//! IntelliJ directory projects are local metadata. Build-generated modules
//! stay under the control of their Maven, Gradle or sbt importer.
use super::{Access, LocalClasspath, Module, Project, binary_jar, entries, metadata};
use roxmltree::{Document, Node};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

struct Layout<'a> {
    root: &'a Path,
    base: &'a Path,
    real: &'a Path,
    access: Access<'a>,
}
#[derive(Default)]
struct Library {
    classes: Vec<PathBuf>,
    sources: Vec<PathBuf>,
    watch: BTreeSet<PathBuf>,
    blocked: Vec<String>,
    needs_trust: bool,
}
struct Definition {
    main: bool,
    tests: bool,
    dir: PathBuf,
    cp: LocalClasspath,
    order: Vec<Entry>,
}
struct Entry {
    tests: bool,
    exported: bool,
    value: Dependency,
}
enum Dependency {
    Module(String),
    Library(Arc<Library>),
    Missing(String),
}

fn level(s: &str) -> Option<(u8, bool)> {
    let s = s.strip_prefix("JDK_")?;
    let release =
        super::version(s.strip_prefix("1_").unwrap_or(s)).filter(|n| (8..=25).contains(n))?;
    Some((release, s.ends_with("_PREVIEW")))
}

impl Layout<'_> {
    fn path(&self, dir: &Path, value: &str, external: &mut bool) -> Option<PathBuf> {
        let raw = value
            .strip_prefix("jar://")
            .or_else(|| value.strip_prefix("file://"))
            .unwrap_or(value);
        let raw = raw.strip_suffix("!/").unwrap_or(raw);
        let raw = percent_encoding::percent_decode_str(raw)
            .decode_utf8()
            .ok()?;
        let raw = raw.as_ref();
        let (key, rest) = raw.split_once('/').unwrap_or((raw, ""));
        let path = match key {
            "$PROJECT_DIR$" => self.real.join(rest),
            "$MODULE_DIR$" => dir.join(rest),
            "$MAVEN_REPOSITORY$" => super::eclipse::variable("M2_REPO")?.join(rest),
            "$USER_HOME$" => PathBuf::from(std::env::var_os("HOME")?).join(rest),
            s if s.starts_with('$') => return None,
            _ => dir.join(raw),
        };
        self.access.path(self.root, &path, external)
    }

    fn local(&self, dir: &Path, value: &str) -> Option<PathBuf> {
        let real = self.path(dir, value, &mut false)?;
        Some(self.base.join(real.strip_prefix(self.real).ok()?))
    }

    fn library(&self, dir: &Path, element: Node<'_, '_>) -> Arc<Library> {
        let mut lib = Library::default();
        for group in element
            .children()
            .filter(|n| n.has_tag_name("CLASSES") || n.has_tag_name("SOURCES"))
        {
            let source = group.has_tag_name("SOURCES");
            let mut dirs = BTreeMap::new();
            let paths = if source {
                &mut lib.sources
            } else {
                &mut lib.classes
            };
            for raw in group
                .children()
                .filter(|n| n.has_tag_name("root"))
                .filter_map(|n| n.attribute("url"))
            {
                let Some(path) = self.path(dir, raw, &mut lib.needs_trust) else {
                    if !source {
                        let label = Path::new(raw.trim_end_matches("!/"))
                            .file_name()
                            .unwrap_or_default();
                        lib.blocked.push(label.to_string_lossy().into_owned());
                    }
                    continue;
                };
                if let Some(jars) = element.children().find(|n| {
                    n.has_tag_name("jarDirectory")
                        && n.attribute("url") == Some(raw)
                        && n.attribute("type").unwrap_or("CLASSES") == group.tag_name().name()
                }) {
                    dirs.insert(path, jars.attribute("recursive") == Some("true"));
                } else {
                    paths.push(path);
                }
            }
            if !dirs.is_empty() {
                if let Some(mut files) = self.access.jars(self.root, dirs, &mut lib.watch) {
                    files.sort_unstable();
                    paths.extend(files.into_iter().filter(|p| source || binary_jar(p)));
                } else {
                    lib.blocked.push("jarDirectory".into());
                }
            }
        }
        Arc::new(lib)
    }

    fn module(
        &self,
        path: &Path,
        project: &BTreeMap<String, Arc<Library>>,
        release: Option<(u8, bool)>,
    ) -> Option<Definition> {
        let text = self.access.read(self.root, path)?;
        let doc = Document::parse(&text).ok()?;
        let root = doc.root_element();
        if root.attribute("external.system.id").is_some() {
            return None;
        }
        let manager = root
            .children()
            .find(|n| n.attribute("name") == Some("NewModuleRootManager"))?;
        let dir = path.parent()?.canonicalize().ok()?;
        let mut owner = None;
        let language = manager
            .attribute("LANGUAGE_LEVEL")
            .and_then(level)
            .or(release);
        let mut cp = LocalClasspath {
            declared: true,
            runtime: language.map(|l| l.0),
            preview: language.is_some_and(|l| l.1),
            ..Default::default()
        };
        cp.excluded.extend(
            manager
                .children()
                .filter(|n| n.has_tag_name("output") || n.has_tag_name("output-test"))
                .filter_map(|n| self.local(&dir, n.attribute("url")?)),
        );
        for content in manager.children().filter(|n| n.has_tag_name("content")) {
            let base = self.local(&dir, content.attribute("url")?)?;
            let actual = base.canonicalize().unwrap_or_else(|_| base.clone());
            if metadata::managed(self.root, &actual) {
                return None;
            }
            owner.get_or_insert(base);
            for item in content.children() {
                let Some(path) = item.attribute("url").and_then(|u| self.local(&dir, u)) else {
                    continue;
                };
                if item.has_tag_name("excludeFolder") {
                    cp.excluded.push(path);
                } else if item.has_tag_name("sourceFolder")
                    && !item
                        .attribute("type")
                        .is_some_and(|s| s.contains("resource"))
                {
                    if item.attribute("isTestSource") == Some("true")
                        || item.attribute("type") == Some("java-test")
                    {
                        cp.test_roots.push(path.clone());
                    }
                    cp.source_roots.push(path);
                }
            }
        }
        let mut order = Vec::new();
        for e in manager.children().filter(|n| n.has_tag_name("orderEntry")) {
            let scope = e.attribute("scope").unwrap_or("COMPILE");
            if scope == "RUNTIME" {
                continue;
            }
            let value = match e.attribute("type") {
                Some("module") => Dependency::Module(e.attribute("module-name")?.to_owned()),
                Some("module-library") => Dependency::Library(
                    self.library(&dir, e.children().find(|n| n.has_tag_name("library"))?),
                ),
                Some("library") => {
                    let name = e.attribute("name")?;
                    project
                        .get(name)
                        .filter(|_| e.attribute("level") == Some("project"))
                        .cloned()
                        .map(Dependency::Library)
                        .unwrap_or_else(|| Dependency::Missing(name.to_owned()))
                }
                _ => continue,
            };
            order.push(Entry {
                tests: scope == "TEST",
                exported: e.has_attribute("exported"),
                value,
            });
        }
        Some(Definition {
            dir: owner?,
            main: cp.source_roots.len() > cp.test_roots.len(),
            tests: !cp.test_roots.is_empty(),
            cp,
            order,
        })
    }
}

