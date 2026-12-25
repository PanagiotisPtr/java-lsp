mod analysis;
mod binary;
mod bsp;
mod cache;
mod eclipse;
mod import;
mod languages;
mod modules;
mod project;
mod server;
mod sources;
mod syntax;
mod text;
mod types;
mod workspace;
use lsp_server::Connection;
use project::Project;
use serde_json::json;
use std::{env, path::PathBuf, time::Instant};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const METHODS: &[&str] = &[
    "javaLsp/projectModel",
    "javaLsp/resolve",
    "javaLsp/prepareChangeSignature",
    "javaLsp/changeSignature",
    "javaLsp/move",
    "javaLsp/extract",
    "javaLsp/inline",
    "javaLsp/generate",
    "javaLsp/beans",
    "workspace/willRenameFiles",
    "textDocument/diagnostic",
    "textDocument/formatting",
    "textDocument/rangeFormatting",
    "textDocument/semanticTokens/full",
    "textDocument/semanticTokens/range",
    "textDocument/foldingRange",
    "textDocument/selectionRange",
    "textDocument/inlayHint",
    "workspace/symbol",
    "textDocument/signatureHelp",
    "textDocument/definition",
    "textDocument/implementation",
    "textDocument/prepareTypeHierarchy",
    "typeHierarchy/supertypes",
    "typeHierarchy/subtypes",
    "textDocument/prepareCallHierarchy",
    "callHierarchy/incomingCalls",
    "callHierarchy/outgoingCalls",
    "textDocument/typeDefinition",
    "textDocument/references",
    "textDocument/documentHighlight",
    "textDocument/completion",
    "completionItem/resolve",
    "textDocument/codeAction",
    "textDocument/hover",
    "textDocument/documentSymbol",
    "textDocument/rename",
    "textDocument/prepareRename",
];
fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    match args.next().and_then(|a| a.into_string().ok()).as_deref() {
        Some("--version") => println!("java-lsp {}", env!("CARGO_PKG_VERSION")),
        Some("--help" | "-h") => {
            println!(
                "java-lsp [--stdio]\njava-lsp --inspect ROOT [JAR_OR_DIRECTORY ...] [--release N] [--jdk PATH] [--class QUALIFIED_NAME]"
            )
        }
        Some("--inspect") => {
            let root = PathBuf::from(args.next().ok_or("Missing root")?).canonicalize()?;
            let start = Instant::now();
            let project = Project::discover(&root);
            let mut extra = vec![];
            let mut probes = vec![];
            let mut release = None;
            let mut jdk = None;
            while let Some(a) = args.next() {
                if a == "--release" {
                    release = Some(
                        project::version(&args.next().ok_or("Missing release")?.to_string_lossy())
                            .ok_or("Invalid Java release")?,
                    )
                } else if a == "--jdk" {
                    jdk = Some(PathBuf::from(args.next().ok_or("Missing JDK path")?))
                } else if a == "--class" {
                    probes.push(
                        args.next()
                            .ok_or("Missing class name")?
                            .to_string_lossy()
                            .to_string(),
                    )
                } else {
                    extra.push(PathBuf::from(a))
                }
            }
            let primary = project.primary(&root);
            let release = release.or_else(|| project::release_hint(primary));
            let home = jdk.or_else(|| project::select_home(release));
            let default = project::LocalClasspath::default();
            let classpath = project.classpaths.get(primary).unwrap_or(&default);
            let libs = classpath.libraries_for(&extra, home.clone(), release);
            let mut methods = serde_json::Map::new();
            let mut details = serde_json::Map::new();
            for name in probes {
                let base = types::base(&name);
                if let Some(c) = libs.declared(base) {
                    details.insert(
                        name.clone(),
                        json!({
                            "archive":libs.archive(base),"coordinates":libs.archive(base).and_then(import::download::coordinates),"classVersion":c.major,"source":c.source,
                            "language":c.metadata,"parents":c.parents,"typeParameters":c.types,
                        }),
                    );
                }
                let value=libs.methods(&name).map(|ms|ms.iter().filter(|m|!m.field()).map(|m|json!({
                    "name":m.name,"args":m.args,"returnType":m.result,"generic":m.generic,"static":m.static_(),
                    "owner":m.owner,"sourceName":m.alias,"parameters":m.params,"flags":m.flags,"receiver":m.receiver
                })).collect::<Vec<_>>());
                methods.insert(name, json!(value));
            }
            let errors = project
                .files
                .values()
                .filter(|f| !f.text.errors.is_empty())
                .map(|f| &f.uri)
                .collect::<Vec<_>>();
            println!(
                "{}",
                json!({"sources":project.files.len(),"reused":project.reused,"parseErrors":errors,
                "declaredClasses": project.files.values().map(|f|f.classes.len()).sum::<usize>(),
                "members": project.files.values().map(|f|f.methods.len()).sum::<usize>(),"buildFiles":project.builds,"javaHome":home,"release":libs.release,
                "classes":libs.count(),"localJars":classpath.entries.iter().filter(|p|p.is_file()).count(),"classDirectories":libs.class_dirs().count(),"incomplete":project.incomplete||!libs.unavailable.is_empty()||extra.is_empty()&&classpath.blocked.iter().any(|(test,_)| !test),"elapsedMs":start.elapsed().as_millis(),"methods":methods,"details":details})
            );
        }
        None | Some("--stdio") => {
            let (conn, io) = Connection::stdio();
            server::serve(&conn)?;
            drop(conn);
            io.join()?;
        }
        _ => return Err("Use --help to see command-line options".into()),
    }
    Ok(())
}

fn file_path(uri: &str) -> Option<PathBuf> {
    Url::parse(uri).ok()?.to_file_path().ok()
}
