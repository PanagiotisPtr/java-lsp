//! Collect the effective reactor and its mediated dependency trees. Resolving
//! an ordinary sibling with build-classpath before packaging it fails, so use
//! workspace edges for reactor artifacts and isolated POMs for external JARs.
use super::*;
use roxmltree::{Document, Node};
use std::fmt::Write;

const HELP: &str = "org.apache.maven.plugins:maven-help-plugin:3.5.1:effective-pom";
const TREE: &str = "org.apache.maven.plugins:maven-dependency-plugin:3.7.0:tree";
const CP: &str = "org.apache.maven.plugins:maven-dependency-plugin:3.7.0:build-classpath";

fn command(root: &Path, offline: bool) -> Command {
    let mut cmd = Build::Maven.tool(root, offline);
    cmd.args(["-B", "-ntp", "-Dstyle.color=never"]);
    if offline {
        cmd.arg("--offline");
    }
    cmd
}
fn child<'t>(n: Node<'t, 't>, name: &str) -> Option<Node<'t, 't>> {
    n.children().find(|c| c.has_tag_name(name))
}
fn text<'t>(n: Node<'t, 't>, key: &str) -> Option<&'t str> {
    child(n, key)?
        .text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
fn gav(n: Node<'_, '_>) -> Option<String> {
    Some(format!(
        "{}:{}:{}",
        text(n, "groupId")?,
        text(n, "artifactId")?,
        text(n, "version")?
    ))
}
fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn coord(v: &Value) -> String {
    format!(
        "{}:{}:{}",
        field(v, "groupId"),
        field(v, "artifactId"),
        field(v, "version")
    )
}

fn trees(log: &Path) -> Result<HashMap<String, Value>> {
    let lines = fs::read_to_string(log)?;
    let mut tree = String::new();
    let mut results = HashMap::new();
    for line in lines.lines() {
        let line = line.split_once("[INFO] ").map_or(line, |(_, s)| s);
        if line == "{" {
            tree.clear()
        }
        if line == "{" || !tree.is_empty() {
            tree.push_str(line)
        }
        if line == "}" {
            if let Ok(v) = serde_json::from_str::<Value>(&tree)
                && v["artifactId"].is_string()
            {
                results.insert(coord(&v), v);
            }
            tree.clear()
        }
    }
    Ok(results)
}

fn module_dir(p: Node<'_, '_>, root: &Path) -> Option<PathBuf> {
    let build = child(p, "build")?;
    for (field, suffix) in [
        ("sourceDirectory", "src/main/java"),
        ("testSourceDirectory", "src/test/java"),
        ("scriptSourceDirectory", "src/main/scripts"),
        ("directory", "target"),
    ] {
        let Some(path) = text(build, field).map(Path::new) else {
            continue;
        };
        if path.ends_with(suffix)
            && let Some(dir) = path.ancestors().nth(Path::new(suffix).components().count())
            && dir.join("pom.xml").is_file()
        {
            return Some(dir.into());
        }
    }
    Some(root.into())
}

// Effective POM executions already include inherited plugin configuration.
// Test compilation may override main language flags inside default-testCompile.
fn compiler(p: Node<'_, '_>, plugin: Option<Node<'_, '_>>, set: &mut SourceSet, test: bool) {
    let conf = plugin.and_then(|m| child(m, "configuration"));
    let goal = if test { "testCompile" } else { "compile" };
    let execution = plugin
        .and_then(|m| child(m, "executions"))
        .into_iter()
        .flat_map(|e| e.children())
        .filter(|e| e.has_tag_name("execution"))
        .filter(|&e| {
            child(e, "goals").is_some_and(|g| g.children().any(|n| n.text() == Some(goal)))
        })
        .max_by_key(|&e| text(e, "id").is_some_and(|id| id.starts_with("default-")))
        .and_then(|e| child(e, "configuration"));
    let setting = |name: &str| {
        execution
            .and_then(|c| text(c, name))
            .or_else(|| conf.and_then(|c| text(c, name)))
            .or_else(|| text(child(p, "properties")?, &format!("maven.compiler.{name}")))
    };
    let level = |key| setting(key).and_then(project::version);
    let args = execution
        .and_then(|c| child(c, "compilerArgs"))
        .or_else(|| conf.and_then(|c| child(c, "compilerArgs")))
        .into_iter()
        .flat_map(|a| a.children())
        .filter(Node::is_element)
        .filter_map(|a| a.text().map(str::trim))
        .collect::<Vec<_>>();
    let release = args.iter().enumerate().find_map(|(i, arg)| {
        let v = if *arg == "--release" {
            *args.get(i + 1)?
        } else {
            arg.strip_prefix("--release=")?
        };
        project::version(v)
    });
    let flags = if test {
        &[
            "testRelease",
            "release",
            "testTarget",
            "target",
            "testSource",
            "source",
        ][..]
    } else {
        &["release", "target", "source"][..]
    };
    set.release = release.or_else(|| flags.iter().find_map(|k| level(k)));
    set.preview = setting("enablePreview") == Some("true") || args.contains(&"--enable-preview");
    let generated = if test {
        "generatedTestSourcesDirectory"
    } else {
        "generatedSourcesDirectory"
    };
    if let Some(path) = setting(generated) {
        set.generated.push(set.dir.join(path))
    }
    if let Some(path) = setting("executable")
        .map(Path::new)
        .filter(|p| p.is_absolute())
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        set.jdk = Some(path.into());
    }
}

