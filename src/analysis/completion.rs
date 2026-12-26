//! Rank visible declarations before reading class files or allocating LSP items.
mod construct;
mod declarations;
mod docs;
mod reference;
mod templates;
mod values;
use super::*;
use std::collections::HashSet;

const LIMIT: usize = 96;

// Native compiler details use a field type or (args) -> result.
pub(super) fn output(detail: &str) -> &str {
    detail.rsplit_once(" -> ").map_or(detail, |(_, ty)| ty)
}

// Prefixes and camel humps, including mixed forms such as ArrL and HMap.
pub(super) fn quality(label: &str, prefix: &str) -> Option<u8> {
    if label == prefix {
        return Some(0);
    }
    if label.starts_with(prefix) {
        return Some(1);
    }
    if label
        .get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    {
        return Some(2);
    }
    let mut chars = label.chars();
    for (i, c) in prefix.chars().enumerate() {
        let next = chars.next()?;
        if next.eq_ignore_ascii_case(&c) {
            continue;
        }
        if i == 0 || !c.is_uppercase() || !chars.any(|x| x == c) {
            return None;
        }
    }
    Some(3)
}

impl File {
    // Broken Java strings, text blocks and comments can turn into a
    // sequence of identifiers in a recovered syntax tree. Check the prefix
    // with the compiler lexer, including Java's Unicode escape translation.
    fn unfinished_literal(&self, offset: usize) -> bool {
        use ristretto_compiler::{DiagnosticBag, FileId, SourceVersion, lexer};
        let prefix = &self.text.source[..offset];
        if !prefix.contains(['"', '\'', '/', '\\']) {
            return false;
        }
        let mut errors = DiagnosticBag::new();
        let lexed = lexer::lex(FileId(0), prefix, SourceVersion::Java25, &mut errors);
        lexed.trivia.last().is_some_and(|c| {
            c.kind == lexer::TriviaKind::LineComment && c.range.end as usize == offset
        }) || errors
            .into_vec()
            .iter()
            .any(|d| d.span.range.end as usize == offset && d.message.starts_with("unclosed "))
    }

    // At EOF a missing brace can turn a whole class into an error node.
    // Reconstruct only a trailing sequence of missing delimiters, keeping
    // the cursor, the identifier being replaced and every declaration fixed.
    fn completion_overlay(&self, offset: usize) -> Option<File> {
        let t = &self.text;
        let end = t.source.len() - t.source[offset..].trim_start_matches(ident).len();
        let mut i = t.index(end);
        let mut existing = String::new();
        for j in i..t.tokens.len() {
            match t.word(j) {
                word @ (")" | "}" | "]") if existing.len() < 32 => existing.push_str(word),
                ";" => (),
                _ => return None,
            }
        }
        let mut tail = String::new();
        while i > 0 {
            i -= 1;
            match t.word(i) {
                ")" | "]" | "}" => i = self.pair(i)?,
                "(" => tail.push(')'),
                "[" => tail.push(']'),
                "{" => tail.push('}'),
                _ => continue,
            }
            if tail.len() > 32 {
                return None;
            }
        }
        if tail.is_empty() || tail == existing {
            return None;
        }
        if tail.starts_with('}') && t.source[end..].starts_with(';') {
            tail.insert(0, ';');
        }
        let next = t.changes(&[json!({"range":t.span(end..t.source.len()),"text":tail})])?;
        Some(File::parse(&self.uri, next, self.ver))
    }

    fn enclosing_sites(&self, at: usize) -> impl Iterator<Item = (&str, bool)> {
        let t = &self.text;
        let initializer = || {
            let bytes = t.tokens.get(at.saturating_sub(1))?.bytes();
            let node = t
                .tree
                .get()?
                .root_node()
                .named_descendant_for_byte_range(bytes.start, bytes.end)?;
            java::expected::parents(node)
                .find(|p| p.kind() == "static_initializer")
                .map(|p| t.index(p.start_byte()))
        };
        let mut boundary = self
            .methods
            .iter()
            .filter(|m| m.static_() && (m.body.contains(&at) || m.field() && m.span.contains(&at)))
            .map(|m| m.span.start)
            .chain((t.lang == Lang::Java).then(initializer).flatten())
            .max();
        self.classes
            .iter()
            .rev()
            .filter(move |c| c.body.contains(&at) || c.flags.contains(Flags::FACADE))
            .map(move |c| {
                let static_ = boundary.is_some_and(|i| i > c.span.start);
                if self.text.lang == Lang::Java
                    && c.flags
                        .intersects(Flags::STATIC | Flags::ENUM | Flags::RECORD | Flags::INTERFACE)
                {
                    boundary = Some(c.span.start);
                }
                (c.name.as_str(), static_)
            })
    }

