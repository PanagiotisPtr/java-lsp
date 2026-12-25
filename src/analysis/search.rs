//! Candidate strings are only a prefilter. A reference is a binding to a
//! particular declaration in this snapshot or a JVM signature in one archive.
use super::*;
use resolve::Entity;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

impl File {
    // Search also visits unopened files, whose outlines have tokens
    // but no retained parse tree. Filter on spelling before resolution.
    pub(super) fn possible_java_reference(&self, at: usize) -> bool {
        let prev = self.text.word(at.wrapping_sub(1));
        self.text.lang == Lang::Java && (prev == "::" || prev.ends_with('>'))
    }

    pub(super) fn constructor_keyword(&self, at: usize) -> bool {
        let t = &self.text;
        match t.word(at) {
            "this" | "super" => t.word(at + 1) == "(",
            "new" => self.possible_java_reference(at),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Symbol {
    Source(String, usize),
    Generated(String, usize, String),
    Binary {
        archive: PathBuf,
        release: u8,
        owner: String,
        member: Option<(String, bool, Vec<String>)>,
    },
}
impl Symbol {
    pub fn of(w: &World, f: &File, i: usize, e: &Entity) -> Option<Self> {
        // Find usages and rename treat a constructor as a use of the
        // class. A signature edit needs the selected overload instead.
        if let Some(m) = e
            .member
            .as_ref()
            .filter(|m| m.m.flags.contains(Flags::CTOR))
        {
            if let Some((src, _)) = e.decl
                && let Some(c) = src.classes.iter().find(|c| c.name == m.m.owner)
            {
                return Some(Self::Source(src.uri.clone(), c.token));
            }
            if e.decl.is_none() {
                let libs = w.libraries(f);
                let owner = &m.m.owner;
                return Some(Self::Binary {
                    archive: libs.archive(owner)?.to_owned(),
                    release: libs.release,
                    owner: owner.clone(),
                    member: None,
                });
            }
        }
        Self::binding(w, f, i, e)
    }
    pub fn binding(w: &World, f: &File, i: usize, e: &Entity) -> Option<Self> {
        let member = e.member.as_ref().map(|m| &m.m);
        if let Some((src, token)) = e.decl {
            if let Some(m) = member
                && m.origin == Origin::Generated
                && m.name == f.text.word(i)
                && m.name != src.text.word(token)
            {
                return Some(Self::Generated(src.uri.clone(), token, m.name.clone()));
            }
            if member.is_none()
                && e.site.static_
                && src.classes.iter().any(|c| {
                    c.token == token && c.flags.contains(Flags::FACADE) && c.name == e.site.ty
                })
            {
                return Some(Self::Generated(
                    src.uri.clone(),
                    token,
                    simple(&e.site.ty).into(),
                ));
            }
            return Some(Self::Source(src.uri.clone(), token));
        }
        let owner = member.map_or_else(|| types::base(&e.site.ty), |m| m.owner.as_str());
        let libs = w.libraries(f);
        Some(Self::Binary {
            archive: libs.archive(owner)?.to_owned(),
            release: libs.release,
            owner: owner.into(),
            member: member.map(|m| (m.name.clone(), m.field(), m.args.clone())),
        })
    }
    pub fn source<'a>(&self, w: &'a World) -> Option<(&'a File, usize)> {
        match self {
            Self::Source(uri, i) | Self::Generated(uri, i, _) => Some((w.files.get(uri)?, *i)),
            _ => None,
        }
    }
    pub(super) fn visible(&self, w: &World, f: &File) -> bool {
        match self {
            Self::Source(uri, i) | Self::Generated(uri, i, _) => {
                if f.uri == *uri {
                    return true;
                }
                let src = &w.files[uri];
                w.visible(f, uri)
                    && !src
                        .declared_method(*i)
                        .is_some_and(|m| m.flags.contains(Flags::LOCAL))
                    && (!src.vars.iter().any(|b| b.token == *i && !b.parameter)
                        || src.methods.iter().any(|m| m.token == *i))
            }
            Self::Binary {
                archive,
                release,
                owner,
                ..
            } => {
                let libs = w.libraries(f);
                *release == libs.release && libs.archive(owner) == Some(archive)
            }
        }
    }
    pub(super) fn names(&self, w: &World, lang: Lang, names: &mut HashSet<String>) {
        let mut add = |m: Member| {
            if let Some(src) = m
                .source
                .filter(|_| lang != Lang::Kotlin && m.m.flags.contains(Flags::INTERNAL))
            {
                names.insert(w.jvm_name(src, &m.m).into_owned());
            }
            names.insert(m.exposed(lang).into());
            for write in [false, true] {
                if let Some(prop) = m.property(lang, write) {
                    names.insert(prop);
                }
            }
        };
        match self {
            Self::Source(uri, token) => {
                let src = &w.files[uri];
                for m in src
                    .methods
                    .iter()
                    .filter(|m| m.token == *token && m.origin != Origin::Generated)
                {
                    add(Member {
                        source: Some(src),
                        m: m.clone(),
                    })
                }
                names.insert(src.text.name(*token).into());
            }
            Self::Generated(_, _, name) => {
                names.insert(name.clone());
            }
            Self::Binary { owner, member, .. } => {
                if let Some((name, _, _)) = member {
                    names.insert(name.clone());
                    if lang == Lang::Scala
                        && let Some(alias) = crate::syntax::scala::decode(name)
                    {
                        names.insert(alias);
                    }
                    if lang == Lang::Kotlin
                        && let Some(alias) = getter(name)
                    {
                        names.insert(alias);
                    }
                } else {
                    names.insert(owner.rsplit(['.', '$']).next().unwrap_or(owner).into());
                }
            }
        }
    }
}
pub(super) struct Search<'a> {
    pub w: &'a World,
    pub cancel: &'a AtomicBool,
}
pub(super) struct Hit<'a> {
    pub file: &'a File,
    pub token: usize,
    pub declaration: bool,
    pub alias: Option<usize>,
}
impl Hit<'_> {
    pub fn location(&self) -> Value {
        json!({"uri":self.file.uri,"range":self.file.text.range(self.token)})
    }
}
impl<'a> Search<'a> {
    pub fn checkpoint(&self) -> Result<(), &'static str> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("Request cancelled")
        } else {
            Ok(())
        }
    }
    pub fn hits(
        &self,
        keys: &BTreeSet<Symbol>,
        only: Option<&File>,
        strict: bool,
    ) -> Result<Vec<Hit<'a>>, &'static str> {
        self.hits_except(keys, only, strict, None)
    }
    // When fixing a broken invocation, only that invocation lacks a
    // valid original binding. All other references are checked normally.
    pub fn hits_except(
        &self,
        keys: &BTreeSet<Symbol>,
        only: Option<&File>,
        strict: bool,
        except: Option<(&str, usize)>,
    ) -> Result<Vec<Hit<'a>>, &'static str> {
        let source = keys
            .first()
            .filter(|_| keys.len() == 1)
            .and_then(|k| k.source(self.w));
        let ctor = source.is_some_and(|(f, token)| {
            f.text.lang == Lang::Java
                && f.declared_method(token)
                    .is_some_and(|m| m.origin == Origin::Declared && m.flags.contains(Flags::CTOR))
                && !f.classes.iter().any(|c| c.token == token)
        });
        let lexical = source.and_then(|(file, token)| {
            (file.type_parameter(token).is_some()
                || file.vars.iter().any(|b| b.token == token && !b.parameter))
            .then_some(file)
        });
        let words = [Lang::Java, Lang::Kotlin, Lang::Scala].map(|lang| {
            let mut names = HashSet::new();
            for key in keys {
                key.names(self.w, lang, &mut names)
            }
            if lang == Lang::Kotlin {
                for &(operator, method) in crate::syntax::KOTLIN_OPERATORS {
                    if names.contains(method) {
                        names.insert(operator.into());
                    }
                }
            }
            names
        });
        let mut hits = vec![];
        let files = if let Some(f) = only.or(lexical) {
            self.w.files.range(f.uri.clone()..=f.uri.clone())
        } else {
            self.w.files.range::<_, String>(..)
        };
        for (uri, file) in files {
            self.checkpoint()?;
            if crate::sources::is_library(uri) {
                continue;
            }
            let t = &file.text;
            let names = &words[match t.lang {
                Lang::Java => 0,
                Lang::Kotlin => 1,
                Lang::Scala => 2,
            }];
            if !names.iter().any(|word| t.source.contains(word))
                || !keys.iter().any(|k| k.visible(self.w, file))
            {
                continue;
            }
            let aliases: BTreeMap<_, _> = file
                .imports
                .iter()
                .filter_map(|imp| {
                    let token = imp.alias?;
                    names
                        .contains(simple(&imp.path))
                        .then_some((t.name(token), token))
                })
                .collect();
            let mut resolver = None;
            for i in 0..t.tokens.len() {
                let name = t.name(i);
                let alias = aliases.get(name).copied();
                let special = ctor && file.constructor_keyword(i);
                if except == Some((uri.as_str(), i))
                    || !special && alias.is_none() && !names.contains(name)
                {
                    continue;
                }
                self.checkpoint()?;
                let r = resolver.get_or_insert_with(|| Resolver::new(self.w, file));
                let e = r.at(i);
                let resolve = if ctor { Symbol::binding } else { Symbol::of };
                let key = e.as_ref().and_then(|e| resolve(self.w, file, i, e));
                if key.as_ref().is_some_and(|k| keys.contains(k)) {
                    if strict && file.operator(i).is_some() && file.operator_name(i) != name {
                        return Err("The edit would change an implicit operator call");
                    }
                    if strict
                        && (r.java.as_ref().is_some_and(|v| v.partial)
                            || e.is_some_and(|e| !e.precise || e.issue.is_some()))
                    {
                        return Err("A possible reference has an ambiguous or incomplete binding");
                    }
                    hits.push(Hit {
                        file,
                        token: i,
                        declaration: keys.contains(&Symbol::Source(uri.clone(), i)),
                        alias,
                    })
                } else if strict && key.is_none() && alias.is_none() && self.possible(keys, r, i) {
                    return Err("An unresolved reference could change the result of this edit");
                }
            }
        }
        Ok(hits)
    }
    fn possible(&self, keys: &BTreeSet<Symbol>, r: &Resolver, i: usize) -> bool {
        let f = r.f;
        let t = &f.text;
        if f.imports.iter().any(|imp| imp.span.contains(&i)) {
            return true;
        }
        let prev = t.word(i.wrapping_sub(1));
        for key in keys {
            let Some((src, token)) = key.source(self.w) else {
                continue;
            };
            if !key.visible(self.w, f) {
                continue;
            }
            if src.type_parameter(token).is_some() {
                if f.type_parameter(i).is_some_and(|p| p.token == token) {
                    return true;
                }
                continue;
            }
            if let Some(m) = src
                .methods
                .iter()
                .find(|m| m.token == token && !m.flags.contains(Flags::CTOR))
            {
                if matches!(prev, "." | "?." | "::") {
                    let Some(site) = r.receiver(i) else {
                        return true;
                    };
                    let ty = types::base(&site.ty);
                    if !self.w.contains(f, ty)
                        || self.w.supertype(f, &site.ty, &m.owner).is_some()
                        || m.receiver.is_some()
                    {
                        return true;
                    }
                } else if t.word(i + 1) == "(" || f.owner(i).is_some_and(|c| c.name == m.owner) {
                    return true;
                }
            } else if let Some(b) = src.vars.iter().find(|b| b.token == token) {
                if f.uri == src.uri && b.scope.contains(&i) || b.parameter && t.word(i + 1) == "=" {
                    return true;
                }
            } else if t.word(i) == src.text.word(token) {
                return true;
            }
        }
        false
    }
    pub fn references(
        &self,
        f: &File,
        key: Symbol,
        highlight: bool,
        include: bool,
    ) -> Result<Value, &'static str> {
        let mut results = vec![];
        if let Some((src, token)) = key.source(self.w)
            && (!highlight || f.uri == src.uri)
            && let Some((owner, _)) = src.parameter_tag(token)
        {
            for (target, tag) in src.parameter_links(owner) {
                if target == token {
                    let range = src.text.span(tag);
                    results.push(if highlight {
                        json!({"range":range,"kind":1})
                    } else {
                        json!({"uri":src.uri,"range":range})
                    });
                }
            }
        }
        let keys = BTreeSet::from([key]);
        let only = highlight.then_some(f);
        for hit in self.doc_hits(&keys, only, false, None)? {
            let range = hit.file.text.span(hit.range);
            results.push(if highlight {
                json!({"range":range,"kind":1})
            } else {
                json!({"uri":hit.file.uri,"range":range})
            })
        }
        let hits = self.hits(&keys, only, false)?;
        for hit in hits {
            if highlight {
                let t = &f.text;
                let i = hit.token;
                let write = hit.declaration
                    || hit.alias == Some(i)
                    || matches!(
                        t.word(i + 1),
                        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "++" | "--"
                    )
                    || matches!(t.word(i.wrapping_sub(1)), "++" | "--");
                results.push(json!({"range":t.range(i),"kind":if write{3}else{2}}));
            } else if include || !hit.declaration {
                results.push(hit.location())
            }
        }
        Ok(Value::Array(results))
    }
}
