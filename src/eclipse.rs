//! Import Eclipse-style classpaths. Libraries outside the workspace are
//! read only when trusted. Never evaluate arbitrary environment variables.
use crate::project::LocalClasspath;
use roxmltree::Document;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn read(root: &Path, path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let meta = path.metadata().ok()?;
    if !path.starts_with(root) || !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    fs::read_to_string(path).ok()
}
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
fn variable(key: &str) -> Option<PathBuf> {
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

#[derive(Clone, Copy, Default)]
pub struct Access<'a> {
    pub trusted: bool,
    pub peers: &'a [PathBuf],
}

pub fn load(root: &Path, base: &Path, cp: &mut LocalClasspath, access: Access<'_>) {
    let Some(xml) = read(root, &base.join(".classpath")) else {
        return;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return;
    };
    let mut links = BTreeMap::new();
    if let Some(project) = read(root, &base.join(".project"))
        && let Ok(p) = Document::parse(&project)
    {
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
    }
    let mut resolve = |path: &str, var: bool| {
        let (key, tail) = path.split_once('/').unwrap_or((path, ""));
        let location = if var {
            variable(key)?.join(tail)
        } else if path.starts_with("file:") {
            crate::file_path(path)?
        } else {
            links
                .get(key)
                .map(|p| p.join(tail))
                .unwrap_or_else(|| base.join(path))
        };
        if !location.is_absolute() {
            return None;
        }
        // A declared source root may only exist in an unsaved document.
        // Resolve its existing ancestor and keep only a plain relative tail.
        let path = match location.canonicalize() {
            Ok(p) => p,
            Err(_) => {
                let base = location.ancestors().find(|p| p.exists())?;
                let tail = location.strip_prefix(base).ok()?;
                if !tail
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    return None;
                }
                base.canonicalize().ok()?.join(tail)
            }
        };
        // A more specific workspace owns its entire subtree, even when
        // this root is trusted. A parent root does not own our files.
        let local = path.starts_with(root);
        if path.parent().is_none()
            || access
                .peers
                .iter()
                .any(|peer| path.starts_with(peer) && (!local || peer.starts_with(root)))
        {
            return None;
        }
        if !local && !access.trusted {
            cp.needs_trust = true;
            return None;
        }
        Some(path)
    };
    for n in doc
        .descendants()
        .filter(|n| n.has_tag_name("classpathentry"))
    {
        let Some(path) = n.attribute("path") else {
            continue;
        };
        let test = n.attribute("test") == Some("true")
            || n.descendants().any(|a| {
                a.has_tag_name("attribute")
                    && matches!(
                        (a.attribute("name"), a.attribute("value")),
                        (Some("test"), Some("true")) | (Some("gradle_scope"), Some("test"))
                    )
            });
        match n.attribute("kind") {
            Some("src") if test => {
                if let Some(dir) =
                    resolve(path, false).filter(|p| p.starts_with(root) && !p.is_file())
                {
                    cp.test_roots.push(dir);
                }
            }
            Some("var") if matches!(path, "JRE_LIB" | "JRE_SRC") => {}
            Some(kind @ ("lib" | "var")) => {
                cp.declared = true;
                let var = kind == "var";
                let Some(path) = resolve(path, var).filter(|p| {
                    !p.exists() || p.is_dir() || p.extension().is_some_and(|e| e == "jar")
                }) else {
                    if let Some(name) = Path::new(path).file_name().and_then(|n| n.to_str()) {
                        cp.blocked.push((test, name.into()));
                    }
                    continue;
                };
                if let Some(src) = n
                    .attribute("sourcepath")
                    .and_then(|p| resolve(p, var && !p.starts_with('/')))
                    && (src.is_dir()
                        || src.is_file()
                            && matches!(
                                src.extension().and_then(|s| s.to_str()),
                                Some("jar" | "zip")
                            ))
                {
                    cp.sources.entry(path.clone()).or_insert(src);
                }
                if test {
                    if !cp.entries.contains(&path) {
                        cp.test_entries.insert(path.clone());
                    }
                } else {
                    cp.test_entries.remove(&path);
                }
                cp.entries.push(path);
            }
            _ => {}
        }
    }
}
#[test]
fn respects_classpath_order_and_workspace_boundary() {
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
        },
    );
    assert_eq!(
        trusted.entries,
        [root.parent().unwrap().join("outside.jar")]
    );
    assert!(!trusted.needs_trust);
}
