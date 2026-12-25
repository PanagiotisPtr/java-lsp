//! Move a compilation unit within one source root. Keep grouped imports,
//! wildcard users, same-package callers and explicit qualifications in sync.
use super::*;
use std::path::{Path, PathBuf};

fn root(w: &World, f: &File, dir: &Path) -> PathBuf {
    if let Some(path) = w
        .target(&f.uri)
        .map(|t| &t.roots)
        .or_else(|| w.folder(&f.uri)?.local_roots(&f.uri))
        .and_then(|roots| {
            roots
                .iter()
                .filter(|r| f.uri.starts_with(r.as_str()))
                .max_by_key(|r| r.len())
        })
        .and_then(|r| crate::file_path(r))
    {
        return path;
    }
    let mut at = dir;
    for segment in f.pkg.split('.').rev().filter(|s| !s.is_empty()) {
        if !at.file_name().is_some_and(|s| s == segment) {
            return w
                .folder(&f.uri)
                .map_or_else(|| dir.into(), |w| w.root.path.clone());
        }
        let Some(next) = at.parent() else {
            return dir.into();
        };
        at = next;
    }
    at.to_owned()
}
fn package_at(f: &File, start: usize, pkg: &str) -> Option<usize> {
    let mut next = start;
    for part in pkg.split('.') {
        if next != start {
            if f.text.word(next) != "." {
                return None;
            }
            next += 1
        }
        if f.text.word(next) != part {
            return None;
        }
        next += 1
    }
    Some(next)
}
fn add_imports(patch: &mut Patch, f: &File, names: BTreeSet<String>) -> Result<(), &'static str> {
    if names.is_empty() {
        return Ok(());
    }
    let names = names.iter().map(String::as_str).collect::<Vec<_>>();
    let edit = f
        .import_edits(&names)
        .ok_or("Cannot add imports to this document")?;
    let range = f.text.region(&edit["range"])?;
    patch.edit(f, range, edit["newText"].as_str().unwrap())
}

fn split_group(
    patch: &mut Patch,
    f: &File,
    open: usize,
    new: &str,
    names: &BTreeSet<&str>,
) -> Result<(), &'static str> {
    let t = &f.text;
    let close = f.pair(open).ok_or("Incomplete import group")?;
    let bytes = t.tokens[open].end()..t.tokens[close].start();
    if t.comments.iter().any(|c| bytes.contains(&c.start())) {
        return Err("Splitting this import could detach a comment");
    }
    let mut groups = [vec![], vec![]];
    let mut start = open + 1;
    for i in open + 1..=close {
        if matches!(t.word(i), "," | "}") {
            if start < i {
                groups[usize::from(names.contains(t.word(start)))].push(start..i)
            }
            start = i + 1
        }
    }
    let mut text = String::new();
    for (n, group) in groups.into_iter().enumerate() {
        if n == 1 {
            text.push_str(&format!("}}{}import {new}.{{", t.line_ending()))
        }
        for (i, r) in group.into_iter().enumerate() {
            if i > 0 {
                text.push_str(", ")
            }
            for tok in r.clone() {
                patch.anchor(
                    f,
                    tok,
                    bytes.start,
                    text.len() + t.tokens[tok].start() - t.tokens[r.start].start(),
                )
            }
            text.push_str(t.code(&r))
        }
    }
    patch.edit(f, bytes, text)
}

