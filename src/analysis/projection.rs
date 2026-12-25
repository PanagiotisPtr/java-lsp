//! Java-facing declarations for live Kotlin and Scala sources. The compiler
//! sees signatures only. Every generated identifier maps to a source token.
use super::*;
use crate::{
    syntax::{Class, Flags, Origin, TypeParam},
    types,
};
use std::fmt::Write;

use types::{boxed, mapped};
impl File {
    pub(super) fn java_member(&self, m: &Method) -> bool {
        if m.flags
            .intersects(Flags::LOCAL | Flags::SCALA_ONLY | Flags::EXPECT)
        {
            return false;
        }
        if self.text.lang == Lang::Kotlin
            && m.flags.contains(Flags::CTOR)
            && self
                .owner(m.token)
                .is_some_and(|c| c.flags.contains(Flags::ANNOTATION))
        {
            return false;
        }
        if self.text.lang == Lang::Kotlin
            && self
                .annotation(m.span.start, m.token, "JvmSynthetic")
                .is_some()
        {
            return false;
        }
        if m.flags.contains(Flags::PROPERTY) {
            return self.text.lang == Lang::Kotlin
                && (self.annotation(m.span.start, m.token, "JvmField").is_some()
                    || (m.span.start..m.token).any(|i| self.text.word(i) == "const"));
        }
        m.receiver.is_none()
            && (m.origin != Origin::Declared
                || self.text.lang != Lang::Kotlin
                || self.annotation(m.span.start, m.token, "JvmName").is_none())
    }
}
impl World {
    // Kotlin internal instance methods are public on the JVM. Constructors,
    // fields, top-level and explicitly exported declarations keep their names.
    pub(super) fn jvm_name<'a>(&self, f: &File, m: &'a Method) -> std::borrow::Cow<'a, str> {
        if f.text.lang == Lang::Kotlin
            && m.flags.contains(Flags::INTERNAL)
            && !m.flags.intersects(Flags::FIELD | Flags::CTOR)
            && f.owner(m.token).is_some()
            && !["JvmName", "PublishedApi"]
                .iter()
                .any(|name| f.annotation(m.span.start, m.token, name).is_some())
        {
            let module = self.kotlin_module(&f.uri).replace(|c: char| !ident(c), "_");
            format!("{}${module}", m.name).into()
        } else {
            (&m.name).into()
        }
    }
    pub(super) fn ty(&self, f: &File, ty: &str) -> String {
        self.ty_at(f, usize::MAX, ty)
    }
    pub(super) fn ty_at(&self, f: &File, at: usize, ty: &str) -> String {
        // The same extension receiver may be checked at hundreds of
        // call sites. Its imports and aliases belong to the declaring file.
        let reusable = match f.text.lang {
            Lang::Kotlin => at == usize::MAX,
            Lang::Scala => !self.aliases.is_empty(),
            Lang::Java => false,
        };
        if !reusable || ty.len() > 256 {
            return self.convert(f, at, ty, false, 0);
        }
        if let Some(hit) = self
            .with_names(f, |n| {
                n.expanded
                    .get(ty)
                    .filter(|(j, _)| *j == at)
                    .map(|(_, v)| v.clone())
            })
            .flatten()
        {
            return hit;
        }
        let result = self.convert(f, at, ty, false, 0);
        if result.len() <= 1024 {
            self.with_names(f, |n| {
                if n.expanded.len() < 512 {
                    n.expanded.insert(ty.into(), (at, result.clone()));
                }
            });
        }
        result
    }
    pub(super) fn scoped_ty(&self, f: &File, at: usize, owner: &str, ty: &str) -> String {
        if f.text.lang == Lang::Scala && ty == "this.type" {
            return owner.into();
        }
        // Several classes in a single Kotlin or Scala file may each declare
        // a nested type of the same name. Start in the method's own class.
        if f.classes.len() > 1 {
            let name = types::base(ty);
            if !name.contains('.')
                && let Some(nested) = f.classes.iter().find(|c| {
                    c.name.rsplit_once('.') == Some((owner, name))
                        && !(f.text.lang == Lang::Scala && c.flags.contains(Flags::OBJECT))
                })
            {
                return self.ty_at(f, at, &ty.replacen(name, &nested.name, 1));
            }
        }
        self.ty_at(f, at, ty)
    }
    fn convert(&self, f: &File, at: usize, ty: &str, mut wrap: bool, depth: u8) -> String {
        let mut ty = ty.trim();
        // Type-use and receiver annotations are not part of the classifier.
        if f.text.lang == Lang::Kotlin {
            while let Some((annotation, rest)) = ty
                .strip_prefix('@')
                .and_then(|s| s.split_once(char::is_whitespace))
                && !annotation.contains(['(', ')'])
            {
                ty = rest.trim_start();
            }
        }
        if f.text.lang == Lang::Scala
            && let Some((head, ann)) = ty.rsplit_once(" @")
            && !ann.contains(['[', ']', '(', ')', ','])
        {
            ty = head.trim_end()
        }
        if depth >= 24 || matches!(ty, "?" | "" | "*" | "_") {
            return "?".into();
        }
        for (prefix, to) in [
            ("? extends ", "? extends "),
            ("? super ", "? super "),
            ("out ", "? extends "),
            ("in ", "? super "),
            ("? <: ", "? extends "),
            ("? >: ", "? super "),
            ("_ <: ", "? extends "),
            ("_ >: ", "? super "),
        ] {
            if let Some(t) = ty.strip_prefix(prefix) {
                return format!("{to}{}", self.convert(f, at, t, true, depth + 1));
            }
        }
        // Singleton object types conform through the module's parents,
        // which need not be parents of the companion's static mirror.
        if f.text.lang == Lang::Scala
            && ty != "this.type"
            && let Some(path) = ty.strip_suffix(".type")
            && let Some(owner) = self.class_at(f, at, path)
        {
            return if self.source(f, &owner).is_some() {
                owner
            } else {
                self.libraries(f).scala_module(&owner).unwrap_or(owner)
            };
        }
        if f.text.lang == Lang::Scala
            && ty.starts_with('[')
            && let Some((params, body)) = ty.split_once("] =>> ")
        {
            let body = self.convert(f, at, body, true, depth + 1);
            return format!("{params}] =>> {body}");
        }
        if f.text.lang != Lang::Java
            && let Some((params, result)) = types::function(ty)
        {
            let mut args = params
                .iter()
                .map(|p| {
                    // Scala 2 encodes the input of (=> T) => R as a
                    // Function0. Scala 3 writes T in the generic signature.
                    if let Some(input) = p.strip_prefix("=>") {
                        let v = self.convert(f, at, input, true, depth + 1);
                        if self.languages(&f.uri).0.starts_with('3') {
                            v
                        } else {
                            format!("scala.$byname<{v}>")
                        }
                    } else {
                        self.convert(f, at, p, true, depth + 1)
                    }
                })
                .collect::<Vec<_>>();
            let owner = if f.text.lang == Lang::Kotlin {
                "kotlin.jvm.functions.Function"
            } else {
                "scala.Function"
            };
            let n = args.len();
            args.push(self.convert(f, at, result, true, depth + 1));
            return format!("{owner}{n}<{}>", args.join(", "));
        }
        if f.text.lang == Lang::Scala {
            if let Some((a, op, b)) = types::compound(ty) {
                let left = self.convert(f, at, a, wrap, depth + 1);
                let right = self.convert(f, at, b, wrap, depth + 1);
                return format!("{left} {op} {right}");
            }
            if let Some(t) = ty.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                let parts = types::components(t);
                if parts.len() > 1 {
                    let args = parts
                        .iter()
                        .map(|p| self.convert(f, at, p, true, depth + 1))
                        .collect::<Vec<_>>();
                    return format!("scala.Tuple{}<{}>", args.len(), args.join(", "));
                }
                return format!("({})", self.convert(f, at, t, wrap, depth + 1));
            }
        }
        // Preserve the difference between List<T?> and List<T>?. The
        // outer nullability is tracked by the binding or parameter.
        if f.text.lang == Lang::Kotlin && depth != 0 && types::nullable(ty) {
            let item = &ty[..ty.len() - 1];
            return self.convert(f, at, item, true, depth + 1) + "?";
        }
        wrap |= types::nullable(ty);
        let ty = ty.trim_end_matches(['?', '!']);
        if let Some(t) = ty.strip_suffix("[]") {
            return self.convert(f, at, t, false, depth + 1) + "[]";
        }
        let raw = types::base(ty);
        let (mut args, tail) = types::generic_parts(ty);
        if f.text.lang == Lang::Kotlin
            && let Some(nested) = tail.strip_prefix('.')
        {
            // Convert an explicit Outer<T>.Inner<U> to the same ordering
            // as an inferred constructor result.
            let (mut inner, rest) = types::generic_parts(nested);
            inner.extend(args);
            let owner = self.class_at(f, at, raw).unwrap_or_else(|| raw.into());
            let joined = format!(
                "{owner}.{}<{}>{rest}",
                types::base(nested),
                inner.join(", ")
            );
            return self.convert(f, at, &joined, wrap, depth + 1);
        }
        if depth < 6
            && f.text.lang != Lang::Java
            && let Some((src, i, alias)) = self.alias_source(f, at, raw).filter(|(s, i, _)| {
                (s.uri == f.uri && s.owner(*i).is_none_or(|c| c.span.contains(&at)))
                    || s.opaque(s.text.word(*i)).is_none()
            })
        {
            let expanded = self.convert(src, i, alias, wrap, depth + 1);
            if expanded.len() > 16384 || !matches!(src.text.word(i + 1), "<" | "[") {
                return expanded;
            }
            if args.is_empty() {
                // A reference to a type constructor leaves its arguments
                // for the use site, as in SeqFactory[Seq].
                return types::base(&expanded).into();
            }
            // Resolve actual arguments in the caller's imports and the
            // alias body in its defining file before substituting.
            let mut env = types::Substitutions::new();
            for (key, arg) in src.type_formals(i).zip(&args) {
                if key != "_" {
                    env.insert(key.into(), self.convert(f, at, arg, true, depth + 1));
                }
            }
            return types::replace(&expanded, &env);
        }
        if let Some(alias) = self.binary_alias(f, at, raw) {
            let env = alias
                .types
                .iter()
                .zip(&args)
                .map(|(p, a)| (p.name.clone(), self.convert(f, at, a, true, depth + 1)))
                .collect();
            return types::replace(&alias.result, &env);
        }
        if f.text.lang != Lang::Java {
            if matches!(raw, "Array" | "scala.Array" | "kotlin.Array") && args.len() == 1 {
                let elem = args[0];
                if f.text.lang == Lang::Kotlin {
                    if elem == "*" {
                        return "?[]".into();
                    }
                    if elem.starts_with("in ") {
                        return "java.lang.Object[]".into();
                    }
                    return self.convert(f, at, elem.trim_start_matches("out "), true, depth + 1)
                        + "[]";
                }
                return self.convert(f, at, elem, false, depth + 1) + "[]";
            }
            if let Some(p) = raw.strip_suffix("Array")
                && mapped(f.text.lang, p) != p
            {
                return format!("{}[]", mapped(f.text.lang, p));
            }
        }
        let name = if f.text.lang == Lang::Scala {
            self.scala_alias(f, raw)
        } else {
            mapped(f.text.lang, raw)
        };
        let mut s = if boxed(name) != name
            || name != raw && (f.text.lang != Lang::Scala || name == "java.lang.Object")
        {
            name.into()
        } else if name != raw {
            self.class_at(f, at, raw).unwrap_or_else(|| name.into())
        } else {
            self.class_at(f, at, name).unwrap_or_else(|| match name {
                _ if f.text.lang == Lang::Kotlin
                    && let Some(s) = types::kotlin_function(name) =>
                {
                    s
                }
                "String" | "Integer" | "Long" | "Boolean" | "Short" | "Byte" | "Float"
                | "Double" | "Character" | "Object" | "Throwable" | "Number" | "CharSequence" => {
                    format!("java.lang.{name}")
                }
                _ => name.to_string(),
            })
        };
        if f.text.lang != Lang::Java
            && f.classes.len() > 1
            && let Some(c) = f
                .classes
                .iter()
                .find(|c| c.inner == Some(args.len()) && c.name == s)
        {
            args.extend(c.types[args.len()..].iter().map(|p| p.name.as_str()));
        }
        if !args.is_empty() {
            s.push('<');
            for (i, arg) in args.into_iter().enumerate() {
                if i > 0 {
                    s.push_str(", ")
                }
                s.push_str(&self.convert(f, at, arg, true, depth + 1))
            }
            s.push('>')
        }
        if wrap {
            types::argument(f.text.lang, &s).into()
        } else {
            s
        }
    }

    pub(super) fn project(&self, f: &File, pkg: &str) -> (String, Option<SourceMap>) {
        let mut p = Printer {
            world: self,
            f,
            out: String::new(),
            map: BTreeMap::new(),
            owners: BTreeMap::new(),
        };
        let mut chunks = Vec::new();
        if f.text.lang == Lang::Java {
            if !f.text.source.contains("lombok") {
                return (f.text.source.clone(), None);
            }
            let mut pieces = BTreeMap::new();
            for c in f
                .classes
                .iter()
                .filter(|c| !c.body.is_empty() && c.body.end <= f.text.tokens.len())
            {
                if c.flags.contains(Flags::ADD_FINAL)
                    && let Some(i) = (c.span.start..c.token)
                        .rev()
                        .find(|&i| f.text.word(i) == "class")
                {
                    pieces.insert(i, (Flags::ADD_FINAL, None));
                }
                if f.text.word(c.body.end - 1) == "}"
                    && (f
                        .methods
                        .iter()
                        .any(|m| m.owner == c.name && m.flags.contains(Flags::LOMBOK))
                        || f.classes
                            .iter()
                            .any(|n| n.flags.contains(Flags::BUILDER) && n.token == c.token))
                {
                    pieces.insert(c.body.end - 1, (Flags::empty(), Some(c)));
                }
            }
            for m in &f.methods {
                if m.flags.intersects(Flags::ADD_PRIVATE | Flags::ADD_FINAL) {
                    pieces.insert(m.span.start, (m.flags, None));
                }
            }
            if pieces.is_empty() {
                return (f.text.source.clone(), None);
            }
            let mut prev = 0;
            for (i, (flags, class)) in pieces {
                let offset = f.text.tokens[i].start();
                p.out.push_str(&f.text.source[prev..offset]);
                let start = p.out.len() as u32;
                if flags.contains(Flags::ADD_PRIVATE) {
                    p.out.push_str("private ")
                }
                if flags.contains(Flags::ADD_FINAL) {
                    p.out.push_str("final ")
                }
                if let Some(c) = class {
                    p.out.push(' ');
                    for m in &f.methods {
                        if m.owner == c.name && m.flags.contains(Flags::LOMBOK) {
                            p.member(m, false);
                        }
                    }
                    for nested in f
                        .classes
                        .iter()
                        .filter(|n| n.flags.contains(Flags::BUILDER) && n.token == c.token)
                    {
                        p.class(nested, 1)
                    }
                }
                chunks.push(Insertion {
                    original: offset as u32,
                    start,
                    end: p.out.len() as u32,
                });
                prev = offset;
            }
            p.out.push_str(&f.text.source[prev..]);
        } else {
            if !pkg.is_empty() {
                let _ = writeln!(p.out, "package {pkg};");
            }
            p.classes(pkg, 0);
        }
        (
            p.out,
            Some(SourceMap {
                names: p.map,
                owners: p.owners,
                chunks,
            }),
        )
    }
}