    // Prefer Outer.Inner for another class in this file. A type
    // parameter or an unrelated member can hide Outer at the use site.
    pub(super) fn nested_path<'n>(&self, w: &World, at: usize, name: &'n str) -> Option<&'n str> {
        if self.text.lang != Lang::Java || !self.classes.iter().any(|c| c.name == name) {
            return None;
        }
        let path = name.strip_prefix(&self.pkg)?.trim_start_matches('.');
        let (outer, _) = path.split_once('.')?;
        if self.type_variable(at, outer).is_some()
            || w.visible_type(self, at, outer).as_deref() != Some(&qualified(&self.pkg, outer))
        {
            return (!self.pkg.is_empty()).then_some(name);
        }
        Some(path)
    }

    fn completion_type(&self, w: &World, at: usize, name: &str, flags: Flags) -> Value {
        if flags.contains(Flags::LOCAL) {
            return json!({"label":simple(name),"kind":class_kind(flags),"detail":format!("{} (local)",scala::unscoped(name))});
        }
        let canonical = name.replace('$', ".");
        let mut item = self.type_item(w, at, &canonical, flags);
        if (item.get("insertText").is_some() || item.get("additionalTextEdits").is_some())
            && let Some(path) = self.nested_path(w, at, name)
        {
            item.as_object_mut().unwrap().remove("additionalTextEdits");
            item["insertText"] = json!(path);
        }
        item
    }

    pub(super) fn imported_type(&self, w: &World, name: &str) -> bool {
        if self.text.lang == Lang::Java && self.module_imports().next().is_some() {
            let short = name.rsplit(['.', '$']).next().unwrap_or(name);
            return w.class_name(self, short).is_some_and(|resolved| {
                resolved == name || resolved.contains('$') && resolved.replace('$', ".") == name
            });
        }
        self.in_scope(name)
    }
    fn in_scope(&self, name: &str) -> bool {
        let (pkg, _) = name.rsplit_once('.').unwrap_or(("", name));
        self.pkg == pkg
            || self.implicit_packages().contains(&pkg)
            || self.imports.iter().any(|imp| {
                imp.alias.is_none()
                    && (imp.path == name
                        || imp
                            .path
                            .rsplit_once('.')
                            .is_some_and(|(path, last)| path == pkg && matches!(last, "*" | "_")))
            })
            || self.classes.iter().any(|c| c.name == name)
    }
    pub(super) fn import_edits(&self, names: &[&str]) -> Option<Value> {
        if names.is_empty() {
            return None;
        }
        let t = &self.text;
        if t.lang == Lang::Java
            && let [name] = names
            && let Some(edit) = self.insert_java_import(name)
        {
            return Some(edit);
        }
        let nl = t.line_ending();
        let semi = if t.lang == Lang::Java { ";" } else { "" };
        let import = names
            .iter()
            .map(|name| format!("import {name}{semi}"))
            .collect::<Vec<_>>()
            .join(nl);
        let at = |i: usize, text: String| Some(t.edit(i..i, &text));
        if let Some(first) = self.imports.first() {
            let start = t.tokens.get(first.span.start)?.start();
            return at(start, format!("{import}{nl}"));
        }
        let mut start = 0;
        if !self.pkg.is_empty() {
            let package = (0..t.tokens.len()).find(|&i| t.word(i) == "package")?;
            let mut end = package + 1;
            while t.word(end + 1) == "." && id(t.word(end + 2)) {
                end += 2
            }
            if t.word(end + 1) == ";" {
                end += 1
            } else if t.lang == Lang::Java {
                return None;
            }
            start = t.tokens.get(end)?.end();
            let rest = t.source[start..].split('\n').next().unwrap_or("");
            if rest.trim_start().starts_with("//") {
                start += rest.trim_end_matches('\r').len();
            }
            return at(start, format!("{nl}{import}{nl}"));
        }
        // Keep a license banner or script shebang at the top.
        if t.source.starts_with("#!")
            && let Some(n) = t.source.find('\n')
        {
            start = n + 1
        }
        for c in &t.comments {
            if c.start() < start
                || !t.source[start..c.start()].trim().is_empty()
                || t.source[c.bytes()].starts_with("/**")
            {
                break;
            }
            let tail = &t.source[c.end()..];
            start = c.end() + tail.len() - tail.trim_start().len();
        }
        at(start, format!("{import}{nl}{nl}"))
    }
    pub(super) fn type_item(&self, w: &World, at: usize, name: &str, flags: Flags) -> Value {
        let short = simple(name);
        let mut item = json!({"label":short,"kind":class_kind(flags),"detail":name});
        if self.text.lang == Lang::Java {
            if self.type_variable(at, short).is_some() {
                item["insertText"] = json!(name);
            } else if let Some(bound) = w.visible_type(self, at, short) {
                if bound != name && bound.replace('$', ".") != name {
                    item["insertText"] = json!(name);
                }
            } else if let Some(edit) = self.import_edits(&[name]) {
                item["additionalTextEdits"] = json!([edit]);
            }
        } else if let Some(alias) = self
            .imports
            .iter()
            .find(|imp| imp.path == name && imp.alias.is_some())
        {
            item["insertText"] = json!(self.import_name(alias));
        } else if self
            .classes
            .iter()
            .any(|c| simple(&c.name) == short && c.name != name)
            || self
                .imports
                .iter()
                .any(|imp| self.import_name(imp) == short && imp.path != name)
        {
            item["insertText"] = json!(name);
        } else if !self.imported_type(w, name)
            && let Some(edit) = self.import_edits(&[name])
        {
            item["additionalTextEdits"] = json!([edit]);
        }
        item
    }
}
fn class_kind(flags: Flags) -> u8 {
    if flags.contains(Flags::INTERFACE) {
        8
    } else if flags.contains(Flags::ENUM) {
        13
    } else {
        7
    }
}