fn source_set(p: Node<'_, '_>, dir: &Path, test: bool) -> Option<SourceSet> {
    let scope = if test { "test" } else { "main" };
    let build = child(p, "build")?;
    let key = |normal, tests| if test { tests } else { normal };
    let mut set = SourceSet {
        id: format!("{}#{scope}", gav(p)?),
        dir: dir.into(),
        scope: scope.into(),
        ..SourceSet::default()
    };
    if test {
        set.deps.push(format!("{}#main", gav(p)?))
    }
    for lang in ["java", "kotlin", "scala"] {
        set.roots.push(if lang == "java" {
            PathBuf::from(text(build, key("sourceDirectory", "testSourceDirectory"))?)
        } else {
            dir.join("src").join(scope).join(lang)
        })
    }
    set.outputs.push(PathBuf::from(text(
        build,
        key("outputDirectory", "testOutputDirectory"),
    )?));
    let out = PathBuf::from(text(build, "directory")?);
    set.generated
        .push(out.join(key("generated-sources", "generated-test-sources")));
    if let Some(props) = child(p, "properties") {
        set.kotlin = text(props, "kotlin.version").map(str::to_owned);
        set.scala = text(props, "scala.version").map(str::to_owned);
    }
    let plugins = child(build, "plugins")
        .into_iter()
        .flat_map(|ps| ps.children().filter(Node::is_element));
    let javac = plugins
        .clone()
        .find(|&n| text(n, "artifactId") == Some("maven-compiler-plugin"));
    compiler(p, javac, &mut set, test);
    for plugin in plugins {
        let id = text(plugin, "artifactId")?;
        if id == "kotlin-maven-plugin" {
            let config = child(plugin, "configuration");
            set.kotlin_module = config
                .and_then(|c| text(c, "moduleName"))
                .or_else(|| text(p, "artifactId"))
                .map(str::to_owned);
            for execution in child(plugin, "executions")
                .into_iter()
                .flat_map(|e| e.children())
            {
                let goal = key("compile", "test-compile");
                if child(execution, "goals")
                    .is_some_and(|goals| goals.children().any(|g| g.text() == Some(goal)))
                    && let Some(conf) = child(execution, "configuration")
                {
                    if let Some(name) = text(conf, "moduleName") {
                        set.kotlin_module = Some(name.into())
                    }
                    if let Some(dirs) = child(conf, "sourceDirs") {
                        set.roots.extend(
                            dirs.children()
                                .filter(Node::is_element)
                                .filter_map(|d| d.text())
                                .map(|s| dir.join(s.trim())),
                        );
                    }
                }
            }
            if let Some(args) = child(plugin, "configuration").and_then(|c| child(c, "args")) {
                set.kotlin_flags.extend(
                    args.children()
                        .filter(Node::is_element)
                        .filter_map(|a| a.text())
                        .filter(|s| {
                            matches!(
                                *s,
                                "-Xcontext-parameters"
                                    | "-Xwhen-guards"
                                    | "-Xmulti-dollar-interpolation"
                                    | "-Xexplicit-backing-fields"
                            )
                        })
                        .map(str::to_owned),
                );
            }
            if let Some(level) = child(plugin, "configuration")
                .and_then(|c| text(c, "languageVersion"))
                .or_else(|| text(plugin, "version"))
            {
                set.kotlin = Some(level.to_owned())
            }
        } else if id == "scala-maven-plugin"
            && let Some(level) =
                child(plugin, "configuration").and_then(|c| text(c, "scalaVersion"))
        {
            set.scala = Some(level.to_owned())
        }
        for execution in plugin.descendants().filter(|n| n.has_tag_name("execution")) {
            let relevant = execution
                .descendants()
                .filter(|n| n.has_tag_name("goal"))
                .filter_map(|n| n.text())
                .any(|goal| {
                    matches!(
                        goal,
                        "add-source" | "add-test-source" | "compile" | "test-compile"
                    ) && goal.contains("test") == test
                });
            if relevant {
                for source in execution
                    .descendants()
                    .filter(|n| n.has_tag_name("source") || n.has_tag_name("sourceDir"))
                {
                    if let Some(s) = source.text().map(str::trim)
                        && !s.is_empty()
                        && (s.contains('/') || id == "build-helper-maven-plugin")
                    {
                        let path = dir.join(s);
                        if !set.roots.contains(&path) {
                            set.roots.push(path)
                        }
                    }
                }
            }
        }
    }
    Some(set)
}

