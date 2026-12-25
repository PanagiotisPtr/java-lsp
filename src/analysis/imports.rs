//! Optimize Java imports from the declarations actually used in this file.
//! Validate the replacement against the same snapshot used for refactorings.
use super::*;
use resolve::Entity;

type Names = BTreeSet<(bool, String)>;

#[derive(Default)]
struct Usage {
    explicit: Names,
    modules: Names,
    implicit: BTreeSet<String>,
    watch: BTreeSet<String>,
    docs: Vec<(usize, Symbol)>,
}

impl Usage {
    fn record(&mut self, r: &Resolver, word: &str, e: &Entity, case: bool) {
        let f = r.f;
        let (owner, member) = match &e.member {
            Some(m) if m.m.flags.contains(Flags::CTOR) => (m.m.owner.as_str(), false),
            Some(m) if m.m.static_() && m.m.name == word => {
                if case
                    && r.w
                        .class_flags(f, &m.m.owner)
                        .is_some_and(|v| v.contains(Flags::ENUM))
                {
                    return;
                }
                (m.m.owner.as_str(), true)
            }
            // The declaration of an implicit constructor is the class itself.
            None if e.site.static_
                || e.decl
                    .is_some_and(|(src, k)| src.classes.iter().any(|c| c.token == k)) =>
            {
                (types::base(&e.site.ty), false)
            }
            _ => return,
        };
        let expanded = owner.replace('$', ".");
        let parent = if member {
            &expanded
        } else {
            let Some((parent, short)) = expanded.rsplit_once('.') else {
                return;
            };
            if word != short {
                return;
            }
            if parent == f.pkg {
                return;
            }
            if parent == "java.lang" {
                self.watch.insert(word.to_owned());
                self.implicit.insert(word.to_owned());
                return;
            }
            parent
        };
        let mut candidate = None;
        for imp in &f.imports {
            let Some((from, last)) = imp.path.rsplit_once('.') else {
                continue;
            };
            if member && !imp.static_ || last != "*" && last != word {
                continue;
            }
            if from != parent
                && !(imp.static_
                    && r.w
                        .absolute(f, from)
                        .zip(r.w.absolute(f, parent))
                        .is_some_and(|(base, actual)| r.w.supertype(f, &base, &actual).is_some()))
            {
                continue;
            }
            candidate = Some((imp.static_, qualified(from, word)));
            if last == word {
                break;
            }
        }
        if let Some(key) = candidate {
            self.watch.insert(word.to_owned());
            self.explicit.insert(key);
        } else if !member
            && let Some(packages) = r.w.imported_packages(f)
            && let Some(export) = packages.get(parent)
        {
            self.watch.insert(word.to_owned());
            if !f.compact() || export.via != "java.base" {
                self.modules
                    .insert((false, format!("module {}", export.via)));
            }
        }
    }

    fn collect(search: &Search, f: &File, after: usize) -> Option<Self> {
        let mut used = Self::default();
        let r = Resolver::new(search.w, f);
        let t = &f.text;
        let names: BTreeSet<_> = f.imports.iter().map(|imp| f.import_name(imp)).collect();
        for i in after..t.tokens.len() {
            let word = t.name(i);
            if !id(word)
                || matches!(t.word(f.java_witness(i).wrapping_sub(1)), "." | "::")
                || !names.contains("*")
                    && !names.contains(word)
                    && !word.starts_with(char::is_uppercase)
            {
                continue;
            }
            search.checkpoint().ok()?;
            if let Some(e) = r.at(i) {
                if !e.decl.is_some_and(|(src, k)| k == i && src.uri == f.uri) {
                    // Each enum label after a comma has the same implicit scope.
                    let mut first = i;
                    while first >= 2 && t.word(first - 1) == "," && id(t.word(first - 2)) {
                        first -= 2;
                    }
                    used.record(&r, word, &e, t.word(first.wrapping_sub(1)) == "case");
                }
            } else if names.contains(word) {
                used.keep(f, word);
            }
        }
        r.doc_types(|at, span, e| {
            let word = &t.source[span.clone()];
            if let Some(e) = e {
                used.record(&r, word, &e, false);
                if let Some(key) = Symbol::binding(r.w, f, at, &e) {
                    used.docs.push((span.start, key));
                }
            } else if names.contains(word) {
                used.keep(f, word);
            }
        });
        Some(used)
    }