impl World {
    pub(super) fn class_flags(&self, f: &File, name: &str) -> Option<Flags> {
        self.class_flags_at(f, usize::MAX, name)
    }
    pub(super) fn class_flags_at(&self, f: &File, at: usize, name: &str) -> Option<Flags> {
        if let Some((_, src, _)) = self.source(f, name) {
            let class = src.classes.iter().find(|c| c.name == name)?;
            let flags = class.flags;
            if f.text.lang == Lang::Java && src.text.lang == Lang::Java {
                if flags.contains(Flags::LOCAL) && src.uri == f.uri {
                    return f
                        .local_class(at, simple(name))
                        .filter(|local| local.name == name)
                        .map(|local| local.flags);
                }
                let nest = src.classes.iter().find(|c| c.span.contains(&class.token))?;
                for c in src.classes.iter().filter(|c| c.span.contains(&class.token)) {
                    if c.flags.contains(Flags::LOCAL)
                        || c.flags.contains(Flags::PRIVATE)
                            && (f.uri != src.uri || at != usize::MAX && !nest.span.contains(&at))
                        || !c.flags.intersects(Flags::ACCESS) && f.pkg != src.pkg
                    {
                        return None;
                    }
                }
            }
            if flags.contains(Flags::QUALIFIED) && f.text.lang == Lang::Scala && f.uri != src.uri {
                use crate::syntax::scala;
                let id = scala::qualifier(&src.text, class.span.start..class.token)?;
                if !scala::encloses(&f.pkg, &name[..usize::from(scala::within(name, id))]) {
                    return None;
                }
            }
            if flags.contains(Flags::LOCAL)
                || flags.contains(Flags::FACADE) && src.text.lang == f.text.lang
                || flags.contains(Flags::PRIVATE) && f.uri != src.uri
                || flags.contains(Flags::INTERNAL)
                    && self.target(&f.uri).map(|t| &t.set.dir)
                        != self.target(&src.uri).map(|t| &t.set.dir)
                || !flags.intersects(Flags::ACCESS) && f.pkg != src.pkg
                || src.pkg.is_empty() && !f.pkg.is_empty() && f.text.lang == Lang::Java
            {
                return None;
            }
            return Some(flags);
        }
        if !self.binary_visible(f, name) {
            return None;
        }
        let libs = self.libraries(f);
        let mut current = name;
        let mut flags = None;
        loop {
            let access = libs.flags(current)?;
            if access.intersects(Flags::PRIVATE | Flags::SYNTHETIC)
                || access.contains(Flags::PREVIEW) && !self.preview_enabled(&f.uri)
                || !access.contains(Flags::PUBLIC)
                    && name.rsplit_once('.').map_or("", |v| v.0) != f.pkg
            {
                return None;
            }
            flags.get_or_insert(access);
            let Some((parent, _)) = current.rsplit_once('$') else {
                return flags;
            };
            current = parent;
        }
    }

