//! Import Eclipse-style classpaths, including linked resources. Follow only
//! local JARs contained inside the requested workspace.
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
pub fn load(root: &Path, base: &Path, cp: &mut LocalClasspath) {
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
    let resolve = |path: &str| {
        let (key, tail) = path.split_once('/').unwrap_or((path, ""));
        let location = links
            .get(key)
            .map(|p| p.join(tail))
            .unwrap_or_else(|| base.join(path));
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
        path.starts_with(root).then_some(path)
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
                if let Some(dir) = resolve(path).filter(|p| !p.is_file()) {
                    cp.test_roots.push(dir);
                }
            }
            Some("lib") => {
                cp.declared = true;
                let Some(path) =
                    resolve(path).filter(|p| p.extension().is_some_and(|e| e == "jar"))
                else {
                    continue;
                };
                if !path.is_file() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        cp.missing.push((test, name.into()));
                    }
                    continue;
                }
                if let Some(src) = n.attribute("sourcepath").and_then(resolve)
                    && src.is_file()
                    && matches!(
                        src.extension().and_then(|s| s.to_str()),
                        Some("jar" | "zip")
                    )
                {
                    cp.sources.entry(path.clone()).or_insert(src);
                }
                if test {
                    if !cp.jars.contains(&path) {
                        cp.test_jars.insert(path.clone());
                    }
                } else {
                    cp.test_jars.remove(&path);
                }
                cp.jars.push(path);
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
    load(&root, &base, &mut cp);
    assert_eq!(
        cp.jars,
        vec![root.join(".cache/b.jar"), root.join(".cache/a.jar")]
    );
}
