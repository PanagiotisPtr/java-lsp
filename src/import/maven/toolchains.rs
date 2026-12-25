//! Match Maven's effective compiler and toolchains plugin configuration.
//! Read only the settings paths reported by Maven in a trusted import.
use super::*;
use std::collections::BTreeSet;

struct Jdk {
    home: PathBuf,
    provides: BTreeMap<String, String>,
}

impl Jdk {
    fn matches(&self, key: &str, want: &str) -> bool {
        self.provides.get(key).is_some_and(|actual| match key {
            "version" => version(actual, want),
            "env" => actual.split(',').any(|name| name == want),
            _ => actual.eq_ignore_ascii_case(want),
        })
    }
}

#[derive(Default)]
pub(super) struct Toolchains {
    files: BTreeSet<PathBuf>,
    variables: BTreeSet<String>,
    properties: BTreeMap<String, String>,
    jdks: Vec<Jdk>,
    installed: Vec<Jdk>,
    runtime: Option<PathBuf>,
}

// Maven compares numeric JDK components, treating trailing zeroes as
// insignificant. Bare versions are exact, not a prefix or lower bound.
fn numeric(s: &str) -> Option<Vec<u32>> {
    let mut parts = s
        .split(['.', '_', '-', '+'])
        .map(str::parse)
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    while parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

fn version(provided: &str, required: &str) -> bool {
    if provided.eq_ignore_ascii_case(required) {
        return true;
    }
    let Some(actual) = numeric(provided) else {
        return false;
    };
    if !required.starts_with(['[', '(']) {
        return numeric(required).is_some_and(|v| actual == v);
    }
    // A union such as (,11],[17,22) is legal too.
    let mut rest = required;
    while let Some(end) = rest.find([']', ')']) {
        if end < 2 || !rest.starts_with(['[', '(']) {
            return false;
        }
        let closed = rest.starts_with('[');
        let last = rest.as_bytes()[end] == b']';
        let spec = &rest[1..end];
        let (start, stop) = spec.split_once(',').unwrap_or((spec, spec));
        let lower = start.trim();
        let upper = stop.trim();
        if (lower.is_empty() || numeric(lower).is_some_and(|v| actual > v || closed && actual == v))
            && (upper.is_empty()
                || numeric(upper).is_some_and(|v| actual < v || last && actual == v))
        {
            return true;
        }
        rest = rest[end + 1..].trim_start_matches([',', ' ']);
    }
    false
}

impl Toolchains {
    pub(super) fn read(root: &Path, log: &str, effective: &str) -> Self {
        let needed =
            effective.contains("<jdkToolchain") || effective.contains("maven-toolchains-plugin");
        let mut result = Self::default();
        let mut paths = Vec::new();
        for line in log.lines() {
            if let Some((_, runtime)) = line
                .strip_prefix("Java version: ")
                .and_then(|l| l.rsplit_once(", runtime: "))
            {
                let mut home = PathBuf::from(runtime.trim());
                if home.ends_with("jre")
                    && home.parent().is_some_and(|p| p.join("bin/javac").is_file())
                {
                    home.pop();
                }
                result.runtime = Some(home);
            }
            let Some((_, reading)) = line.split_once("[DEBUG] Reading ") else {
                continue;
            };
            let Some((kind, value)) = reading.split_once(" from ") else {
                continue;
            };
            let file = PathBuf::from(value.trim());
            if !file.is_absolute() {
                continue;
            }
            match kind {
                "user settings" | "global settings" => (),
                "user toolchains" | "global toolchains" if needed => paths.push(file.clone()),
                _ => continue,
            }
            result.files.insert(file);
        }
        if needed
            && paths.is_empty()
            && let Some(home) = Build::Maven.user_home()
        {
            let path = home.join("toolchains.xml");
            result.files.insert(path.clone());
            paths.push(path);
        }
        // Maven reads global settings first, then merges user entries
        // ahead of them. Preserve document order inside each file.
        for path in paths.into_iter().rev() {
            if !path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 4 * 1024 * 1024)
            {
                continue;
            }
            let Ok(xml) = fs::read_to_string(path) else {
                continue;
            };
            let Ok(doc) = Document::parse(&xml) else {
                continue;
            };
            for node in doc
                .root_element()
                .children()
                .filter(|n| n.has_tag_name("toolchain"))
            {
                if text(node, "type") != Some("jdk") {
                    continue;
                }
                let Some(raw) = child(node, "configuration").and_then(|c| text(c, "jdkHome"))
                else {
                    continue;
                };
                let Some(home) = result
                    .expand(raw)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                else {
                    continue;
                };
                result.files.insert(home.join("release"));
                if project::jdk_version(&home).is_none() || !home.join("bin/javac").is_file() {
                    continue;
                }
                let provides = child(node, "provides")
                    .into_iter()
                    .flat_map(|p| p.children())
                    .filter(Node::is_element)
                    .filter_map(|n| {
                        Some((n.tag_name().name().into(), result.expand(n.text()?.trim())?))
                    })
                    .collect();
                result.jdks.push(Jdk { home, provides });
            }
        }
        if effective.contains("select-jdk-toolchain") {
            // The help plugin does not include command-line properties
            // unless referenced explicitly in the POM.
            let file = root.join(".mvn/maven.config");
            if file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024)
                && let Ok(config) = fs::read_to_string(file)
            {
                for line in config.lines() {
                    if let Some((key, value)) = line
                        .trim()
                        .strip_prefix("-Dtoolchain.jdk.")
                        .and_then(|s| s.split_once('='))
                    {
                        result.properties.insert(key.into(), value.into());
                    }
                }
            }
            result.discover();
        }
        result
    }

    fn expand(&mut self, mut value: &str) -> Option<String> {
        let mut expanded = String::new();
        while let Some((before, tail)) = value.split_once("${") {
            let (property, after) = tail.split_once('}')?;
            expanded.push_str(before);
            let name = match property {
                "java.home" => {
                    expanded.push_str(self.runtime.as_ref()?.to_str()?);
                    value = after;
                    continue;
                }
                "user.home" => "HOME",
                _ => property.strip_prefix("env.")?,
            };
            if name.is_empty() || name.len() > 256 || name.contains(['=', '\0']) {
                return None;
            }
            self.variables.insert(name.to_owned());
            expanded.push_str(&std::env::var(name).ok()?);
            value = after;
        }
        expanded.push_str(value);
        Some(expanded)
    }

    pub(super) fn record(self, model: &mut Model) {
        if let Some(set) = model.first_mut() {
            set.config_files = self.files.into_iter().collect();
            set.config_env = self.variables.into_iter().collect();
        }
    }

    fn matching(&self, req: Node<'_, '_>) -> Option<PathBuf> {
        self.jdks
            .iter()
            .find(|jdk| {
                req.children()
                    .filter(Node::is_element)
                    .all(|n| jdk.matches(n.tag_name().name(), n.text().unwrap_or("").trim()))
            })
            .map(|j| j.home.clone())
    }

    // The discovery goal considers the running JDK, declared toolchains
    // and installed candidates in that order. Read release metadata
    // without running the java executable found at a candidate path.
    fn discover(&mut self) {
        let mut homes = BTreeMap::<PathBuf, Vec<String>>::new();
        for (k, v) in std::env::vars_os() {
            if let Some(key) = k
                .to_str()
                .filter(|s| s.starts_with("JAVA") && s.ends_with("_HOME"))
            {
                self.variables.insert(key.into());
                homes.entry(PathBuf::from(v)).or_default().push(key.into());
            }
        }
        for h in project::installations(None)
            .into_iter()
            .chain(self.runtime.clone())
        {
            homes.entry(h).or_default();
        }
        for (home, env) in homes {
            if !home.is_absolute() || !home.join("bin/javac").is_file() {
                continue;
            }
            let file = home.join("release");
            let Some(data) = project::jdk_metadata(&home) else {
                continue;
            };
            let mut props = BTreeMap::new();
            for line in data.lines() {
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let key = match key {
                    "JAVA_VERSION" => "version",
                    "IMPLEMENTOR" => "vendor",
                    "JAVA_RUNTIME_VERSION" => "runtime.version",
                    "JAVA_RUNTIME_NAME" => "runtime.name",
                    _ => continue,
                };
                props.insert(key.into(), value.trim_matches('"').to_owned());
            }
            let Some(release) = props.get("version").and_then(|s| project::version(s)) else {
                continue;
            };
            if !env.is_empty() {
                props.insert("env".into(), env.join(","));
            }
            if self.runtime.as_ref() == Some(&home) {
                props.insert("current".into(), "true".into());
            }
            if matches!(release, 8 | 11 | 17 | 21 | 25) {
                props.insert("lts".into(), "true".into());
            }
            self.files.insert(file);
            self.installed.push(Jdk {
                home,
                provides: props,
            });
        }
    }

    fn discovered(&self, build: Node<'_, '_>, conf: Option<Node<'_, '_>>) -> Option<PathBuf> {
        let setting = |name: &str, key: &str| {
            conf.and_then(|c| text(c, name))
                .or_else(|| self.properties.get(key).map(String::as_str))
                .or_else(|| {
                    text(
                        child(build.parent()?, "properties")?,
                        &format!("toolchain.jdk.{key}"),
                    )
                })
        };
        let requirements = [
            ("version", "version"),
            ("vendor", "vendor"),
            ("env", "env"),
            ("runtimeName", "runtime.name"),
            ("runtimeVersion", "runtime.version"),
        ]
        .map(|(name, key)| (key, setting(name, key)));
        let matches = |j: &&Jdk| {
            requirements
                .iter()
                .all(|(key, value)| value.is_none_or(|v| j.matches(key, v)))
        };
        if requirements.iter().all(|(_, v)| v.is_none()) {
            return self.runtime.clone();
        }
        if setting("useJdk", "mode").is_none_or(|s| s == "IfMatch")
            && let Some(runtime) = self
                .installed
                .iter()
                .filter(matches)
                .find(|j| j.provides.contains_key("current"))
        {
            return Some(runtime.home.clone());
        }
        if let Some(declared) = self.jdks.iter().find(matches) {
            return Some(declared.home.clone());
        }
        if setting("discoverToolchains", "discover") == Some("false") {
            return None;
        }
        let order = setting("comparator", "comparator").unwrap_or("lts,current,env,version,vendor");
        self.installed
            .iter()
            .filter(matches)
            .max_by(|a, b| {
                order
                    .split(',')
                    .fold(std::cmp::Ordering::Equal, |cmp, key| {
                        cmp.then_with(|| {
                            let key = key.trim();
                            let a = a.provides.get(key);
                            let b = b.provides.get(key);
                            match key {
                                "version" => {
                                    a.and_then(|s| numeric(s)).cmp(&b.and_then(|s| numeric(s)))
                                }
                                "vendor" => b.cmp(&a),
                                _ => a.is_some().cmp(&b.is_some()),
                            }
                        })
                    })
            })
            .map(|j| j.home.clone())
    }

    pub(super) fn select(
        &self,
        build: Node<'_, '_>,
        compiler: Option<Node<'_, '_>>,
        set: &mut SourceSet,
    ) {
        let override_jdk = set
            .jdk
            .take()
            .or_else(|| compiler.and_then(|req| self.matching(req)));
        let executions = child(build, "plugins")
            .into_iter()
            .flat_map(|ps| ps.children())
            .filter(|&p| text(p, "artifactId") == Some("maven-toolchains-plugin"))
            .filter_map(|p| child(p, "executions"))
            .flat_map(|ex| ex.children());
        for exec in executions {
            if text(exec, "phase") == Some("none") {
                continue;
            }
            let conf = child(exec, "configuration");
            let Some(goals) = child(exec, "goals") else {
                continue;
            };
            if goals.children().any(|g| g.text() == Some("toolchain"))
                && let Some(req) = conf
                    .and_then(|c| child(c, "toolchains"))
                    .and_then(|t| child(t, "jdk"))
            {
                set.jdk = self.matching(req);
            } else if goals
                .children()
                .any(|g| g.text() == Some("select-jdk-toolchain"))
            {
                set.jdk = self.discovered(build, conf);
            } else {
                continue;
            }
            if set.jdk.is_none() {
                set.unresolved.push("Maven JDK toolchain".into());
            }
        }
        // The compiler plugin falls back to the build JDK if its optional
        // per-execution selector finds no matching configured toolchain.
        if override_jdk.is_some() {
            set.jdk = override_jdk;
        }
        if compiler.is_some() && set.jdk.is_none() {
            set.jdk.clone_from(&self.runtime);
        }
    }
}

#[test]
fn jdk_version_constraints_are_not_prefixes() {
    for (actual, requirement, yes) in [
        ("17.0.2", "17", false),
        ("17.0", "17", true),
        ("17", "[17]", true),
        ("17.0.2", "[17,18)", true),
        ("18", "[17,18)", false),
        ("17", "(17,18)", false),
        ("1.8.0_442", "[1.8, 11)", true),
        ("21.0.1", "(,11],[17,22)", true),
        ("14", "(,11],[17,22)", false),
        ("23", "[21,)", true),
        ("21", "[", false),
    ] {
        assert_eq!(
            version(actual, requirement),
            yes,
            "{actual} vs {requirement}"
        );
    }
}
