//! Refactor declarations, not spellings. Linked accessors, overrides and
//! aliases must still resolve to their original declarations after the edit.
mod extract;
mod function;
mod generate;
mod inline;
mod interface;
mod javadoc;
mod moving;
mod patch;
mod repair;
mod signature;
use super::*;
use crate::syntax::property_names;
pub(super) use extract::{before, indent};
pub(super) use patch::Patch;
pub(super) use repair::default_value;
use resolve::Entity;

use crate::text::identifier;

impl World {
    // Keep unambiguous types short in the destination file. The
    // declaration and the caller can have different imports.
    pub(super) fn java_spelling(&self, dest: &File, ty: &str) -> String {
        types::map_names(ty, |word, result| {
            let short = simple(word);
            result.push_str(if self.class_name(dest, short).as_deref() == Some(word) {
                short
            } else {
                word
            });
        })
    }
}
impl java::View {
    // The compiler's symbols may omit source parameter names. Prefer the
    // declaration token, then the class file's metadata and debug locals.
    fn parameter_hints(
        &self,
        w: &World,
        from: &File,
        m: &ristretto_compiler::sema::MethodSymbol,
    ) -> Vec<String> {
        // CandidateMethod stores a compact symbol without parameter vectors.
        let owner = self.db.symbols().for_file(self.id).get_class_sym(m.owner);
        let m = owner
            .as_ref()
            .and_then(|c| {
                c.methods
                    .iter()
                    .find(|full| full.name == m.name && full.descriptor == m.descriptor)
            })
            .unwrap_or(m);
        let name = m.name.as_str();
        if !m.span.file.is_synthetic()
            && let Some((src, token)) = self.location(w, m.span)
            && let Some(method) = src.methods.iter().find(|method| {
                method.token == token
                    && (method.name == name
                        || m.is_constructor() && method.flags.contains(Flags::CTOR))
                    && method.params.len() == m.params.len()
            })
        {
            return method
                .params
                .iter()
                .map(|p| {
                    p.name
                        .clone()
                        .unwrap_or_else(|| src.text.name(p.token).into())
                })
                .collect();
        }
        if m.span.file.is_synthetic()
            && let Some(class) = w.libraries(from).declared(&m.owner.replace('/', "."))
            && let Some((args, _)) = crate::binary::descriptor(m.descriptor.as_str())
            && let Some(method) = class.members.iter().find(|method| {
                !method.field()
                    && method.args == args
                    && (method.name == name
                        || m.is_constructor() && method.flags.contains(Flags::CTOR))
            })
        {
            return method
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    p.name
                        .clone()
                        .or_else(|| m.param_names.get(i).cloned())
                        .unwrap_or_default()
                })
                .collect();
        }
        m.param_names.clone()
    }
}
fn fresh(used: &mut BTreeSet<String>, base: &str) -> String {
    let mut name = base.to_owned();
    let mut n = 1;
    while !used.insert(name.clone()) {
        n += 1;
        name = format!("{base}{n}");
    }
    name
}

fn parameter_name(
    name: Option<&String>,
    index: usize,
    ty: &str,
    used: &mut BTreeSet<String>,
) -> String {
    let mut hint = name.cloned().unwrap_or_default();
    if !identifier(&hint, Lang::Java) || hint == format!("arg{index}") {
        let short = simple(types::base(ty));
        hint = short
            .chars()
            .take(1)
            .flat_map(char::to_lowercase)
            .chain(short.chars().skip(1))
            .collect();
        if !identifier(&hint, Lang::Java) {
            hint = "value".into()
        }
    }
    fresh(used, &hint)
}