struct Insertion {
    original: u32,
    start: u32,
    end: u32,
}
pub(super) struct SourceMap {
    pub names: BTreeMap<u32, usize>,
    pub owners: BTreeMap<u32, String>,
    chunks: Vec<Insertion>,
}
impl SourceMap {
    pub fn insert(source: &str, additions: BTreeMap<u32, String>) -> (String, Self) {
        let mut out = String::with_capacity(source.len());
        let mut chunks = Vec::with_capacity(additions.len());
        let mut prev = 0;
        for (original, text) in additions {
            let at = original as usize;
            out.push_str(&source[prev..at]);
            let start = out.len() as u32;
            out.push_str(&text);
            chunks.push(Insertion {
                original,
                start,
                end: out.len() as u32,
            });
            prev = at;
        }
        out.push_str(&source[prev..]);
        (
            out,
            Self {
                names: BTreeMap::new(),
                owners: BTreeMap::new(),
                chunks,
            },
        )
    }

    pub fn generated(&self, byte: u32) -> u32 {
        let i = self.chunks.partition_point(|c| c.original <= byte);
        if i == 0 {
            return byte;
        }
        let c = &self.chunks[i - 1];
        byte + (c.end - c.original)
    }
    pub fn original(&self, byte: u32) -> Option<u32> {
        if self.chunks.is_empty() {
            return None;
        }
        let i = self.chunks.partition_point(|c| c.start <= byte);
        if i == 0 {
            return Some(byte);
        }
        let c = &self.chunks[i - 1];
        Some(byte.checked_sub(c.end)? + c.original)
    }
}