    pub(super) fn matching_types<'a>(
        &'a self,
        f: &'a File,
        at: usize,
        prefix: &'a str,
        exact: bool,
        annotation: bool,
    ) -> Vec<(&'a str, Flags, u8)> {
        let libs = self.libraries(f);
        let mut candidates = vec![];
        let modules = self.imported_packages(f);
        let packages: HashSet<_> = f
            .imports
            .iter()
            .filter_map(|i| i.path.rsplit_once('.').map(|x| x.0))
            .collect();
        let mut add = |name: &'a str, local: bool| {
            let short = name.rsplit(['.', '$']).next().unwrap_or(name);
            if exact && prefix != short
                || short.is_empty()
                || name.contains('$') && f.text.lang != Lang::Java
            {
                return;
            }
            let Some(score) = quality(short, prefix) else {
                return;
            };
            let pkg = name.rsplit_once('.').map_or("", |x| x.0);
            let priority = if !name.contains('$')
                && modules.as_ref().is_some_and(|m| m.contains_key(pkg))
                || (modules.is_none() || !name.contains('$')) && f.in_scope(name)
            {
                0
            } else if prefix.is_empty() && !local {
                return;
            } else if local {
                1
            } else if packages.contains(pkg) {
                2
            } else if pkg == "java.util" {
                3
            } else if name.starts_with("java.") || name.starts_with("javax.") {
                4
            } else if name.starts_with("sun.") || name.starts_with("jdk.internal.") {
                return;
            } else if name.contains(".shaded.") || name.contains(".internal.") {
                6
            } else {
                5
            };
            let rank = if score == 0 {
                priority
            } else {
                6 + priority + score
            };
            candidates.push((rank, short.len(), short, name.len(), name));
        };
        for name in self.classes.keys() {
            add(name.as_str(), true)
        }
        if prefix.is_empty() {
            for pkg in f
                .implicit_packages()
                .iter()
                .copied()
                .chain([f.pkg.as_str()])
                .chain(modules.iter().flat_map(|m| m.keys().map(String::as_str)))
            {
                let base = format!("{pkg}.");
                for name in libs.in_package(&base) {
                    add(name, false)
                }
            }
            for imp in &f.imports {
                if matches!(simple(&imp.path), "*" | "_") {
                    for name in libs.in_package(&imp.path[..imp.path.len() - 1]) {
                        add(name, false)
                    }
                } else if !imp.static_ && imp.module().is_none() {
                    add(&imp.path, false)
                }
            }
        } else {
            for name in libs.matching(prefix) {
                add(name, false)
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        candidates
            .into_iter()
            .filter_map(|(rank, _, _, _, name)| {
                let flags = self.class_flags_at(f, at, name)?;
                (!annotation || flags.contains(Flags::ANNOTATION)).then_some((name, flags, rank))
            })
            .take(LIMIT + 1)
            .collect()
    }
    pub(super) fn nested_types(
        &self,
        f: &File,
        at: usize,
        owner: &str,
        prefix: &str,
    ) -> Vec<Value> {
        if f.text.lang != Lang::Java {
            return vec![];
        }
        let mut rows = vec![];
        if at != 0 && "class".starts_with(prefix) {
            rows.push(json!({"label":"class","kind":14}));
        }
        let mut pending = vec![owner.to_string()];
        let mut seen = HashSet::new();
        let mut names = HashSet::new();
        while let Some(ty) = pending.pop() {
            let outer = types::base(&ty);
            if outer == "java.lang.Object" || !seen.insert(outer.to_owned()) || seen.len() > 64 {
                continue;
            }
            let mut add = |name: &str| {
                let short = name.rsplit(['.', '$']).next()?;
                if !id(short) || quality(short, prefix).is_none() || !names.insert(short.to_owned())
                {
                    return None;
                }
                let flags = self.class_flags_at(f, at, name)?;
                if outer != owner && flags.contains(Flags::PRIVATE) {
                    return None;
                }
                rows.push(
                    json!({"label":short,"kind":class_kind(flags),"detail":name.replace('$',".")}),
                );
                Some(())
            };
            if let Some((_, src, _)) = self.source(f, outer) {
                for c in &src.classes {
                    if c.name.rsplit_once('.').is_some_and(|(p, _)| p == outer)
                        && !c.flags.contains(Flags::LOCAL)
                    {
                        add(&c.name);
                    }
                }
            } else {
                for n in self.libraries(f).in_package(&format!("{outer}$")) {
                    add(n);
                }
            }
            if at != 0 {
                pending.extend(self.parents(f, outer));
            }
        }
        rows
    }

    fn module_items(&self, f: &File, at: usize, prefix: &str, items: &mut Items) -> bool {
        let t = &f.text;
        if t.lang != Lang::Java || self.libraries(f).release < 9 {
            return false;
        }
        let mut start = at;
        while start >= 2 && t.word(start - 1) == "." && id(t.word(start - 2)) {
            start -= 2
        }
        let import = start >= 2
            && t.word(start - 2) == "import"
            && t.word(start - 1) == "module"
            && self.libraries(f).release >= 25;
        if !import {
            if !f.uri.ends_with("module-info.java") {
                return false;
            }
            let mut k = start;
            while k > 0 && matches!(t.word(k - 1), "static" | "transitive") {
                k -= 1
            }
            if k == 0 || t.word(k - 1) != "requires" {
                return false;
            }
        }
        let base = (start..at).map(|i| t.word(i)).collect::<String>();
        let current = self.module(&f.uri);
        for m in self.available_modules(f) {
            let Some(label) = m.name.strip_prefix(&base).filter(|s| s.starts_with(prefix)) else {
                continue;
            };
            if import && !self.reads_module(f, m)
                || !import && current.is_some_and(|c| c.name == m.name)
            {
                continue;
            }
            let rank = u8::from(!m.name.starts_with("java."));
            items.push(
                rank,
                json!({"label":label,"detail":format!("module {}", m.name),"kind":9}),
            );
        }
        true
    }

    fn package_items(&self, f: &File, path: &str, static_: bool, items: &mut Items) {
        let libs = self.libraries(f);
        let base = &path[..path.rfind('.').map_or(0, |i| i + 1)];
        let prefix = &path[base.len()..];
        let container = base.trim_end_matches('.');
        if !base.is_empty()
            && let Some(ty) = self.absolute(f, container)
        {
            for row in self.nested_types(f, 0, &ty, prefix) {
                items.push(1, row);
            }
            if static_ || f.text.lang != Lang::Java {
                for m in self.members(f, 0, &Site::class(ty), false, false) {
                    items.member(&m, f.text.lang, prefix, 1)
                }
            }
            return;
        }
        let mut labels = HashSet::new();
        let mut add = |pkg: &str, module: Option<&crate::modules::Module>| {
            let label = pkg[base.len()..].split('.').next().unwrap_or("");
            if label.is_empty()
                || labels.contains(label)
                || !id(label)
                || label.contains('$')
                || module.is_some_and(|m| !self.can_read(libs, &f.uri, m, pkg))
            {
                return;
            }
            labels.insert(label.to_owned());
            items.push(0, json!({"label":label,"kind":9}))
        };
        for (pkg, module) in libs.packages(path) {
            add(pkg, module)
        }
        let mut classes = BTreeSet::new();
        for (name, entries) in &self.classes {
            if !name.starts_with(base) || !entries.iter().any(|(src, _)| self.visible(f, &src.uri))
            {
                continue;
            }
            if let Some((pkg, _)) = name.rsplit_once('.')
                && pkg.starts_with(path)
            {
                add(pkg, None)
            }
            if !name[base.len()..].contains('.') && quality(simple(name), prefix).is_some() {
                classes.insert(name.as_str());
            }
        }
        for name in libs.in_package(base) {
            if quality(simple(name), prefix).is_some() {
                classes.insert(name);
            }
        }
        for name in classes {
            if items.rows.len() > LIMIT {
                break;
            }
            if let Some(flags) = self.class_flags(f, name) {
                items.push(
                    quality(simple(name), prefix).unwrap_or_default(),
                    json!({"label":simple(name),"kind":class_kind(flags),"detail":name}),
                )
            }
        }
    }
}

