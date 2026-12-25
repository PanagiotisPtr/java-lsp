//! Shared declaration model. A source location is a token in a particular file
//! revision. Generated JVM views retain the token of the underlying declaration.
mod annotations;
mod flow;
mod lombok;
mod lower;
pub mod scala;
pub use flow::Fact;
mod synthetic;
pub use synthetic::{capitalize, java_accessors, property_names};

use crate::text::{Lang, Text, ident_start};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, OnceLock},
};

bitflags::bitflags! {
    #[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Hash, Serialize, Deserialize)]
    pub struct Flags: u64 {
        // Low bits correspond to JVM access flags.
        const PUBLIC = 1;
        const PRIVATE = 2;
        const PROTECTED = 4;
        const STATIC = 8;
        const FINAL = 16;
        const VOLATILE = 64;
        const VARARGS = 128;
        const INTERFACE = 512;
        const ABSTRACT = 1024;
        const SYNTHETIC = 4096;
        const ANNOTATION = 8192;
        const ENUM = 16384;
        const RECORD = 1 << 16;
        const SEALED = 1 << 17;
        const OBJECT = 1 << 18;
        const COMPANION = 1 << 19;
        const DATA = 1 << 20;
        const IMPLICIT = 1 << 21;
        const INTERNAL = 1 << 22;
        const FIELD = 1 << 23;
        const PROPERTY = 1 << 24;
        const CTOR = 1 << 25;
        const FACADE = 1 << 26;
        const LOCAL = 1 << 27;
        const DEPRECATED = 1 << 28;
        const OVERRIDE = 1 << 29;
        const DEFAULT = 1 << 30;
        const KOTLIN = 1 << 31;
        const SCALA = 1 << 32;
        const NULLABLE = 1 << 33;
        const NOT_NULL = 1 << 34;
        const LOMBOK = 1 << 35;
        const BUILDER = 1 << 36;
        const ADD_FINAL = 1 << 37;
        const ADD_PRIVATE = 1 << 38;
        const GIVEN = 1 << 39;
        const SCALA_ONLY = 1 << 40;
        const INLINE_ONLY = 1 << 41;
        const EXPECT = 1 << 42;
        const ACTUAL = 1 << 43;
        const MULTIFILE = 1 << 44;
        const TYPE_ALIAS = 1 << 45;
        const INFIX = 1 << 46;
        const OPERATOR = 1 << 47;
        const QUALIFIED = 1 << 48;
        // A Scala method ending in () may be passed as a thunk.
        const EMPTY_CLAUSE = 1 << 49;
        const PREVIEW = 1 << 50;
        const MAY_HAVE_PREVIEW = 1 << 51;
        const SINGLETON_RESULT = 1 << 52;
        const MUST_CLOSE = 1 << 53;
        const WILL_CLOSE = 1 << 54;
        const NON_NULL_API = 1 << 55;
        const NON_NULL_FIELDS = 1 << 56;
        const NULL_MARKED = 1 << 57;
        const NULL_UNMARKED = 1 << 58;
        const TYPE_USE = 1 << 59;
        const KOTLIN_HIDDEN = 1 << 60;
        const FUN_INTERFACE = 1 << 61;
        const LOW_PRIORITY = 1 << 62;
        const UNSTABLE_PROPERTY = 1 << 63;
        const JSPECIFY = Self::NULL_MARKED.bits() | Self::NULL_UNMARKED.bits();
        const NULL_SCOPE = Self::JSPECIFY.bits() | Self::NON_NULL_API.bits() | Self::NON_NULL_FIELDS.bits();
        const ACCESS = Self::QUALIFIED.bits() | Self::PUBLIC.bits() | Self::PRIVATE.bits() | Self::PROTECTED.bits() | Self::INTERNAL.bits();
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, Hash)]
pub struct TypeParam {
    pub token: usize,
    pub name: String,
    pub bounds: Vec<String>,
    pub lower: Option<String>,
    pub variance: i8,
}
impl TypeParam {
    pub fn label(&self, lang: Lang) -> String {
        let mut text = self.name.clone();
        if let Some(lower) = &self.lower {
            text.push_str(" >: ");
            text.push_str(lower);
        }
        if !self.bounds.is_empty() {
            text.push_str(match lang {
                Lang::Java => " extends ",
                Lang::Kotlin => " : ",
                Lang::Scala => " <: ",
            });
            text.push_str(&self.bounds.join(" & "));
        }
        text
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Class {
    pub name: String,
    pub token: usize,
    pub span: Range<usize>,
    pub body: Range<usize>,
    pub flags: Flags,
    pub parents: Vec<String>,
    pub types: Vec<TypeParam>,
    /// For an inner class the receiver supplies all type arguments after
    /// this index. Only the leading ones belong to the declaration.
    pub inner: Option<usize>,
}
impl Class {
    pub fn declared_types(&self) -> &[TypeParam] {
        &self.types[..self.inner.unwrap_or(self.types.len())]
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    Declared,
    Getter,
    Setter,
    Overload,
    Bridge,
    Generated,
}

/// Parameter modes that differ between source calls and JVM descriptors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Passing {
    #[default]
    Value,
    ByName,
    Repeated,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Param {
    pub token: usize,
    pub group: u8,
    pub passing: Passing,
    /// Kotlin's first function input is bound to this, outside the lambda parameters.
    pub extension: bool,
    pub optional: bool,
    pub implicit: bool,
    pub name: Option<String>,
    pub nullable: Option<bool>,
    #[serde(skip)]
    pub will_close: bool,
    /// Unconditional requireNonNull in bytecode, separate from annotations.
    #[serde(skip)]
    pub checked: bool,
}

/// Kotlin distinctions lost when a signature is erased to JVM types.
/// Source declarations retain them in the declared spelling.
#[derive(Debug, Clone, Copy, Default)]
pub struct KotlinTypes {
    pub result_mutable: Option<bool>,
    pub receiver_mutable: Option<bool>,
    pub array_out: bool,
    pub java_property: bool,
    pub java_is_setter: bool,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Method {
    /// A declaration in a Scala signature, as opposed to a JVM forwarder.
    #[serde(skip)]
    pub scala_declared: bool,
    #[serde(skip)]
    pub kotlin: KotlinTypes,
    pub flags: Flags,
    pub token: usize,
    pub owner: String,
    pub name: String,
    pub args: Vec<String>,
    pub result: String,
    pub generic: Option<(Vec<String>, String)>,
    pub throws: Box<[String]>,
    pub types: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub span: Range<usize>,
    pub body: Range<usize>,
    pub receiver: Option<String>,
    pub origin: Origin,
    /// Binary members have no source header to inspect.
    #[serde(skip)]
    pub contract: Option<Arc<str>>,
    /// Length of the enclosing package or class named by private[p] or protected[p].
    pub within: u16,
    pub alias: Option<String>,
}
impl Method {
    fn scope_end(&self) -> usize {
        // Primary constructors have a header span and a separate class body.
        self.span.end.max(self.body.end)
    }
    pub fn contexts(&self) -> usize {
        self.params.iter().take_while(|p| p.implicit).count()
    }
    pub fn field(&self) -> bool {
        self.flags.contains(Flags::FIELD)
    }
    pub fn stable_field(&self) -> bool {
        self.flags.contains(Flags::FIELD | Flags::FINAL)
            && !self
                .flags
                .intersects(Flags::UNSTABLE_PROPERTY | Flags::ABSTRACT)
    }
    pub fn static_(&self) -> bool {
        self.flags.contains(Flags::STATIC)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binding {
    pub token: usize,
    pub ty: String,
    pub scope: Range<usize>,
    pub value: Range<usize>,
    pub parameter: bool,
    pub component: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Import {
    pub path: String,
    pub scope_end: usize,
    pub alias: Option<usize>,
    pub static_: bool,
    pub span: Range<usize>,
}

impl Import {
    pub fn module(&self) -> Option<&str> {
        self.path.strip_prefix("module ")
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Body {
    Ascribed(Range<usize>, String),
    Mixin(Option<usize>, String),
    Result(Range<usize>),
    Lambda(Vec<usize>, Range<usize>),
    Branches(Vec<Range<usize>>),
    Yield(Range<usize>, Range<usize>),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct File {
    pub uri: String,
    pub ver: Option<i32>,
    pub text: Text,
    pub pkg: String,
    pub imports: Vec<Import>,
    pub classes: Vec<Class>,
    local_classes: Vec<(usize, Range<usize>)>,
    pub methods: Vec<Method>,
    pub vars: Vec<Binding>,
    pub(crate) type_tokens: Vec<u32>,
    pub aliases: Vec<(usize, String)>,
    pub scala3: Option<usize>,
    pub scala: scala::Syntax,
    pub bodies: std::collections::BTreeMap<(usize, usize), Body>,
    pub operators: Vec<(usize, Range<usize>)>,
    functions: Vec<(usize, Range<usize>)>,
    pairs: Vec<u32>,
    refinements: Vec<flow::Refinement>,
    #[serde(skip)]
    names: OnceLock<Arc<Names>>,
    #[serde(skip)]
    parents: OnceLock<Arc<[u32]>>,
}

// Large generated files may contain thousands of declarations. This
// optional index lives with one immutable outline and never owns its text.
#[derive(Default)]
struct Names {
    declarations: HashMap<usize, usize>,
    locals: HashMap<String, Vec<usize>>,
    // Ordered by start, with links to the previous declaration ending later.
    spans: Vec<(usize, usize)>,
}

pub fn id(s: &str) -> bool {
    s.chars().next().is_some_and(ident_start)
}
pub fn simple(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}
pub fn qualified(pkg: &str, name: &str) -> String {
    if pkg.is_empty() {
        name.into()
    } else {
        format!("{pkg}.{name}")
    }
}
pub fn singular(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with("children") {
        return Some(name[..name.len() - 3].into());
    }
    if let Some(base) = name.strip_suffix("ies") {
        return Some(format!("{base}y"));
    }
    if [
        "sses", "xes", "ches", "shes", "buses", "statuses", "aliases",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
    {
        return Some(name[..name.len() - 2].into());
    }
    name.strip_suffix('s')
        .filter(|v| !v.ends_with('s'))
        .map(str::to_owned)
}

pub fn getter(name: &str) -> Option<String> {
    let s = name.strip_prefix("get")?;
    let first = s.chars().next()?;
    if !first.is_uppercase() {
        return None;
    }
    if s.chars().nth(1).is_some_and(char::is_uppercase) {
        Some(s.into())
    } else {
        Some(format!(
            "{}{}",
            first.to_lowercase(),
            &s[first.len_utf8()..]
        ))
    }
}

impl File {
    pub fn parse(uri: &str, mut text: Text, ver: Option<i32>) -> Self {
        let tree = text.tree.take();
        let mut pairs = vec![0; text.tokens.len()];
        let mut stack = Vec::new();
        for i in 0..pairs.len() {
            match text.word(i) {
                "(" | "{" | "[" | "\u{24}{" => stack.push(i),
                ")" | "}" | "]" => {
                    let Some(&j) = stack.last() else { continue };
                    if matches!(
                        (text.word(j), text.word(i)),
                        ("(", ")") | ("{" | "\u{24}{", "}") | ("[", "]")
                    ) {
                        pairs[j] = i as u32 + 1;
                        pairs[i] = j as u32 + 1;
                        stack.pop();
                    }
                }
                _ => (),
            }
        }
        let mut file = Self {
            uri: uri.into(),
            text,
            ver,
            pkg: String::new(),
            imports: vec![],
            classes: vec![],
            local_classes: vec![],
            methods: vec![],
            vars: vec![],
            type_tokens: vec![],
            aliases: vec![],
            scala3: None,
            scala: Default::default(),
            bodies: Default::default(),
            operators: vec![],
            functions: vec![],
            pairs,
            refinements: vec![],
            names: OnceLock::new(),
            parents: OnceLock::new(),
        };
        if let Some(tree) = tree {
            file.lower(tree.root_node());
            file.operators.sort_unstable_by_key(|(i, _)| *i);
            if file.text.lang == Lang::Scala {
                for m in &mut file.methods {
                    if m.flags.contains(Flags::QUALIFIED)
                        && let Some(boundary) = scala::qualifier(&file.text, m.span.start..m.token)
                    {
                        m.within = scala::within(&m.owner, boundary);
                    }
                }
            }
            file.generate();
            file.mark_scopes();
            if ver.is_some() {
                let _ = file.text.tree.set(tree);
            }
        }
        file
    }
    pub fn compact(&self) -> bool {
        self.text.lang == Lang::Java
            && self
                .classes
                .first()
                .is_some_and(|c| c.flags.contains(Flags::FACADE))
    }
    pub fn module_imports(&self) -> impl Iterator<Item = &str> {
        self.compact()
            .then_some("java.base")
            .into_iter()
            .chain(self.imports.iter().filter_map(Import::module))
    }
    pub fn import_name<'a>(&'a self, imp: &'a Import) -> &'a str {
        if imp.module().is_some() {
            return "*";
        }
        imp.alias
            .map_or_else(|| simple(&imp.path), |i| self.text.name(i))
    }
    pub fn operator_name(&self, at: usize) -> &str {
        if self.text.lang == Lang::Scala {
            return self.text.word(at);
        }
        match self.text.word(at) {
            "[" if self.pair(at).is_some_and(|j| self.text.word(j + 1) == "=") => "set",
            op => KOTLIN_OPERATORS
                .iter()
                .find_map(|&(sym, method)| (sym == op).then_some(method))
                .unwrap_or(op),
        }
    }
    pub fn operator(&self, at: usize) -> Option<&Range<usize>> {
        let index = self.operators.binary_search_by_key(&at, |(i, _)| *i).ok()?;
        Some(&self.operators[index].1)
    }
    pub fn pair(&self, i: usize) -> Option<usize> {
        (*self.pairs.get(i)? as usize).checked_sub(1)
    }
    // Record the enclosing delimiter once, so a call can supply context
    // even at the end of a long lambda or argument list.
    pub fn openers(&self, mut at: usize) -> impl Iterator<Item = (usize, usize)> {
        let parents = self.parents.get_or_init(|| {
            let mut out = Vec::with_capacity(self.pairs.len());
            let mut parent = 0;
            for (i, &pair) in self.pairs.iter().enumerate() {
                if pair != 0 && pair as usize <= i {
                    parent = out[pair as usize - 1];
                }
                out.push(parent);
                if pair as usize > i + 1 {
                    parent = i as u32 + 1;
                }
            }
            out.into()
        });
        std::iter::from_fn(move || {
            at = (*parents.get(at)? as usize).checked_sub(1)?;
            Some((at, self.pair(at)?))
        })
    }
    pub fn name_start(&self, i: usize) -> usize {
        let t = &self.text;
        let mut start = i;
        while start >= 2 && i - start < 60 && t.word(start - 1) == "." && id(t.word(start - 2)) {
            start -= 2
        }
        start
    }
    pub fn type_token(&self, i: usize) -> bool {
        self.type_tokens.binary_search(&(i as u32)).is_ok()
    }
    /// Method type parameters shadow class parameters. A static context
    /// in Java cannot refer to parameters of its enclosing class.
    pub fn type_parameters(&self, i: usize) -> impl Iterator<Item = (usize, &TypeParam)> {
        let methods = self
            .methods_at(i)
            .map(|m| (&m.span, m.types.as_slice(), m.static_()));
        let classes = self.classes.iter().map(|c| {
            (
                &c.span,
                c.declared_types(),
                c.flags
                    .intersects(Flags::STATIC | Flags::RECORD | Flags::INTERFACE | Flags::ENUM),
            )
        });
        let owners = methods
            .chain(classes)
            .filter(move |(r, _, _)| r.contains(&i));
        let boundary = if self.text.lang == Lang::Java {
            owners
                .clone()
                .filter(|(_, _, s)| *s)
                .map(|(r, _, _)| r.start)
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        owners
            .filter(move |(r, _, _)| r.start >= boundary)
            .flat_map(|(r, params, _)| params.iter().map(move |p| (r.len(), p)))
    }

    /// Keep type variables distinct from variables with the same spelling.
    /// Include references in the parameter's own recursive bounds.
    pub fn type_parameter(&self, i: usize) -> Option<&TypeParam> {
        let type_use = self.type_token(i)
            || self.text.lang == Lang::Java
                && self.text.word(i + 1) == "::"
                && self.binding(i).is_none();
        if !type_use || self.text.word(i.wrapping_sub(1)) == "." {
            return None;
        }
        self.type_variable(i, self.text.word(i))
    }
    pub fn type_variable(&self, i: usize, name: &str) -> Option<&TypeParam> {
        self.type_parameters(i)
            .filter(|(_, p)| p.name == name)
            .min_by_key(|(len, _)| *len)
            .map(|(_, p)| p)
    }
    pub fn kotlin_common(&self) -> bool {
        self.text.lang == Lang::Kotlin
            && (self.uri.contains("/commonMain/") || self.uri.contains("/commonTest/"))
    }
    pub fn local_class(&self, at: usize, name: &str) -> Option<&Class> {
        self.local_classes.iter().rev().find_map(|(id, scope)| {
            let c = &self.classes[*id];
            (scope.contains(&at) && simple(&c.name) == name).then_some(c)
        })
    }
    pub fn owner(&self, i: usize) -> Option<&Class> {
        self.classes.iter().rev().find(|c| c.span.contains(&i))
    }
    // Kotlin's extension receiver is visible in default arguments, even
    // on an expect declaration that has no function body.
    fn method_scope(&self, m: &Method) -> Range<usize> {
        if self.text.lang == Lang::Kotlin && m.receiver.is_some() {
            m.token + 1..m.span.end
        } else {
            m.body.clone()
        }
    }
    fn names(&self) -> Option<&Names> {
        (self.methods.len() + self.vars.len() >= 96).then(|| {
            self.names
                .get_or_init(|| {
                    let mut index = Names::default();
                    for (i, m) in self.methods.iter().enumerate() {
                        let rank = |j: usize| {
                            let v = &self.methods[j];
                            (
                                v.name != self.text.name(v.token),
                                v.origin != Origin::Declared,
                            )
                        };
                        index
                            .declarations
                            .entry(m.token)
                            .and_modify(|j| {
                                if rank(i) < rank(*j) {
                                    *j = i
                                }
                            })
                            .or_insert(i);
                        if m.origin == Origin::Declared && m.scope_end() > m.span.start {
                            index.spans.push((i, m.scope_end()));
                        }
                    }
                    index
                        .spans
                        .sort_by_key(|&(j, _)| self.methods[j].span.start);
                    for i in 0..index.spans.len() {
                        let mut prev = i;
                        while prev > 0
                            && self.methods[index.spans[prev - 1].0].scope_end() <= index.spans[i].1
                        {
                            prev = index.spans[prev - 1].1;
                        }
                        index.spans[i].1 = prev;
                    }
                    for (j, b) in self.vars.iter().enumerate() {
                        index
                            .locals
                            .entry(self.text.name(b.token).into())
                            .or_default()
                            .push(j);
                    }
                    Arc::new(index)
                })
                .as_ref()
        })
    }

    pub fn declared_method(&self, i: usize) -> Option<&Method> {
        if let Some(index) = self.names() {
            return Some(&self.methods[*index.declarations.get(&i)?]);
        }
        self.methods
            .iter()
            .filter(|m| m.token == i)
            .min_by_key(|m| (m.name != self.text.name(i), m.origin != Origin::Declared))
    }

    /// Innermost declared method first, including local functions.
    pub fn enclosing_methods(&self, at: usize) -> impl Iterator<Item = &Method> {
        self.methods_at(at)
            .filter(move |m| self.method_scope(m).contains(&at))
    }

    // Method type parameters also cover the declaration header.
    fn methods_at(&self, at: usize) -> impl Iterator<Item = &Method> + Clone {
        let spans = self.names().map(|n| &n.spans);
        let mut next = spans.map_or(self.methods.len(), |s| {
            s.partition_point(|&(j, _)| self.methods[j].span.start <= at)
        });
        std::iter::from_fn(move || {
            while next > 0 {
                next -= 1;
                let m = &self.methods[spans.map_or(next, |s| s[next].0)];
                if let Some(s) = spans {
                    if m.scope_end() <= at {
                        next = s[next].1;
                        continue;
                    }
                } else if m.origin != Origin::Declared {
                    continue;
                }
                return Some(m);
            }
            None
        })
    }
    pub fn local_functions(&self, at: usize) -> impl Iterator<Item = (usize, &Method)> {
        self.functions.iter().filter_map(move |(j, scope)| {
            let m = &self.methods[*j];
            (scope.contains(&at) && (self.text.lang == Lang::Scala || m.token <= at))
                .then_some((scope.start, m))
        })
    }
    pub fn local(&self, i: usize) -> Option<&Binding> {
        let name = self.text.name(i);
        let visible = |b: &Binding| b.token == i || b.scope.contains(&i);
        if let Some(index) = self.names() {
            return index
                .locals
                .get(name)?
                .iter()
                .rev()
                .map(|&j| &self.vars[j])
                .find(|b| visible(b));
        }
        self.vars
            .iter()
            .rev()
            .find(|b| visible(b) && self.text.name(b.token) == name)
    }

    pub fn binding(&self, i: usize) -> Option<&Binding> {
        if self.text.lang == Lang::Scala
            && i >= 2
            && self.text.word(i - 1) == "."
            && self.text.word(i - 2) == "this"
            && let Some(c) = self.owner(i)
        {
            // A plain constructor argument is visible through this even
            // when a local shadows it. A val or var has its own accessor.
            return self.vars.iter().find(|b| {
                b.parameter
                    && (c.token..c.body.start).contains(&b.token)
                    && self.text.name(b.token) == self.text.name(i)
                    && self.declared_method(b.token).is_none()
            });
        }
        if i > 0
            && (matches!(self.text.word(i - 1), "." | "?.")
                || self.text.lang != Lang::Scala && self.text.word(i - 1) == "::")
        {
            return None;
        }
        self.local(i)
    }
    #[cfg(test)]
    pub fn variable(&self, i: usize) -> Option<&str> {
        self.binding(i).map(|b| b.ty.as_str())
    }
    /// The last top-level statement may contain semicolons in a nested
    /// lambda, block, match or comprehension. Skip entire paired regions.
    pub fn tail(&self, mut body: Range<usize>) -> Range<usize> {
        while !body.is_empty() && self.text.word(body.end - 1) == ";" {
            body.end -= 1
        }
        let mut i = body.end;
        while i > body.start {
            i -= 1;
            match self.text.word(i) {
                ")" | "]" | "}" => i = self.pair(i).filter(|&j| j < i).unwrap_or(i),
                ";" | "return" => {
                    body.start = i + 1;
                    break;
                }
                _ => (),
            }
        }
        body
    }

    /// Parameter names inside a type alias or a higher-kinded bound,
    /// skipping variance markers and the parameter's own constraints.
    pub fn type_formals(&self, at: usize) -> impl Iterator<Item = &str> {
        self.arguments(at + 1, true)
            .unwrap_or_default()
            .into_iter()
            .take(128)
            .map(|param| {
                param
                    .map(|j| self.text.word(j))
                    .find(|s| id(s) && !matches!(*s, "in" | "out"))
                    .unwrap_or("_")
            })
    }

    pub fn arguments(&self, open: usize, decl: bool) -> Option<Vec<Range<usize>>> {
        self.arguments_to(open, self.pair(open)?, decl)
    }

    pub fn arguments_to(&self, open: usize, close: usize, decl: bool) -> Option<Vec<Range<usize>>> {
        let mut i = open + 1;
        let mut start = i;
        let mut result = vec![];
        let mut angles = 0usize;
        while i < close {
            match self.text.word(i) {
                "(" | "{" | "[" | "\u{24}{" => {
                    let j = self.pair(i)?;
                    if j <= i {
                        return None;
                    }
                    i = j;
                }
                "<" if self.pair(i).is_some_and(|j| j > i && j < close) => i = self.pair(i)?,
                "<" if decl => angles += 1,
                ">" if decl => angles = angles.saturating_sub(1),
                "," if angles == 0 => {
                    result.push(start..i);
                    start = i + 1;
                }
                _ => (),
            }
            i += 1;
        }
        if start < close {
            result.push(start..close)
        }
        Some(result)
    }
}
pub const KOTLIN_OPERATORS: &[(&str, &str)] = &[
    ("[", "get"),
    ("[", "set"),
    ("..", "rangeTo"),
    ("..<", "rangeUntil"),
    ("in", "contains"),
    ("!in", "contains"),
    ("+", "plus"),
    ("-", "minus"),
    ("*", "times"),
    ("/", "div"),
    ("%", "rem"),
];
// Kotlin and Scala integer constants can fit a narrower expected type. An Int
// variable with the very same value still needs an explicit conversion.
pub fn integer(input: &str, negative: bool) -> Option<i128> {
    // Scala may include a unary minus in the literal token itself.
    let negative = negative || input.starts_with('-');
    let s = input
        .strip_prefix(['-', '+'])
        .unwrap_or(input)
        .trim_end_matches(['u', 'U']);
    if s.len() > 128 || !s.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let s = s.replace('_', "");
    let (radix, digits) = if let Some(n) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (16, n)
    } else if let Some(n) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        (2, n)
    } else {
        (10, s.as_str())
    };
    let n = i128::from_str_radix(digits, radix).ok()?;
    Some(if negative { -n } else { n })
}
impl Text {
    pub fn literal(&self, word: &str) -> Option<&'static str> {
        let ty = literal_type(word)?;
        if self.lang == Lang::Kotlin
            && word.len() >= 10
            && ty == "int"
            && integer(word, false).is_some_and(|n| i32::try_from(n).is_err())
        {
            return Some("long");
        }
        Some(ty)
    }
}
pub fn literal_type(s: &str) -> Option<&'static str> {
    if s.starts_with('"') {
        return Some("String");
    }
    if s.starts_with('\'') {
        return Some("char");
    }
    if matches!(s, "true" | "false") {
        return Some("boolean");
    }
    if s == "null" {
        return Some("null");
    }
    // Signed numeric literals can be one token in the Scala grammar.
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    if !s
        .trim_start_matches('.')
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_digit)
    {
        return None;
    }
    if s.ends_with(['u', 'U']) {
        return Some("kotlin.UInt");
    }
    if s.strip_suffix('L').is_some_and(|s| s.ends_with(['u', 'U'])) {
        return Some("kotlin.ULong");
    }
    let hex = s.starts_with("0x") || s.starts_with("0X");
    Some(match s.as_bytes().last()? {
        b'l' | b'L' => "long",
        b'f' | b'F' if !hex => "float",
        b'd' | b'D' if !hex => "double",
        _ if s.contains('.') || !hex && s.contains(['e', 'E']) => "double",
        _ => "int",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parsed(s: &str, lang: Lang) -> File {
        let f = File::parse("file:///p/Example.kt", Text::new(s.into(), lang), Some(1));
        assert!(f.text.errors.is_empty(), "{:?}", f.text.errors);
        f
    }
    #[test]
    fn java_declarations_and_scopes() {
        let f = parsed(
            r#"
package example;
import static java.util.Collections.*;
abstract class Store<T extends Number> extends Base<T> implements Face {
    List<? extends T> rows;
    interface Nested { String name(); }
    record Entry(String id, int count) {}
    <R> R get(List<R> values, String... other) {
        R head = values.get(0);
        if (head instanceof String label) { label.length(); }
        consume(label);
        values.forEach(item -> item.hashCode());
        return head;
    }
}"#,
            Lang::Java,
        );
        assert_eq!(f.imports[0].path, "java.util.Collections.*");
        assert!(f.imports[0].static_);
        assert_eq!(f.classes[0].parents, ["Base<T>", "Face"]);
        assert_eq!(f.classes[0].types[0].bounds, ["Number"]);
        assert_eq!(f.classes[1].name, "example.Store.Nested");
        let get = f.methods.iter().find(|m| m.name == "get").unwrap();
        assert_eq!(get.types[0].name, "R");
        assert_eq!(get.args, ["List<R>", "String[]"]);
        assert!(get.flags.contains(Flags::VARARGS));
        let record = f
            .methods
            .iter()
            .find(|m| m.name == "id" && m.origin == Origin::Getter)
            .unwrap();
        assert_eq!(record.result, "String");
        let calls: Vec<_> = (0..f.text.tokens.len())
            .filter(|&i| f.text.word(i) == "label")
            .map(|i| f.variable(i))
            .collect();
        assert_eq!(calls, [Some("String"), Some("String"), None]);
        assert_eq!(
            f.variable(f.text.index(f.text.source.find("item.hash").unwrap())),
            Some("?")
        );
    }

    #[test]
    fn kotlin_jvm_properties_and_defaults() {
        let f = parsed(
            r#"@file:JvmName("Extensions")
package example
import dto.Person as Customer
data class Box<out T>(val item:T, var id:Int = 0) {
    companion object {
        @JvmStatic fun make(s:String): Box<String> = Box(s)
    }
    @JvmOverloads fun label(x:String, y:Int=1, z:String="!"):String = x
}
fun Customer.fullName():String = name
"#,
            Lang::Kotlin,
        );
        assert_eq!(f.import_name(&f.imports[0]), "Customer");
        assert_eq!(f.classes[0].types[0].variance, 1);
        for name in ["getItem", "getId", "setId", "component1", "copy"] {
            assert!(
                f.methods
                    .iter()
                    .any(|m| m.owner == "example.Box" && m.name == name),
                "{name}"
            )
        }
        assert!(!f.methods.iter().any(|m| m.name == "setItem"));
        let lengths = f
            .methods
            .iter()
            .filter(|m| m.name == "label")
            .map(|m| m.args.len())
            .collect::<Vec<_>>();
        assert_eq!(lengths, [3, 2, 1]);
        assert!(
            f.methods
                .iter()
                .any(|m| m.name == "make" && m.owner == "example.Box" && m.static_())
        );
        assert!(f.methods.iter().any(|m| m.name == "fullName"
            && m.owner == "example.Extensions"
            && m.args == ["Customer"]));
    }

    #[test]
    fn scala_companions_implicit_clauses_and_imports() {
        let f = parsed(
            r#"package example
import lib.{Order => Sort, Thing, _}
case class Row[+T](item: T, var id: Int = 0) extends HasId {
    def order[U](key: U)(implicit s: Sort[U]): Int = 1
}
trait HasId { def id: Int }
object Row { def create(): Row[String] = Row("text") }
"#,
            Lang::Scala,
        );
        assert_eq!(
            f.imports
                .iter()
                .map(|i| (i.path.as_str(), f.import_name(i)))
                .collect::<Vec<_>>(),
            [
                ("lib.Order", "Sort"),
                ("lib.Thing", "Thing"),
                ("lib._", "_")
            ]
        );
        assert_eq!(f.classes[0].types[0].variance, 1);
        assert_eq!(f.classes[0].parents, ["HasId"]);
        let m = f.methods.iter().find(|m| m.name == "order").unwrap();
        assert_eq!(m.args, ["U", "Sort[U]"]);
        assert!(m.params[1].implicit);
        assert!(f.methods.iter().any(|m| m.name == "create" && m.static_()));
        assert!(
            f.methods
                .iter()
                .any(|m| m.name == "apply" && m.flags.contains(Flags::STATIC))
        );
        assert!(
            f.methods
                .iter()
                .any(|m| m.name == "id_$eq" && m.args == ["Int"])
        );
    }

    #[test]
    fn scala3_layout_and_extensions() {
        let f = parsed(
            "enum Color:\n  case Red, Green\nobject Extras:\n  extension (x: String)\n    def size2: Int = x.length * 2\n",
            Lang::Scala,
        );
        assert!(f.methods.iter().any(|m| m.name == "Red" && m.static_()));
        assert!(
            f.methods
                .iter()
                .any(|m| m.name == "size2" && m.receiver.as_deref() == Some("String"))
        );
    }
}
