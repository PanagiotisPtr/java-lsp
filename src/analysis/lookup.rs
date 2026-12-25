//! Resolve imports and inheritance in the caller's build target. A language
//! surface and a generated JVM surface may refer to the same source token.
use super::*;
use crate::syntax::TypeParam;
use std::collections::{HashSet, VecDeque};

/// Only immutable snapshots get name caches. A weak handle prevents reuse
/// of the key without retaining the file, syntax tree or old buffer contents.
pub(super) struct Names {
    _file: std::sync::Weak<File>,
    pub(super) referenced: Option<Arc<BTreeSet<String>>>,
    pub(super) packages: Option<Arc<module_imports::Packages>>,
    not_aliases: HashSet<String>,
    pub(super) expanded: std::collections::HashMap<String, (usize, String)>,
    results: std::collections::HashMap<String, Option<String>>,
}

// Shared by queries on one immutable world. The file selects the build
// target, JPMS visibility, test scope and language-specific type mappings.
pub type Ancestry =
    std::sync::OnceLock<std::sync::Mutex<lru::LruCache<(usize, String), Arc<Vec<String>>>>>;

#[derive(Clone, Debug)]
pub(super) struct Site {
    pub ty: String,
    pub static_: bool,
    pub mutable: Option<bool>,
}
impl Site {
    pub fn owner(c: &crate::syntax::Class) -> Self {
        if c.types.is_empty() {
            return Self::instance(&c.name);
        }
        let params = c
            .types
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Self::instance(format!("{}<{params}>", c.name))
    }
    pub fn instance(ty: impl Into<String>) -> Self {
        Self {
            ty: ty.into(),
            static_: false,
            mutable: None,
        }
    }
    pub fn class(ty: impl Into<String>) -> Self {
        Self {
            ty: ty.into(),
            static_: true,
            mutable: None,
        }
    }
}
#[derive(Clone)]
pub(super) struct Member<'a> {
    pub source: Option<&'a File>,
    pub m: Method,
}
impl<'a> Member<'a> {
    fn intrinsic(owner: &str, name: &str, result: &str, flags: Flags) -> Self {
        Self {
            source: None,
            m: Method {
                owner: owner.into(),
                name: name.into(),
                result: result.into(),
                flags: flags | Flags::PUBLIC | Flags::FINAL,
                token: usize::MAX,
                ..Default::default()
            },
        }
    }
    pub fn decl(&self) -> Option<(&'a File, usize)> {
        Some((self.source?, self.m.token))
    }
    pub fn lang(&self) -> Lang {
        self.source.map_or_else(
            || {
                if self.m.flags.contains(Flags::KOTLIN) {
                    Lang::Kotlin
                } else if self.m.flags.contains(Flags::SCALA) {
                    Lang::Scala
                } else {
                    Lang::Java
                }
            },
            |s| s.text.lang,
        )
    }
    pub fn contexts(&self, lang: Lang) -> usize {
        if lang == Lang::Kotlin && self.lang() == Lang::Kotlin {
            self.m.contexts()
        } else {
            0
        }
    }
    pub fn hidden(&self, lang: Lang) -> usize {
        self.contexts(lang)
            + usize::from(self.m.receiver.is_some() && self.source.is_none() && lang != Lang::Java)
    }
    pub fn display(&self, lang: Lang) -> String {
        display_from(&self.m, self.hidden(lang))
    }
    pub fn param_name(&self, i: usize) -> Option<&str> {
        let p = self.m.params.get(i)?;
        p.name
            .as_deref()
            .or_else(|| Some(self.source?.text.name(p.token)))
    }
    pub fn exposed(&self, lang: Lang) -> &str {
        if lang == self.lang()
            && let Some(alias) = &self.m.alias
        {
            return alias;
        }
        if lang == Lang::Kotlin && self.m.remove_at() {
            return "removeAt";
        }
        &self.m.name
    }
    pub fn property(&self, lang: Lang, write: bool) -> Option<String> {
        let m = &self.m;
        if m.field() || m.flags.contains(Flags::CTOR) {
            return None;
        }
        if lang == self.lang()
            && let Some(alias) = &m.alias
            && (self.lang() != Lang::Kotlin
                || matches!(
                    (write, m.origin),
                    (true, Origin::Setter) | (false, Origin::Getter)
                ))
            && m.args.len() == self.hidden(lang) + usize::from(write)
        {
            return Some(alias.clone());
        }
        if lang != Lang::Kotlin
            || m.static_()
            || self.lang() == Lang::Kotlin && !m.kotlin.java_property
        {
            return None;
        }
        if !write && let Some(name) = m.collection_property() {
            return Some(name.into());
        }
        if !write
            && m.args.is_empty()
            && (m.name == "length"
                && matches!(
                    m.owner.as_str(),
                    "java.lang.String"
                        | "java.lang.CharSequence"
                        | "java.lang.StringBuilder"
                        | "java.lang.AbstractStringBuilder"
                        | "java.lang.StringBuffer"
                )
                || m.name == "size" && m.owner.starts_with("java.util."))
        {
            return Some(m.name.clone());
        }
        if write && m.args.len() == 1 && m.result == "void" {
            let suffix = m.name.strip_prefix("set")?;
            if m.kotlin.java_is_setter {
                return Some(format!("is{suffix}"));
            }
            return getter(&format!("get{suffix}"));
        }
        if write || !m.args.is_empty() || m.result == "void" {
            return None;
        }
        if matches!(m.result.as_str(), "boolean" | "Boolean")
            && m.name
                .strip_prefix("is")
                .is_some_and(|s| s.starts_with(char::is_uppercase))
        {
            return Some(m.name.clone());
        }
        getter(&m.name)
    }
    pub fn matches(
        &self,
        lang: Lang,
        name: &str,
        call: bool,
        write: bool,
        reference: bool,
    ) -> bool {
        let m = &self.m;
        if m.flags.contains(Flags::CTOR) {
            return false;
        }
        if !call && !reference && self.property(lang, write).as_deref() == Some(name) {
            return true;
        }
        if name != self.exposed(lang) {
            return false;
        }
        if reference {
            return true;
        }
        if call {
            return !m.field()
                && !(lang == Lang::Kotlin
                    && self.lang() == Lang::Kotlin
                    && matches!(m.origin, Origin::Setter | Origin::Getter));
        }
        m.field()
            || lang == Lang::Scala
                && (m.args.is_empty()
                    || m.params.len() == m.args.len() && m.params.iter().all(|p| p.implicit))
    }
}
impl Method {
    pub(super) fn package<'a>(&'a self, src: Option<&'a File>) -> &'a str {
        src.map_or_else(
            || self.owner.rsplit_once('.').map_or("", |s| s.0),
            |src| &src.pkg,
        )
    }
    fn remove_at(&self) -> bool {
        self.name == "remove"
            && self.args == ["int"]
            && self.owner.starts_with("java.util.")
            && self.owner.ends_with("List")
    }
    fn collection_property(&self) -> Option<&'static str> {
        if self.args.is_empty()
            && self.owner.starts_with("java.util.")
            && self.owner.ends_with("Map")
        {
            match self.name.as_str() {
                "entrySet" => Some("entries"),
                "keySet" => Some("keys"),
                "values" => Some("values"),
                _ => None,
            }
        } else {
            None
        }
    }

    /// A JVM forwarder may be the most specific declaration without having
    /// the language metadata of the original trait or companion method.
    fn scala_params(&self) -> bool {
        self.flags.contains(Flags::IMPLICIT)
            || self
                .params
                .iter()
                .any(|p| p.group > 0 || p.implicit || p.passing != crate::syntax::Passing::Value)
    }

    fn inherit_params(&mut self, from: &Self) {
        if from.params.is_empty() || self.args.len() != from.params.len() {
            return;
        }
        self.params.resize_with(self.args.len(), Default::default);
        for (p, inherited) in self.params.iter_mut().zip(&from.params) {
            p.optional |= inherited.optional;
            p.implicit |= inherited.implicit;
            if p.group == 0 {
                p.group = inherited.group;
            }
            if p.passing == crate::syntax::Passing::Value {
                p.passing = inherited.passing;
            }
            if p.name.is_none() {
                p.name.clone_from(&inherited.name);
            }
        }
    }
}