struct Expected<'a> {
    world: &'a World,
    file: &'a File,
    goal: java::expected::Goal,
    at: usize,
}

#[derive(Default)]
struct Items<'a> {
    rows: Vec<((bool, u8), Value)>,
    expected: Option<Expected<'a>>,
}
impl Items<'_> {
    fn push(&mut self, rank: u8, item: Value) {
        self.rows.push(((true, rank), item))
    }
    // A compatible result belongs in the leading group. Preserve the full
    // basic completion list for chains and expressions still being typed.
    fn prefers(&self, actual: &str) -> bool {
        self.expected.as_ref().is_some_and(|e| {
            let actual = e.world.ty_at(e.file, e.at, actual);
            e.world
                .conversion(e.file, &actual, &e.goal.ty)
                .is_some_and(|cost| cost < 40)
        })
    }
    fn typed(&mut self, rank: u8, actual: &str, item: Value) {
        self.rows.push(((!self.prefers(actual), rank), item));
    }
    fn member(&mut self, m: &Member, lang: Lang, prefix: &str, rank: u8) {
        let mut add = |name: &str, kind: u8| {
            if let Some(q) = quality(name, prefix) {
                self.typed(
                    rank + q,
                    m.m.signature().1,
                    json!({"label":name,"kind":kind,"detail":m.display(lang)}),
                )
            }
        };
        if let Some(prop) = m.property(lang, false) {
            add(&prop, 10)
        }
        add(m.exposed(lang), if m.m.field() { 5 } else { 2 })
    }
    fn finish(mut self, ready: bool, snippets: bool) -> Value {
        let nullary = |row: &Value| {
            row["kind"] == 2
                && row["detail"]
                    .as_str()
                    .is_some_and(|s| s.trim_start_matches("stream().").contains("()"))
        };
        let qualified = |row: &Value| {
            matches!(row["kind"].as_u64(), Some(7 | 8 | 13))
                && row["insertText"].as_str().is_some_and(|s| s.contains('.'))
        };
        self.rows.sort_by(|(a, x), (b, y)| {
            a.cmp(b)
                .then_with(|| x["label"].as_str().cmp(&y["label"].as_str()))
                .then_with(|| qualified(x).cmp(&qualified(y)))
                // A label shared by overloads needs no placeholder if an
                // equally suitable overload can be called without arguments.
                .then_with(|| nullary(y).cmp(&nullary(x)))
        });
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for ((basic, _), mut item) in self.rows {
            let Some(label) = item["label"].as_str() else {
                continue;
            };
            let detail = if matches!(item["kind"].as_u64(), Some(7 | 8 | 13 | 15)) {
                item["detail"].as_str().unwrap_or("")
            } else {
                ""
            };
            if !seen.insert((label.to_owned(), detail.to_owned(), item["kind"] == 2)) {
                continue;
            }
            if snippets
                && item["kind"] == 2
                && !item["insertText"]
                    .as_str()
                    .is_some_and(|s| s.ends_with(")"))
            {
                let args = if nullary(&item) { "" } else { "$1" };
                let text = item["insertText"].as_str().unwrap_or(label);
                let insert = format!("{}({args})$0", text.replace('$', "\\$"));
                item["insertText"] = json!(insert);
                item["insertTextFormat"] = json!(2);
            }
            item["sortText"] = json!(format!("{}{:02}", u8::from(basic), rows.len()));
            rows.push(item);
            if rows.len() == LIMIT {
                break;
            }
        }
        json!({"isIncomplete":!ready||rows.len()==LIMIT,"items":rows})
    }
}
impl World {
    fn unqualified(&self, f: &File, at: usize, prefix: &str, call: bool, items: &mut Items) {
        let t = &f.text;
        for (_, p) in f.type_parameters(at) {
            if let Some(q) = quality(&p.name, prefix) {
                items.push(
                    q,
                    json!({"label":p.name,"kind":25,"detail":p.label(t.lang)}),
                );
            }
        }
        if !call && self.declarations(f, at, prefix, items) {
            return self.keywords(f, at, prefix, items);
        }
        if !call && let Some(e) = &items.expected {
            let ty = e.goal.ty.clone();
            self.enum_values(f, at, prefix, &ty, None, items);
        }
        for b in f.vars.iter().rev() {
            let name = t.word(b.token);
            let Some(q) = quality(name, prefix) else {
                continue;
            };
            if b.scope.contains(&at) && (t.lang != Lang::Java || !b.value.contains(&at)) {
                let inferred;
                let ty = if b.ty == "var" && items.expected.is_some() {
                    inferred = Resolver::new(self, f).binding(b, b.token).site.ty;
                    &inferred
                } else {
                    &b.ty
                };
                items.typed(q, ty, json!({"label":name,"kind":6,"detail":ty}));
            } else if !prefix.is_empty()
                && let Some(edits) = f.bring_into_scope(b, at)
            {
                items.push(q+4, json!({"label":name,"kind":6,"detail":format!("{} (from if block)",b.ty),"additionalTextEdits":edits}));
            }
        }
        for (_, m) in f.local_functions(at) {
            if m.receiver.is_none() {
                items.member(
                    &Member {
                        source: Some(f),
                        m: m.clone(),
                    },
                    t.lang,
                    prefix,
                    0,
                );
            }
        }
        if t.lang == Lang::Kotlin {
            let resolver = Resolver::outline(self, f);
            if let Some(receiver) = resolver.implicit_receiver(at) {
                for m in resolver.on_site(at, &receiver) {
                    items.member(&m, t.lang, prefix, 1)
                }
            }
        }
        for (name, static_) in f.enclosing_sites(at) {
            let site = Site {
                ty: name.into(),
                static_,
                mutable: None,
            };
            for m in self.members(f, at, &site, !static_, false) {
                items.member(&m, t.lang, prefix, 2)
            }
        }
        let mut owners = HashSet::new();
        for imp in &f.imports {
            if let Some(alias) = imp.alias
                && let Some(q) = quality(t.word(alias), prefix)
            {
                items.push(
                    q + 2,
                    json!({"label":t.word(alias),"detail":imp.path,"kind":18}),
                )
            }
            if !imp.static_ || t.lang != Lang::Java {
                continue;
            }
            if let Some((owner, _)) = imp.path.rsplit_once('.')
                && owners.insert(owner)
            {
                for m in self.members(f, at, &Site::class(owner), false, false) {
                    if f.imports.iter().any(|i| {
                        i.static_
                            && i.path.rsplit_once('.').is_some_and(|(path, last)| {
                                path == owner && (last == "*" || last == m.m.name)
                            })
                    }) {
                        items.member(&m, t.lang, prefix, 3)
                    }
                }
            }
        }
        self.keywords(f, at, prefix, items)
    }
    fn keywords(&self, f: &File, at: usize, prefix: &str, items: &mut Items) {
        let t = &f.text;
        let words = match t.lang {
            Lang::Java => {
                "abstract assert boolean break byte case catch char class continue default do double else enum extends final finally float for if implements import instanceof int interface long native new package private protected public return short static strictfp super switch synchronized this throw throws transient try void volatile while true false null"
            }
            Lang::Kotlin => {
                "as break class continue do else false for fun if in interface is null object package return super this throw true try typealias typeof val var when while"
            }
            Lang::Scala => {
                "abstract case catch class def do else extends false final finally for if implicit import lazy match new null object override package private protected return sealed super this throw trait try true type val var while with yield"
            }
        };
        let release = self.libraries(f).release;
        let extra = if t.lang != Lang::Java {
            ""
        } else if release >= 17 {
            "var yield record sealed permits"
        } else if release == 16 {
            "var yield record"
        } else if release >= 14 {
            "var yield"
        } else if release >= 10 {
            "var"
        } else {
            ""
        };
        let in_body = t.lang == Lang::Java && f.enclosing_methods(at).next().is_some();
        for keyword in words
            .split_whitespace()
            .chain(extra.split_whitespace())
            .filter(|x| x.starts_with(prefix) && !(in_body && *x == "throws"))
        {
            items.push(6, json!({"label":keyword,"kind":14}))
        }
    }

