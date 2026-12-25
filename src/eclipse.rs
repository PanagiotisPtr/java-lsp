//! Import Eclipse-style classpaths, including linked resources. Follow only
//! local JARs contained inside the requested workspace.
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
pub fn libraries(
    root: &Path,
    base: &Path,
    sources: &mut BTreeMap<PathBuf, PathBuf>,
) -> Vec<PathBuf> {
    let Some(xml) = read(root, &base.join(".classpath")) else {
        return vec![];
    };
    let Ok(doc) = Document::parse(&xml) else {
        return vec![];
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
        let location = path
            .split_once('/')
            .and_then(|(key, tail)| links.get(key).map(|p| p.join(tail)))
            .unwrap_or_else(|| base.join(path));
        let path = location.canonicalize().ok()?;
        (path.starts_with(root) && path.is_file()).then_some(path)
    };
    doc.descendants()
        .filter(|n| n.has_tag_name("classpathentry") && n.attribute("kind") == Some("lib"))
        .filter_map(|n| {
            let path = resolve(n.attribute("path")?)?;
            if path.extension()? != "jar" {
                return None;
            }
            if let Some(src) = n.attribute("sourcepath").and_then(resolve)
                && matches!(
                    src.extension().and_then(|s| s.to_str()),
                    Some("jar" | "zip")
                )
            {
                sources.entry(path.clone()).or_insert(src);
            }
            Some(path)
        })
        .collect()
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
    assert_eq!(
        libraries(&root, &base, &mut BTreeMap::new()),
        vec![root.join(".cache/b.jar"), root.join(".cache/a.jar")]
    );
}