fn dependencies(
    tree: &Value,
    reactor: &HashMap<String, PathBuf>,
    set: &mut SourceSet,
) -> Result<String> {
    let mut xml = String::new();
    let mut stack = vec![tree];
    while let Some(node) = stack.pop() {
        if let Some(children) = node["children"].as_array() {
            stack.extend(children.iter().rev())
        }
        let scope = field(node, "scope");
        if scope.is_empty() || set.scope == "main" && matches!(scope, "runtime" | "test") {
            continue;
        }
        if field(node, "type") == "pom" || scope == "system" {
            continue;
        }
        let id = coord(node);
        let classifier = field(node, "classifier");
        if reactor.contains_key(&id) {
            let test = classifier == "tests" || field(node, "type") == "test-jar";
            set.deps
                .push(format!("{id}#{}", if test { "test" } else { "main" }));
            continue;
        }
        xml.push_str("<dependency>");
        for key in ["groupId", "artifactId", "version", "type", "classifier"] {
            let value = field(node, key);
            if value.contains(['&', '<', '>']) {
                return Err("Invalid dependency coordinate".into());
            }
            if !value.is_empty() {
                write!(xml, "<{key}>{value}</{key}>")?
            }
        }
        xml.push_str("<exclusions><exclusion><groupId>*</groupId><artifactId>*</artifactId></exclusion></exclusions></dependency>");
    }
    Ok(xml)
}

fn header(id: &str) -> String {
    format!(
        "<project><modelVersion>4.0.0</modelVersion><groupId>java.lsp.model</groupId><artifactId>{id}</artifactId><version>1</version><packaging>pom</packaging>"
    )
}

pub(super) fn maven(root: &Path, tmp: &Path, offline: bool) -> Result<Model> {
    let effective = tmp.join("effective.xml");
    let log = tmp.join("reactor.log");
    run(command(root, offline)
        .arg(HELP)
        .arg(format!("-Doutput={}", effective.display()))
        // A project may set -q in .mvn/maven.config. Keep the structured
        // tree visible in our private log without enabling other verbose output.
        .args([
            TREE,
            "-DoutputType=json",
            "-Dorg.slf4j.simpleLogger.log.org.apache.maven.plugins.dependency=info",
        ])
        .stdout(fs::File::create(&log)?))?;
    let trees = trees(&log)?;
    let text_xml = fs::read_to_string(&effective)?;
    let doc = Document::parse(&text_xml)?;
    let projects: Vec<_> = doc
        .root_element()
        .descendants()
        .filter(|n| n.has_tag_name("project") && n.ancestors().count() <= 3)
        .collect();
    let reactor: HashMap<_, _> = projects
        .iter()
        .filter_map(|&p| Some((gav(p)?, module_dir(p, root)?)))
        .collect();
    let mut aggregator = header("resolved") + "<modules>";
    let mut sets = vec![];
    let mut fetch = vec![];
    for p in projects {
        let id = gav(p).ok_or("Project without coordinates")?;
        let dir = reactor.get(&id).ok_or("Missing Maven build path")?;
        if text(p, "packaging") == Some("pom") && !dir.join("src").is_dir() {
            continue;
        }
        let tree = trees.get(&id).ok_or("Missing module dependency tree")?;
        let repositories = child(p, "repositories").map_or("", |n| &text_xml[n.range()]);
        for test in [false, true] {
            let mut set = source_set(p, dir, test).ok_or("Missing Maven source roots")?;
            let deps = dependencies(tree, &reactor, &mut set)?;
            for d in child(p, "dependencies")
                .into_iter()
                .flat_map(|d| d.children())
            {
                if let Some(path) = text(d, "systemPath") {
                    set.classpath.push(PathBuf::from(path))
                }
            }
            if !deps.is_empty() {
                let name = format!("target{}", sets.len());
                let folder = tmp.join(&name);
                fs::create_dir(&folder)?;
                write!(aggregator, "<module>{name}</module>")?;
                let xml = format!(
                    "{}{repositories}<dependencies>{deps}</dependencies></project>",
                    header(&name)
                );
                fs::write(folder.join("pom.xml"), xml)?;
                fetch.push((sets.len(), folder.join("classpath")));
            }
            sets.push(set);
        }
    }
    if !fetch.is_empty() {
        let pom = tmp.join("pom.xml");
        fs::write(&pom, aggregator + "</modules></project>")?;
        run(command(root, offline)
            .arg("-f")
            .arg(&pom)
            .args([CP, "-Dmdep.outputFile=classpath"]))?;
        for (index, output) in fetch {
            let data = fs::read_to_string(output)?;
            sets[index]
                .classpath
                .extend(std::env::split_paths(data.trim()).filter(|p| p.is_absolute()))
        }
    }
    Ok(sets)
}