impl File {
    pub(super) fn implicit_packages(&self) -> &'static [&'static str] {
        match self.text.lang {
            Lang::Java => &["java.lang"],
            Lang::Kotlin => &[
                "java.lang",
                "kotlin",
                "kotlin.annotation",
                "kotlin.collections",
                "kotlin.comparisons",
                "kotlin.io",
                "kotlin.math",
                "kotlin.ranges",
                "kotlin.sequences",
                "kotlin.text",
                "kotlin.jvm",
            ],
            Lang::Scala => &["java.lang", "scala"],
        }
    }
    pub(super) fn opaque(&self, raw: &str) -> Option<String> {
        let (token, _) = self.aliases.iter().find(|(i, _)| {
            self.text.word(*i) == raw && *i >= 2 && self.text.word(i - 2) == "opaque"
        })?;
        let owner = self.owner(*token).map_or(self.pkg.as_str(), |c| &c.name);
        Some(qualified(owner, raw))
    }
    pub(super) fn exports(&self) -> impl Iterator<Item = (usize, &Method)> {
        self.methods.iter().enumerate().filter(|(_, m)| {
            self.text.lang != Lang::Java
                && (m.receiver.is_some()
                    || m.flags.contains(Flags::IMPLICIT)
                    || m.static_()
                        && self
                            .classes
                            .iter()
                            .any(|c| c.name == m.owner && c.flags.contains(Flags::FACADE)))
        })
    }
    // The innermost active Scala import and package object affect
    // both class and alias lookup. Reuse plain keys in file scope.
    fn lookup_key<'s>(&self, at: usize, name: &'s str) -> std::borrow::Cow<'s, str> {
        if self.text.lang == Lang::Scala && at != usize::MAX {
            let from = self.imports_at(at).next_back().map_or(0, |x| x.span.end);
            let pkg = self.package_at(at);
            if pkg != self.pkg {
                return format!("#{pkg}#{from}#{name}").into();
            }
            if from != self.imports.last().map_or(0, |i| i.span.end)
                || self
                    .imports
                    .last()
                    .is_some_and(|i| i.scope_end != self.text.tokens.len())
            {
                return format!("#{from}#{name}").into();
            }
        }
        name.into()
    }
    pub(super) fn imports_at(
        &self,
        at: usize,
    ) -> impl DoubleEndedIterator<Item = &crate::syntax::Import> {
        self.imports.iter().filter(move |s| {
            self.text.lang != Lang::Scala
                || if at == usize::MAX {
                    s.scope_end == self.text.tokens.len()
                } else {
                    (s.span.end..s.scope_end).contains(&at)
                }
        })
    }
    pub(super) fn imports_member(&self, at: usize, src: &File, m: &Method, name: &str) -> bool {
        if self.text.lang == Lang::Kotlin {
            if m.flags.contains(Flags::LOCAL) {
                return name == m.name
                    && self.uri == src.uri
                    && self.local_functions(at).any(|(_, v)| v.token == m.token);
            }
            if self.uri == src.uri
                && name == m.name
                && m.receiver.is_some()
                && self
                    .classes
                    .iter()
                    .any(|c| c.name == m.owner && c.body.contains(&at))
            {
                return true;
            }
        }
        let top = src
            .classes
            .iter()
            .any(|c| c.name == m.owner && c.flags.contains(Flags::FACADE));
        let path = if top {
            m.owner.strip_suffix(".package").unwrap_or(&src.pkg)
        } else {
            &m.owner
        };
        if name == m.name
            && top
            && (self.pkg == path
                || self.text.lang == Lang::Scala
                    && (path == "scala" || self.packages_at(at).any(|p| p == path))
                || self.uri == src.uri
                || self.text.lang == Lang::Kotlin
                    && self.implicit_packages().contains(&src.pkg.as_str()))
        {
            return true;
        }
        self.imports_at(at).any(|imp| {
            imp.path.rsplit_once('.').is_some_and(|(pkg, last)| {
                pkg == path
                    && (matches!(last, "*" | "_")
                        && !m.flags.contains(Flags::GIVEN)
                        && m.name == name
                        || last == m.name && self.import_name(imp) == name)
            })
        })
    }
}
impl World {
    /// Only completion needs a scan. Resolving a call starts from its name
    /// and any explicitly renamed imports in this file.
    pub(super) fn exported<'a>(
        &'a self,
        f: &File,
        name: Option<&str>,
    ) -> Box<dyn Iterator<Item = (&'a File, &'a Method)> + 'a> {
        let lists: Box<dyn Iterator<Item = _>> = if let Some(key) = name {
            let direct = self.exports.get(key);
            let aliases = f
                .imports
                .iter()
                .filter(|imp| imp.alias.is_some() && f.import_name(imp) == key)
                .filter_map(|imp| self.exports.get(simple(&imp.path)))
                .collect::<Vec<_>>();
            Box::new(direct.into_iter().chain(aliases))
        } else {
            Box::new(self.exports.values())
        };
        Box::new(
            lists
                .flatten()
                .map(|(src, index)| (src.as_ref(), &src.methods[*index])),
        )
    }
    pub(super) fn alias_source(
        &self,
        f: &File,
        at: usize,
        name: &str,
    ) -> Option<(&File, usize, &str)> {
        if self.aliases.is_empty() {
            return None;
        }
        let decoded = (f.text.lang == Lang::Scala && name.starts_with('$'))
            .then(|| crate::syntax::scala::decode(name))
            .flatten();
        let name = decoded.as_deref().unwrap_or(name);
        if let Some((i, _)) = f
            .scala
            .local_aliases
            .iter()
            .rev()
            .find(|(i, r)| r.contains(&at) && f.text.word(*i) == name)
            && let Some(src) = self.files.get(&f.uri)
        {
            return Some((
                src,
                *i,
                src.aliases.iter().find(|(j, _)| j == i)?.1.as_str(),
            ));
        }
        let imp = f
            .imports_at(at)
            .find(|im| im.alias.is_some() && f.import_name(im) == name);
        let short = imp.map_or_else(|| simple(name), |im| simple(&im.path));
        let qualified_name = imp
            .map_or(name, |im| &im.path)
            .rsplit_once('.')
            .map(|x| x.0)
            // Signature conversion also passes the declaring method's
            // position. Its extension receiver cannot qualify a parameter.
            .or_else(|| {
                (at >= 2 && f.text.word(at) == name && f.text.word(at - 1) == ".")
                    .then(|| f.text.word(at - 2))
            });
        let candidates = self.aliases.get(short)?;
        let (src, i) = unique(candidates.iter().filter_map(|(src, i)| {
            let src = src.as_ref();
            let uri = &src.uri;
            if src.text.lang != f.text.lang || src.scala.local_aliases.iter().any(|(j, _)| j == i) {
                return None;
            }
            if src.text.lang == Lang::Kotlin
                && uri != &f.uri
                && src.text.word(i.wrapping_sub(2)) == "private"
            {
                return None;
            }
            let owner = src.owner(*i);
            let path = owner.map_or(src.pkg.as_str(), |c| {
                c.name.strip_suffix(".package").unwrap_or(&c.name)
            });
            if let Some(q) = qualified_name {
                if q != path
                    && !f
                        .packages_at(at)
                        .any(|p| path.strip_prefix(p).and_then(|s| s.strip_prefix('.')) == Some(q))
                    && path.strip_prefix(&f.pkg).and_then(|s| s.strip_prefix('.')) != Some(q)
                    && self.class_at(f, at, q).as_deref() != Some(path)
                {
                    return None;
                }
            } else if f.text.lang == Lang::Scala
                && uri != &f.uri
                && f.scala_declaration(at, name, false).is_some()
                || !(owner.is_none_or(|c| c.flags.contains(Flags::FACADE))
                    && (f.pkg == path
                        || f.packages_at(at).any(|p| p == path)
                        || f.text.lang == Lang::Kotlin && f.implicit_packages().contains(&path))
                    || f.uri == *uri && owner.is_none_or(|c| c.span.contains(&at))
                    || f.imports_at(at).any(|im| {
                        im.path.rsplit_once('.').is_some_and(|(x, n)| {
                            (x == path
                                || path.strip_prefix(&f.pkg).and_then(|s| s.strip_prefix('.'))
                                    == Some(x))
                                && (matches!(n, "*" | "_") || n == short)
                        })
                    }))
            {
                return None;
            }
            self.visible(f, uri).then_some((src, *i))
        }))
        .or_else(|| {
            if f.text.lang != Lang::Scala || qualified_name.is_some() {
                return None;
            }
            self.inherited_type(f, at, name, |path, key| {
                let (_, src, _) = self.source(f, path)?;
                let token = candidates.iter().find_map(|(s, i)| {
                    (s.uri == src.uri
                        && src.text.word(*i) == key
                        && src.text.word(i.wrapping_sub(2)) != "private"
                        && !(src.text.word(i.wrapping_sub(2)) == "]"
                            && src.text.word(i.wrapping_sub(5)) == "private")
                        && !src.scala.local_aliases.iter().any(|(j, _)| j == i)
                        && src
                            .owner(*i)
                            .is_some_and(|c| c.name == path && !c.flags.contains(Flags::OBJECT)))
                    .then_some(*i)
                })?;
                Some((src, token))
            })
        })?;
        let raw = &src.aliases.iter().find(|(t, _)| *t == i)?.1;
        Some((src, i, raw))
    }
    fn scala_binary_alias(&self, f: &File, at: usize, name: &str) -> Option<Method> {
        let libs = self.libraries(f);
        let get = |pkg: &str, key: &str| {
            let owner = self.selection_owner(f, at, pkg)?;
            if self.source(f, &owner).is_some() || !self.binary_visible(f, &owner) {
                return None;
            }
            libs.declared(&owner)?
                .aliases
                .iter()
                .find(|m| m.name == key && m.static_())
                .cloned()
        };
        if let Some((path, key)) = name.rsplit_once('.') {
            return get(path, key);
        }
        if let Some(im) = f.imports_at(at).rev().find(|im| f.import_name(im) == name) {
            let (path, key) = im.path.rsplit_once('.')?;
            return get(path, key);
        }
        if name.len() < 2 {
            return None;
        }
        // A wildcard import in a block can shadow a type in another
        // compilation unit of the same package.
        if let Some(owner) = self.class_at(f, at, name)
            && (f.classes.iter().any(|c| c.name == owner)
                || !f
                    .imports_at(at)
                    .any(|im| im.path.ends_with("._") || im.path.ends_with(".*")))
        {
            return None;
        }
        f.imports_at(at)
            .rev()
            .filter_map(|im| {
                im.path
                    .strip_suffix("._")
                    .or_else(|| im.path.strip_suffix(".*"))
            })
            .find_map(|p| get(p, name))
            .or_else(|| f.packages_at(at).find_map(|p| get(p, name)))
            .or_else(|| get(&f.pkg, name))
            .or_else(|| {
                self.inherited_type(f, at, name, |owner, key| {
                    if self.source(f, owner).is_some() || !self.binary_visible(f, owner) {
                        return None;
                    }
                    libs.declared(owner)?
                        .aliases
                        .iter()
                        .find(|m| m.name == key && !m.static_())
                        .cloned()
                })
            })
    }
    pub(super) fn binary_alias(&self, f: &File, at: usize, name: &str) -> Option<Method> {
        let lang = f.text.lang;
        if lang == Lang::Java
            || types::mapped(lang, name) != name
            || lang == Lang::Scala && !simple(name).starts_with(char::is_uppercase)
        {
            return None;
        }
        let mut scoped = f.lookup_key(at, name);
        if lang == Lang::Scala
            && f.classes.len() > 1
            && !name.contains('.')
            && let Some(c) = f.owner(at)
        {
            scoped = format!("{}#{scoped}", c.token).into();
        }
        let key = scoped.as_ref();
        if self
            .with_names(f, |n| n.not_aliases.contains(key))
            .unwrap_or(false)
        {
            return None;
        }
        let result = if lang == Lang::Scala {
            self.scala_binary_alias(f, at, name).and_then(|mut alias| {
                alias.result = self
                    .libraries(f)
                    .alias_signature(alias.result, None, &mut 6)?;
                Some(alias)
            })
        } else {
            self.find_binary_alias(f, name)
        };
        if result.is_none() && name.len() < 512 {
            self.with_names(f, |n| {
                if n.not_aliases.len() < 1024 {
                    n.not_aliases.insert(key.into());
                }
            });
        }
        result
    }
    fn find_binary_alias(&self, f: &File, name: &str) -> Option<Method> {
        let libs = self.libraries(f);
        let get = |pkg: &str, key: &str| {
            let index = libs.kotlin(pkg)?;
            let a = index.aliases.get(key)?;
            (self.binary_visible(f, &a.owner) && self.source(f, &a.owner).is_none())
                .then(|| a.clone())
        };
        if let Some((pkg, key)) = name.rsplit_once('.') {
            return get(pkg, key);
        }
        if let Some(im) = f.imports.iter().find(|im| f.import_name(im) == name) {
            let (pkg, key) = im.path.rsplit_once('.')?;
            return get(pkg, key);
        }
        if self.class_name(f, name).is_some() {
            return None;
        }
        get(&f.pkg, name).or_else(|| {
            f.imports
                .iter()
                .filter_map(|s| s.path.strip_suffix(".*"))
                .chain(f.implicit_packages().iter().copied())
                .find_map(|pkg| get(pkg, name))
        })
    }
    pub(super) fn type_alias(
        &self,
        f: &File,
        at: usize,
        name: &str,
    ) -> Option<(&File, usize, String)> {
        let (src, i, raw) = self.alias_source(f, at, name)?;
        let ty = if src.uri != f.uri || src.owner(i).is_some_and(|c| !c.span.contains(&at)) {
            src.opaque(src.text.word(i))
                .unwrap_or_else(|| self.ty_at(src, i, raw))
        } else {
            self.ty_at(src, i, raw)
        };
        Some((src, i, ty))
    }
    pub(super) fn absolute(&self, f: &File, name: &str) -> Option<String> {
        if self.contains(f, name)
            || f.text.lang == Lang::Kotlin
                && name.ends_with("Array")
                && self.libraries(f).intrinsic(name).is_some()
        {
            return Some(name.into());
        }
        if !name.contains('.') {
            return None;
        }
        if f.text.lang == Lang::Scala
            && let Some((pkg, key)) = name.rsplit_once('.')
            && let Some(id) = crate::syntax::scala::encode(key)
        {
            return self.absolute(f, &qualified(pkg, &id));
        }
        if f.text.lang == Lang::Scala
            && let Some((pkg, key)) = name.rsplit_once('.')
            && simple(pkg).starts_with(char::is_lowercase)
            && !pkg.ends_with(".package")
            && (key.starts_with(char::is_uppercase) || self.contains(f, &format!("{pkg}.package")))
        {
            let from = format!("{pkg}.package${key}");
            if self.contains(f, &from) {
                return Some(from);
            }
            if let Some(module) = self.libraries(f).scala_module(&from)
                && self.binary_visible(f, &module)
            {
                return Some(module);
            }
            let source = format!("{pkg}.package.{key}");
            if self.classes.contains_key(&source) && self.contains(f, &source) {
                return Some(source);
            }
        }
        let mut nested = name.to_owned();
        for _ in 0..16 {
            let i = nested.rfind('.')?;
            nested.replace_range(i..i + 1, "$");
            if self.contains(f, &nested) {
                return Some(nested);
            }
            if f.text.lang == Lang::Scala
                && simple(&nested[..i]).starts_with(char::is_uppercase)
                && let Some(module) = self.libraries(f).scala_module(&nested)
                && self.binary_visible(f, &module)
            {
                return Some(module);
            }
        }
        None
    }
    pub(super) fn with_names<T>(&self, f: &File, op: impl FnOnce(&mut Names) -> T) -> Option<T> {
        let key = std::ptr::from_ref(f) as usize;
        let cache = self
            .catalog
            .0
            .get_or_init(|| std::sync::Mutex::new(lru::LruCache::new(192.try_into().unwrap())));
        let mut cache = cache.lock().ok()?;
        if let Some(names) = cache.get_mut(&key) {
            return Some(op(names));
        }
        let entry = self
            .files
            .get(&f.uri)
            .filter(|a| std::ptr::eq(a.as_ref(), f))?;
        Some(op(cache.get_or_insert_mut(key, || Names {
            _file: Arc::downgrade(entry),
            not_aliases: Default::default(),
            expanded: Default::default(),
            results: Default::default(),
            referenced: None,
            packages: None,
        })))
    }

    pub(super) fn class_name(&self, f: &File, name: &str) -> Option<String> {
        self.class_at(f, usize::MAX, name)
    }
    /// A Scala package object contributes ordinary selections and
    /// imported implicits under the name of the package.
    pub(super) fn selection_owner(&self, f: &File, at: usize, name: &str) -> Option<String> {
        self.class_at(f, at, name).or_else(|| {
            if f.text.lang == Lang::Scala && name.len() < 512 {
                self.class_at(f, at, &format!("{name}.package"))
            } else {
                None
            }
        })
    }
    // Resolve the proposed spelling in the caller, including member
    // types inherited from source and binary parents. Keep compiler
    // queries out of class_at, which also builds the compiler inputs.
    pub(super) fn visible_type(&self, f: &File, at: usize, name: &str) -> Option<String> {
        if let Some(local) = f.local_class(at, name) {
            return Some(local.name.clone());
        }
        if f.text.lang == Lang::Java
            && let Some(owner) = f.classes.iter().rev().find(|c| c.body.contains(&at))
            && f.classes
                .iter()
                .any(|c| !c.parents.is_empty() && c.body.contains(&at))
        {
            let key = format!("^{}#{name}", owner.token);
            return self.cached_class(f, &key, || {
                self.java(f)
                    .and_then(|v| v.resolve_type(f, at, &[name]))
                    .or_else(|| self.class_at(f, at, name))
            });
        }
        self.class_at(f, at, name)
    }
    pub(super) fn class_at(&self, f: &File, at: usize, name: &str) -> Option<String> {
        // Preserve unresolved type parameters such as T#Element. Only a
        // concrete projection can name a nested JVM class.
        if f.text.lang == Lang::Scala
            && name.contains('#')
            && name.len() < 512
            && let Some((prefix, member)) = name.split_once('#')
            && !prefix.is_empty()
            && member.starts_with(char::is_uppercase)
        {
            return self.class_at(f, at, &name.replace('#', "."));
        }
        let plain = self.imported_class(f, at, name);
        if f.text.lang != Lang::Scala
            || name.len() < 2
            || !simple(name).starts_with(char::is_uppercase)
            || at >= f.text.tokens.len()
        {
            return plain;
        }
        // A wildcard import is weaker than a nested type on the
        // enclosing receiver. For example, BaseRunner.Writer wins over
        // java.io.Writer only in the subclass and its self-typed traits.
        if let Some(full) = &plain
            && (name.contains('.')
                || !full.rsplit_once('.').is_some_and(|(path, _)| {
                    f.imports_at(at).any(|im| {
                        im.path
                            .rsplit_once('.')
                            .is_some_and(|(p, key)| p == path && matches!(key, "*" | "_"))
                    })
                }))
        {
            return plain;
        }
        let inherited = || {
            self.inherited_type(f, at, name, |owner, name| {
                let nested = qualified(owner, name);
                if self.contains(f, &nested) {
                    return Some(nested);
                }
                let binary = format!("{}${name}", owner.trim_end_matches('$'));
                if self.contains(f, &binary) {
                    return Some(binary);
                }
                if let Some(module) = self.libraries(f).scala_module(&binary)
                    && self.binary_visible(f, &module)
                {
                    return Some(module);
                }
                None
            })
        };
        if name.len() > 512 || name.contains('.') {
            return inherited().or(plain);
        }
        let key = format!(
            "^{}#{}",
            f.classes
                .iter()
                .rev()
                .find(|c| c.body.contains(&at))
                .map_or(usize::MAX, |c| c.token),
            f.lookup_key(at, name)
        );
        self.cached_class(f, &key, inherited).or(plain)
    }

    fn inherited_type<T>(
        &self,
        f: &File,
        at: usize,
        name: &str,
        mut lookup: impl FnMut(&str, &str) -> Option<T>,
    ) -> Option<T> {
        // A class can inherit a member type, including a nested interface.
        // Resolve parent headers without reading their own inherited names
        // so an incomplete or circular declaration cannot recurse here.
        // In "class Inner extends Base" the enclosing templates can
        // supply Base, even though Inner's own body has not begun.
        let prefix = |at, path| {
            let owner = self.imported_class(f, at, path)?;
            // A stable object prefix inherits the module's parents. The
            // static mirror of an Enumeration does not extend Enumeration.
            if self.source(f, &owner).is_none()
                && let Some(module) = self.libraries(f).scala_module(&owner)
                && self.binary_visible(f, &module)
            {
                return Some(module);
            }
            Some(owner)
        };
        let (mut todo, name) = if let Some((path, tail)) = name.rsplit_once('.') {
            (vec![prefix(at, path)?], tail)
        } else {
            let imports = f.imports_at(at).filter_map(|imp| {
                let (path, key) = imp.path.rsplit_once('.')?;
                if !simple(path).starts_with(char::is_uppercase)
                    || !matches!(key, "*" | "_") && key != name
                {
                    return None;
                }
                prefix(imp.span.start, path)
            });
            let mut roots = imports.collect::<Vec<_>>();
            for c in f.classes.iter().filter(|c| c.body.contains(&at)) {
                if !c.parents.is_empty() {
                    roots.push(c.name.clone());
                }
                if let Some((token, required)) = f.self_requirements(at, &c.name, true) {
                    roots.extend(
                        required
                            .iter()
                            .filter_map(|ty| self.imported_class(f, token, types::base(ty))),
                    );
                }
            }
            if roots.is_empty() {
                return None;
            }
            (roots, name)
        };
        let mut seen = HashSet::new();
        while let Some(owner) = todo.pop() {
            if !seen.insert(owner.clone()) || seen.len() > 64 {
                continue;
            }
            if let Some(value) = lookup(&owner, name) {
                return Some(value);
            }
            if let Some((_, src, _)) = self.source(f, &owner) {
                for c in src.classes.iter().filter(|c| c.name == owner) {
                    todo.extend(
                        c.parents
                            .iter()
                            .filter_map(|p| self.imported_class(src, c.token, types::base(p))),
                    )
                }
            } else if let Some(bin) = self.libraries(f).declared(&owner) {
                todo.extend(bin.parents.iter().map(|p| types::base(p).to_owned()));
            }
        }
        None
    }
    fn imported_class(&self, f: &File, at: usize, name: &str) -> Option<String> {
        // Local and nested declarations depend on the enclosing template,
        // including names in the headers of bases. Resolve before caching.
        if let Some(local) = f.local_class(at, name) {
            return Some(local.name.clone());
        }
        if f.text.lang != Lang::Kotlin && f.classes.len() > 1 && at < f.text.tokens.len() {
            let (head, rest) = name.split_once('.').unwrap_or((name, ""));
            // The first segment of Nested.Inner depends on the caller too.
            // A sibling top-level class can import an unrelated Nested.
            if let Some(c) = f
                .classes
                .iter()
                .rev()
                .filter(|c| c.body.contains(&at))
                .find_map(|owner| {
                    f.classes.iter().find(|c| {
                        !c.flags.contains(Flags::LOCAL)
                            && c.name.rsplit_once('.') == Some((&owner.name, head))
                    })
                })
            {
                return if rest.is_empty() {
                    Some(c.name.clone())
                } else {
                    self.absolute(f, &qualified(&c.name, rest))
                };
            }
        }
        if name.len() > 512 {
            return self.find_class(f, at, name);
        }
        self.cached_class(f, &f.lookup_key(at, name), || self.find_class(f, at, name))
    }
    fn cached_class(
        &self,
        f: &File,
        lookup: &str,
        find: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        if let Some(hit) = self
            .with_names(f, |n| n.results.get(lookup).cloned())
            .flatten()
        {
            return hit;
        }
        let result = find();
        self.with_names(f, |n| {
            if n.results.len() < 2048 {
                n.results.insert(lookup.into(), result.clone());
            }
        });
        result
    }
    fn imported_path(&self, f: &File, at: usize, name: &str) -> Option<String> {
        if f.text.lang != Lang::Scala {
            return self.absolute(f, name);
        }
        if let Some(path) = name.strip_prefix("_root_.") {
            return self.absolute(f, path);
        }
        self.absolute(f, name)
            .or_else(|| {
                f.packages_at(at)
                    .find_map(|p| self.absolute(f, &qualified(p, name)))
            })
            .or_else(|| self.absolute(f, &format!("scala.{name}")))
            .or_else(|| {
                // In "import a._; import Nested._", Nested is in scope
                // through the first import. Resolve the prefix only using
                // preceding imports, without recursively re-entering lookup.
                let (head, tail) = name.split_once('.')?;
                if !head.starts_with(char::is_uppercase) {
                    return None;
                }
                f.imports_at(at).rev().find_map(|im| {
                    let (p, key) = im.path.rsplit_once('.')?;
                    if matches!(key, "_" | "*") {
                        self.absolute(f, &qualified(p, name))
                    } else if f.import_name(im) == head {
                        self.absolute(f, &qualified(&im.path, tail))
                    } else {
                        None
                    }
                })
            })
    }

    // Distinguish an ambiguous import from a miss so local defaults
    // can't silently take the place of conflicting wildcard candidates.
    fn wildcard_class(&self, f: &File, at: usize, name: &str) -> Option<Option<String>> {
        let mut imports = f.imports_at(at).filter_map(|s| {
            s.path
                .strip_suffix(".*")
                .or_else(|| s.path.strip_suffix("._"))
                .and_then(|pkg| self.imported_path(f, s.span.start, &format!("{pkg}.{name}")))
                .filter(|ty| {
                    // A named Scala 3 given can have a nested JVM module.
                    // Its classfile is not an ordinary wildcard import.
                    if f.text.lang == Lang::Scala
                        && let Some((owner, key)) =
                            ty.strip_suffix('$').and_then(|s| s.rsplit_once('$'))
                        && let Some(c) = self.libraries(f).declared(owner)
                    {
                        return !c
                            .api(Lang::Scala)
                            .iter()
                            .any(|m| m.name == key && m.flags.contains(Flags::GIVEN));
                    }
                    true
                })
        });
        let first = imports.next()?;
        Some(imports.all(|other| other == first).then_some(first))
    }
    fn find_class(&self, f: &File, at: usize, name: &str) -> Option<String> {
        let name = name.trim_matches('\x60');
        if name.is_empty() || name == "?" {
            return None;
        }
        if f.text.lang == Lang::Scala
            && !name.contains('.')
            && let Some(id) = crate::syntax::scala::encode(name)
        {
            return self.imported_class(f, at, &id);
        }
        if let Some((head, tail)) = name.split_once('.') {
            if let Some(abs) = self.absolute(f, name) {
                return Some(abs);
            }
            if f.text.lang == Lang::Scala {
                if head == "_root_" {
                    return self.absolute(f, tail);
                }
                if let Some(import) = f.imports_at(at).find(|im| f.import_name(im) == head)
                    && let Some(v) =
                        self.imported_path(f, import.span.start, &format!("{}.{tail}", import.path))
                {
                    return Some(v);
                }
                if head.starts_with(char::is_lowercase) {
                    if let Some(v) = f
                        .packages_at(at)
                        .find_map(|p| self.absolute(f, &qualified(p, name)))
                        .or_else(|| self.absolute(f, &format!("scala.{name}")))
                    {
                        return Some(v);
                    }
                    // A wildcard also imports packages, even if they have no
                    // package object. E.g. import a._ followed by b.Event.
                    if let Some(found) = self.wildcard_class(f, at, name) {
                        return found;
                    }
                }
            }
            let owner = self.imported_class(f, at, head)?;
            return self.absolute(f, &format!("{owner}.{tail}"));
        }
        if let Some(c) = f.classes.iter().find(|c| {
            simple(&c.name) == name
                && !c.flags.contains(Flags::LOCAL)
                && (f.text.lang == Lang::Kotlin
                    || c.name
                        .rsplit_once('.')
                        .is_none_or(|(prefix, _)| prefix == f.package_at(at)))
        }) {
            return Some(c.name.clone());
        }
        let alias = (f.text.lang == Lang::Scala && name.starts_with('$'))
            .then(|| crate::syntax::scala::decode(name))
            .flatten();
        let mut explicit = f
            .imports_at(at)
            .filter(|s| f.import_name(s) == alias.as_deref().unwrap_or(name))
            .filter_map(|s| self.imported_path(f, s.span.start, &s.path));
        if let Some(first) = explicit.next() {
            return explicit.all(|x| x == first).then_some(first);
        }
        let local = qualified(f.package_at(at), name);
        if self.contains(f, &local) {
            return Some(local);
        }
        // A wildcard import shadows pre-imported aliases. In particular
        // mutable.Map and java.util.List must not turn into immutable types.
        if let Some(found) = self.wildcard_class(f, at, name) {
            return found;
        }
        if f.text.lang == Lang::Scala {
            for pkg in f.packages_at(at).skip(1) {
                let item = qualified(pkg, name);
                if self.contains(f, &item) {
                    return Some(item);
                }
            }
            let alias = self.scala_alias(f, name);
            if alias != name && self.contains(f, alias) {
                return Some(alias.into());
            }
        }
        // The JVM also defines Byte, Long and other pre-imported names.
        // Kotlin's own declarations provide their companion members.
        if f.text.lang == Lang::Kotlin && types::mapped(Lang::Kotlin, name) != name {
            let item = format!("kotlin.{name}");
            if self.classes.contains_key(&item) && self.source(f, &item).is_some() {
                return Some(item);
            }
        }
        let mut defaults = f
            .implicit_packages()
            .iter()
            .filter_map(|pkg| self.absolute(f, &format!("{pkg}.{name}")));
        // Scala's later pre-import of scala._ shadows java.lang._.
        // Explicit and local imports were handled above.
        if f.text.lang == Lang::Scala {
            return defaults.next_back();
        }
        let Some(first) = defaults.next() else {
            return self.module_class(f, name);
        };
        defaults.all(|other| other == first).then_some(first)
    }

    pub(super) fn scala_alias<'s>(&self, f: &File, name: &'s str) -> &'s str {
        let name = if matches!(
            name,
            "scala.Seq"
                | "scala.IndexedSeq"
                | "scala.Iterable"
                | "scala.List"
                | "scala.TraversableOnce"
                | "scala.Traversable"
                | "scala.Ordering"
                | "scala.Iterator"
        ) {
            simple(name)
        } else {
            name
        };
        match name {
            "$less$colon$less" if self.languages(&f.uri).0.starts_with("2.12") => {
                "scala.Predef$$less$colon$less"
            }
            "$eq$colon$eq" if self.languages(&f.uri).0.starts_with("2.12") => {
                "scala.Predef$$eq$colon$eq"
            }
            "$less$colon$less" => "scala.$less$colon$less",
            "$eq$colon$eq" => "scala.$eq$colon$eq",
            "Seq" | "IndexedSeq" if self.languages(&f.uri).0.starts_with("2.12") => {
                if name == "Seq" {
                    "scala.collection.Seq"
                } else {
                    "scala.collection.IndexedSeq"
                }
            }
            "Traversable" | "TraversableOnce" if !self.languages(&f.uri).0.starts_with("2.12") => {
                if name == "Traversable" {
                    "scala.collection.Iterable"
                } else {
                    "scala.collection.IterableOnce"
                }
            }
            _ => types::mapped(Lang::Scala, name),
        }
    }

    pub(super) fn erased_parameter(&self, f: &File, m: &Method, ty: &str) -> String {
        if f.text.lang != Lang::Java {
            return types::erase(&self.ty(f, ty));
        }
        let mut erased = m.erased_arg(ty);
        if erased.contains('.') {
            return erased;
        }
        let name = erased.trim_end_matches("[]");
        if !m.static_()
            && f.owner(m.token).is_some_and(|c| !c.types.is_empty())
            && let Some(bounds) = self.variable_bounds(f, m.token, name)
        {
            let base = bounds
                .first()
                .map_or("java.lang.Object", |s| types::base(s));
            erased.replace_range(..name.len(), base);
            return erased;
        }
        self.ty_at(f, m.token, &erased)
    }

    // For C[X] <: View[X], selecting through C[String] must first
    // specialize the bound to View[String], then select its members.
    pub(super) fn variable_bounds(&self, f: &File, at: usize, ty: &str) -> Option<Vec<String>> {
        let name = types::base(ty);
        if name.contains('.') || types::boxed(name) != name || ty.ends_with("[]") {
            return None;
        }
        let p = f.type_variable(at, name)?;
        let mut env = types::Substitutions::new();
        if f.text.lang == Lang::Scala && f.text.word(p.token + 1) == "[" {
            for (key, arg) in f.type_formals(p.token).zip(types::arguments(ty)) {
                if key != "_" {
                    env.insert(key.into(), arg.into());
                }
            }
        }
        Some(
            p.bounds
                .iter()
                .map(|b| {
                    let t = self.ty_at(f, p.token, b);
                    if env.is_empty() {
                        t
                    } else {
                        types::replace(&t, &env)
                    }
                })
                .collect(),
        )
    }

    pub(super) fn parameters(&self, f: &File, owner: &str) -> Vec<TypeParam> {
        if let Some((_, src, _)) = self.source(f, owner) {
            return src
                .classes
                .iter()
                .find(|c| c.name == owner && !c.flags.contains(Flags::OBJECT))
                .map(|c| c.types.clone())
                .unwrap_or_default();
        }
        self.classfile(f, owner)
            .map_or_else(Vec::new, |c| c.parameters(f.text.lang).to_vec())
    }
    fn classfile(&self, f: &File, owner: &str) -> Option<Arc<crate::binary::BinaryClass>> {
        let libs = self.libraries(f);
        libs.declared(owner).or_else(|| {
            if f.text.lang != Lang::Java {
                libs.intrinsic(owner)
            } else {
                None
            }
        })
    }
    pub(super) fn parents(&self, f: &File, ty: &str) -> Vec<String> {
        self.direct_parents(f, ty, false)
    }
    fn direct_parents(&self, f: &File, ty: &str, members: bool) -> Vec<String> {
        let name = types::base(ty);
        if let Some((_, src, _)) = self.source(f, name) {
            if src.text.lang == Lang::Scala
                && simple(name).starts_with("$anonymous")
                && ty.len() > name.len()
            {
                return types::arguments(ty)
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            }
            let mut list = vec![];
            let instance = members
                && src.text.lang == Lang::Scala
                && src
                    .classes
                    .iter()
                    .any(|c| c.name == name && !c.flags.contains(Flags::OBJECT));
            for c in src
                .classes
                .iter()
                .filter(|c| c.name == name && !(instance && c.flags.contains(Flags::OBJECT)))
            {
                let env = types::bind(&c.types, ty);
                if c.flags.contains(Flags::ENUM) && src.text.lang != Lang::Scala {
                    list.push(format!("java.lang.Enum<{name}>"));
                } else if c.flags.contains(Flags::ANNOTATION) {
                    list.push("java.lang.annotation.Annotation".into());
                }
                for t in &c.parents {
                    list.push(types::replace(
                        &self.scoped_ty(src, c.token, &c.name, t),
                        &env,
                    ));
                }
            }
            if list.is_empty() && name != "java.lang.Object" {
                list.push("java.lang.Object".into())
            }
            return list;
        }
        if let Some(c) = self.libraries(f).declared(name) {
            let env = types::bind(c.parameters(f.text.lang), ty);
            return c
                .supertypes(f.text.lang)
                .iter()
                .map(|t| types::replace(t, &env))
                .collect();
        }
        vec![]
    }
    pub(super) fn supertype(&self, f: &File, ty: &str, parent: &str) -> Option<String> {
        if types::base(ty) == parent {
            return Some(ty.into());
        }
        self.ancestors(f, ty, parent)
            .iter()
            .find(|t| types::base(t) == parent)
            .cloned()
    }
    /// Share the same instantiated parents for subtype tests and Scala
    /// companion search. Only complete traversals can enter the cache.
    pub(super) fn ancestors(&self, f: &File, ty: &str, stop: &str) -> Arc<Vec<String>> {
        let cached = f.text.lang != Lang::Java
            && ty.len() <= 1024
            && self
                .files
                .get(&f.uri)
                .is_some_and(|s| std::ptr::eq(s.as_ref(), f));
        let cache = self
            .ancestry
            .get_or_init(|| std::sync::Mutex::new(lru::LruCache::new(1024.try_into().unwrap())));
        let key = (std::ptr::from_ref(f) as usize, ty.to_owned());
        if cached
            && let Ok(mut c) = cache.lock()
            && let Some(entries) = c.get(&key)
        {
            return entries.clone();
        }
        let mut seen = HashSet::from([types::base(ty).to_owned()]);
        let mut all = vec![];
        let mut bytes = 0;
        let mut i = 0;
        loop {
            let item = if i == 0 {
                ty
            } else {
                String::as_str(&all[i - 1])
            };
            for p in self.parents(f, item) {
                if !seen.insert(types::base(&p).to_owned()) {
                    continue;
                }
                if (!cached || bytes > 8192) && types::base(&p) == stop {
                    return Arc::new(vec![p]);
                }
                if seen.len() > 128 {
                    return Arc::new(all);
                }
                bytes += p.len() + std::mem::size_of::<String>();
                if p.len() <= 16384 {
                    all.push(p)
                }
            }
            if i >= all.len() {
                break;
            }
            i += 1;
        }
        let all = Arc::new(all);
        if cached
            && bytes <= 8192
            && let Ok(mut c) = cache.lock()
        {
            c.put(key, all.clone());
        }
        all
    }
    // Kotlin's common declaration and its JVM implementation are one
    // API. Match the signature as well as the name to preserve overloads.
    pub(super) fn platform_peer(&self, src: &File, m: &Method) -> Option<(&File, usize)> {
        let flags = if m.flags.contains(Flags::ACTUAL) {
            Flags::EXPECT
        } else {
            Flags::ACTUAL
        };
        let same = |other: &File, n: &Method| {
            other.pkg == src.pkg
                && n.flags.contains(flags)
                && m.field() == n.field()
                && n.origin == m.origin
                && n.name == m.name
                && n.receiver.is_some() == m.receiver.is_some()
                && n.args.len() == m.args.len()
                && n.types.len() == m.types.len()
                && (self.visible(src, &other.uri) || self.visible(other, &src.uri))
                && m.receiver
                    .iter()
                    .chain(&m.args)
                    .zip(n.receiver.iter().chain(&n.args))
                    .all(|(a, b)| {
                        a == b
                            || types::nullable(a) == types::nullable(b)
                                && self.ty(src, a) == self.ty(other, b)
                    })
        };
        if m.static_() {
            unique(
                self.exported(src, Some(&m.name))
                    .filter_map(|(other, n)| same(other, n).then_some((other, n.token))),
            )
        } else {
            unique(
                self.classes
                    .get(&m.owner)?
                    .iter()
                    .flat_map(|(other, _)| {
                        let other = other.as_ref();
                        other.methods.iter().map(move |n| (other, n))
                    })
                    .filter_map(|(other, n)| {
                        (n.owner == m.owner && same(other, n)).then_some((other, n.token))
                    }),
            )
        }
    }
    pub(super) fn accessible(&self, f: &File, at: usize, src: Option<&File>, m: &Method) -> bool {
        if f.text.lang == Lang::Kotlin && m.flags.contains(Flags::KOTLIN_HIDDEN) {
            return false;
        }
        // Use the common API for calls, but keep the implementation
        // available to expand actual type aliases and index JVM facades.
        if f.kotlin_common()
            && src.is_some_and(|s| s.uri.contains("/jvmMain/") || s.uri.contains("/jvmTest/"))
        {
            return false;
        }
        if m.flags.contains(Flags::EXPECT)
            && !f.kotlin_common()
            && let Some(src) = src
            && let Some((peer, _)) = self.platform_peer(src, m)
            && self.visible(f, &peer.uri)
        {
            return false;
        }
        if m.flags.contains(Flags::QUALIFIED) {
            // Qualified Scala access becomes public at the JVM boundary.
            if f.text.lang != Lang::Scala {
                return true;
            }
            let boundary = m.owner.get(..usize::from(m.within)).unwrap_or_default();
            if crate::syntax::scala::encloses(f.owner(at).map_or(&f.pkg, |c| &c.name), boundary) {
                return true;
            }
            return m.flags.contains(Flags::PROTECTED)
                && f.owner(at)
                    .is_some_and(|c| self.supertype(f, &c.name, &m.owner).is_some());
        }
        if m.flags.contains(Flags::PUBLIC) {
            return true;
        }
        let caller = f.owner(at);
        let same = caller.is_some_and(|c| c.name == m.owner);
        if same {
            return true;
        }
        if m.flags.contains(Flags::PRIVATE) {
            if f.text.lang == Lang::Kotlin
                && f.text.word(at.wrapping_sub(1)) == ")"
                && let Some(open) = f.pair(at - 1)
                && f.text.word(open.wrapping_sub(1)) == "Suppress"
                && f.text.word(open.wrapping_sub(2)) == "@"
                && (open + 1..at - 1)
                    .any(|j| f.text.word(j).trim_matches('"') == "INVISIBLE_MEMBER")
            {
                return true;
            }
            return src.is_some_and(|s| {
                s.uri == f.uri
                    && (m.flags.contains(Flags::CTOR)
                        && s.text.lang == Lang::Kotlin
                        && s.classes.iter().any(|c| {
                            c.token == m.token
                                && c.flags.contains(Flags::PRIVATE)
                                && c.name == crate::syntax::qualified(&s.pkg, simple(&m.owner))
                        })
                        && !(m.token + 1..m.span.end).any(|j| s.text.word(j) == "private")
                        || s.classes
                            .iter()
                            .any(|c| c.flags.contains(Flags::FACADE) && c.name == m.owner)
                        || caller.is_some_and(|c| {
                            let outer = |s: &str| {
                                s.strip_prefix(&f.pkg)
                                    .unwrap_or(s)
                                    .trim_start_matches('.')
                                    .split('.')
                                    .next()
                                    .unwrap_or("")
                                    .to_string()
                            };
                            outer(&c.name) == outer(&m.owner)
                        }))
            });
        }
        if m.flags.contains(Flags::INTERNAL) {
            return f.text.lang != Lang::Kotlin
                || src.is_some_and(|s| {
                    self.target(&s.uri).map(|t| &t.set.dir)
                        == self.target(&f.uri).map(|t| &t.set.dir)
                });
        }
        if m.flags.contains(Flags::PROTECTED)
            && f.text.lang == Lang::Scala
            && (m.flags.contains(Flags::SCALA) || src.is_some_and(|s| s.text.lang == Lang::Scala))
        {
            return f
                .classes
                .iter()
                .rev()
                .filter(|c| c.body.contains(&at))
                .any(|c| {
                    self.supertype(f, &c.name, &m.owner).is_some()
                        || f.self_requirements(at, &c.name, true)
                            .is_some_and(|(tok, bounds)| {
                                bounds.iter().any(|b| {
                                    self.supertype(f, &self.ty_at(f, tok, b), &m.owner)
                                        .is_some()
                                })
                            })
                });
        }
        let pkg = m.package(src);
        let protected = m.flags.contains(Flags::PROTECTED);
        let kotlin = f.text.lang == Lang::Kotlin
            && (src.is_some_and(|s| s.text.lang == Lang::Kotlin)
                || m.flags.contains(Flags::KOTLIN));
        f.pkg == pkg && !(protected && kotlin)
            || protected
                && f.classes
                    .iter()
                    .rev()
                    .filter(|c| c.body.contains(&at))
                    .any(|c| self.supertype(f, &c.name, &m.owner).is_some())
    }
    fn exposed(&self, f: &File, src: &File, m: &Method) -> bool {
        match (f.text.lang, src.text.lang) {
            (Lang::Java, _) => src.java_member(m),
            (Lang::Kotlin, Lang::Kotlin) => {
                matches!(m.origin, Origin::Declared | Origin::Generated)
            }
            (Lang::Scala, Lang::Scala) => m.origin != Origin::Getter && m.origin != Origin::Setter,
            (_, Lang::Java) => !m.flags.contains(Flags::PROPERTY),
            (_, Lang::Kotlin) => src.java_member(m),
            (_, Lang::Scala) => src.java_member(m),
        }
    }

    /// Reading a projected receiver in Kotlin or Scala may need its
    /// declared upper bound, even after substituting the receiver.
    fn projected_member(
        &self,
        lang: Lang,
        raw: &Method,
        ty: &str,
        source: Option<&File>,
        params: &[TypeParam],
        env: &types::Substitutions,
    ) -> Method {
        let mut m = raw.specialize(env);
        let name = types::base(ty);
        let collection = name.starts_with("java.util.");
        if !env.is_empty() && env.values().any(|t| t.starts_with('?')) {
            let (params_now, ret) = m.signature();
            let read = types::captured_read(lang, raw.signature().1, params, env, |p, bound| {
                source.map_or_else(|| bound.to_owned(), |src| self.ty_at(src, p.token, bound))
            });
            if lang == Lang::Scala {
                if let Some(t) = read {
                    m.generic = Some((params_now.to_vec(), t))
                }
                return m;
            }
            let read = match read.as_deref().unwrap_or(ret) {
                "java.lang.Object" if collection && ret == "?" => "java.lang.Object?",
                "?" if collection => "java.lang.Object?",
                "java.util.Iterator<?>" if collection => "java.util.Iterator<java.lang.Object?>",
                s => s,
            };
            // Only bottom can be passed to a captured star. The erased
            // declaration still governs overload identity.
            if read != ret || params_now.iter().any(|v| v == "?") {
                let args = params_now
                    .iter()
                    .map(|t| {
                        if t == "?" {
                            "kotlin.Nothing".into()
                        } else {
                            t.clone()
                        }
                    })
                    .collect();
                m.generic = Some((args, read.into()));
            }
        }
        if lang == Lang::Scala {
            return m;
        }
        if m.field()
            && env.contains_key(&m.result)
            && let Some((_, ty)) = &mut m.generic
        {
            let item = calls::value(Lang::Kotlin, ty);
            if item != ty {
                *ty = item.into();
            }
        }
        if name == "java.lang.Throwable" && matches!(m.name.as_str(), "getMessage" | "getCause") {
            m.flags |= Flags::NULLABLE;
        }
        if collection && name.ends_with("Map") {
            if let Some(key) = m.collection_property()
                && let Some((k, v)) = types::map_parts(ty)
            {
                let result = match key {
                    "keys" => format!("java.util.Set<{k}>"),
                    "values" => format!("java.util.Collection<{v}>"),
                    _ => format!("java.util.Set<java.util.Map$Entry<{k}, {v}>>"),
                };
                m.generic = Some((vec![], result));
            }
            // Map.get is erased to Object. Kotlin reads K and returns V?.
            if m.name == "get"
                && m.args == ["java.lang.Object"]
                && let [key, value] = types::arguments(ty).as_slice()
            {
                m.generic = Some((vec![(*key).into()], (*value).into()));
                m.flags |= Flags::NULLABLE;
            }
            if matches!(m.name.as_str(), "put" | "putIfAbsent" | "replace") && m.args.len() == 2
                || m.name == "remove" && m.args.len() == 1
            {
                m.flags |= Flags::NULLABLE;
            }
        }
        m
    }

    pub(super) fn members<'a>(
        &'a self,
        f: &File,
        at: usize,
        site: &Site,
        implicit: bool,
        ctors: bool,
    ) -> Vec<Member<'a>> {
        self.select_members(f, at, site, implicit, ctors, None)
    }

    pub(super) fn select_members<'a>(
        &'a self,
        f: &File,
        at: usize,
        site: &Site,
        implicit: bool,
        ctors: bool,
        wanted: Option<&str>,
    ) -> Vec<Member<'a>> {
        let (primary, extra) = if f.text.lang == Lang::Kotlin
            && let Some((a, '&', b)) = types::compound(&site.ty)
        {
            (a, Some(b))
        } else {
            (site.ty.as_str(), None)
        };
        let mut out = vec![];
        let mut seen = HashSet::new();
        let mut signatures = std::collections::HashMap::<u64, usize>::new();
        let mut pending = VecDeque::from([if f.text.lang == Lang::Kotlin {
            types::boxed(primary.trim_end_matches('?')).to_owned()
        } else {
            site.ty.clone()
        }]);
        let mut array = None;
        if f.text.lang == Lang::Kotlin && !site.static_ {
            let value = primary.trim_end_matches('?');
            if let Some(item) = value.strip_suffix("[]") {
                let owner = types::kotlin_primitive(item)
                    .map_or_else(|| format!("kotlin.Array<{item}>"), |v| format!("{v}Array"));
                if self.libraries(f).intrinsic(types::base(&owner)).is_some()
                    || self.classes.contains_key(types::base(&owner))
                {
                    array = Some(owner);
                }
            } else if let Some(primitive) =
                types::kotlin_primitive(calls::value(Lang::Kotlin, value))
            {
                pending.push_front(primitive.into());
            } else if matches!(value, "java.lang.String" | "java.lang.CharSequence") {
                pending.push_back(value.replacen("java.lang.", "kotlin.", 1));
            }
        }
        if f.text.lang == Lang::Scala && !site.static_ {
            if !ctors
                && let Some((token, required)) =
                    f.self_requirements(at, types::base(&site.ty), implicit)
            {
                pending.extend(required.iter().map(|t| self.ty_at(f, token, t)));
            }
            if let Some(item) = site.ty.strip_suffix("[]")
                && self.contains(f, "scala.Array")
            {
                array = Some(format!(
                    "scala.Array<{}>",
                    types::argument(Lang::Scala, item)
                ));
            } else if types::boxed(&site.ty) != site.ty && site.ty != "void" {
                pending.push_front(types::argument(Lang::Scala, &site.ty).into());
                pending.push_back(types::boxed(&site.ty).into());
            }
        }
        if let Some(owner) = array {
            pending = VecDeque::from([owner, "java.lang.Object".into()]);
        } else if primary.ends_with("[]") && !site.static_ {
            let name = if f.text.lang == Lang::Kotlin {
                "size"
            } else {
                "length"
            };
            out.push(Member::intrinsic(&site.ty, name, "int", Flags::FIELD));
            if f.text.lang == Lang::Kotlin {
                let item = primary.strip_suffix("[]").unwrap_or("?");
                for (name, args, ret) in [
                    ("get", vec!["int".into()], item),
                    ("set", vec!["int".into(), item.into()], "void"),
                    ("isEmpty", vec![], "boolean"),
                    ("isNotEmpty", vec![], "boolean"),
                ] {
                    if wanted.is_none_or(|key| key == name) {
                        out.push(Member {
                            source: None,
                            m: Method {
                                flags: Flags::PUBLIC | Flags::KOTLIN | Flags::OPERATOR,
                                name: name.into(),
                                owner: site.ty.clone(),
                                args,
                                result: ret.into(),
                                ..Default::default()
                            },
                        })
                    }
                }
            }
            pending = VecDeque::from(["java.lang.Object".into()]);
        }
        if let Some(extra) = extra {
            pending.push_back(extra.to_owned());
        }
        if f.text.lang == Lang::Scala && !ctors {
            let mut add = |owner: &str| {
                // A Scala object is a value. A Java static qualifier is
                // not, even when it declares a method named eq or ne.
                if site.static_
                    && !implicit
                    && self.source(f, primary).map_or_else(
                        || self.libraries(f).scala_module(primary).is_none(),
                        |(_, src, _)| {
                            !src.classes
                                .iter()
                                .any(|c| c.name == primary && c.flags.contains(Flags::OBJECT))
                        },
                    )
                {
                    return;
                }
                if wanted.is_some_and(|n| !matches!(n, "==" | "!="))
                    && !implicit
                    && !site.static_
                    && owner == "scala.Any"
                {
                    pending.clear();
                }
                pending.push_back(owner.into())
            };
            if wanted
                .is_none_or(|k| matches!(k, "isInstanceOf" | "asInstanceOf" | "##" | "==" | "!="))
            {
                add("scala.Any")
            }
            if types::boxed(&site.ty) == site.ty
                && wanted.is_none_or(|k| matches!(k, "eq" | "ne" | "synchronized"))
            {
                add("scala.AnyRef")
            }
        }
        let scala = f.text.lang == Lang::Scala;
        let mut splits = 0;
        while let Some(ty) = pending.pop_front() {
            // Scala 2 writes an intersection as A with B, Scala 3 as A & B.
            // Both sides contribute members with their own type arguments.
            if scala
                && splits < 128
                && ty.len() <= 16 * 1024
                && let Some((a, '&', b)) = types::compound(&ty)
            {
                splits += 1;
                pending.push_front(a.into());
                pending.push_front(b.into());
                continue;
            }
            // Visit the Kotlin declaration before its mapped JVM class,
            // including interfaces reached through a type-parameter bound.
            if f.text.lang == Lang::Kotlin && !site.static_ && !ctors {
                let mapped = match ty.as_str() {
                    "java.lang.String" => "kotlin.String",
                    "java.lang.CharSequence" => "kotlin.CharSequence",
                    "java.lang.Object" => "kotlin.Any",
                    "java.lang.Throwable" => "kotlin.Throwable",
                    v if v.starts_with("java.lang.Enum<") => "kotlin.Enum",
                    "java.lang.StringBuilder" if f.kotlin_common() => "kotlin.text.StringBuilder",
                    "java.lang.Appendable" if f.kotlin_common() => "kotlin.text.Appendable",
                    _ => "",
                };
                if !mapped.is_empty()
                    && !seen.contains(mapped)
                    && self.classes.contains_key(mapped)
                    && seen.len() < 128
                {
                    pending.push_front(ty);
                    pending.push_front(mapped.into());
                    continue;
                }
            }
            let name = types::base(&ty);
            if name.is_empty()
                || ty.len() > 16 * 1024
                || !seen.insert(name.to_owned())
                || seen.len() > 128
            {
                continue;
            }
            if !site.static_
                && f.text.lang != Lang::Java
                && let Some(bounds) = self.variable_bounds(f, at, &ty)
            {
                if bounds.is_empty() {
                    pending.push_front("java.lang.Object".into());
                }
                for b in bounds {
                    pending.push_front(b);
                }
                continue;
            }
            let inherited = ty != primary;
            let sources = self.sources(f, name);
            let source = sources.as_ref().map(|s| s.primary);
            let mut binary = None;
            let (params, flags, ms) = if let Some(src) = source {
                let Some(c) = src
                    .classes
                    .iter()
                    .filter(|c| c.name == name)
                    .min_by_key(|c| c.flags.contains(Flags::OBJECT))
                else {
                    continue;
                };
                (c.types.as_slice(), c.flags, src.methods.as_slice())
            } else if let Some(c) = self.classfile(f, name) {
                let bin = binary.insert(c);
                (bin.parameters(f.text.lang), bin.flags, bin.api(f.text.lang))
            } else {
                // Tuple element types are present in the expression even
                // while the first build import is still fetching scala-library.
                if scala
                    && !ctors
                    && !site.static_
                    && let Some(n) = name.strip_prefix("scala.Tuple")
                    && let Ok(arity @ 1..=22) = n.parse::<usize>()
                {
                    let args = types::arguments(&ty);
                    if args.len() == arity {
                        for (i, t) in args.into_iter().enumerate() {
                            let key = format!("_{}", i + 1);
                            if wanted.is_none_or(|s| s == key) {
                                out.push(Member::intrinsic(name, &key, t, Flags::SCALA));
                            }
                        }
                    }
                }
                continue;
            };
            let env = types::bind(params, &ty);
            let parts = sources
                .into_iter()
                .flat_map(|s| s.parts)
                .flat_map(|src| src.methods.iter().map(move |m| (Some(src), m)));
            for (source, m) in ms.iter().map(|m| (source, m)).chain(parts) {
                if let Some(key) = wanted
                    && scala
                    && m.name != key
                    && m.alias.as_deref() != Some(key)
                    && !m.flags.contains(Flags::INTERNAL)
                {
                    continue;
                }
                // Keep one spelling of the Kotlin length property when
                // Kotlin and java.lang declarations are both present.
                if m.name == "length"
                    && f.text.lang == Lang::Kotlin
                    && out.iter().any(|x| x.m.name == "length")
                {
                    continue;
                }
                if name == "java.lang.Throwable"
                    && f.text.lang == Lang::Kotlin
                    && matches!(m.name.as_str(), "getMessage" | "getCause")
                    && out.iter().any(|x| {
                        x.m.owner == "kotlin.Throwable"
                            && x.m.name
                                == if m.name == "getMessage" {
                                    "message"
                                } else {
                                    "cause"
                                }
                    })
                {
                    continue;
                }
                if m.owner != name
                    || ctors != m.flags.contains(Flags::CTOR)
                    || m.flags.contains(Flags::PREVIEW)
                        && f.text.lang == Lang::Java
                        && !self.preview_enabled(&f.uri)
                    || m.receiver.is_some() && source.is_some()
                    || m.flags.contains(Flags::LOCAL)
                    || m.flags.contains(Flags::EXPECT) && f.text.lang != Lang::Kotlin
                {
                    continue;
                }
                // Discard unrelated names before accessibility checks, generic
                // substitution and inherited JVM signature comparisons.
                let jvm_name = source
                    .filter(|_| f.text.lang != Lang::Kotlin && m.flags.contains(Flags::INTERNAL))
                    .map(|src| self.jvm_name(src, m));
                if let Some(key) = wanted
                    && (!scala || jvm_name.is_some())
                    && jvm_name.as_deref().unwrap_or(&m.name) != key
                    && m.alias.as_deref() != Some(key)
                    && !(f.text.lang == Lang::Kotlin
                        && (m.name.starts_with("get")
                            || m.name.starts_with("set")
                            || key == "removeAt" && m.remove_at()
                            || m.collection_property() == Some(key)))
                {
                    continue;
                }
                // @varargs forwarders are a Java-only view of Scala's
                // repeated parameter. They must not compete with its original.
                if scala
                    && m.flags.contains(Flags::SCALA | Flags::VARARGS)
                    && ms.iter().any(|src| {
                        src.name == m.name
                            && src.args.len() == m.args.len()
                            && src
                                .params
                                .last()
                                .is_some_and(|p| p.passing == crate::syntax::Passing::Repeated)
                    })
                {
                    continue;
                }
                if inherited
                    && !flags.contains(Flags::COMPANION)
                    && (m.flags.contains(Flags::PRIVATE)
                        || m.static_() && !m.field() && flags.contains(Flags::INTERFACE))
                {
                    continue;
                }
                let object = flags.contains(Flags::OBJECT) && f.text.lang == Lang::Kotlin
                    || scala && site.static_ && inherited;
                if !ctors
                    && !implicit
                    && (site.static_ && !object && !m.static_()
                        || !site.static_ && m.static_() && f.text.lang != Lang::Java)
                {
                    continue;
                }
                if source.is_some_and(|src| !self.exposed(f, src, m))
                    || !self.accessible(f, at, source, m)
                {
                    continue;
                }
                let mut m = if f.text.lang == Lang::Kotlin || scala && ty.contains('?') {
                    self.projected_member(f.text.lang, m, &ty, source, params, &env)
                } else {
                    m.specialize(&env)
                };
                if let Some(name) = jvm_name {
                    m.name = name.into_owned()
                }
                // Binary methods include the extension receiver in their JVM arguments.
                m.receiver = None;
                let returns_this = scala && m.signature().1 == "this.type";
                if returns_this {
                    m.flags
                        .set(Flags::SINGLETON_RESULT, site.static_ || m.static_());
                    m.generic = Some((m.signature().0.to_vec(), site.ty.clone()));
                }
                if let Some(src) = source
                    && (!env.is_empty() || inherited)
                {
                    let (args, r) = m.signature();
                    let ty = |v: &str| {
                        let mut t = self.scoped_ty(src, m.token, name, v);
                        if src.text.lang == Lang::Kotlin
                            && !env.is_empty()
                            && types::base(&t)
                                .strip_prefix(name)
                                .is_some_and(|s| s.starts_with('.'))
                        {
                            t = types::replace(&t, &env);
                        }
                        if f.text.lang == Lang::Kotlin && types::nullable(v) && !t.ends_with('?') {
                            t.push('?');
                        }
                        t
                    };
                    m.generic = Some((args.iter().map(|v| ty(v)).collect(), ty(r)));
                }
                let key = m.dispatch_key(f.text.lang, |ty| {
                    if let Some(src) = source
                        && src.text.lang == Lang::Java
                    {
                        return self.erased_parameter(src, &m, ty);
                    }
                    if source.is_none() && !m.flags.intersects(Flags::KOTLIN | Flags::SCALA) {
                        return m.erased_arg(ty);
                    }
                    let erased = types::erase(ty);
                    if let Some(src) = source
                        && !erased.contains('.')
                    {
                        self.ty_at(src, m.token, &erased)
                    } else {
                        erased
                    }
                });
                // Scala permits overloads such as IterableOps.map and
                // MapOps.map with different generic argument shapes. Their
                // erased parameters collide but the JVM results differ.
                let key = if scala
                    && !m.types.is_empty()
                    && let Some(&j) = signatures.get(&key)
                    && let old = &out[j].m
                    && old.result != m.result
                    && !old.types.is_empty()
                    && old.signature().0.iter().zip(m.signature().0).any(|(a, b)| {
                        a.bytes().filter(|c| *c == b'<').count()
                            != b.bytes().filter(|c| *c == b'<').count()
                    }) {
                    crate::cache::hash((key, &m.result))
                } else {
                    key
                };
                if let Some(&j) = signatures.get(&key) {
                    if f.text.lang == Lang::Kotlin
                        && name == "kotlin.Any"
                        && out[j].source.is_none()
                        && out[j].m.owner.starts_with("java.")
                    {
                        out[j] = Member { source, m };
                    } else if f.text.lang == Lang::Kotlin
                        && out[j].lang() == Lang::Kotlin
                        && source.is_none_or(|s| s.text.lang == Lang::Java)
                        && !m.flags.intersects(Flags::KOTLIN | Flags::SCALA)
                    {
                        // An override keeps the synthetic property of its Java accessor.
                        out[j].m.kotlin.java_property = true;
                    } else if scala {
                        let old = &mut out[j];
                        if old.m.flags.contains(Flags::ABSTRACT)
                            && !m.flags.contains(Flags::ABSTRACT)
                            // A right-hand mixin can lead to a shared base
                            // before we have visited its override on the left.
                            || inherited && !m.flags.contains(Flags::ABSTRACT)
                                && old.m.owner != m.owner && old.m.owner != types::base(primary)
                                && (old.source.is_some() || old.m.scala_declared && m.scala_declared)
                                && self.supertype(f, &ty, &old.m.owner).is_some()
                            || inherited && !m.flags.contains(Flags::ABSTRACT)
                                && old.source.is_none() && old.m.flags.contains(Flags::SCALA)
                                && !old.m.scala_declared && m.scala_declared
                            || old.m.field() && old.m.owner == m.owner && !m.field()
                            || old.source.is_none()
                                && (returns_this && old.m.flags.contains(Flags::SCALA)
                                    || m.scala_params() && !old.m.scala_params()
                                    // Scala 2 emits Object-returning forwarders even for
                                    // a concrete instantiation of a generic trait.
                                    || old.m.flags.contains(Flags::SCALA)
                                        && old.m.signature().1=="java.lang.Object"
                                        && m.generic.is_some()
                                        && m.signature().1!="java.lang.Object"
                                    || m.signature().1.contains('<')
                                        && (types::base(m.signature().1) == old.m.signature().1
                                            || old.m.signature().1 == "java.lang.Object"
                                            || types::base(m.signature().1)
                                                == types::base(old.m.signature().1)
                                                && old
                                                    .m
                                                    .signature()
                                                    .1
                                                    .contains("java.lang.Object")
                                                && !m.signature().1.contains("java.lang.Object")))
                        {
                            m.inherit_params(&old.m);
                            *old = Member { source, m };
                        } else {
                            old.m.inherit_params(&m);
                        }
                    }
                } else {
                    signatures.insert(key, out.len());
                    out.push(Member { source, m });
                }
            }
            if ctors {
                break;
            }
            if scala
                && !inherited
                && let Some(src) = source
                && (site.static_
                    || implicit
                        && f.classes.iter().any(|c| {
                            c.name == name
                                && c.flags.contains(Flags::OBJECT)
                                && c.span.contains(&at)
                        }))
            {
                // Methods in a companion and in its class have the same owner.
                // Only the object's parents contribute singleton members.
                for c in src
                    .classes
                    .iter()
                    .filter(|c| c.name == name && c.flags.contains(Flags::OBJECT))
                {
                    for p in &c.parents {
                        let parent = if types::base(p) == simple(name)
                            && src
                                .classes
                                .iter()
                                .any(|d| d.name == name && !d.flags.contains(Flags::OBJECT))
                        {
                            self.ty_at(src, c.token, &p.replacen(simple(name), name, 1))
                        } else {
                            self.scoped_ty(src, c.token, name, p)
                        };
                        // The companion may directly extend its class. Their
                        // names coincide but their member sets are disjoint.
                        if types::base(&parent) == name {
                            let instance = Site::instance(parent);
                            for item in self.select_members(f, at, &instance, false, false, wanted)
                            {
                                let key = item.m.dispatch_key(Lang::Scala, types::erase);
                                if !item.m.flags.contains(Flags::PRIVATE)
                                    && !signatures.contains_key(&key)
                                {
                                    signatures.insert(key, out.len());
                                    out.push(item);
                                }
                            }
                        } else {
                            pending.push_front(parent);
                        }
                    }
                }
                continue;
            }
            if scala && site.static_ && !inherited && flags.contains(Flags::SCALA) {
                if let Some(module) = self.libraries(f).scala_module(name) {
                    for mut item in
                        self.select_members(f, at, &Site::instance(module), false, false, wanted)
                    {
                        if item.m.owner == "java.lang.Object"
                            || !item.m.flags.contains(Flags::PUBLIC)
                        {
                            continue;
                        }
                        let key = item.m.dispatch_key(f.text.lang, types::erase);
                        if let Some(&j) = signatures.get(&key) {
                            let old = &mut out[j].m;
                            // Mirror classes also contain static forwarders
                            // for methods inherited by the singleton.
                            if !old.scala_declared
                                && item.m.scala_declared
                                && item.m.owner.trim_end_matches('$') != name
                            {
                                item.m.flags |= Flags::STATIC;
                                item.m.inherit_params(old);
                                out[j] = item;
                                continue;
                            }
                            old.inherit_params(&item.m);
                            if old.types.is_empty() && !item.m.types.is_empty()
                                || !old.signature().1.contains('<')
                                    && item.m.signature().1.contains('<')
                            {
                                // Some Scala static forwarders erase the entire
                                // generic signature. The module has the arguments,
                                // the forwarder may already have the array result.
                                let (args, ret) = item.m.signature();
                                let prior = old.signature().1;
                                let ret = if ret.starts_with("java.lang.Object")
                                    && prior.ends_with("[]")
                                {
                                    prior
                                } else {
                                    ret
                                };
                                old.generic = Some((args.to_vec(), ret.into()));
                                old.types = item.m.types;
                            }
                        } else {
                            item.m.flags |= Flags::STATIC;
                            signatures.insert(key, out.len());
                            out.push(item);
                        }
                    }
                }
                continue;
            }
            if (site.static_ || implicit)
                && f.text.lang == Lang::Kotlin
                && let Some(src) = source
            {
                pending.extend(
                    src.classes
                        .iter()
                        .filter(|c| {
                            c.flags.contains(Flags::COMPANION)
                                && c.name.rsplit_once('.').is_some_and(|p| p.0 == name)
                        })
                        .map(|c| c.name.clone()),
                )
            }
            // The rightmost Scala mixin wins. Reuse the same class and
            // substitutions already selected for this member lookup.
            let mut enqueue = |p: String| {
                if scala {
                    pending.push_front(p)
                } else {
                    pending.push_back(p)
                }
            };
            if let Some(bin) = binary {
                for p in bin.supertypes(f.text.lang) {
                    enqueue(types::replace(p, &env))
                }
            } else {
                self.direct_parents(f, &ty, true)
                    .into_iter()
                    .for_each(enqueue);
            }
        }
        if f.text.lang == Lang::Kotlin && wanted.is_none_or(|s| s.starts_with("is")) {
            for j in 0..out.len() {
                let m = &out[j].m;
                if m.args == ["boolean"]
                    && m.result == "void"
                    && let Some(suffix) = m.name.strip_prefix("set")
                {
                    let pair = out.iter().any(|g| {
                        g.m.name.strip_prefix("is") == Some(suffix)
                            && g.m.args.is_empty()
                            && g.m.result == "boolean"
                            && !g.m.static_()
                    });
                    out[j].m.kotlin.java_is_setter = pair;
                }
            }
        }
        if f.text.lang == Lang::Scala
            && wanted.is_none_or(|key| key == "apply")
            && out.iter().any(|m| {
                m.m.name == "apply" && m.m.args.len() == 1 && m.m.owner != "scala.Function1"
            })
        {
            // The erased Function1 bridge must not accept a wrong index or key.
            out.retain(|m| m.m.name != "apply" || m.m.owner != "scala.Function1");
        }
        out
    }
}