struct Printer<'a> {
    world: &'a World,
    f: &'a File,
    out: String,
    map: BTreeMap<u32, usize>,
    owners: BTreeMap<u32, String>,
}
impl Printer<'_> {
    fn ident(&mut self, name: &str, token: usize) {
        self.map.insert(self.out.len() as u32, token);
        self.out.push_str(name);
    }
    // Kotlin attaches the outer arguments to the inner type, while Java
    // writes Outer<T>.Inner<U>. Preserve the two scopes in the projection.
    fn inner_type(&self, ty: &str) -> Option<String> {
        let name = types::base(ty);
        let (prefix, local) = name.rsplit_once('.')?;
        let (_, src, token) = self.world.source(self.f, name)?;
        let c = src
            .classes
            .iter()
            .find(|c| c.token == token && c.name == name)?;
        let n = c.inner?;
        let args = types::arguments(ty);
        if args.len() != c.types.len() || args.len() <= n {
            return None;
        }
        let mut result = format!("{prefix}<{}>.{local}", args[n..].join(", "));
        if n > 0 {
            result.push_str(&format!("<{}>", args[..n].join(", ")));
        }
        Some(result)
    }
    fn ty(&mut self, at: usize, owner: &str, raw: &str) {
        if self.f.text.lang == Lang::Java {
            self.out.push_str(raw);
            return;
        }
        let mut t = self.world.scoped_ty(self.f, at, owner, raw);
        if t.contains('<')
            && let Some(nested) = self.inner_type(&t)
        {
            t = nested;
        }
        if self.f.text.lang == Lang::Scala
            && let Some(item) = t.strip_suffix("[]")
            && self
                .f
                .declared_method(at)
                .into_iter()
                .flat_map(|m| &m.types)
                .chain(self.f.owner(at).into_iter().flat_map(|c| &c.types))
                .any(|p| p.name == item && p.bounds.is_empty())
        {
            self.out.push_str("java.lang.Object");
            return;
        }
        // The JVM exposes F[A,B] as F when F is a class or method
        // parameter. Java cannot apply a type variable to arguments.
        if self.f.text.lang == Lang::Scala && t.contains('<') {
            let name = types::base(&t);
            if self.f.type_parameters(at).any(|(_, p)| p.name == name) {
                t.truncate(name.len());
            }
        }
        if let Some((left, op, _)) = types::compound(&t) {
            self.out
                .push_str(if op == '|' { "java.lang.Object" } else { left });
            return;
        }
        if matches!(t.as_str(), "?" | "null" | "var") || t.contains("->") || t.contains("=>") {
            self.out.push_str("java.lang.Object")
        } else {
            self.out
                .push_str(&types::jvm_generics(&t).replace('$', "."))
        }
    }
    fn parameters(&mut self, at: usize, owner: &str, params: &[TypeParam]) {
        if params.is_empty() {
            return;
        }
        self.out.push('<');
        for (i, p) in params.iter().enumerate() {
            if i != 0 {
                self.out.push(',')
            }
            self.out.push_str(&p.name);
            for (j, b) in p.bounds.iter().enumerate() {
                self.out.push_str(if j == 0 { " extends " } else { " & " });
                self.ty(at, owner, b)
            }
        }
        self.out.push_str("> ")
    }
    fn classes(&mut self, owner: &str, depth: u8) {
        if depth >= 32 {
            return;
        }
        let f = self.f;
        let mut seen = BTreeSet::new();
        for c in &f.classes {
            if c.flags.intersects(Flags::LOCAL | Flags::EXPECT)
                || c.name.rsplit_once('.').map_or("", |x| x.0) != owner
                || !seen.insert(&c.name)
            {
                continue;
            }
            let c = f
                .classes
                .iter()
                .find(|x| x.name == c.name && !x.flags.contains(Flags::OBJECT))
                .unwrap_or(c);
            self.class(c, depth);
        }
    }
    fn class(&mut self, c: &Class, depth: u8) {
        let parts = if c.flags.contains(Flags::MULTIFILE) {
            let Some(sources) = self.world.sources(self.f, &c.name) else {
                return;
            };
            if sources.primary.uri != self.f.uri {
                return;
            }
            sources.parts
        } else {
            Vec::new()
        };
        self.access(if c.flags.contains(Flags::BUILDER) {
            c.flags
        } else {
            Flags::PUBLIC
        });
        if depth > 0 && c.inner.is_none() {
            self.out.push_str("static ")
        }
        let iface = c.flags.intersects(Flags::INTERFACE | Flags::ANNOTATION);
        let enumeration = c.flags.contains(Flags::ENUM) && self.f.text.lang == Lang::Kotlin;
        self.out.push_str(if enumeration {
            "enum "
        } else if c.flags.contains(Flags::ANNOTATION) {
            "@interface "
        } else if iface {
            "interface "
        } else {
            "class "
        });
        self.ident(simple(&c.name), c.token);
        self.parameters(c.token, &c.name, c.declared_types());
        let mut implemented = false;
        for (n, t) in c.parents.iter().enumerate() {
            let ty = self.world.scoped_ty(self.f, c.token, &c.name, t);
            let name = types::base(&ty);
            let interface = !iface
                && (enumeration
                    || n > 0
                    || self.world.source(self.f, name).is_some_and(|(_, f, _)| {
                        f.classes
                            .iter()
                            .any(|c| c.name == name && c.flags.contains(Flags::INTERFACE))
                    })
                    || self
                        .world
                        .libraries(self.f)
                        .declared(name)
                        .is_some_and(|c| c.flags.contains(Flags::INTERFACE)));
            self.out.push_str(if interface && !implemented {
                " implements "
            } else if n == 0 {
                " extends "
            } else {
                ", "
            });
            implemented |= interface;
            // An anonymous type constructor is a wildcard in the JVM
            // signature. A Java extends clause requires a denotable type.
            if ty.contains("] =>> ") {
                self.out.push_str(name);
                self.out.push('<');
                for (i, arg) in types::arguments(&ty).into_iter().enumerate() {
                    if i != 0 {
                        self.out.push(',');
                    }
                    if arg.contains("] =>> ") {
                        self.out.push_str("java.lang.Object");
                    } else {
                        self.out.push_str(&types::jvm_generics(arg));
                    }
                }
                self.out.push('>');
            } else {
                self.out.push_str(&types::jvm_generics(&ty));
            }
        }
        self.out.push_str("{\n");
        let f = self.f;
        if enumeration {
            for m in f
                .methods
                .iter()
                .filter(|m| m.owner == c.name && m.flags.contains(Flags::ENUM))
            {
                self.ident(&m.name, m.token);
                self.out.push(',');
            }
            self.out.push_str(";\n");
        }
        for src in std::iter::once(f).chain(parts) {
            if src.uri != f.uri {
                self.owners.insert(self.out.len() as u32, src.uri.clone());
                self.f = src;
            }
            for m in &src.methods {
                if enumeration
                    && (m.flags.intersects(Flags::ENUM | Flags::CTOR)
                        || m.origin == Origin::Generated
                            && matches!(m.name.as_str(), "values" | "valueOf"))
                {
                    continue;
                }
                if m.owner != c.name
                    || !src.java_member(m)
                    || !id(&m.name)
                    || !m.name.chars().all(ident)
                {
                    continue;
                }
                self.member(m, iface);
            }
        }
        if self.f.uri != f.uri {
            self.owners.insert(self.out.len() as u32, f.uri.clone());
            self.f = f;
        }
        self.classes(&c.name, depth + 1);
        self.out.push_str("}\n")
    }
    fn access(&mut self, flags: Flags) {
        self.out.push_str(if flags.contains(Flags::PRIVATE) {
            "private "
        } else if flags.contains(Flags::PROTECTED) && self.f.text.lang != Lang::Scala {
            "protected "
        } else if flags.contains(Flags::LOMBOK) && !flags.contains(Flags::PUBLIC) {
            ""
        } else {
            "public "
        });
    }
    fn member(&mut self, m: &Method, iface: bool) {
        let f = self.f;
        self.access(m.flags);
        if m.flags.contains(Flags::LOMBOK | Flags::FINAL) {
            self.out.push_str("final ")
        }
        if m.static_() {
            self.out.push_str("static ")
        }
        self.parameters(m.token, &m.owner, &m.types);
        if !m.flags.contains(Flags::CTOR) {
            if m.result == "?"
                && let Some(ty) = Resolver::outline(self.world, f).inferred_result(m)
            {
                self.ty(m.token, &m.owner, &ty);
            } else {
                self.ty(m.token, &m.owner, &m.result)
            }
            self.out.push(' ');
        }
        self.ident(&self.world.jvm_name(f, m), m.token);
        if m.field() {
            self.out.push_str(";\n");
            return;
        }
        self.out.push('(');
        for (i, t) in m.args.iter().enumerate() {
            if i != 0 {
                self.out.push(',')
            }
            if m.flags.contains(Flags::VARARGS) && i + 1 == m.args.len() {
                self.ty(m.token, &m.owner, t.trim_end_matches("[]"));
                self.out.push_str("...")
            } else {
                self.ty(m.token, &m.owner, t)
            }
            let _ = write!(self.out, " p{i}");
        }
        if m.flags.contains(Flags::ANNOTATION) {
            self.out.push(')');
            if let Some(eq) = m.span.clone().find(|&i| f.text.word(i) == "=") {
                self.out.push_str(" default ");
                for i in eq + 1..m.span.end {
                    let token = match f.text.word(i) {
                        "[" => "{",
                        "]" => "}",
                        "::" => ".",
                        other => other,
                    };
                    self.out.push_str(token);
                }
            }
            self.out.push_str(";\n");
            return;
        }
        self.out.push_str(if iface && !m.static_() {
            ");\n"
        } else {
            "){throw new RuntimeException();}\n"
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiple_insertions_preserve_every_original_byte() {
        let src = "import lombok.*; @Data class A {int x;} @Value @Builder class B {String message; int n;} class Tail {String emoji=\"😀\";}";
        let f = File::parse(
            "file:///Model.java",
            crate::text::Text::new(src.into(), Lang::Java),
            Some(1),
        );
        let (generated, map) = World::default().project(&f, &f.pkg);
        let map = map.unwrap();
        assert!(
            generated.contains("getMessage()")
                && generated.contains("int getX()")
                && generated.contains("class BBuilder")
        );
        for (i, b) in src.bytes().enumerate() {
            let j = map.generated(i as u32);
            assert_eq!(generated.as_bytes()[j as usize], b);
            assert_eq!(map.original(j), Some(i as u32));
        }
        for (&at, &idx) in &map.names {
            assert_eq!(map.original(at), None);
            assert!(idx < f.text.tokens.len());
        }
    }
}
