//! Import Eclipse-style classpaths. Libraries outside the workspace are
//! read only when trusted. Never evaluate arbitrary environment variables.
use super::{
    Access, LocalClasspath, Project,
    graph::{self, Definition, Dependency, Entry, Library},
    metadata,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use roxmltree::{Document, Node};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

fn expand(base: &Path, location: &str) -> Option<PathBuf> {
    if location.starts_with("file:") {
        return crate::file_path(location);
    }
    let (key, tail) = location.split_once('/').unwrap_or((location, ""));
    let dir = if key == "PROJECT_LOC" {
        base
    } else {
        let n = key
            .strip_prefix("PARENT-")?
            .strip_suffix("-PROJECT_LOC")?
            .parse()
            .ok()?;
        base.ancestors().nth(n)?
    };
    Some(dir.join(tail))
}
pub(super) fn variable(key: &str) -> Option<PathBuf> {
    let env = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let home = || env("HOME");
    match key {
        "M2_REPO" => env("M2_REPO")
            .or_else(|| env("MAVEN_REPO_LOCAL"))
            .or_else(|| Some(home()?.join(".m2/repository"))),
        "GRADLE_USER_HOME" => env(key).or_else(|| Some(home()?.join(".gradle"))),
        "IVY_HOME" => env(key).or_else(|| Some(home()?.join(".ivy2"))),
        _ => None,
    }
}

fn flag(n: Node<'_, '_>, key: &str) -> bool {
    n.attribute(key) == Some("true")
        || n.descendants().any(|a| {
            a.has_tag_name("attribute")
                && (a.attribute("name") == Some(key) && a.attribute("value") == Some("true")
                    || key == "test"
                        && a.attribute("name") == Some("gradle_scope")
                        && a.attribute("value") == Some("test"))
        })
}

// A nested source root has its own filters. Test the most specific root,
// including roots with no filter of their own.
#[derive(Clone, Default)]
pub(crate) struct Filters(BTreeMap<PathBuf, (GlobSet, GlobSet)>);

impl Filters {
    pub(crate) fn matches(&self, path: &Path) -> bool {
        if self.0.is_empty() {
            return true;
        }
        path.ancestors()
            .find_map(|dir| {
                let (allow, deny) = self.0.get(dir)?;
                let rel = path.strip_prefix(dir).ok()?;
                Some((allow.is_empty() || allow.is_match(rel)) && !deny.is_match(rel))
            })
            .unwrap_or(true)
    }
    pub(crate) fn contains(&self, uri: &str) -> bool {
        self.0.is_empty() || crate::file_path(uri).is_some_and(|p| self.matches(&p))
    }
}

fn patterns(raw: Option<&str>) -> Option<GlobSet> {
    let mut set = GlobSetBuilder::new();
    let raw = raw.unwrap_or("");
    if raw.len() > 64 * 1024 {
        return None;
    }
    for (i, s) in raw.split('|').filter(|s| !s.is_empty()).enumerate() {
        if i >= 1024 || s.len() > 4096 {
            return None;
        }
        let mut pattern = s
            .replace('[', "[[]")
            .replace('{', "[{]")
            .replace('}', "[}]");
        if s.ends_with('/') {
            pattern.push_str("**");
        }
        set.add(
            GlobBuilder::new(&pattern)
                .literal_separator(true)
                .build()
                .ok()?,
        );
    }
    set.build().ok()
}

fn release(level: &str) -> Option<u8> {
    super::version(level).filter(|n| (8..=25).contains(n))
}

// Register names before resolving project references. An Eclipse project
// may have a different name from its directory, even in a fresh checkout.
pub(super) fn describe(
    root: &Path,
    base: &Path,
    cp: &mut LocalClasspath,
    access: Access<'_>,
) -> Option<String> {
    let real = base.canonicalize().ok()?;
    if access.explicit || metadata::managed(root, &real) {
        return None;
    }
    let project = access.read(root, &base.join(".project"))?;
    let doc = Document::parse(&project).ok()?;
    let name = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("name"))?
        .text()?
        .trim();
    if matches!(name, "" | "." | "..") || name.contains('/') {
        return None;
    }
    let xml = access.read(root, &base.join(".classpath"))?;
    let entries = Document::parse(&xml).ok()?;
    let dir = |value: &str| {
        if value.starts_with('/') {
            return None;
        }
        let path = access.path(root, &real.join(value), &mut false)?;
        Some(base.join(path.strip_prefix(&real).ok()?))
    };
    let links = links(base, &doc);
    let project = Names::from([(name.to_owned(), base.to_owned())]);
    for n in entries
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("classpathentry"))
    {
        let Some(path) = n.attribute("path") else {
            continue;
        };
        match n.attribute("kind") {
            Some("src") if !path.starts_with('/') => {
                if let Some(src) = dir(path) {
                    if flag(n, "test") {
                        cp.test_roots.push(src.clone());
                    }
                    if n.has_attribute("including") || n.has_attribute("excluding") {
                        if let (Some(allow), Some(deny)) = (
                            patterns(n.attribute("including")),
                            patterns(n.attribute("excluding")),
                        ) {
                            cp.filters.0.insert(src.clone(), (allow, deny));
                        } else {
                            cp.blocked.push((flag(n, "test"), "Source patterns".into()));
                            cp.excluded.push(src.clone());
                        }
                    }
                    cp.source_roots.push(src);
                } else {
                    cp.blocked.push((flag(n, "test"), "Source folder".into()));
                }
            }
            Some(kind @ ("lib" | "var")) => {
                // Prune attachment directories before walking for builds. A
                // source distribution can itself contain a pom.xml.
                if let Some(raw) = n.attribute("sourcepath")
                    && let Some(src) = location(
                        base,
                        &links,
                        Some(&project),
                        raw,
                        kind == "var" && !raw.starts_with('/'),
                    )
                    && let Some(path) = access.path(root, &src, &mut false)
                    && let Ok(rel) = path.strip_prefix(&real)
                    && !rel.as_os_str().is_empty()
                    && path.is_dir()
                {
                    cp.excluded.push(base.join(rel));
                }
            }
            Some("con") if path.starts_with("org.eclipse.jdt.launching.JRE_CONTAINER/") => {
                cp.runtime = path
                    .rsplit('/')
                    .next()
                    .and_then(|s| s.strip_prefix("JavaSE-"))
                    .and_then(release);
            }
            _ => {}
        }
        let output = if n.attribute("kind") == Some("output") {
            Some(path)
        } else {
            n.attribute("output")
        };
        if let Some(out) = output.and_then(dir).filter(|p| p != base) {
            cp.excluded.push(out);
        }
    }
    if !cp.filters.0.is_empty() {
        for src in &cp.source_roots {
            cp.filters
                .0
                .entry(src.clone())
                .or_insert_with(|| (GlobSet::empty(), GlobSet::empty()));
        }
    }
    if let Some(prefs) = access.read(root, &base.join(".settings/org.eclipse.jdt.core.prefs")) {
        let entries: BTreeMap<_, _> = prefs
            .lines()
            .filter_map(|s| {
                s.trim()
                    .strip_prefix("org.eclipse.jdt.core.compiler.")?
                    .split_once('=')
            })
            .collect();
        cp.runtime = ["source", "compliance", "codegen.targetPlatform"]
            .into_iter()
            .find_map(|k| release(entries.get(k)?))
            .or(cp.runtime);
        cp.preview = entries.get("problem.enablePreviewFeatures") == Some(&"enabled");
    }
    cp.declared = true;
    Some(name.into())
}

