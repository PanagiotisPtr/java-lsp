//! Repair unreadable imports without changing the project's build or exports.
use super::*;
use crate::modules::Module;

fn require(desc: &File, name: &str) -> Option<(usize, String)> {
    let open = Module::declaration(desc)?.end;
    let t = &desc.text;
    let close = desc.pair(open)?;
    let next = t.tokens[open + 1].start();
    let at = t.line_start(t.row(next));
    let indent = &t.source[at..next];
    let statement = format!("requires {name};");
    if at > t.tokens[open].end() && indent.trim().is_empty() {
        let extra = if open + 1 == close { "    " } else { "" };
        return Some((at, format!("{indent}{extra}{statement}{}", t.line_ending())));
    }
    let at = t.tokens[open].end();
    let gap = if next == at { " " } else { "" };
    Some((at, format!(" {statement}{gap}")))
}

impl Repairs<'_> {
    pub(super) fn requires(
        &mut self,
        r: &Range<usize>,
        d: &Value,
        existing_import: bool,
    ) -> Option<()> {
        let w = self.w;
        let f = self.f;
        let t = &f.text;
        let from = w.module(&f.uri)?;
        let (desc, _) = w.source_modules(f).find(|(_, m)| std::ptr::eq(*m, from))?;
        if !self.editable(desc) || !desc.text.errors.is_empty() || w.libraries(f).release < 9 {
            return None;
        }
        let at = t.index(r.start);
        let imp = f.imports.iter().find(|imp| imp.span.contains(&at));
        if existing_import && f.imports.is_empty() && !t.source[r.clone()].contains('.') {
            return None;
        }
        let mut choices = BTreeSet::new();
        let mut add = |m: &Module, import: Option<&str>| {
            if (!existing_import || import.is_none())
                && choices.len() < 6
                && m.name.split('.').all(|s| identifier(s, Lang::Java))
                && !w.reads_module(f, m)
            {
                choices.insert((m.name.clone(), import.map(str::to_owned)));
            }
        };
        let libs = w.libraries(f);
        if let Some(name) = imp.and_then(|im| im.module()) {
            add(w.available_modules(f).find(|m| m.name == name)?, None);
        } else if let Some(pkg) = imp
            .filter(|im| !im.static_)
            .and_then(|im| im.path.strip_suffix(".*"))
        {
            for m in w
                .available_modules(f)
                .filter(|m| m.exports.contains_key(pkg) && m.permits(pkg, Some(&from.name)))
            {
                add(m, None);
            }
        } else {
            let use_name = if let Some(im) = imp {
                if im.static_ {
                    im.path.rsplit_once('.')?.0.to_owned()
                } else {
                    im.path.clone()
                }
            } else if matches!(actions::missing_kind(d), Some("class" | "variable")) {
                (at..t.index(r.end)).map(|k| t.word(k)).collect()
            } else {
                return None;
            };
            let word = simple(&use_name);
            if !id(word) || !word.starts_with(char::is_uppercase) {
                return None;
            }
            let explicit = f.imports.iter().find(|im| f.import_name(im) == word);
            let blocked = f
                .module_imports()
                .next()
                .map(|_| w.module_packages(f, false));
            let mut candidate = |name: &str, m: &Module| {
                let Some((pkg, _)) = name.rsplit_once('.') else {
                    return;
                };
                if !m.permits(pkg, Some(&from.name))
                    || use_name.contains('.') && name != use_name
                    || explicit.is_some_and(|im| im.path != name)
                {
                    return;
                }
                if let Some(export) = blocked.as_ref().and_then(|p| p.get(pkg))
                    && export.owner == m.name
                    && let Some(root) = w
                        .available_modules(f)
                        .find(|module| module.name == export.via)
                {
                    add(root, None);
                    return;
                }
                let imported = imp.is_some()
                    || use_name.contains('.')
                    || explicit.is_some()
                    || f.imports
                        .iter()
                        .any(|im| im.path.strip_suffix(".*") == Some(pkg));
                add(m, (!imported).then_some(name));
            };
            for name in libs.matching(word).filter(|s| simple(s) == word) {
                if let Some(m) = libs.module(name)
                    && libs
                        .flags(name)
                        .is_some_and(|flags| flags.contains(Flags::PUBLIC))
                {
                    candidate(name, m);
                }
            }
            if w.filenames.contains_key(word) {
                for (name, entries) in w.classes.iter().filter(|(n, _)| simple(n) == word) {
                    for (src, i) in entries {
                        if w.in_classpath(f, &src.uri)
                            && let Some(m) = w.module(&src.uri)
                            && src
                                .classes
                                .iter()
                                .any(|c| c.token == *i && c.flags.contains(Flags::PUBLIC))
                        {
                            candidate(name, m);
                        }
                    }
                }
            }
        }
        // An existing wildcard or module import identifies the intended
        // package. Do not mask it with a different single-type import.
        if choices.iter().any(|(_, import)| import.is_none()) {
            choices.retain(|(_, import)| import.is_none());
        }
        for (module, import) in choices {
            let (at, statement) = require(desc, &module)?;
            let mut title = format!("Add 'requires {module}' to module '{}'", from.name);
            let mut patch = if let Some(name) = import {
                title.push_str(&format!(" and import {name}"));
                actions::import_patch(f, &f.import_edits(&[&name])?, [simple(&name)])?
            } else {
                Patch::default()
            };
            patch.edit(desc, at..at, &statement).ok()?;
            self.fixes.push((title, patch))
        }
        Some(())
    }
}
