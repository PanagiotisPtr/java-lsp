//! Collect the effective reactor and its mediated dependency trees. Resolving
//! an ordinary sibling with build-classpath before packaging it fails, so use
//! workspace edges for reactor artifacts and isolated POMs for external JARs.
mod toolchains;
use super::*;
use roxmltree::{Document, Node};
use std::fmt::Write;
use toolchains::Toolchains;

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

fn trees(lines: &str) -> HashMap<String, Value> {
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
    results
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
fn compiler(
    p: Node<'_, '_>,
    build: Node<'_, '_>,
    plugin: Option<Node<'_, '_>>,
    set: &mut SourceSet,
    test: bool,
    tools: &Toolchains,
) {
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
    let release = javac_release(&args);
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
    let selector = execution
        .and_then(|c| child(c, "jdkToolchain"))
        .or_else(|| conf.and_then(|c| child(c, "jdkToolchain")));
    tools.select(build, selector, set);
}

fn source_set(p: Node<'_, '_>, dir: &Path, test: bool, tools: &Toolchains) -> Option<SourceSet> {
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
    compiler(p, build, javac, &mut set, test, tools);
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

fn dependencies<'a>(
    tree: &'a Value,
    reactor: &HashMap<String, PathBuf>,
    set: &mut SourceSet,
) -> Vec<&'a Value> {
    let mut deps = vec![];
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
        deps.push(node);
    }
    deps
}

fn write_dependency(node: &Value, xml: &mut String) -> Result<()> {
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
    Ok(())
}

fn header(id: &str) -> String {
    format!(
        "<project><modelVersion>4.0.0</modelVersion><groupId>java.lsp.model</groupId><artifactId>{id}</artifactId><version>1</version><packaging>pom</packaging>"
    )
}

struct Fetch<'a> {
    index: usize,
    repositories: &'a str,
    deps: Vec<&'a Value>,
}

// Match only complete artifact IDs from Maven's resolution error for this
// specific temporary module. Never publish raw diagnostics or repository URLs.
fn missing_artifacts(log: &str, index: usize) -> std::collections::HashSet<&str> {
    log.split_once(&format!(
        " on project target{index}: Could not resolve dependencies"
    ))
    .and_then(|(_, failure)| failure.split("Failed to execute goal").next())
    .unwrap_or("")
    .split_ascii_whitespace()
    .map(|s| s.trim_matches([',', ';', ':']))
    .filter(|s| s.contains(':'))
    .collect()
}
fn artifact_key(dep: &Value) -> String {
    let ext = match field(dep, "type") {
        "test-jar" | "bundle" | "maven-plugin" => "jar",
        other => other,
    };
    [
        field(dep, "groupId"),
        field(dep, "artifactId"),
        ext,
        field(dep, "classifier"),
        field(dep, "version"),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(":")
}

// Walk from the longest possible group prefix. A project may use both
// org.example:util and example:util at the same version.
fn resolved_id<'a>(ids: &'a HashMap<PathBuf, String>, archive: &Path) -> Option<&'a String> {
    let mut parts = archive.parent()?.components();
    while parts.next().is_some() {
        if let Some(id) = ids.get(parts.as_path()) {
            return Some(id);
        }
    }
    None
}