    pub(super) fn completion(&self, f: &File, offset: usize) -> Value {
        self.with_completion_view(f, offset, |w, f| w.suggest(f, offset))
            .unwrap_or_else(|| Items::default().finish(true, false))
    }

    fn with_completion_view<T>(
        &self,
        f: &File,
        offset: usize,
        query: impl FnOnce(&Self, &File) -> T,
    ) -> Option<T> {
        let t = &f.text;
        if t.lang == Lang::Java && t.source.len() <= 192 * 1024 && !t.errors.is_empty() {
            if f.unfinished_literal(offset) {
                return None;
            }
            if let Some(closed) = f.completion_overlay(offset) {
                // Temporary symbols must not displace live compiler views.
                let mut overlay = self.clone();
                overlay.java_cache = Arc::default();
                let closed = Arc::new(closed);
                overlay.insert(closed.clone());
                return Some(query(&overlay, &closed));
            }
        }
        Some(query(self, f))
    }

    fn suggest(&self, f: &File, offset: usize) -> Value {
        let t = &f.text;
        let head = &t.source[..offset];
        let before = head.trim_end_matches(ident);
        let prefix = &head[before.len()..];
        let line = head.rsplit(['\n', ';']).next().unwrap_or("").trim_start();
        let mut items = Items::default();
        if t.comments.iter().any(|c| {
            c.start() < offset
                && (offset < c.end() || offset == c.end() && t.source[c.bytes()].starts_with("//"))
        }) || t.at(offset).is_some_and(|i| {
            t.word(i).starts_with(['"', '\''])
                && t.tokens[i].start() < offset
                && offset < t.tokens[i].end()
        }) {
            return items.finish(true, false);
        }
        let at = t.index(before.len());
        let selection = f.java_witness(at);
        let op = t.word(selection.wrapping_sub(1));
        if !line.starts_with("import ") {
            items.expected = self
                .completion_goal(f, before.len(), selection)
                .map(|goal| Expected {
                    world: self,
                    file: f,
                    goal,
                    at,
                });
        }
        let tail = t.source[offset..].trim_start_matches(ident);
        let end = t.source.len() - tail.len();
        // Token lookup also skips comments between the name and argument list.
        let next = t.word(t.index(end));
        let call = next == "(";
        let mut snippets = self.snippets && !call;
        let mut ready = self.ready;
        if self.module_items(f, at, prefix, &mut items) {
            snippets = false;
        } else if let Some(path) = line
            .strip_prefix("import")
            .filter(|s| s.starts_with(char::is_whitespace))
            .map(str::trim_start)
        {
            let static_ = path.strip_prefix("static ").map(str::trim_start);
            self.package_items(f, static_.unwrap_or(path), static_.is_some(), &mut items);
            snippets = false;
        } else if self.contextual_values(f, at, prefix, &mut items).is_some() {
            snippets = false;
        } else if matches!(op, "." | "?." | "::") {
            let reference = op == "::";
            snippets &= !reference;
            let n = selection - 1 - usize::from(t.word(selection.wrapping_sub(2)) == "?");
            if let Some(end) = n.checked_sub(1) {
                if reference && t.lang == Lang::Java {
                    Resolver::new(self, f).reference_items(end, at, prefix, &mut items);
                } else if !reference
                    && selection == at
                    && let Some(view) = self.java(f)
                    && let Some(rows) = view.complete(self, f, end, prefix)
                {
                    // Stream conversions appear after the first character.
                    // Ask clients to refresh when they would otherwise filter locally.
                    ready &= !prefix.is_empty();
                    for row in rows {
                        if call && row["insertText"].as_str().is_some_and(|s| s.ends_with(')')) {
                            continue;
                        }
                        let via_stream = row["detail"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("stream()."));
                        let rank = quality(row["label"].as_str().unwrap_or(""), prefix)
                            .unwrap_or_default();
                        let result = output(row["detail"].as_str().unwrap_or(""));
                        let key = (!items.prefers(result), rank + u8::from(via_stream));
                        items.rows.push((key, row));
                    }
                } else {
                    let resolver = Resolver::new(self, f);
                    if let Some(mut site) = resolver.end(end) {
                        if selection != at {
                            site.ty = self.reference_type(f, end, site.ty);
                        }
                        let mut methods = resolver.on_site(n, &site);
                        resolver.witness_methods(at, &mut methods);
                        for m in methods {
                            if selection == at || site.static_ || !m.m.static_() {
                                items.member(&m, t.lang, prefix, 0)
                            }
                        }
                        if !reference && selection == at && site.static_ && t.lang == Lang::Java {
                            for row in self.nested_types(f, n, &site.ty, prefix) {
                                items.push(1, row)
                            }
                        }
                        if reference && site.static_ {
                            for m in resolver.on_site(n, &Site::instance(site.ty)) {
                                if !m.m.field() {
                                    items.member(&m, t.lang, prefix, 1)
                                }
                            }
                        }
                    } else if !reference && selection == at {
                        let path = &head[head.trim_end_matches(|c| ident(c) || c == '.').len()..];
                        if !path.starts_with('.') {
                            self.package_items(f, path, false, &mut items)
                        }
                    }
                }
            }
        } else {
            let annotation = before.ends_with('@');
            let prev = t.word(at.wrapping_sub(1));
            let new = t.lang == Lang::Java && prev == "new";
            if !annotation && !new && !(t.lang == Lang::Java && prev == "instanceof") {
                self.unqualified(f, at, prefix, call, &mut items)
            }
            if new && next != "[" {
                ready &= items.expected.is_none() || self.libraries(f).headers_ready();
                self.constructors(f, at, prefix, !matches!(next, "<" | "("), &mut items);
            } else {
                for (name, flags, rank) in self.matching_types(f, at, prefix, false, annotation) {
                    items.push(rank + 4, f.completion_type(self, at, name, flags));
                }
            }
        }
        if snippets
            && selection == at
            && t.lang == Lang::Java
            && templates::available(prefix, before.ends_with('.'))
        {
            if prefix.len() < 2 {
                // Refresh on the second character to avoid crowding the
                // first member list with live and postfix expansions.
                ready = false;
            } else {
                self.templates(f, before.len(), end, prefix, &mut items);
            }
        }
        let mut result = items.finish(ready, snippets);
        if let Some(rows) = result["items"].as_array_mut() {
            // An implicit insertion replaces only the typed prefix in many
            // clients. Replace the whole identifier but leave existing calls.
            let range = (end > offset).then(|| t.span(before.len()..end));
            for row in rows {
                // A block replaces an existing statement terminator too.
                let block = row["kind"] == 15
                    && t.source[end..].starts_with(';')
                    && row["insertText"].as_str().is_some_and(|s| s.ends_with('}'));
                // Older omnifunc filters against the expanded text, which
                // can start with an annotation or a different method name.
                if self.legacy_snippets
                    && self.completion_edits
                    && row["insertTextFormat"] == 2
                    && row["insertText"]
                        .as_str()
                        .is_some_and(|s| s.contains('\n') || !s.starts_with(prefix))
                {
                    row["data"]["javaLspSnippet"] = row["insertText"].take();
                    row["insertText"] = row["label"].clone();
                }
                if block {
                    row["textEdit"] =
                        t.edit(before.len()..end + 1, row["insertText"].as_str().unwrap());
                } else if let Some(range) = &range {
                    let text = row["insertText"].as_str().or_else(|| row["label"].as_str());
                    row["textEdit"] = json!({"range":range,"newText":text});
                }
                if self.completion_edits
                    && end - offset <= 512
                    && (block
                        || range.is_some()
                        || row["additionalTextEdits"].is_array()
                        || row["insertTextFormat"] == 2)
                {
                    row["data"]["javaLspSuffix"] =
                        json!(&t.source[offset..end + usize::from(block)]);
                }
                if row["documentation"].is_null()
                    && matches!(row["kind"].as_u64(), Some(2 | 4 | 5 | 7 | 8 | 10 | 13 | 20))
                {
                    row["data"]["javaLsp"] = json!([f.uri, f.ver, offset]);
                }
            }
        }
        result
    }
}
