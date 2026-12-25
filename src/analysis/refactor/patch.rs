//! Refactoring is an optimistic transaction. Build a private revision, rebind
//! usages there, and check disk inputs before handing one edit to the client.
//! The server never writes to the workspace.
use super::*;
use crate::text::Text;
use std::ops::Range;

#[derive(Default)]
struct Change {
    end: usize,
    text: String,
}
pub(super) struct Tag {
    text: String,
    links: Vec<(usize, Symbol)>,
}
#[derive(Default)]
struct Draft {
    changes: BTreeMap<usize, Change>,
    destination: Option<String>,
    checked: BTreeSet<usize>,
    links: Vec<(usize, usize, Symbol)>,
    repaired: Option<Value>,
    anchors: BTreeMap<usize, (usize, usize)>,
    locals: BTreeSet<String>,
}
impl Draft {
    fn mapped(&self, offset: usize, anchor: bool) -> Option<usize> {
        let mut delta = 0isize;
        for (&start, c) in self.changes.range(..=offset) {
            // Anchors count from the start of inserted text. An old
            // token at that position follows the insertion.
            if anchor && offset == start {
                break;
            }
            if offset < c.end {
                if start != offset || c.text.is_empty() {
                    return None;
                }
                break;
            }
            delta += c.text.len() as isize - (c.end - start) as isize;
        }
        offset.checked_add_signed(delta)
    }
    fn rewrite(&self, f: &File, span: Range<usize>) -> Result<String, &'static str> {
        let mut code = String::new();
        let mut prev = span.start;
        for (&start, c) in &self.changes {
            code.push_str(f.text.source.get(prev..start).ok_or("Overlapping edits")?);
            code.push_str(&c.text);
            prev = c.end
        }
        code.push_str(
            f.text
                .source
                .get(prev..span.end)
                .ok_or("Overlapping edits")?,
        );
        Ok(code)
    }
    fn apply(&self, f: &File, uri: &str) -> Result<Arc<File>, &'static str> {
        let code = self.rewrite(f, 0..f.text.source.len())?;
        let out = File::parse(uri, Text::new(code, f.text.lang), f.ver);
        if out.text.errors.len() > f.text.errors.len() {
            return Err("The edit introduces a syntax error");
        }
        Ok(Arc::new(out))
    }
}
#[derive(Default)]
pub(in crate::analysis) struct Patch {
    docs: BTreeMap<String, Draft>,
    signature: Option<Symbol>,
    pub narrow_throws: bool,
    created: Option<Arc<File>>,
    pub watch: BTreeSet<String>,
    pub bean_names: BTreeSet<String>,
    pub lexical: bool,
    pub(super) family: BTreeSet<Symbol>,
    pub(super) constructors: bool,
    external_move: bool,
}
impl Patch {
    pub fn moving(external_move: bool) -> Self {
        Self {
            external_move,
            ..Self::default()
        }
    }
    pub fn edit(
        &mut self,
        f: &File,
        r: Range<usize>,
        new: impl Into<String>,
    ) -> Result<(), &'static str> {
        let text = new.into();
        let old = f.text.source.get(r.clone()).ok_or("Invalid edit range")?;
        if text == old {
            return Ok(());
        }
        let doc = self.docs.entry(f.uri.clone()).or_default();
        if let Some(prev) = doc.changes.get(&r.start) {
            if prev.end == r.end && prev.text == text {
                return Ok(());
            }
            return Err("Two edits have the same location");
        }
        doc.changes.insert(r.start, Change { end: r.end, text });
        Ok(())
    }
    pub(super) fn local(&mut self, f: &File, hint: &str) -> String {
        let used = &mut self.docs.entry(f.uri.clone()).or_default().locals;
        if used.is_empty() {
            used.extend(
                (0..f.text.tokens.len())
                    .map(|i| f.text.name(i))
                    .filter(|n| id(n))
                    .map(str::to_owned),
            );
        }
        let base = if identifier(hint, Lang::Java) {
            hint
        } else {
            "argument"
        };
        fresh(used, base)
    }

    pub(super) fn prepend(
        &mut self,
        f: &File,
        pos: usize,
        prefix: String,
    ) -> Result<(), &'static str> {
        // A renamed call may itself be the first token of the statement.
        let doc = self.docs.entry(f.uri.clone()).or_default();
        if let Some(change) = doc.changes.get_mut(&pos)
            && change.end > pos
        {
            doc.anchors
                .entry(f.text.index(pos))
                .or_insert((pos, prefix.len()));
            change.text.insert_str(0, &prefix);
            return Ok(());
        }
        self.edit(f, pos..pos, prefix)
    }

    // A replacement may move a parameter or an argument to a different
    // position. Record where to check its binding in the new text.
    pub fn anchor(&mut self, f: &File, token: usize, base: usize, relative: usize) {
        self.docs
            .entry(f.uri.clone())
            .or_default()
            .anchors
            .insert(token, (base, relative));
    }
    // The target error must disappear. Even an unrelated error with
    // the same code and text is accounted for exactly once.
    pub fn repair(&mut self, f: &File, diagnostic: &Value) {
        self.docs.entry(f.uri.clone()).or_default().repaired = Some(diagnostic.clone());
    }
    pub fn signature(&mut self, f: &File, i: usize) {
        self.signature = Some(Symbol::Source(f.uri.clone(), i));
        self.watch.insert(f.text.name(i).into());
    }
    pub(super) fn check_link(&mut self, f: &File, offset: usize, key: Symbol) {
        self.docs
            .entry(f.uri.clone())
            .or_default()
            .links
            .push((offset, 0, key));
    }

    // A parameter description can contain a link to the method being
    // changed. Move any edits and binding checks with the description.
    pub(super) fn take_tag(&mut self, f: &File, span: Range<usize>) -> Result<Tag, &'static str> {
        let doc = self.docs.entry(f.uri.clone()).or_default();
        let edits = Draft {
            changes: doc.changes.extract_if(span.clone(), |_, _| true).collect(),
            ..Draft::default()
        };
        let text = edits.rewrite(f, span.clone())?;
        let links = doc
            .links
            .extract_if(.., |(pos, _, _)| span.contains(pos))
            .map(|(pos, _, key)| Some((edits.mapped(pos, false)?.checked_sub(span.start)?, key)))
            .collect::<Option<_>>()
            .ok_or("Cannot move a Javadoc link")?;
        Ok(Tag { text, links })
    }

    pub(super) fn put_tag(
        &mut self,
        f: &File,
        slot: Range<usize>,
        tag: Tag,
    ) -> Result<(), &'static str> {
        let doc = self.docs.entry(f.uri.clone()).or_default();
        doc.links.extend(
            tag.links
                .into_iter()
                .map(|(rel, key)| (slot.start, rel, key)),
        );
        self.edit(f, slot, tag.text)
    }

    pub fn check(&mut self, f: &File, i: usize) {
        self.docs
            .entry(f.uri.clone())
            .or_default()
            .checked
            .insert(i);
    }
    // A create operation is limited to a new sibling in the same source
    // set. Clients must refuse a destination created after this check.
    pub fn create_type(&mut self, w: &World, from: &File, name: &str, text: String) -> Option<()> {
        if !w.document_changes || !w.resource_create || !identifier(name, Lang::Java) {
            return None;
        }
        let path = crate::file_path(&from.uri)?;
        let dir = path.parent().filter(|d| d.is_dir())?;
        let path = dir.join(format!("{name}.java"));
        let uri = url::Url::from_file_path(&path).ok()?.to_string();
        if path.symlink_metadata().err()?.kind() != std::io::ErrorKind::NotFound
            || w.files.contains_key(&uri)
            || w.folder(&from.uri).map(|p| &p.root.uri) != w.folder(&uri).map(|p| &p.root.uri)
            || w.target(&from.uri).map(|p| &p.set.id) != w.target(&uri).map(|p| &p.set.id)
        {
            return None;
        }
        let created = File::parse(&uri, Text::new(text, Lang::Java), None);
        if !created.text.errors.is_empty() || created.pkg != from.pkg || created.classes.len() != 1
        {
            return None;
        }
        self.created = Some(Arc::new(created));
        self.watch.insert(name.into());
        Some(())
    }

    pub fn move_file(&mut self, w: &World, f: &File, to: String) -> Result<(), &'static str> {
        if to == f.uri {
            return Ok(());
        }
        if !self.external_move && (!w.document_changes || !w.resource_rename) {
            return Err("This edit needs a client that supports file renames and rollback");
        }
        let dest = crate::file_path(&to).ok_or("Invalid destination URI")?;
        if w.files.contains_key(&to) || dest.symlink_metadata().is_ok() {
            return Err("A file already exists at the destination");
        }
        if w.folder(&f.uri).map(|w| &w.root.uri) != w.folder(&to).map(|w| &w.root.uri)
            || w.target(&f.uri).map(|t| &t.set.id) != w.target(&to).map(|t| &t.set.id)
        {
            return Err("A file move cannot cross build targets");
        }
        self.docs.entry(f.uri.clone()).or_default().destination = Some(to);
        Ok(())
    }
    fn uri<'b>(&'b self, uri: &'b str) -> &'b str {
        self.docs
            .get(uri)
            .and_then(|d| d.destination.as_deref())
            .unwrap_or(uri)
    }
    fn token(&self, f: &File, after: &World, i: usize) -> Option<usize> {
        let Some(doc) = self.docs.get(&f.uri) else {
            return Some(i);
        };
        let next = after.files.get(self.uri(&f.uri))?;
        let offset = match doc.anchors.get(&i) {
            Some(&(base, rel)) => doc.mapped(base, true)?.checked_add(rel)?,
            None => doc.mapped(f.text.tokens.get(i)?.start(), false)?,
        };
        let j = next.text.index(offset);
        (next.text.tokens.get(j)?.start() == offset).then_some(j)
    }
    pub(in crate::analysis) fn remap(
        &self,
        before: &World,
        after: &World,
        key: Symbol,
    ) -> Option<Symbol> {
        let Some((src, i)) = key.source(before) else {
            return Some(key);
        };
        let token = self.token(src, after, i)?;
        let uri = self.uri(&src.uri).to_owned();
        Some(match key {
            Symbol::Generated(_, _, name) => Symbol::Generated(uri, token, name),
            _ => Symbol::Source(uri, token),
        })
    }

    fn verify(&self, search: &Search, after: &World) -> Result<(), &'static str> {
        let w = search.w;
        for (uri, f) in &w.files {
            search.checkpoint()?;
            let doc = self.docs.get(uri);
            if doc.is_none()
                && (self.lexical
                    || self.watch.is_empty()
                    || crate::sources::is_library(uri)
                    || !self.watch.iter().any(|name| f.text.source.contains(name))
                    || !self.docs.keys().any(|target| w.visible(f, target)))
            {
                continue;
            }
            let next = after
                .files
                .get(self.uri(uri))
                .ok_or("Missing destination document")?;
            let mut resolvers = None;
            for i in 0..f.text.tokens.len() {
                let required = doc.is_some_and(|d| d.checked.contains(&i));
                // A signature change can capture a call that formerly
                // selected a different overload, including Type::new.
                if !(required
                    || self.watch.contains(f.text.name(i))
                    || self.constructors && f.constructor_keyword(i))
                {
                    continue;
                }
                let Some(j) = self.token(f, after, i) else {
                    if required {
                        return Err("The edit removed a required reference");
                    }
                    continue;
                };
                search.checkpoint()?;
                let (old, new) = resolvers
                    .get_or_insert_with(|| (Resolver::new(w, f), Resolver::new(after, next)));
                let Some(e) = old.at(i).filter(|e| e.precise) else {
                    if required {
                        return Err("Cannot verify the original binding");
                    }
                    continue;
                };
                let expected =
                    Symbol::binding(w, f, i, &e).and_then(|key| self.remap(w, after, key));
                if !required && expected.is_none() {
                    continue;
                }
                let actual = new
                    .at(j)
                    .filter(|e| e.precise && e.issue.is_none())
                    .and_then(|e| {
                        // An implicit constructor is identified by its class.
                        // Preserve that identity when it becomes explicit.
                        // Already explicit overloads must still match exactly.
                        if !required
                            && e.member
                                .as_ref()
                                .is_some_and(|m| m.m.flags.contains(Flags::CTOR))
                            && let Some(key) = Symbol::of(after, next, j, &e)
                            && Some(&key) == expected.as_ref()
                        {
                            return Some(key);
                        }
                        Symbol::binding(after, next, j, &e)
                    });
                if actual.is_none() || actual != expected {
                    return Err("The edit would change or lose a binding");
                }
            }
            if let Some(doc) = doc {
                for (offset, rel, key) in &doc.links {
                    let actual = doc.mapped(*offset, false).and_then(|pos| {
                        let pos = pos.checked_add(*rel)?;
                        let owner = next.documented_at(pos)?;
                        let (_, choices) = Resolver::outline(after, next).doc_link(owner, pos)?;
                        let [target] = choices.as_slice() else {
                            return None;
                        };
                        Symbol::binding(after, next, owner, target)
                    });
                    if actual.is_none() || actual != self.remap(w, after, key.clone()) {
                        return Err("The edit would change or lose a Javadoc link");
                    }
                }
                let mut old = None;
                for d in after
                    .basic_diagnostics(next)
                    .into_iter()
                    .filter(|d| d["severity"] == 1)
                {
                    let diagnostics = old.get_or_insert_with(|| {
                        let mut allowed = w.basic_diagnostics(f);
                        if let Some(fixed) = &doc.repaired {
                            allowed.retain(|d| d != fixed);
                        }
                        allowed
                    });
                    let Some(idx) = diagnostics.iter().position(|v| {
                        v["severity"] == 1 && v["code"] == d["code"] && v["message"] == d["message"]
                    }) else {
                        return Err("The edited program has a new error");
                    };
                    diagnostics.swap_remove(idx);
                }
            }
        }
        Ok(())
    }

    pub fn finish(self, search: &Search) -> Result<Value, &'static str> {
        self.validate(search, |_| Ok(()))
    }

    pub fn validate(
        mut self,
        search: &Search,
        check: impl FnOnce(&World) -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let w = search.w;
        // A signature quick fix may compile by itself and still invalidate a
        // caller. Recheck known users, including closed files and aliases.
        if let Some(key) = self.signature.take() {
            // Narrowing a throws clause can repair a library override
            // without changing its descriptor. Recheck source overrides
            // and callers (a formerly reachable catch may become invalid).
            let keys = search.related(key, self.narrow_throws)?;
            if keys.len() != 1 && !self.narrow_throws {
                return Err("Changing the signature would break an override");
            }
            for hit in search.hits(&keys, None, false)? {
                if (!hit.declaration || self.narrow_throws)
                    && !self
                        .docs
                        .get(&hit.file.uri)
                        .is_some_and(|d| d.repaired.is_some())
                {
                    self.check(hit.file, hit.token);
                }
            }
        }
        let mut after = w.clone();
        after.java_cache = Default::default();
        for (uri, doc) in &self.docs {
            search.checkpoint()?;
            let src = &w.files[uri];
            if crate::sources::is_library(uri) {
                return Err("Library sources are read-only");
            }
            if !doc.changes.is_empty() || doc.destination.is_some() {
                let next = doc.apply(src, self.uri(uri))?;
                if doc.destination.is_some() {
                    after.remove(uri)
                }
                after.insert(next);
            }
        }
        if let Some(new) = &self.created {
            after.insert(new.clone());
            if after
                .basic_diagnostics(new)
                .iter()
                .any(|d| d["severity"] == 1)
            {
                return Err("The new type has compiler errors");
            }
        }
        // An edit can compile and keep every explicit call bound to its
        // old declaration while silently changing virtual dispatch.
        if !self.family.is_empty() {
            let expected = self
                .family
                .iter()
                .map(|k| self.remap(w, &after, k.clone()))
                .collect::<Option<BTreeSet<_>>>()
                .ok_or("Cannot track the override hierarchy")?;
            let next = Search {
                w: &after,
                cancel: search.cancel,
            };
            if next.family(expected.first().unwrap().clone())? != expected {
                return Err("The edit would add or remove an override");
            }
        }
        search.verify_beans(&self, &after)?;
        self.verify(search, &after)?;
        check(&after)?;
        let mut documents = vec![];
        if let Some(new) = self.created {
            documents.push(json!({"kind":"create","uri":new.uri,"options":{"overwrite":false,"ignoreIfExists":false}}));
            documents.push(json!({"textDocument":{"uri":new.uri,"version":null},
                "edits":[new.text.edit(0..0, &new.text.source)]}));
        }
        let mut moves = vec![];
        let mut changes = serde_json::Map::new();
        for (uri, d) in self.docs {
            search.checkpoint()?;
            let f = &w.files[&uri];
            if f.ver.is_none() {
                let path = crate::file_path(&uri).ok_or("Missing file path")?;
                if path.is_symlink()
                    || !path.is_file()
                    || std::fs::read_to_string(path).as_deref().ok() != Some(&f.text.source)
                {
                    return Err("File changed on disk. Reload before refactoring");
                }
            }
            if !self.external_move
                && let Some(dest) = d.destination
            {
                moves.push(json!({"kind":"rename","oldUri":uri,"newUri":dest,"options":{"overwrite":false,"ignoreIfExists":false}}));
            }
            if d.changes.is_empty() {
                continue;
            }
            let edits = d
                .changes
                .into_iter()
                .map(|(start, c)| f.text.edit(start..c.end, &c.text))
                .collect::<Vec<_>>();
            if w.document_changes {
                documents.push(json!({"textDocument":{"uri":uri,"version":f.ver},"edits":edits}));
            } else {
                changes.insert(uri, Value::Array(edits));
            }
        }
        documents.extend(moves);
        if w.document_changes {
            Ok(json!({"documentChanges":documents}))
        } else {
            Ok(json!({"changes":changes}))
        }
    }
}
