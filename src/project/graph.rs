//! Editor metadata shares one ordered resolver for source and library dependencies.
use super::{LocalClasspath, Module, Project};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Library {
    pub(super) classes: Vec<PathBuf>,
    pub(super) sources: Vec<PathBuf>,
    pub(super) watch: BTreeSet<PathBuf>,
    pub(super) blocked: Vec<String>,
    pub(super) needs_trust: bool,
}
pub(super) struct Definition {
    main: bool,
    tests: bool,
    dir: PathBuf,
    cp: LocalClasspath,
    order: Vec<Entry>,
}
pub(super) struct Entry {
    pub(super) tests: bool,
    pub(super) exported: bool,
    pub(super) value: Dependency,
}
pub(super) enum Dependency {
    Module { id: String, without_tests: bool },
    Library(Arc<Library>),
    Missing(String),
}

impl Definition {
    pub(super) fn new(dir: PathBuf, cp: LocalClasspath, order: Vec<Entry>) -> Self {
        Self {
            main: cp.source_roots.len() > cp.test_roots.len(),
            tests: !cp.test_roots.is_empty(),
            dir,
            cp,
            order,
        }
    }
}

impl Library {
    pub(super) fn add(&self, cp: &mut LocalClasspath, tests: bool) {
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
fn link(
    cp: &mut LocalClasspath,
    base: &Path,
    kind: &'static str,
    name: &str,
    graph: &BTreeMap<String, Definition>,
) {
    let mut m = Module {
        project: base.to_owned(),
        kind,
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
        .map(|e| (e, e.tests, false))
        .collect();
    let mut seen = BTreeSet::new();
    while let Some((e, tests, restricted)) = pending.pop() {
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
            Dependency::Module { id, without_tests } => {
                let restricted = restricted || *without_tests;
                if name == id || !seen.insert((id, tests, restricted)) {
                    continue;
                }
                let Some(dep) = graph.get(id) else {
                    cp.blocked.push((tests, id.clone()));
                    continue;
                };
                if dep.main {
                    if !tests {
                        m.main.push(format!("{id}#main"));
                    }
                    m.tests.push(format!("{id}#main"));
                }
                if dep.tests && !restricted {
                    m.tests.push(format!("{id}#test"));
                }
                pending.extend(
                    dep.order
                        .iter()
                        .rev()
                        .filter(|n| n.exported && (!restricted || !n.tests))
                        .map(|n| (n, tests || n.tests, restricted)),
                );
            }
        }
    }
    for ids in [&mut m.main, &mut m.tests] {
        let mut unique = BTreeSet::new();
        ids.retain(|id| unique.insert(id.clone()));
    }
    cp.module = Some(m);
}

pub(super) fn finish(
    project: &mut Project,
    base: &Path,
    kind: &'static str,
    mut graph: BTreeMap<String, Definition>,
) {
    let ids: Vec<_> = graph.keys().cloned().collect();
    for id in ids {
        let def = graph.get_mut(&id).unwrap();
        let mut cp = std::mem::take(&mut def.cp);
        let dir = std::mem::take(&mut def.dir);
        link(&mut cp, base, kind, &id, &graph);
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