#[test]
fn import_memo_isolated_by_file_and_topology() {
    fn insert(w: &mut World, path: &str, body: &str) {
        let text = crate::text::Text::new(body.into(), Lang::Scala);
        w.insert(Arc::new(File::parse(path, text, Some(1))));
    }
    let mut w = World::default();
    insert(&mut w, "use", "import a._\nclass Use");
    let caller = w.files["use"].clone();
    assert_eq!(w.class_name(&caller, "Target"), None);
    let stale = w.clone();
    insert(&mut w, "a", "package a\nclass Target");
    assert_eq!(w.class_name(&caller, "Target").as_deref(), Some("a.Target"));
    assert_eq!(stale.class_name(&caller, "Target"), None);
    insert(&mut w, "b", "package b\nclass Target");
    assert_eq!(w.class_name(&caller, "Target").as_deref(), Some("a.Target"));
    let other = w.clone();
    insert(&mut w, "use", "import b._\nclass Use");
    assert_eq!(
        w.class_name(&w.files["use"], "Target").as_deref(),
        Some("b.Target")
    );
    assert_eq!(
        other.class_name(&caller, "Target").as_deref(),
        Some("a.Target")
    );
    w.remove("b");
    assert_eq!(w.class_name(&w.files["use"], "Target"), None);
}
