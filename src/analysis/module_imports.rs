//! Java 25 single-module imports. Readability and the exported surface
//! depend on the caller, including unsaved edits to module-info.java.
use super::*;
use crate::modules::Module;

pub(super) struct Export {
    pub owner: String,
    pub via: String,
}
pub(super) type Packages = BTreeMap<String, Export>;

impl World {
    pub(crate) fn source_modules<'a>(
        &'a self,
        f: &'a File,
    ) -> impl Iterator<Item = (&'a File, &'a Module)> {
        self.modules.iter().filter_map(move |(root, m)| {
            let descriptor = self.files.get(&format!("{root}module-info.java"))?;
            self.in_classpath(f, &descriptor.uri)
                .then_some((descriptor.as_ref(), m.as_ref()))
        })
    }

    pub(super) fn available_modules<'a>(&'a self, f: &'a File) -> impl Iterator<Item = &'a Module> {
        self.source_modules(f)
            .map(|(_, m)| m)
            .chain(self.libraries(f).modules())
    }

    pub(super) fn module_inputs<'a>(&'a self, f: &'a File, mut add: impl FnMut(&'a File)) {
        if self.modules.is_empty() || self.libraries(f).release < 9 {
            return;
        }
        let current = self.module(&f.uri);
        if current.is_none()
            && !f
                .module_imports()
                .any(|name| self.modules.values().any(|m| m.name == name))
        {
            return;
        }
        for (src, _) in self.source_modules(f) {
            add(src);
        }
        // A descriptor must see at least one declaration from each exported
        // or opened package, even when it names no individual class in it.
        if let Some(root) = f.uri.strip_suffix("module-info.java")
            && let Some(module) = current
        {
            let mut seen = BTreeSet::new();
            for (_, src) in self
                .files
                .range(root.to_owned()..)
                .take_while(|(uri, _)| uri.starts_with(root))
            {
                if !src.pkg.is_empty()
                    && !src.classes.is_empty()
                    && !seen.contains(&src.pkg)
                    && self
                        .module(&src.uri)
                        .is_some_and(|owner| std::ptr::eq(owner, module))
                {
                    seen.insert(&src.pkg);
                    add(src);
                }
            }
        }
    }

    pub(super) fn module_roots(
        &self,
        wanted: &std::collections::HashSet<&str>,
    ) -> Vec<std::path::PathBuf> {
        if self.modules.is_empty() {
            return vec![];
        }
        let mut roots: Vec<_> = wanted
            .iter()
            .filter_map(|uri| {
                let root = uri.strip_suffix("module-info.java")?;
                Some((root, self.modules.get(root)?))
            })
            .collect();
        roots.sort_unstable_by_key(|(root, _)| std::cmp::Reverse(*root));
        roots
            .into_iter()
            .map(|(root, module)| format!("{}={root}", module.name).into())
            .collect()
    }

    pub(super) fn reads_module(&self, f: &File, m: &Module) -> bool {
        if let Some(from) = self.module(&f.uri) {
            self.reads(self.libraries(f), &f.uri, from, &m.name)
        } else {
            // Unnamed callers cannot read a system aggregator like java.se.
            !m.platform || m.exports.values().any(Vec::is_empty)
        }
    }

    pub(super) fn imported_packages(&self, f: &File) -> Option<Arc<Packages>> {
        if f.text.lang != Lang::Java || self.libraries(f).release < 25 {
            return None;
        }
        f.module_imports().next()?;
        if let Some(packages) = self.with_names(f, |n| n.packages.clone()).flatten() {
            return Some(packages);
        }
        let packages = Arc::new(self.module_packages(f, true));
        self.with_names(f, |n| n.packages = Some(packages.clone()));
        Some(packages)
    }

    // Only the missing-requires fix can consider imports that are not
    // currently readable. It still checks exports and the transitive graph.
    pub(super) fn module_packages(&self, f: &File, readable: bool) -> Packages {
        let modules: BTreeMap<_, _> = self
            .available_modules(f)
            .map(|m| (m.name.as_str(), m))
            .collect();
        let consumer = self.module(&f.uri).map(|m| m.name.as_str());
        let mut packages = Packages::new();
        let mut seen = BTreeSet::new();
        // Claim shared packages for the implicit java.base import first.
        for via in f.module_imports() {
            let Some(root) = modules
                .get(via)
                .filter(|m| self.reads_module(f, m) == readable)
            else {
                continue;
            };
            let mut queue = vec![*root];
            while let Some(m) = queue.pop() {
                if !seen.insert(m.name.as_str()) {
                    continue;
                }
                let mut add = |pkg: &str| {
                    packages.entry(pkg.to_owned()).or_insert_with(|| Export {
                        owner: m.name.clone(),
                        via: via.into(),
                    });
                };
                if m.automatic {
                    for (pkg, module) in self.libraries(f).packages("") {
                        if module.is_some_and(|other| other.name == m.name) {
                            add(pkg)
                        }
                    }
                } else {
                    for pkg in m.exports.keys().filter(|pkg| m.permits(pkg, consumer)) {
                        add(pkg)
                    }
                }
                for (dep, transitive) in &m.requires {
                    if *transitive && let Some(next) = modules.get(dep.as_str()) {
                        queue.push(*next)
                    }
                }
            }
        }
        packages
    }

    pub(super) fn module_class(&self, f: &File, short: &str) -> Option<String> {
        let packages = self.imported_packages(f)?;
        let libs = self.libraries(f);
        let mut candidates = packages.iter().filter_map(|(pkg, export)| {
            let name = qualified(pkg, short);
            let owner = if let Some((uri, src, _)) = self.source(f, &name) {
                if src.pkg != *pkg {
                    return None;
                }
                self.module(uri)?
            } else {
                libs.module(&name)?
            };
            (owner.name == export.owner && self.class_flags(f, &name)?.contains(Flags::PUBLIC))
                .then_some(name)
        });
        let first = candidates.next()?;
        candidates.next().is_none().then_some(first)
    }
}