type Names = BTreeMap<String, PathBuf>;

pub(super) fn finish(project: &mut Project, root: &Path, base: &Path, access: Access<'_>) {
    let mut names = Names::new();
    let mut duplicates = BTreeSet::new();
    let projects = std::mem::take(&mut project.eclipse);
    for (name, dir) in &projects {
        if names.insert(name.clone(), dir.clone()).is_some() {
            duplicates.insert(name.clone());
        }
    }
    for (name, dir) in projects {
        if duplicates.contains(&name)
            && let Some(cp) = project.classpaths.get_mut(&dir)
        {
            cp.blocked
                .push((false, format!("Duplicate project {name}")));
        }
    }
    names.retain(|name, _| !duplicates.contains(name));
    let mut graph = BTreeMap::new();
    for (name, dir) in &names {
        let mut cp = project.classpaths.remove(dir).unwrap_or_default();
        let order = read(root, dir, &mut cp, access, Some(&names));
        graph.insert(name.clone(), Definition::new(dir.clone(), cp, order));
    }
    graph::finish(project, base, "Eclipse", graph);
}

pub(super) fn load(root: &Path, base: &Path, cp: &mut LocalClasspath, access: Access<'_>) {
    read(root, base, cp, access, None);
}

fn links(base: &Path, p: &Document<'_>) -> Names {
    let mut links = Names::new();
    for link in p.descendants().filter(|n| n.has_tag_name("link")) {
        let field = |key: &str| {
            link.children()
                .find(|n| n.has_tag_name(key))
                .and_then(|n| n.text())
        };
        if let Some(name) = field("name")
            && let Some(target) = field("locationURI")
                .and_then(|s| expand(base, s))
                .or_else(|| field("location").map(PathBuf::from))
        {
            links.insert(name.to_owned(), target);
        }
    }
    links
}