impl Library {
    fn add(&self, cp: &mut LocalClasspath, tests: bool) {
        cp.needs_trust |= self.needs_trust;
        cp.blocked
            .extend(self.blocked.iter().map(|name| (tests, name.clone())));
        cp.watch.extend(self.watch.iter().cloned());
        for path in &self.classes {
            if !cp.entries.contains(path) {
                cp.entries.push(path.clone());
                if tests {
                    cp.test_entries.insert(path.clone());
                }
            } else if !tests {
                cp.test_entries.remove(path);
            }
            let attachment = match self.sources.as_slice() {
                [one] if self.classes.len() == 1 => Some(one),
                [] => None,
                many => path.file_stem().and_then(|s| s.to_str()).and_then(|stem| {
                    let name = format!("{stem}-sources.jar");
                    many.iter()
                        .find(|p| p.file_name().is_some_and(|s| s == name.as_str()))
                }),
            };
            if let Some(src) = attachment {
                cp.sources
                    .entry(path.clone())
                    .or_insert_with(|| src.clone());
            }
        }
    }
}

// Direct dependencies are visible to their declaring module. A consumer
// follows only exported edges. A test edge restricts the entire subtree.
fn link(cp: &mut LocalClasspath, base: &Path, name: &str, graph: &BTreeMap<String, Definition>) {
    let mut m = Module {
        project: base.to_owned(),
        name: name.into(),
        main: vec![],
        tests: vec![],
    };
    if cp.source_roots.len() > cp.test_roots.len() {
        m.tests.push(format!("{name}#main"));
    }
    let mut pending: Vec<_> = graph[name]
        .order
        .iter()
        .rev()
        .map(|e| (e, e.tests))
        .collect();
    let mut seen = BTreeSet::new();
    while let Some((e, tests)) = pending.pop() {
        if cp.entries.len() + cp.blocked.len() > 4096 || pending.len() > 32768 {
            cp.blocked.push((false, "Module dependency limit".into()));
            break;
        }
        match &e.value {
            Dependency::Library(lib) if lib.classes.len() > 4096 => {
                cp.blocked.push((tests, "Library size limit".into()))
            }
            Dependency::Library(lib) => lib.add(cp, tests),
            Dependency::Missing(label) => cp.blocked.push((tests, label.clone())),
            Dependency::Module(id) => {
                if name == id || !seen.insert((id, tests)) {
                    continue;
                }
                let Some(dep) = graph.get(id) else {
                    cp.blocked.push((tests, id.clone()));
                    continue;
                };
                if dep.main && !tests {
                    m.main.push(format!("{id}#main"));
                }
                if !seen.contains(&(id, !tests)) {
                    if dep.main {
                        m.tests.push(format!("{id}#main"));
                    }
                    if dep.tests {
                        m.tests.push(format!("{id}#test"));
                    }
                }
                pending.extend(
                    dep.order
                        .iter()
                        .rev()
                        .filter(|n| n.exported)
                        .map(|n| (n, tests || n.tests)),
                );
            }
        }
    }
    cp.module = Some(m);
}