fn declared(src: &File, i: usize) -> Option<&Method> {
    src.methods
        .iter()
        .find(|m| m.token == i && m.origin == Origin::Declared && !m.flags.contains(Flags::CTOR))
}
// Derive generated spellings with the same lowering used by resolution. A
// prefix or a singular can change independently of the field's own name.
fn lombok_names(
    src: &File,
    token: usize,
    new: &str,
) -> Result<BTreeMap<String, String>, &'static str> {
    let mut names = BTreeMap::new();
    let linked = |m: &&Method| {
        m.token == token && m.flags.contains(Flags::LOMBOK) && m.origin != Origin::Generated
    };
    let before = src.methods.iter().filter(linked).collect::<Vec<_>>();
    if before.is_empty() {
        return Ok(names);
    }
    let mut text = src.text.source.clone();
    text.replace_range(src.text.tokens[token].bytes(), new);
    let next = File::parse(&src.uri, crate::text::Text::new(text, Lang::Java), src.ver);
    let after = next.methods.iter().filter(linked).collect::<Vec<_>>();
    let conflict = "The rename would drop or conflict with a generated Lombok member";
    if before.len() != after.len() {
        return Err(conflict);
    }
    let mut insert = |old: String, new: String| {
        if names.get(&old).is_some_and(|prev| prev != &new) {
            return Err(conflict);
        }
        names.insert(old, new);
        Ok(())
    };
    for (a, b) in before.into_iter().zip(after) {
        if a.origin != b.origin || a.owner != b.owner || a.args.len() != b.args.len() {
            return Err(conflict);
        }
        if next.methods.iter().any(|other| {
            other.token != token
                && other.owner == b.owner
                && other.name == b.name
                && !other.field()
                && other.args == b.args
        }) {
            return Err(conflict);
        }
        insert(a.name.clone(), b.name.clone())?;
        let old = Member {
            source: Some(src),
            m: a.clone(),
        };
        let updated = Member {
            source: Some(&next),
            m: b.clone(),
        };
        for write in [false, true] {
            if let Some(key) = old.property(Lang::Kotlin, write)
                && let Some(value) = updated.property(Lang::Kotlin, write)
            {
                insert(key, value)?;
            }
        }
    }
    Ok(names)
}
fn replacement(
    src: &File,
    token: usize,
    f: &File,
    used: &str,
    new: &str,
) -> Result<String, &'static str> {
    let old = src.text.name(token);
    if used == old {
        return Ok(new.into());
    }
    let Some(m) = declared(src, token) else {
        return Err("Cannot rewrite this form of the declaration");
    };
    if src.text.lang == Lang::Kotlin
        && m.flags.contains(Flags::INTERNAL)
        && f.text.lang != Lang::Kotlin
        && let Some((base, module)) = used.split_once('$')
    {
        let (get, set) = property_names(old, true);
        let (new_get, new_set) = property_names(new, true);
        let name = if base == get {
            &new_get
        } else if base == set {
            &new_set
        } else if base == old {
            new
        } else {
            return Err("Unrecognized internal member");
        };
        return Ok(format!("{name}${module}"));
    }
    if m.flags.contains(Flags::PROPERTY) {
        let boolean = src.text.lang == Lang::Kotlin;
        let (get, set) = property_names(old, boolean);
        let (new_get, new_set) = property_names(new, boolean);
        if used == get {
            return Ok(new_get);
        }
        if used == set {
            return Ok(new_set);
        }
        if used == format!("{old}_$eq") {
            return Ok(format!("{new}_$eq"));
        }
    }
    if f.text.lang == Lang::Kotlin {
        let target = Member {
            source: Some(src),
            m: m.clone(),
        };
        for write in [false, true] {
            if target.property(Lang::Kotlin, write).as_deref() == Some(used) {
                if src
                    .methods
                    .iter()
                    .any(|x| x.token != token && x.owner == m.owner && x.name == old)
                {
                    return Err("Cannot safely rename an overloaded synthetic property");
                }
                let mut next = target;
                next.m.name = new.into();
                return next
                    .property(Lang::Kotlin, write)
                    .ok_or("The new name does not expose a Kotlin property");
            }
        }
    }
    if src.annotation(m.span.start, m.token, "JvmName").is_some() {
        return Ok(used.into());
    }
    Err("A generated reference has no safe replacement")
}