fn location(
    base: &Path,
    links: &Names,
    names: Option<&Names>,
    path: &str,
    var: bool,
) -> Option<PathBuf> {
    let workspace = path.strip_prefix('/').and_then(|path| {
        let (name, tail) = path.split_once('/')?;
        Some(names?.get(name)?.join(tail))
    });
    let (key, tail) = path.split_once('/').unwrap_or((path, ""));
    let location = if var {
        variable(key)?.join(tail)
    } else if path.starts_with("file:") {
        crate::file_path(path)?
    } else if let Some(p) = workspace {
        p
    } else {
        links
            .get(key)
            .map(|p| p.join(tail))
            .unwrap_or_else(|| base.join(path))
    };
    Some(location)
}

fn read(
    root: &Path,
    base: &Path,
    cp: &mut LocalClasspath,
    access: Access<'_>,
    names: Option<&Names>,
) -> Vec<Entry> {
    let mut order = vec![];
    let Some(xml) = access.read(root, &base.join(".classpath")) else {
        return order;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return order;
    };
    let links = access
        .read(root, &base.join(".project"))
        .and_then(|xml| Some(links(base, &Document::parse(&xml).ok()?)))
        .unwrap_or_default();
    let resolve = |path: &str, var: bool, external: &mut bool| {
        access.path(root, &location(base, &links, names, path, var)?, external)
    };
    for n in doc
        .descendants()
        .filter(|n| n.has_tag_name("classpathentry"))
    {
        let Some(path) = n.attribute("path") else {
            continue;
        };
        let tests = flag(n, "test");
        let value = match n.attribute("kind") {
            Some("src") if names.is_some() && path.starts_with('/') => Dependency::Module {
                id: path[1..].into(),
                without_tests: flag(n, "without_test_code"),
            },
            Some("src") if names.is_none() && tests && !path.starts_with('/') => {
                if let Some(dir) = resolve(path, false, &mut cp.needs_trust)
                    .filter(|p| p.starts_with(root) && !p.is_file())
                {
                    cp.test_roots.push(dir);
                }
                continue;
            }
            Some("var") if matches!(path, "JRE_LIB" | "JRE_SRC") => continue,
            Some(kind @ ("lib" | "var")) => {
                cp.declared = true;
                let var = kind == "var";
                let mut lib = Library::default();
                if let Some(bin) = resolve(path, var, &mut lib.needs_trust).filter(|p| {
                    !p.exists() || p.is_dir() || p.extension().is_some_and(|e| e == "jar")
                }) {
                    lib.classes.push(bin);
                    if let Some(src) = n
                        .attribute("sourcepath")
                        .and_then(|p| resolve(p, var && !p.starts_with('/'), &mut lib.needs_trust))
                        && (src.is_dir()
                            || src.is_file()
                                && matches!(
                                    src.extension().and_then(|s| s.to_str()),
                                    Some("jar" | "zip")
                                ))
                    {
                        lib.sources.push(src);
                    }
                } else if let Some(name) = Path::new(path).file_name().and_then(|n| n.to_str()) {
                    lib.blocked.push(name.into());
                }
                if names.is_none() {
                    lib.add(cp, tests);
                    continue;
                }
                Dependency::Library(lib.into())
            }
            _ => continue,
        };
        order.push(Entry {
            tests,
            exported: n.attribute("exported") == Some("true"),
            value,
        });
    }
    order
}