impl Search<'_> {
    pub(in crate::analysis) fn will_rename(&self, files: &Value) -> Result<Value, &'static str> {
        let Some([item]) = files.as_array().map(Vec::as_slice) else {
            return Ok(Value::Null);
        };
        let Some(src) = item["oldUri"]
            .as_str()
            .and_then(|uri| self.w.files.get(uri))
        else {
            return Ok(Value::Null);
        };
        let old = crate::file_path(&src.uri).ok_or("Invalid old URI")?;
        let new = item["newUri"]
            .as_str()
            .and_then(crate::file_path)
            .ok_or("Invalid new URI")?;
        if old.parent() == new.parent() {
            if src.text.lang != Lang::Java || old.extension() != new.extension() {
                return Ok(Value::Null);
            }
            let Some(name) = new.file_stem().and_then(|s| s.to_str()) else {
                return Ok(Value::Null);
            };
            let Some(c) = src
                .classes
                .iter()
                .find(|c| old.file_stem().is_some_and(|s| s == simple(&c.name)))
            else {
                return Ok(Value::Null);
            };
            let e = Resolver::outline(self.w, src)
                .at(c.token)
                .ok_or("Missing class declaration")?;
            return self.rename(src, c.token, &e, Some(name), true);
        }
        self.move_source(src, item, true)
    }

    pub(in crate::analysis) fn move_source(
        &self,
        src: &File,
        p: &Value,
        external: bool,
    ) -> Result<Value, &'static str> {
        self.ready(src)?;
        if src.scala.packages.iter().any(|(s, _)| s.end != usize::MAX) {
            return Err("Cannot move Scala package blocks or package objects");
        }
        let t = &src.text;
        if p.get("version").is_some() && p["version"] != json!(src.ver) {
            return Err("The file has changed");
        }
        let path = crate::file_path(&src.uri).ok_or("A file URI is required")?;
        let dir = root(self.w, src, path.parent().ok_or("Missing source root")?);
        let mut dest = dir.clone();
        let package = if let Some(new) = p["newPackage"].as_str() {
            new.to_owned()
        } else {
            let target = p["newUri"]
                .as_str()
                .and_then(crate::file_path)
                .ok_or("Expected newPackage or newUri")?;
            target
                .parent()
                .and_then(|d| d.strip_prefix(&dir).ok())
                .and_then(|d| d.to_str())
                .ok_or("The destination is outside the source root")?
                .replace('/', ".")
        };
        if src.pkg == package {
            return Err("The file is already in this package");
        }
        for part in package.split('.') {
            if !identifier(part, t.lang) {
                return Err("Invalid target package");
            }
            dest.push(part);
            if dest.is_symlink() || dest.exists() && !dest.is_dir() {
                return Err("The target package path is not a regular directory");
            }
        }
        dest.push(path.file_name().ok_or("Missing filename")?);
        if p.get("newUri").is_some()
            && p["newUri"].as_str().and_then(crate::file_path).as_ref() != Some(&dest)
        {
            return Err("The destination must match the new package and keep the filename");
        }
        let mut patch = Patch::moving(external);
        patch.move_file(
            self.w,
            src,
            crate::file_uri(&dest).ok_or("Invalid target path")?,
        )?;
        let mut keys = BTreeSet::new();
        let mut names = BTreeSet::new();
        for c in &src.classes {
            if c.flags.contains(Flags::LOCAL)
                || c.name.rsplit_once('.').map_or("", |x| x.0) != src.pkg
            {
                continue;
            }
            let name = simple(&c.name);
            if self.w.contains(src, &qualified(&package, name)) {
                return Err("The destination already contains this type");
            }
            keys.insert(Symbol::Source(src.uri.clone(), c.token));
            names.insert(name);
            if c.flags.contains(Flags::FACADE) {
                for (_, m) in src
                    .exports()
                    .filter(|(_, m)| m.owner == c.name && m.origin == Origin::Declared)
                {
                    keys.insert(Symbol::Source(src.uri.clone(), m.token));
                    names.insert(m.name.as_str());
                }
            }
        }
        if keys.is_empty() {
            return Err("No top-level declarations to move");
        }
        patch.watch.extend(names.iter().map(|s| s.to_string()));
        if src.pkg.is_empty() {
            let first = t.tokens.first().ok_or("Empty file")?.start();
            let semi = if t.lang == Lang::Java { ";" } else { "" };
            patch.edit(
                src,
                first..first,
                format!(
                    "package {package}{semi}{}{}",
                    t.line_ending(),
                    t.line_ending()
                ),
            )?;
        } else {
            let start = (0..t.tokens.len())
                .find(|&i| t.word(i) == "package")
                .ok_or("Missing package")?
                + 1;
            let end = package_at(src, start, &src.pkg)
                .ok_or("Multiple package clauses cannot be moved together")?;
            patch.edit(
                src,
                t.token_bytes(&(start..end)).ok_or("Invalid package")?,
                &package,
            )?;
        }
        let mut pending: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        // Types in the old package may cease to be implicitly visible.
        for i in 0..t.tokens.len() {
            let name = t.word(i);
            if !id(name)
                || names.contains(name)
                || t.word(i.wrapping_sub(1)) == "."
                || src.imports.iter().any(|imp| imp.span.contains(&i))
            {
                continue;
            }
            let path = qualified(&src.pkg, name);
            let sibling = self.w.contains(src, &path)
                && self.w.class_name(src, name).as_deref() == Some(&path);
            let top = t.lang != Lang::Java
                && self.w.exports.contains_key(name)
                && Resolver::outline(self.w, src)
                    .at(i)
                    .and_then(|e| e.decl)
                    .is_some_and(|(other, _)| other.uri != src.uri && other.pkg == src.pkg);
            if !sibling && !top {
                continue;
            }
            if src.pkg.is_empty()
                || sibling
                    && !self
                        .w
                        .class_flags(src, &path)
                        .is_some_and(|flags| flags.intersects(Flags::PUBLIC | Flags::INTERNAL))
            {
                return Err("Moving the file would lose access to a package-private type");
            }
            if !src.imports.iter().any(|imp| imp.path == path) {
                pending.entry(&src.uri).or_default().insert(path);
            }
            patch.check(src, i);
        }

        let mut wildcards = BTreeSet::new();
        // javac rejects a wildcard import if the package becomes empty.
        if !src.pkg.is_empty() {
            let prefix = format!("{}.", src.pkg);
            for f in self.w.files.values() {
                self.checkpoint()?;
                for imp in f.imports.iter().filter(|s| {
                    matches!(s.path.strip_prefix(&prefix), Some("*" | "_")) && !s.static_
                }) {
                    let start = imp.span.start + 1;
                    if !self.w.visible(f, &src.uri)
                        || self.w.libraries(f).in_package(&prefix).next().is_some()
                        || self.w.files.values().any(|v| {
                            v.uri != src.uri
                                && v.pkg == src.pkg
                                && !v.classes.is_empty()
                                && self.w.visible(f, &v.uri)
                        })
                    {
                        continue;
                    }
                    let end = package_at(f, start, &src.pkg).ok_or("Invalid wildcard import")?;
                    patch.edit(
                        f,
                        f.text
                            .token_bytes(&(start..end))
                            .ok_or("Missing package name")?,
                        &package,
                    )?;
                    wildcards.insert(f.uri.as_str());
                }
            }
        }
        let mut groups = BTreeSet::new();
        for hit in self.hits(&keys, None, true)? {
            let f = hit.file;
            let i = hit.token;
            let t = &f.text;
            let name = t.word(i);
            patch.check(f, i);
            if hit.alias.is_some() || hit.declaration || !names.contains(name) {
                continue;
            }
            if i >= 2 && t.word(i - 1) == "." && names.contains(t.word(i - 2)) {
                // A static member is already qualified through a moved class.
                continue;
            }
            if !src.pkg.is_empty() {
                let n = 2 * src.pkg.split('.').count();
                if let Some(start) = i.checked_sub(n)
                    && t.word(i - 1) == "."
                    && package_at(f, start, &src.pkg) == Some(i - 1)
                {
                    patch.edit(
                        f,
                        t.token_bytes(&(start..i - 1)).ok_or("Missing qualifier")?,
                        &package,
                    )?;
                    continue;
                }
                if let Some(imp) = f.imports.iter().find(|imp| imp.span.contains(&i)) {
                    if !groups.insert((&f.uri, imp.span.start)) {
                        continue;
                    }
                    let start = imp.span.start + 1;
                    let end = package_at(f, start, &src.pkg).ok_or("Cannot rewrite this import")?;
                    if t.word(end + 1) != "{" {
                        return Err("Unexpected import form");
                    }
                    if wildcards.contains(f.uri.as_str())
                        || f.imports
                            .iter()
                            .filter(|v| v.span == imp.span)
                            .all(|s| names.contains(simple(&s.path)))
                    {
                        patch.edit(
                            f,
                            t.token_bytes(&(start..end)).ok_or("Invalid import")?,
                            &package,
                        )?;
                    } else {
                        split_group(&mut patch, f, end + 1, &package, &names)?
                    }
                    continue;
                }
            }
            if f.uri == src.uri || f.pkg == package || wildcards.contains(f.uri.as_str()) {
                continue;
            }
            if src.classes.iter().any(|c| {
                simple(&c.name) == name && !c.flags.intersects(Flags::PUBLIC | Flags::INTERNAL)
            }) {
                return Err("A caller would lose access to a package-private type");
            }
            if !f
                .imports
                .iter()
                .any(|imp| imp.path == qualified(&src.pkg, name) && imp.alias.is_none())
            {
                pending
                    .entry(&f.uri)
                    .or_default()
                    .insert(qualified(&package, name));
            }
        }
        for (uri, imports) in pending {
            add_imports(&mut patch, &self.w.files[uri], imports)?
        }
        patch.finish(self)
    }
}