impl<'a> Search<'a> {
    pub(super) fn ready(&self, f: &File) -> Result<(), &'static str> {
        if !self.w.ready
            || self
                .w
                .folder(&f.uri)
                .is_some_and(|folder| folder.incomplete_for_edit(&f.uri))
        {
            return Err("Incomplete workspace index. Refresh the build before refactoring");
        }
        if self.w.duplicate_class(f) {
            return Err("Resolve duplicate class declarations before refactoring");
        }
        if crate::sources::is_library(&f.uri) {
            return Err("Library sources are read-only");
        }
        self.checkpoint()
    }

    fn family(&self, key: Symbol) -> Result<BTreeSet<Symbol>, &'static str> {
        self.related(key, false)
    }
    fn related(&self, key: Symbol, allow_library: bool) -> Result<BTreeSet<Symbol>, &'static str> {
        let (f, token) = key.source(self.w).ok_or("Library sources are read-only")?;
        let mut keys = BTreeSet::from([key]);
        let missing_peer = "Cannot verify both the common and JVM declarations";
        if let Some(method) =
            declared(f, token).filter(|m| m.flags.intersects(Flags::ACTUAL | Flags::EXPECT))
        {
            let (other, at) = self.w.platform_peer(f, method).ok_or(missing_peer)?;
            keys.insert(Symbol::Source(other.uri.clone(), at));
        }
        if let Some(c) = f
            .classes
            .iter()
            .find(|c| c.token == token && !c.flags.contains(Flags::FACADE))
        {
            if c.flags.intersects(Flags::ACTUAL | Flags::EXPECT) {
                let flags = if c.flags.contains(Flags::ACTUAL) {
                    Flags::EXPECT
                } else {
                    Flags::ACTUAL
                };
                let (src, i) = unique(self.w.classes[&c.name].iter().filter(|(other, t)| {
                    (self.w.visible(f, &other.uri) || self.w.visible(other, &f.uri))
                        && other
                            .classes
                            .iter()
                            .any(|d| d.token == *t && d.flags.contains(flags))
                }))
                .ok_or(missing_peer)?;
                keys.insert(Symbol::Source(src.uri.clone(), *i));
            }
            for other in f.classes.iter().filter(|x| x.name == c.name) {
                keys.insert(Symbol::Source(f.uri.clone(), other.token));
            }
            return Ok(keys);
        }
        let Some(method) = declared(f, token).filter(|m| {
            !m.flags
                .intersects(Flags::FIELD | Flags::STATIC | Flags::LOCAL | Flags::PRIVATE)
        }) else {
            return Ok(keys);
        };
        let mut queue = vec![(f, method)];
        while let Some((src, m)) = queue.pop() {
            let base = Member {
                source: Some(src),
                m: m.clone(),
            };
            let mut parent = false;
            for ty in self.w.parents(src, &m.owner) {
                for inherited in self
                    .w
                    .members(src, m.token, &Site::instance(ty), true, false)
                {
                    if self.w.overrides(src, m, src, &inherited) {
                        parent = true;
                        if !allow_library && inherited.source.is_none() {
                            return Err("This method overrides a library declaration");
                        }
                    }
                }
            }
            if !parent && m.flags.contains(Flags::OVERRIDE) {
                return Err("The overridden method could not be verified");
            }
            for other in self.w.files.values() {
                self.checkpoint()?;
                if !other.text.source.contains(&m.name) {
                    continue;
                }
                for v in other
                    .methods
                    .iter()
                    .filter(|v| v.origin == Origin::Declared && v.name == m.name)
                {
                    let k = Symbol::Source(other.uri.clone(), v.token);
                    if !keys.contains(&k)
                        && (self.w.overrides(other, v, src, &base)
                            || self.w.overrides(
                                src,
                                m,
                                other,
                                &Member {
                                    source: Some(other),
                                    m: v.clone(),
                                },
                            ))
                    {
                        keys.insert(k);
                        queue.push((other.as_ref(), v))
                    }
                }
            }
        }
        Ok(keys)
    }

    fn conflicts(
        &self,
        f: &File,
        i: usize,
        new: &str,
        patch: &mut Patch,
    ) -> Result<(), &'static str> {
        let old = f.text.name(i);
        if !identifier(new, f.text.lang) {
            return Err("Invalid or reserved name");
        }
        if f.aliases.iter().any(|(t, _)| *t == i)
            && (f.aliases.iter().any(|(j, _)| f.text.word(*j) == new)
                || self.w.class_name(f, new).is_some())
        {
            return Err("That type name is already in use");
        }
        if let Some(c) = f
            .classes
            .iter()
            .find(|c| c.token == i && !c.flags.contains(Flags::FACADE))
        {
            if self.w.source(f, &c.name).is_none() {
                return Err("Ambiguous class declaration");
            }
            let pkg = c.name.rsplit_once('.').map_or("", |x| x.0);
            if self.w.contains(f, &qualified(pkg, new)) {
                return Err("That type name is already in use");
            }
            if f.text.lang == Lang::Java && c.flags.contains(Flags::PUBLIC) && pkg == f.pkg {
                let path = crate::file_path(&f.uri).ok_or("A Java file URI is required")?;
                if path.file_stem().is_some_and(|s| s == old) {
                    let dest = path.with_file_name(format!("{new}.java"));
                    patch.move_file(
                        self.w,
                        f,
                        url::Url::from_file_path(dest)
                            .map_err(|_| "Invalid destination")?
                            .into(),
                    )?
                }
            }
        } else if let Some(m) = declared(f, i) {
            let sources = self
                .w
                .sources(f, &m.owner)
                .ok_or("Ambiguous owner of declaration")?;
            let (getter, setter) = property_names(new, f.text.lang == Lang::Kotlin);
            if sources.files().any(|file| {
                file.methods.iter().any(|v| {
                    (file.uri != f.uri || v.token != i)
                        && v.owner == m.owner
                        && (v.name == new
                            && m.field() == v.field()
                            && (m.field()
                                || v.args.len() == m.args.len()
                                    && v.args.iter().zip(&m.args).all(|(a, b)| {
                                        self.w.erased_parameter(file, v, a)
                                            == self.w.erased_parameter(f, m, b)
                                    }))
                            || m.flags.contains(Flags::PROPERTY)
                                && (v.name == getter && v.args.is_empty()
                                    || v.name == setter && v.args.len() == 1)
                            || v.field() && crate::syntax::getter(new).as_ref() == Some(&v.name))
                })
            }) {
                return Err("The new name conflicts with another member");
            }
        } else if f.type_parameter(i).is_some() {
            if f.type_parameters(i).any(|(_, p)| p.name == new)
                || self.w.class_name(f, new).is_some()
            {
                return Err("That type name is already in scope");
            }
            patch.lexical = true;
        } else if let Some(var) = f.vars.iter().find(|b| b.token == i) {
            patch.lexical = !var.parameter;
            if f.vars.iter().any(|v| {
                v.token != i
                    && f.text.word(v.token) == new
                    && v.scope.start < var.scope.end
                    && var.scope.start < v.scope.end
            }) {
                return Err("The new name shadows a local or parameter");
            }
        } else if !f.aliases.iter().any(|(t, _)| *t == i) {
            return Err("This declaration cannot be renamed safely");
        }
        Ok(())
    }

    pub(super) fn rename(
        &self,
        f: &File,
        i: usize,
        e: &Entity,
        new: Option<&str>,
        external: bool,
    ) -> Result<Value, &'static str> {
        let Some(key) =
            Symbol::of(self.w, f, i, e).filter(|k| e.precise && matches!(k, Symbol::Source(_, _)))
        else {
            if new.is_none() {
                return Ok(Value::Null);
            }
            return Err("Only unambiguous workspace declarations can be renamed");
        };
        let (src, token) = key.source(self.w).unwrap();
        if new.is_none() && self.w.duplicate_class(src) {
            return Ok(Value::Null);
        }
        if src
            .declared_method(token)
            .is_some_and(|m| m.flags.contains(Flags::OPERATOR))
        {
            return if new.is_none() {
                Ok(Value::Null)
            } else {
                Err("Renaming would invalidate Kotlin's operator convention")
            };
        }
        let alias = f.imports.iter().filter_map(|s| s.alias).find(|&j| {
            f.text.word(j) == f.text.word(i)
                && Resolver::outline(self.w, f)
                    .at(j)
                    .and_then(|e| Symbol::of(self.w, f, j, &e))
                    .as_ref()
                    == Some(&key)
        });
        let old = alias.map_or_else(|| src.text.name(token), |a| f.text.name(a));
        let Some(new) = new else {
            return Ok(json!({"range":f.text.range(i),"placeholder":old}));
        };
        self.ready(src)?;
        let mut patch = Patch::moving(external);
        if old == new {
            return patch.finish(self);
        }
        patch.watch.insert(new.into());
        let keys = if alias.is_some() {
            patch.lexical = true;
            if !identifier(new, f.text.lang)
                || f.imports.iter().any(|imp| f.import_name(imp) == new)
                || self.w.class_name(f, new).is_some()
            {
                return Err("Invalid or conflicting import alias");
            }
            BTreeSet::from([key])
        } else {
            let keys = self.family(key)?;
            for k in &keys {
                let (s, t) = k.source(self.w).unwrap();
                self.conflicts(s, t, new, &mut patch)?;
                self.implicit_bean(&mut patch, s, t, new)?;
                patch.rename_tag(s, t, new)?;
            }
            keys
        };
        if alias.is_none()
            && old == "value"
            && let Some(annotation) = src
                .owner(token)
                .filter(|c| c.flags.contains(Flags::ANNOTATION))
        {
            // Java permits @Tag("text") only for the element named value.
            // Expand the shorthand before changing the element's name.
            for caller in self.w.files.values() {
                self.checkpoint()?;
                if caller.text.lang != Lang::Java
                    || !self.w.visible(caller, &src.uri)
                    || !caller.text.source.contains('@')
                {
                    continue;
                }
                let r = Resolver::outline(self.w, caller);
                let text = &caller.text;
                for open in 1..text.tokens.len() {
                    if text.word(open) == "("
                        && !matches!(text.word(open + 1), ")" | "")
                        && text.word(open + 2) != "="
                        && r.annotation_owner(open).as_ref() == Some(&annotation.name)
                        && self
                            .w
                            .source(caller, &annotation.name)
                            .is_some_and(|(path, _, _)| path == src.uri)
                    {
                        let start = text.tokens[open].end();
                        patch.check(caller, open - 1);
                        patch.edit(caller, start..start, format!("{new} = "))?;
                    }
                }
            }
        }
        let lombok =
            if alias.is_none() && src.text.lang == Lang::Java && src.text.source.contains("lombok")
            {
                lombok_names(src, token, new)?
            } else {
                BTreeMap::new()
            };
        patch.watch.extend(lombok.values().cloned());
        if alias.is_none() {
            for hit in self.doc_hits(&keys, None, false, Some(new))? {
                let file = hit.file;
                patch.check_link(file, hit.range.start, hit.key);
                if !hit.selected {
                    continue;
                }
                let spelling = &file.text.source[hit.range.clone()];
                let name = match lombok.get(spelling) {
                    Some(next) => next.clone(),
                    None => replacement(src, token, file, spelling, new)?,
                };
                patch.edit(file, hit.range, name)?;
            }
        }
        let hits = self.hits(&keys, alias.map(|_| f), true)?;
        if !hits.iter().any(|h| h.file.uri == f.uri && h.token == i) {
            return Err("No verified reference at this position");
        }
        for hit in hits {
            let file = hit.file;
            let at = hit.token;
            patch.check(file, at);
            if hit.alias != alias {
                continue;
            }
            let name = if alias.is_some() || !lombok.is_empty() && hit.declaration {
                new.to_owned()
            } else if let Some(name) = lombok.get(file.text.name(at)) {
                name.clone()
            } else {
                replacement(src, token, file, file.text.name(at), new)?
            };
            if !identifier(&name, file.text.lang) {
                return Err("The new spelling is reserved in a calling language");
            }
            patch.watch.insert(name.clone());
            patch.edit(file, file.text.tokens[at].bytes(), name)?;
        }
        if alias.is_none()
            && declared(src, token).is_some_and(|m| {
                !m.flags.intersects(
                    Flags::FIELD | Flags::STATIC | Flags::PRIVATE | Flags::LOCAL | Flags::CTOR,
                )
            })
        {
            patch.family = keys;
        }
        patch.finish(self)
    }
}