#[test]
fn respects_classpath_order_and_workspace_boundary() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    let base = root.join(".jdtls");
    fs::create_dir_all(root.join(".cache")).unwrap();
    fs::create_dir(&base).unwrap();
    for p in [".cache/b.jar", ".cache/a.jar", "../outside.jar"] {
        fs::write(root.join(p), "").unwrap()
    }
    fs::write(base.join(".project"),r#"<projectDescription><linkedResources><link><name>vendor</name><locationURI>PARENT-1-PROJECT_LOC/.cache</locationURI></link></linkedResources></projectDescription>"#).unwrap();
    fs::write(base.join(".classpath"),r#"<classpath><classpathentry kind="lib" path="vendor/b.jar"/><classpathentry kind="lib" path="vendor/a.jar"/><classpathentry kind="lib" path="../../outside.jar"/></classpath>"#).unwrap();
    let root = root.canonicalize().unwrap();
    let mut cp = LocalClasspath::default();
    load(&root, &base, &mut cp, Access::default());
    assert!(cp.needs_trust);
    assert_eq!(cp.blocked, [(false, "outside.jar".to_owned())]);
    assert_eq!(
        cp.entries,
        vec![root.join(".cache/b.jar"), root.join(".cache/a.jar")]
    );
    let mut trusted = LocalClasspath::default();
    load(
        &root,
        &base,
        &mut trusted,
        Access {
            trusted: true,
            peers: &[root.join(".cache")],
            ..Default::default()
        },
    );
    assert_eq!(
        trusted.entries,
        [root.parent().unwrap().join("outside.jar")]
    );
    assert!(!trusted.needs_trust);
}

#[test]
fn named_projects_isolate_attachments_and_follow_only_permitted_exports() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let top = tmp.path().canonicalize().unwrap();
    let root = top.join("repo");
    let jar = top.join("external.jar");
    fs::write(&jar, "").unwrap();
    for (name, dep) in [
        ("consumer", r#"<classpathentry kind="src" path="/sdk"/>"#),
        (
            "sdk",
            r#"<classpathentry kind="src" path="/consumer" exported="true"/>
        <classpathentry kind="lib" path="../../external.jar" sourcepath="attached" exported="true"/>"#,
        ),
    ] {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("attached")).unwrap();
        fs::write(
            dir.join(".project"),
            format!("<projectDescription><name>{name}</name></projectDescription>"),
        )
        .unwrap();
        fs::write(dir.join(".classpath"),format!(r#"<classpath><classpathentry kind="src" path=""/>{dep}<classpathentry kind="output" path="classes"/></classpath>"#)).unwrap();
    }
    let sdk = root.join("sdk");
    fs::write(sdk.join("attached/Source.java"), "class Source {}").unwrap();
    fs::write(sdk.join("attached/pom.xml"), "<project/>").unwrap();
    fs::create_dir(sdk.join("classes")).unwrap();
    fs::write(sdk.join("classes/Generated.java"), "class Generated {}").unwrap();
    for (trusted, peers) in [(false, vec![]), (true, vec![]), (true, vec![jar.clone()])] {
        let p = Project::discover_in(
            &root,
            &[],
            Access {
                trusted,
                peers: &peers,
                ..Default::default()
            },
        );
        let cp = &p.classpaths[&root.join("consumer")];
        assert!(p.builds.is_empty(), "unexpected builds: {:?}", p.builds);
        assert!(p.files.is_empty());
        assert_eq!(cp.module.as_ref().unwrap().main, ["sdk#main"]);
        assert_eq!(cp.needs_trust, !trusted);
        if trusted && peers.is_empty() {
            assert_eq!(cp.sources.get(&jar), Some(&sdk.join("attached")));
        } else {
            assert_eq!(cp.blocked, [(false, "external.jar".into())]);
            assert!(cp.entries.is_empty());
        }
    }
    let p = Project::discover_in(
        &root,
        std::slice::from_ref(&sdk),
        Access {
            trusted: true,
            peers: std::slice::from_ref(&sdk),
            ..Default::default()
        },
    );
    let cp = &p.classpaths[&root.join("consumer")];
    assert!(cp.entries.is_empty());
    assert_eq!(cp.blocked, [(false, "sdk".into())]);
}