fn classpaths(
    root: &Path,
    tmp: &Path,
    offline: bool,
    sets: &mut Model,
    mut requests: Vec<Fetch<'_>>,
) -> Result<()> {
    let pom = tmp.join("pom.xml");
    let log = tmp.join("resolution.log");
    // Run once for the common case. On a partial failure keep all successful
    // targets and retry only the failed ones without their missing artifacts.
    for attempt in 0..2 {
        if requests.is_empty() {
            return Ok(());
        }
        let mut aggregator = header("resolved") + "<modules>";
        for request in &requests {
            let name = format!("target{}", request.index);
            let folder = tmp.join(&name);
            fs::create_dir_all(&folder)?;
            write!(aggregator, "<module>{name}</module>")?;
            let mut xml = header(&name) + request.repositories + "<dependencies>";
            for node in &request.deps {
                write_dependency(node, &mut xml)?;
            }
            fs::write(folder.join("pom.xml"), xml + "</dependencies></project>")?;
        }
        fs::write(&pom, aggregator + "</modules></project>")?;
        let status = run(command(root, offline)
            .arg("-f")
            .arg(&pom)
            .args(["-q", "--fail-at-end", CP, "-Dmdep.outputFile=classpath"])
            .stdout(fs::File::create(&log)?));
        if attempt != 0 && status.is_err() {
            return status;
        }
        let log = if status.is_err() {
            fs::read_to_string(&log)?
        } else {
            String::new()
        };
        let mut retry = vec![];
        let mut partial = false;
        for mut request in requests {
            let index = request.index;
            let file = tmp.join(format!("target{index}/classpath"));
            if file.is_file() {
                let data = fs::read_to_string(file)?;
                // Match the exact group/artifact/version suffix, independent
                // of cache location or the dependency plugin's output order.
                let ids = request
                    .deps
                    .iter()
                    .map(|d| {
                        let dir = PathBuf::from(field(d, "groupId").replace('.', "/"))
                            .join(field(d, "artifactId"))
                            .join(field(d, "version"));
                        (dir, coord(d))
                    })
                    .collect::<HashMap<_, _>>();
                let set = &mut sets[index];
                for path in std::env::split_paths(data.trim()).filter(|p| p.is_absolute()) {
                    if let Some(id) = resolved_id(&ids, &path)
                        && download::needs_mapping(&path, id)
                    {
                        set.artifacts.insert(path.clone(), id.clone());
                    }
                    set.classpath.push(path);
                }
                continue;
            }
            let missing = missing_artifacts(&log, index);
            request.deps.retain(|d| {
                if !missing.contains(artifact_key(d).as_str()) {
                    return true;
                }
                let id = if field(d, "classifier").is_empty() {
                    coord(d)
                } else {
                    artifact_key(d)
                };
                sets[index].unresolved.push(id);
                false
            });
            if sets[index].unresolved.is_empty() {
                return Err("Missing Maven classpath".into());
            }
            partial = true;
            if !request.deps.is_empty() {
                retry.push(request);
            }
        }
        if !partial {
            return status;
        }
        requests = retry;
    }
    Ok(())
}

pub(super) fn maven(root: &Path, tmp: &Path, offline: bool) -> Result<Model> {
    let effective = tmp.join("effective.xml");
    let log = tmp.join("reactor.log");
    run(command(root, offline)
        // The launcher has already resolved wrapper flags, -t, -gt and
        // alternative settings. Request their paths, not a settings dump.
        .args(["-V", "-Dorg.slf4j.simpleLogger.log.org.apache.maven.cli.MavenCli=debug",
            "-Dorg.slf4j.simpleLogger.log.org.apache.maven.cli.configuration.SettingsXmlConfigurationProcessor=debug"])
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
    let output = fs::read_to_string(log)?;
    let trees = trees(&output);
    let text_xml = fs::read_to_string(&effective)?;
    let tools = Toolchains::read(root, &output, &text_xml);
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
            let mut set = source_set(p, dir, test, &tools).ok_or("Missing Maven source roots")?;
            let deps = dependencies(tree, &reactor, &mut set);
            for d in child(p, "dependencies")
                .into_iter()
                .flat_map(|d| d.children())
            {
                if let Some(path) = text(d, "systemPath") {
                    set.classpath.push(PathBuf::from(path))
                }
            }
            if !deps.is_empty() {
                fetch.push(Fetch {
                    index: sets.len(),
                    repositories,
                    deps,
                });
            }
            sets.push(set);
        }
    }
    tools.record(&mut sets);
    classpaths(root, tmp, offline, &mut sets, fetch)?;
    Ok(sets)
}

#[test]
fn maven_coordinate_retains_every_group_segment() {
    let ids = HashMap::from([
        (
            PathBuf::from("example/util/1"),
            "example:util:1".to_string(),
        ),
        (
            PathBuf::from("org/example/util/1"),
            "org.example:util:1".to_string(),
        ),
    ]);
    for (id, value) in &ids {
        let jar = Path::new("/var/custom-cache").join(id).join("util-1.jar");
        assert_eq!(resolved_id(&ids, &jar), Some(value));
    }
}

#[test]
fn unavailable_artifacts_are_specific_to_the_target_classifier_and_version() {
    let log = "[ERROR] Failed to execute goal on project target1: Could not resolve dependencies for project x
[ERROR] dependency: com.example:app:jar:tests:1.0 (compile)
[ERROR] Failed to execute goal on project target10: Could not resolve dependencies for project y
[ERROR] dependency: com.example:app:jar:1.0 (compile)";
    let mut dep = serde_json::json!({"groupId":"com.example","artifactId":"app",
        "version":"1.0","type":"test-jar","classifier":"tests"});
    let first = missing_artifacts(log, 1);
    let other = missing_artifacts(log, 10);
    assert!(first.contains(artifact_key(&dep).as_str()));
    assert!(!other.contains(artifact_key(&dep).as_str()));
    dep["classifier"] = Value::Null;
    dep["type"] = "jar".into();
    assert!(!first.contains(artifact_key(&dep).as_str()));
    assert!(other.contains(artifact_key(&dep).as_str()));
    dep["version"] = "1".into();
    assert!(!other.contains(artifact_key(&dep).as_str()));
}