    fn keep(&mut self, f: &File, word: &str) {
        self.explicit.extend(
            f.imports
                .iter()
                .filter(|i| f.import_name(i) == word)
                .map(|i| (i.static_, i.path.clone())),
        );
    }

    fn grouped(&self, w: &World, f: &File, combine: bool) -> Names {
        let mut counts = BTreeMap::new();
        if combine {
            for (s, name) in &self.explicit {
                if let Some((from, _)) = name.rsplit_once('.') {
                    *counts.entry((*s, from)).or_insert(0usize) += 1;
                }
            }
        }
        let stars: BTreeSet<_> = counts
            .into_iter()
            .filter(|((s, path), n)| {
                *n >= if *s { 3 } else { 5 } || !s && matches!(*path, "java.awt" | "javax.swing")
            })
            .map(|(key, _)| key)
            .collect();
        let other = |except: &str, short: &str| {
            let visible = |pkg: &str| pkg != except && w.contains(f, &qualified(pkg, short));
            visible(&f.pkg) || stars.iter().any(|(s, pkg)| !s && visible(pkg))
        };
        let mut entries = self.modules.clone();
        for (s, name) in &self.explicit {
            let Some((from, short)) = name.rsplit_once('.') else {
                continue;
            };
            if stars.contains(&(*s, from)) {
                entries.insert((*s, qualified(from, "*")));
                // Two competing stars, an implicit java.lang import or a
                // same-package class can still require a single-type import.
                if *s || !(other(from, short) || w.contains(f, &qualified("java.lang", short))) {
                    continue;
                }
            }
            entries.insert((*s, name.clone()));
        }
        for word in &self.implicit {
            if other("java.lang", word) {
                entries.insert((false, qualified("java.lang", word)));
            }
        }
        entries
    }
}

fn order(static_: bool, name: &str) -> (u8, &str) {
    let section = if static_ {
        3
    } else if name.starts_with("module ") {
        4
    } else if name.starts_with("java.") {
        2
    } else if name.starts_with("javax.") {
        1
    } else {
        0
    };
    (section, name)
}

fn separate(a: u8, b: u8) -> bool {
    a != b && (a, b) != (1, 2)
}

fn render(entries: Names, nl: &str) -> String {
    let mut list: Vec<_> = entries.iter().map(|(s, name)| order(*s, name)).collect();
    list.sort_unstable();
    let mut block = String::new();
    let mut previous = 0;
    for (group, name) in list {
        if !block.is_empty() {
            block.push_str(nl);
            if separate(previous, group) {
                block.push_str(nl);
            }
        }
        previous = group;
        block.push_str(if group == 3 {
            "import static "
        } else {
            "import "
        });
        block.push_str(name);
        block.push(';');
    }
    block
}

impl File {
    fn import_block(&self) -> Option<(usize, std::ops::Range<usize>)> {
        let t = &self.text;
        let first = self.imports.first()?.span.start;
        let mut end = first;
        for imp in &self.imports {
            if end < imp.span.start || t.word(imp.span.start) != "import" {
                return None;
            }
            end = imp.span.end;
        }
        let bytes = t.token_bytes(&(first..end))?;
        if t.comments
            .iter()
            .any(|c| t.row(c.start()) <= t.row(bytes.end) && t.row(c.end()) >= t.row(bytes.start))
        {
            return None;
        }
        Some((end, bytes))
    }