pub(super) fn load(
    project: &mut Project,
    root: &Path,
    base: &Path,
    paths: &[PathBuf],
    access: Access<'_>,
) {
    if base.ancestors().any(|d| project.catalogs.contains(d))
        && !base.join(".idea/modules.xml").is_file()
    {
        return;
    }
    let Ok(real) = base.canonicalize() else {
        return;
    };
    if metadata::managed(root, &real) {
        return;
    }
    let layout = Layout {
        root,
        base,
        real: &real,
        access,
    };
    let idea = base.join(".idea");
    let read = |file: &str| access.read(root, &idea.join(file));
    let modules = if let Some(xml) = read("modules.xml") {
        let Ok(doc) = Document::parse(&xml) else {
            return;
        };
        project.catalogs.insert(base.to_owned());
        doc.descendants()
            .filter(|n| n.has_tag_name("module"))
            .filter_map(|n| {
                layout.local(
                    &real,
                    n.attribute("filepath").or_else(|| n.attribute("fileurl"))?,
                )
            })
            .collect::<Vec<_>>()
    } else {
        paths
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "iml"))
            .cloned()
            .collect()
    };
    if modules.is_empty() {
        return;
    }
    let release = read("misc.xml").and_then(|s| {
        Document::parse(&s)
            .ok()?
            .descendants()
            .find(|n| n.attribute("name") == Some("ProjectRootManager"))?
            .attribute("languageLevel")
            .and_then(level)
    });
    let mut libraries = BTreeMap::new();
    let library_dir = idea.join("libraries");
    if library_dir
        .canonicalize()
        .is_ok_and(|p| p.starts_with(&real) && access.permitted(root, &p))
    {
        let paths = entries(&library_dir);
        project.incomplete |= paths.len() > 2048;
        for path in paths.iter().take(2048) {
            if !path.extension().is_some_and(|e| e == "xml") {
                continue;
            }
            let Some(xml) = access.read(root, path) else {
                continue;
            };
            let Ok(doc) = Document::parse(&xml) else {
                continue;
            };
            for n in doc.descendants().filter(|n| n.has_tag_name("library")) {
                if let Some(name) = n.attribute("name") {
                    libraries.insert(name.to_owned(), layout.library(&real, n));
                }
            }
        }
    }
    project.incomplete |= modules.len() > 1024;
    let mut graph = BTreeMap::new();
    for path in modules.iter().take(1024) {
        if let Some(name) = path.file_stem().and_then(|s| s.to_str())
            && let Some(module) = layout.module(path, &libraries, release)
        {
            project.incomplete |= graph.insert(name.to_owned(), module).is_some();
        }
    }
    let ids: Vec<_> = graph.keys().cloned().collect();
    for id in ids {
        let def = graph.get_mut(&id).unwrap();
        let mut cp = std::mem::take(&mut def.cp);
        let dir = std::mem::take(&mut def.dir);
        link(&mut cp, base, &id, &graph);
        if project
            .classpaths
            .get(&dir)
            .is_some_and(|p| p.module.is_some())
        {
            project.incomplete = true;
        } else {
            project.classpaths.insert(dir, cp);
        }
    }
}