use std::ops::Range;

impl File {
    fn module_names(&self, mut visit: impl FnMut(Range<usize>, bool)) {
        for imp in &self.imports {
            if imp.module().is_some() {
                visit(imp.span.start + 2..imp.span.end - 1, false)
            }
        }
        if self.uri.ends_with("module-info.java") {
            Module::parse(self, visit);
        }
    }
}

impl Search<'_> {
    pub(super) fn module_query(
        &self,
        f: &File,
        i: usize,
        method: &str,
        p: &Value,
    ) -> Result<Option<Value>, &'static str> {
        if !matches!(
            method,
            "textDocument/definition"
                | "textDocument/hover"
                | "textDocument/references"
                | "textDocument/documentHighlight"
        ) || !f.uri.ends_with("module-info.java")
            && f.imports.last().is_none_or(|imp| i >= imp.span.end)
        {
            return Ok(None);
        }
        let mut span = None;
        f.module_names(|s, _| {
            if s.contains(&i) {
                span = Some(s)
            }
        });
        let Some(span) = span else { return Ok(None) };
        let name = span.clone().map(|j| f.text.word(j)).collect::<String>();
        let Some(module) = self.w.available_modules(f).find(|m| m.name == name) else {
            return Ok(Some(Value::Null));
        };
        let range =
            |file: &File, s: Range<usize>| file.text.token_bytes(&s).map(|r| file.text.span(r));
        let answer = match method {
            "textDocument/definition" => {
                let location = |src: &File| {
                    let span = Module::declaration(src)?;
                    Some(json!({"uri":src.uri,"range":range(src,span)?}))
                };
                self.w
                    .source_modules(f)
                    .find(|(_, m)| std::ptr::eq(*m, module))
                    .and_then(|(src, _)| location(src))
                    .or_else(|| {
                        location(
                            crate::sources::descriptor(
                                self.w.source_scope(&f.uri),
                                self.w.libraries(f),
                                module,
                            )?
                            .as_ref(),
                        )
                    })
                    .unwrap_or_default()
            }
            "textDocument/hover" => {
                let prefix = if module.automatic {
                    "automatic module"
                } else {
                    "module"
                };
                json!({"range":range(f,span),"contents":{"kind":"plaintext","value":format!("{prefix} {name}")}})
            }
            _ => {
                let highlight = method == "textDocument/documentHighlight";
                let archive = self.w.libraries(f).module_archive(module);
                let mut hits = vec![];
                for src in self.w.files.values() {
                    self.checkpoint()?;
                    if src.text.lang != Lang::Java
                        || highlight && src.uri != f.uri
                        || !src.text.source.contains(simple(&name))
                    {
                        continue;
                    }
                    src.module_names(|s, decl| {
                        if decl && !highlight && p["context"]["includeDeclaration"] != true {
                            return;
                        }
                        let text = s.clone().map(|j| src.text.word(j)).collect::<String>();
                        if text != name {
                            return;
                        }
                        let Some(other) = self.w.available_modules(src).find(|m| m.name == name)
                        else {
                            return;
                        };
                        if !std::ptr::eq(other, module)
                            && !archive.is_some_and(|path| {
                                Some(path) == self.w.libraries(src).module_archive(other)
                            })
                        {
                            return;
                        }
                        let Some(range) = range(src, s) else { return };
                        hits.push(if highlight {
                            json!({"range":range,"kind":if decl{3}else{2}})
                        } else {
                            json!({"uri":src.uri,"range":range})
                        });
                    })
                }
                json!(hits)
            }
        };
        Ok(Some(answer))
    }
}