    // Completion must send a small insertion. Avoid moving the user's other
    // imports or attaching an end-of-line comment to the new declaration.
    pub(super) fn insert_java_import(&self, name: &str) -> Option<Value> {
        let t = &self.text;
        let nl = t.line_ending();
        let key = name
            .strip_prefix("static ")
            .map_or_else(|| order(false, name), |s| order(true, s));
        let imports = &self.imports;
        let i = imports.partition_point(|x| order(x.static_, &x.path) < key);
        let before = i.checked_sub(1).map(|p| &imports[p]);
        let after = imports.get(i);
        let statement = format!("import {name};");
        if let Some(prev) = before {
            let at = t.tokens.get(prev.span.end - 1)?.end();
            let gap = separate(order(prev.static_, &prev.path).0, key.0);
            if (!gap || after.is_none())
                && t.source[at..]
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .is_empty()
            {
                let extra = if gap { nl } else { "" };
                return Some(t.edit(at..at, &format!("{nl}{extra}{statement}")));
            }
        }
        let next = after?;
        let at = t.tokens.get(next.span.start)?.start();
        let extra = if separate(key.0, order(next.static_, &next.path).0) {
            nl
        } else {
            ""
        };
        Some(t.edit(at..at, &format!("{statement}{nl}{extra}")))
    }

    pub(super) fn missing_imports(&self, names: &[&str]) -> Option<Value> {
        let t = &self.text;
        if t.lang == Lang::Java && names.len() > 1 {
            let mut entries: Names = names.iter().map(|&name| (false, name.to_owned())).collect();
            if let Some((_, span)) = self.import_block() {
                entries.extend(
                    self.imports
                        .iter()
                        .map(|imp| (imp.static_, imp.path.clone())),
                );
                return Some(t.edit(span, &render(entries, t.line_ending())));
            }
        }
        self.import_edits(names)
    }
}

impl Search<'_> {
    pub(super) fn organize_imports(&self, f: &File) -> Option<Value> {
        let t = &f.text;
        if !t.errors.is_empty() {
            return None;
        }
        let (end, bytes) = f.import_block()?;
        let nl = t.line_ending();
        if t.lang != Lang::Java {
            let block = f
                .imports
                .iter()
                .map(|imp| t.code(&imp.span))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(nl);
            return (t.source[bytes.clone()] != block)
                .then(|| self.w.edit_for(f, vec![t.edit(bytes, &block)]));
        }
        let incomplete = !self.w.ready
            || self.w.libraries(f).home.is_none()
            || self.w.folder(&f.uri).is_some_and(|d| d.incomplete(&f.uri))
            || self.w.java(f).is_none_or(|v| {
                v.partial || v.diagnostics(f, false).iter().any(|d| d["severity"] == 1)
            });
        if incomplete {
            // A missing library can hide a static use or an entire package.
            // An ambiguous call can have a provisional binding. Never
            // silently choose an overload by dropping a competing import.
            let words: BTreeSet<_> = (end..t.tokens.len()).map(|i| t.word(i)).collect();
            let entries = f
                .imports
                .iter()
                .filter(|i| {
                    let word = f.import_name(i);
                    word == "*"
                        || words.contains(word)
                        || t.comments
                            .iter()
                            .any(|c| t.source[c.bytes()].contains(word))
                })
                .map(|i| (i.static_, i.path.clone()))
                .collect();
            let block = render(entries, nl);
            return (t.source[bytes.clone()] != block)
                .then(|| self.w.edit_for(f, vec![t.edit(bytes, &block)]));
        }
        let usage = Usage::collect(self, f, end)?;
        for combine in [true, false] {
            let block = render(usage.grouped(self.w, f, combine), nl);
            if t.source[bytes.clone()] == block {
                return None;
            }
            let mut range = bytes.clone();
            if block.is_empty() && t.source[range.end..].starts_with(nl) {
                range.end += nl.len();
                if t.source[range.end..].starts_with(nl) {
                    range.end += nl.len();
                }
            }
            let mut patch = refactor::Patch::default();
            patch.lexical = true;
            patch.watch.clone_from(&usage.watch);
            patch.edit(f, range, &block).ok()?;
            for (offset, symbol) in &usage.docs {
                patch.check_link(f, *offset, symbol.clone());
            }
            if let Ok(edit) = patch.finish(self) {
                return Some(edit);
            }
        }
        None
    }
}