#[test]
fn cycles_respect_exported_scope_and_external_boundaries() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let root = dir.join("project");
    fs::create_dir_all(root.join(".idea")).unwrap();
    let jar = dir.join("shared.jar");
    fs::write(&jar, "").unwrap();
    let mut list = String::new();
    for (name, dep) in [("a", "b"), ("b", "c"), ("c", "b")] {
        let folder = root.join(name);
        fs::create_dir_all(folder.join("src")).unwrap();
        list.push_str(&format!(
            r#"<module filepath="$PROJECT_DIR$/{name}/{name}.iml"/>"#
        ));
        let lib = if name == "c" {
            r#"<orderEntry type="module-library" exported="" scope="TEST"><library>
            <CLASSES><root url="jar://$MODULE_DIR$/../../shared.jar!/"/></CLASSES>
            </library></orderEntry>"#
        } else {
            ""
        };
        fs::write(folder.join(format!("{name}.iml")),format!(r#"<module>
            <component name="NewModuleRootManager" LANGUAGE_LEVEL="JDK_1_8">
            <content url="file://$MODULE_DIR$"><sourceFolder url="file://$MODULE_DIR$/src"/></content>
            <orderEntry type="module" module-name="{dep}" exported=""/>{lib}
            </component></module>"#)).unwrap();
    }
    fs::write(
        root.join(".idea/modules.xml"),
        format!("<project>{list}</project>"),
    )
    .unwrap();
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
        let cp = &p.classpaths[&root.join("a")];
        assert_eq!(cp.runtime, Some(8));
        assert_eq!(cp.module.as_ref().unwrap().main, ["b#main", "c#main"]);
        assert_eq!(cp.needs_trust, !trusted);
        if trusted && peers.is_empty() {
            assert_eq!(cp.entries, std::slice::from_ref(&jar));
            assert!(cp.test_entries.contains(&jar));
        } else {
            assert!(cp.entries.is_empty());
            assert_eq!(cp.blocked, [(true, "shared.jar".into())]);
        }
    }
    fs::write(root.join("settings.gradle"), "").unwrap();
    assert!(
        Project::discover(&root)
            .classpaths
            .values()
            .all(|cp| cp.module.is_none())
    );
}
