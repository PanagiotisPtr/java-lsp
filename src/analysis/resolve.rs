//! Resolve one occurrence on the caller's snapshot. All JVM views of a
//! generated member retain the same (file, token) declaration identity.
mod body;
mod kotlin;
mod patterns;
use super::*;
use crate::{syntax::Binding, types::base};
use calls::Argument;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
};

type Memo<K, V> = RefCell<HashMap<K, (u8, Option<V>)>>;
type KotlinMethod = (Arc<crate::binary::BinaryClass>, usize);

#[derive(Default)]
pub(super) struct Scope<'a> {
    expected: OnceCell<HashMap<usize, (usize, &'a str)>>,
    patterns: RefCell<HashMap<usize, Rc<patterns::Matched>>>,
    ends: Memo<usize, Site>,
    initializers: OnceCell<HashMap<(&'a str, &'a str), usize>>,
    priming: Cell<bool>,
    pub(super) scala: scala::Scope<'a>,
    kotlin: RefCell<HashMap<String, Vec<KotlinMethod>>>,
}
#[derive(Default)]
struct Traversal<'a> {
    remaining: Cell<usize>,
    truncated: Cell<u32>,
    // Bodies are inferred before substituting the caller's type arguments.
    inferred: Memo<(&'a str, usize), String>,
}
pub(super) struct Resolver<'a> {
    pub w: &'a World,
    pub f: &'a File,
    pub java: Option<Arc<java::View>>,
    pub(super) locals: imbl::OrdMap<(&'a str, usize), (usize, String)>,
    pub(super) scope: Rc<Scope<'a>>,
    depth: u8,
    traversal: Rc<Traversal<'a>>,
}
pub(super) struct Entity<'a> {
    pub decl: Option<(&'a File, usize)>,
    pub member: Option<Member<'a>>,
    pub site: Site,
    pub issue: Option<String>,
    pub precise: bool,
}
impl File {
    // At a member name, skip an explicit Java type argument list in
    // receiver.<A,B>method or Type::<A,B>method. A trailing comparison,
    // a generic declaration and a shift must not start a selection.
    pub(super) fn java_witness(&self, at: usize) -> usize {
        let t = &self.text;
        if t.lang != Lang::Java || t.word(at.wrapping_sub(1)) != ">" {
            return at;
        }
        self.open_angle(at - 1)
            .filter(|&i| i >= 2 && matches!(t.word(i - 1), "." | "::"))
            .unwrap_or(at)
    }
    fn open_angle(&self, close: usize) -> Option<usize> {
        let mut depth = 1;
        for i in (0..close).rev() {
            match self.text.word(i) {
                ">" => depth += 1,
                "<" if depth == 1 => return Some(i),
                "<" => depth -= 1,
                ";" | "{" | "}" | "=" => break,
                _ => (),
            }
        }
        None
    }
}
impl<'a> Entity<'a> {
    fn simple(site: Site, decl: Option<(&'a File, usize)>) -> Self {
        Self {
            site,
            decl,
            member: None,
            issue: None,
            precise: true,
        }
    }
    pub(super) fn member(member: Member<'a>, ty: String) -> Self {
        Self {
            decl: member.decl(),
            site: Site {
                ty,
                static_: member.m.flags.contains(Flags::SINGLETON_RESULT),
                mutable: if member.lang() == Lang::Kotlin {
                    member
                        .m
                        .kotlin
                        .result_mutable
                        .or_else(|| types::mutability(&member.m.result))
                } else {
                    None
                },
            },
            member: Some(member),
            issue: None,
            precise: true,
        }
    }
    fn selected(best: calls::Choice<'a>) -> Self {
        let mut entity = Self::member(best.member, best.result);
        entity.issue = best.issue;
        entity.precise = best.precise && entity.issue.is_none();
        entity
    }
    pub fn location(&self, w: &World, f: &File) -> Option<Value> {
        if let Some((src, token)) = self.decl {
            return Some(json!({"uri":src.uri,"range":src.text.range(token)}));
        }
        if let Some(m) = &self.member {
            let loc = w.dependency_source(f, &m.m.owner, Some(&m.m))?;
            return Some(if loc.is_array() {
                loc
            } else {
                Value::Array(vec![loc])
            });
        }
        if self.site.static_ || f.text.lang == Lang::Scala && self.site.ty.ends_with('$') {
            return w.dependency_source(f, base(&self.site.ty), None);
        }
        None
    }
    pub fn result_type(&self, lang: Lang) -> std::borrow::Cow<'_, str> {
        if simple(&self.site.ty).starts_with("$anonymous")
            && let Some((src, _)) = self.decl
            && src.text.lang == Lang::Kotlin
        {
            return crate::syntax::qualified(&src.pkg, "<anonymous>").into();
        }
        if lang == Lang::Scala && simple(base(&self.site.ty)).starts_with("$anonymous") {
            let parents = types::arguments(&self.site.ty);
            return if parents.is_empty() {
                "<anonymous>".into()
            } else {
                scala::label(lang, &parents.join(" & ")).into_owned().into()
            };
        }
        scala::label(lang, &self.site.ty)
    }
    pub fn display(&self) -> String {
        if let Some(m) = &self.member {
            let mut s = display(&m.m);
            let ret = m.m.signature().1;
            if self.site.ty != "?" && ret == "?" {
                s.replace_range(..1, &self.result_type(m.lang()))
            }
            return s;
        }
        if self.site.static_ {
            return self.site.ty.clone();
        }
        if let Some((f, i)) = self.decl {
            return format!("{} {}", self.result_type(f.text.lang), f.text.word(i));
        }
        self.site.ty.clone()
    }
}
impl<'a> Resolver<'a> {
    pub fn new(w: &'a World, f: &'a File) -> Self {
        Self {
            java: w.java(f),
            ..Self::outline(w, f)
        }
    }
    pub fn outline(w: &'a World, f: &'a File) -> Self {
        Self {
            w,
            f,
            java: None,
            scope: Rc::default(),
            locals: Default::default(),
            depth: 0,
            traversal: Rc::default(),
        }
    }
    pub(super) fn nested(&self, f: &'a File) -> Option<Self> {
        // The traversal budget bounds one expression, not all the independent
        // occurrences in a diagnostic, highlighting or reference request.
        if self.depth == 0 {
            self.traversal.remaining.set(768);
        }
        if self.depth >= 48 || self.traversal.remaining.get() == 0 {
            self.traversal.truncated.update(|n| n.wrapping_add(1));
            return None;
        }
        self.traversal
            .remaining
            .set(self.traversal.remaining.get() - 1);
        Some(Self {
            w: self.w,
            f,
            java: if f.uri == self.f.uri {
                self.java.clone()
            } else {
                None
            },
            locals: if f.uri == self.f.uri {
                self.locals.clone()
            } else {
                Default::default()
            },
            scope: if f.uri == self.f.uri {
                self.scope.clone()
            } else {
                Rc::default()
            },
            depth: self.depth + 1,
            traversal: self.traversal.clone(),
        })
    }
    pub(super) fn class(&self, i: usize, ty: &str) -> Option<Entity<'a>> {
        let name = if self.f.text.lang == Lang::Kotlin
            && self.f.classes.len() > 1
            && !ty.contains('.')
            && let Some(owner) = self.f.owner(i)
            && let Some(nested) = self
                .f
                .classes
                .iter()
                .find(|c| c.name.rsplit_once('.') == Some((&owner.name, ty)))
        {
            Some(nested.name.clone())
        } else if self.f.text.lang == Lang::Scala && self.f.text.word(i + 1) == "." {
            self.w.selection_owner(self.f, i, ty)
        } else {
            self.w.class_at(self.f, i, ty)
        }
        .or_else(|| {
            if self.f.text.lang == Lang::Scala
                && ty.starts_with(char::is_uppercase)
                && !ty.contains('.')
            {
                return self.f.imports_at(i).rev().find_map(|imp| {
                    let (path, key) = imp.path.rsplit_once('.')?;
                    let key = if matches!(key, "*" | "_") {
                        ty
                    } else if self.f.import_name(imp) == ty {
                        key
                    } else {
                        return None;
                    };
                    let parent = self.value_owner(imp, path)?;
                    self.w
                        .class_at(self.f, i, &qualified(base(&parent.ty), key))
                });
            }
            let mapped = types::mapped(self.f.text.lang, ty);
            (self.f.text.lang == Lang::Kotlin && mapped != ty && types::boxed(mapped) != mapped)
                .then(|| types::boxed(mapped).to_owned())
        })?;
        let decl = self.w.source(self.f, &name).map(|(_, f, i)| (f, i));
        if self.f.text.lang == Lang::Java
            && decl.is_some_and(|(src, _)| src.text.lang == Lang::Java)
        {
            self.w.class_flags_at(self.f, i, &name)?;
        }
        let site = if self.f.text.lang == Lang::Scala && name.ends_with('$') {
            Site::instance(name)
        } else {
            Site::class(name)
        };
        Some(Entity::simple(site, decl))
    }
    fn package_value(&self, i: usize, name: &str) -> Option<Entity<'a>> {
        let f = self.f;
        let entries = self.w.exports.get(name)?;
        if f.scala_declaration(i, name, true).is_some() {
            return None;
        }
        let (src, m) = entries.iter().find_map(|(src, j)| {
            let m = &src.methods[*j];
            let pkg = m.owner.strip_suffix(".package")?;
            (src.text.lang == Lang::Scala
                && m.field()
                && f.imports_member(i, src, m, name)
                && self.w.visible(f, &src.uri)
                && self.w.accessible(f, i, Some(src), m)
                && !f
                    .imports_at(i)
                    .any(|imp| f.import_name(imp) == name && imp.path != qualified(pkg, name)))
            .then_some((src, m))
        })?;
        let mut entity = self.declared(src, m.token, name)?;
        entity.site.static_ = m.result.ends_with(".type")
            || m.result == "?"
                && src.text.name(m.body.end.wrapping_sub(1)) == simple(&entity.site.ty);
        Some(entity)
    }
    fn interpolator(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        let name = f.text.word(i);
        let site = Site::instance("scala.StringContext");
        let mut methods = self.w.select_members(f, i, &site, false, false, Some(name));
        if methods.is_empty() {
            methods.extend(self.extensions(i, Some(name), &site));
            methods.extend(self.view_members(i, &site, Some(name)));
        }
        let mut methods = methods.into_iter().filter(|m| {
            m.m.name == name && !m.m.field() && !(m.m.args.is_empty() && m.m.result.ends_with('$'))
        });
        let target = methods.next()?;
        if methods.next().is_some() {
            return None;
        }
        let result = target.m.signature().1;
        let ty = target
            .source
            .map_or_else(|| result.into(), |src| self.w.ty(src, result));
        Some(Entity::member(target, ty))
    }

    fn value(&self, word: &str) -> Option<String> {
        self.f.text.literal(word).map(|v| {
            if v == "String" {
                "java.lang.String".into()
            } else {
                v.into()
            }
        })
    }
    pub fn expr(&self, r: Range<usize>) -> Option<String> {
        if r.is_empty() {
            return None;
        }
        let f = self.f;
        let t = &f.text;
        if t.lang == Lang::Kotlin && t.word(r.start) == "[" && f.pair(r.start) == Some(r.end - 1) {
            // Array literals in annotation arguments.
            let child = self.nested(f)?;
            let mut element = None::<String>;
            for item in f.arguments(r.start, false)? {
                let ty = child.expr(item)?;
                element = Some(match element {
                    Some(old) => self.join(&old, &ty, 0),
                    None => ty,
                });
            }
            return Some(format!("{}[]", element.as_deref().unwrap_or("?")));
        }
        if t.lang == Lang::Kotlin
            && t.word(r.start) == "object"
            && let Some(c) = f
                .classes
                .iter()
                .find(|c| c.body.end == r.end && c.body.start > r.start)
            && c.flags.contains(Flags::LOCAL)
        {
            return Some(c.name.clone());
        }
        if t.lang == Lang::Kotlin && t.word(r.start) == "return@" && r.len() > 2 {
            return self.nested(f)?.expr(r.start + 2..r.end);
        }
        if t.lang == Lang::Kotlin && t.word(r.start) == "by" {
            let child = self.nested(f)?;
            let ty = child.expr(r.start + 1..r.end)?;
            return self.delegate(r.start, &ty);
        }
        if t.lang == Lang::Kotlin
            && matches!(t.word(r.start), "throw" | "return" | "continue" | "break")
        {
            return Some("kotlin.Nothing".into());
        }
        if t.lang != Lang::Java
            && let Some(body) = f.bodies.get(&(r.start, r.end))
        {
            return self.nested(f)?.expression_result(body, r.start);
        }
        if t.lang == Lang::Scala {
            if r.len() >= 2
                && (t.word(r.end - 1) == "_" && id(t.word(r.end - 2))
                    || t.word(r.start) == "("
                        && f.pair(r.start)
                            .is_some_and(|j| j + 1 < r.end && t.word(j + 1) == "=>"))
            {
                return self.nested(f)?.scala_function(r);
            }
            if matches!(t.word(r.start), "throw" | "return") {
                return Some("scala.runtime.Nothing$".into());
            }
            if r.len() == 2 && t.word(r.start) == "(" && t.word(r.start + 1) == ")" {
                return Some("void".into());
            }
        }
        if r.len() >= 3 && !f.operators.is_empty() {
            let from = f.operators.partition_point(|(i, _)| *i <= r.start);
            if let Some((op, _)) = f.operators[from..]
                .iter()
                .take_while(|(i, _)| *i < r.end)
                .find(|(_, s)| *s == r)
            {
                // Scala permits symbolic operators returning non-boolean
                // values, including && on Spark columns.
                if t.lang == Lang::Scala
                    && (matches!(t.word(*op), "==" | "!=")
                        || matches!(t.word(*op), "&&" | "||")
                            && matches!(t.word(r.start), "!" | "true" | "false"))
                {
                    return Some("boolean".into());
                }
                if let Some(e) = self.operator(*op, &r) {
                    return Some(e.site.ty);
                }
            }
        }
        if t.lang == Lang::Scala
            && r.len() >= 3
            && t.word(r.start) == "_"
            && t.word(r.start + 1) == ":"
        {
            return Some(self.w.ty_at(f, r.start, &self.spell(r.start + 2..r.end)));
        }
        if r.len() == 1
            && let Some(lit) = self.value(t.word(r.start))
        {
            return Some(lit);
        }
        if let Some(view) = &self.java
            && let Some((ty, _)) = view.ty(f, r.end - 1)
        {
            return Some(ty);
        }
        if t.word(r.start) == "("
            && let Some(close) = f.pair(r.start)
        {
            if close + 1 == r.end {
                let child = self.nested(f)?;
                if t.lang == Lang::Scala
                    && let Some(parts) = f.arguments(r.start, false)
                    && parts.len() > 1
                {
                    let args = parts
                        .into_iter()
                        .map(|arg| {
                            child
                                .expr(arg)
                                .map(|s| types::argument(t.lang, &s).to_string())
                        })
                        .collect::<Option<Vec<_>>>()?;
                    return Some(format!("scala.Tuple{}<{}>", args.len(), args.join(", ")));
                }
                return child.expr(r.start + 1..close);
            }
            if f.text.lang == Lang::Java
                && close + 1 < r.end
                && !matches!(t.word(close + 1), "." | "::" | "[" | "+" | "-" | "*" | "/")
            {
                return Some(self.w.ty_at(f, r.start, &self.spell(r.start + 1..close)));
            }
        }
        let mut i = r.start;
        while i < r.end {
            match t.word(i) {
                "(" | "[" | "{" | "\u{24}{" => i = f.pair(i).unwrap_or(i),
                "<" if f.pair(i).is_some_and(|j| j > i && j < r.end) => i = f.pair(i)?,
                "in" | "!in" | "is" | "!is" | "===" | "!==" if t.lang == Lang::Kotlin => {
                    return Some("boolean".into());
                }
                "<" | ">"
                    if t.lang != Lang::Java
                        && i > r.start
                        && i + 1 < r.end
                        && (t.lang == Lang::Kotlin && f.pair(i).is_none()
                            || t.tokens[i - 1].end() < t.tokens[i].start()) =>
                {
                    return Some("boolean".into());
                }
                "instanceof" if t.lang == Lang::Java => return Some("boolean".into()),
                "==" | "!=" | "<=" | ">=" | "&&" | "||" => {
                    return Some("boolean".into());
                }
                "?:" if t.lang == Lang::Kotlin => {
                    let child = self.nested(f)?;
                    let Some(left) = child.expr(r.start..i) else {
                        return child.expr(i + 1..r.end).filter(|t| t != "kotlin.Nothing");
                    };
                    let Some(rhs) = child.expr(i + 1..r.end) else {
                        return Some(left);
                    };
                    if rhs == "kotlin.Nothing" || left.trim_end_matches('?') == rhs {
                        return Some(left.trim_end_matches('?').into());
                    }
                    if left == "null" || self.w.conversion(f, &left, &rhs).is_some() {
                        return Some(rhs);
                    }
                    return Some(left.trim_end_matches('?').into());
                }
                "as" | "as?" if t.lang == Lang::Kotlin => {
                    if let Some(op) = (i + 1..r.end).find(|&j| {
                        matches!(t.word(j), "?:" | "==" | "!=" | "is" | "!is" | "&&" | "||")
                    }) {
                        i = op;
                        continue;
                    }
                    let raw = self.spell(i + 1..r.end);
                    let mut ty = self.w.ty_at(f, i, &raw);
                    if t.word(i) == "as?" || types::nullable(&raw) {
                        ty = types::boxed(&ty).to_owned() + "?";
                    }
                    return Some(ty);
                }
                "->" if t.lang == Lang::Scala && i > r.start => {
                    let child = self.nested(f)?;
                    return Some(format!(
                        "scala.Tuple2<{}, {}>",
                        types::argument(t.lang, &child.expr(r.start..i)?),
                        types::argument(t.lang, &child.expr(i + 1..r.end)?)
                    ));
                }
                "+" | "-" | "*" | "/" | "%" if i > r.start => {
                    let child = self.nested(f)?;
                    let left = child.expr(r.start..i);
                    let right = child.expr(i + 1..r.end);
                    if t.word(i) == "+"
                        && [left.as_deref(), right.as_deref()].contains(&Some("java.lang.String"))
                    {
                        return Some("java.lang.String".into());
                    }
                    for ty in ["double", "float", "long", "int"] {
                        if left.as_deref() == Some(ty) || right.as_deref() == Some(ty) {
                            return Some(ty.into());
                        }
                    }
                    return left.or(right);
                }
                "->" | "=>" => return None,
                _ => (),
            }
            i += 1
        }
        let site = self.nested(f)?.end(r.end - 1)?;
        if t.lang == Lang::Scala
            && site.static_
            && self.w.source(f, &site.ty).is_none()
            && let Some(module) = self.w.libraries(f).scala_module(&site.ty)
        {
            return Some(module);
        }
        Some(site.ty)
    }
    pub(super) fn spell(&self, r: Range<usize>) -> String {
        r.map(|i| match self.f.text.word(i) {
            "with" if self.f.text.lang == Lang::Scala => " with ",
            "<:" => " <: ",
            ">:" => " >: ",
            word => word,
        })
        .collect()
    }
    // A chain of receivers and inferred locals can exceed the recursion
    // budget even when every individual step is trivial. Evaluate the
    // endpoints in dependency order, including forward references.
    fn prime_chain(&self, mut i: usize) {
        let f = self.f;
        let t = &f.text;
        let mut pending = Vec::new();
        let cache = self.scope.ends.borrow();
        while pending.len() < 256 && cache.len() + pending.len() < 4096 {
            let at = if matches!(t.word(i), ")" | "}") {
                let Some((at, _)) = f.pair(i).and_then(|j| self.call_token(j)) else {
                    break;
                };
                at
            } else {
                i
            };
            let next = if at >= 2 && matches!(t.word(at - 1), "." | "?.") {
                at - 2
            } else if let Some(b) = f.binding(at)
                && b.ty == "?"
                && !b.value.is_empty()
                && b.value.end <= at
            {
                b.value.end - 1
            } else if let Some(owner) = f.owner(at)
                && let Some(&j) = self
                    .scope
                    .initializers
                    .get_or_init(|| {
                        f.methods
                            .iter()
                            .filter(|m| m.result == "?" && m.args.is_empty() && !m.body.is_empty())
                            .map(|m| ((m.owner.as_str(), m.name.as_str()), m.body.end - 1))
                            .collect()
                    })
                    .get(&(owner.name.as_str(), t.name(at)))
            {
                j
            } else {
                break;
            };
            if cache.contains_key(&next) || pending.contains(&next) {
                break;
            }
            pending.push(next);
            i = next;
        }
        drop(cache);
        if pending.len() < 4 {
            return;
        }
        self.scope.priming.set(true);
        for at in pending.into_iter().rev() {
            if self.traversal.remaining.get() == 0 || self.end(at).is_none() {
                break;
            }
        }
        self.scope.priming.set(false);
    }
    pub fn end(&self, i: usize) -> Option<Site> {
        if self.java.is_some() || !self.locals.is_empty() {
            return self.end_inner(i);
        }
        self.memo(
            &self.scope.ends,
            i,
            4096,
            |s| &s.ty,
            || {
                if self.depth >= 6 && self.f.text.lang != Lang::Java && !self.scope.priming.get() {
                    self.prime_chain(i);
                }
                self.end_inner(i)
            },
        )
    }
    // A pending entry breaks recursion through assignments and properties.
    // Reuse a depth-limited answer only in an equally deep or deeper query.
    // A shallower caller can finish the job and replace the partial answer.
    fn memo<K: Copy + Eq + std::hash::Hash, V: Clone>(
        &self,
        memo: &Memo<K, V>,
        key: K,
        limit: usize,
        ty: impl Fn(&V) -> &str,
        infer: impl FnOnce() -> Option<V>,
    ) -> Option<V> {
        let state = &self.traversal;
        if let Some((depth, value)) = memo.borrow().get(&key)
            && self.depth >= *depth
        {
            if *depth != 0 {
                state.truncated.update(|n| n.wrapping_add(1));
            }
            return value.clone();
        }
        memo.borrow_mut().insert(key, (0, None));
        let cuts = state.truncated.get();
        let value = infer();
        let mut memo = memo.borrow_mut();
        if memo.len() <= limit
            && state.remaining.get() > 0
            && let Some(s) = value.as_ref().map(ty)
            && s != "?"
            && s.len() <= 1024
        {
            let depth = if cuts == state.truncated.get() {
                0
            } else {
                self.depth.max(1)
            };
            memo.insert(key, (depth, value.clone()));
        } else {
            memo.remove(&key);
        }
        value
    }
    // Keep an anonymous class's identity for its own members. The
    // constructor can infer its actual superclass only in the enclosing
    // expression, so carry the instantiated parents with this particular use.
    fn anonymous(&self, c: &crate::syntax::Class) -> Site {
        let f = self.f;
        let mut parents = self.w.parents(f, &c.name);
        if let Some(first) = parents.first_mut()
            && let Some(&(_, close)) = f
                .scala
                .anon_calls
                .iter()
                .find(|&&(token, _)| token == c.token)
            && let Some(call) = self.nested(f).and_then(|r| r.end(close))
            && base(&call.ty) == base(first)
            && call.ty.contains('<')
        {
            *first = call.ty;
        }
        Site::instance(format!("{}<{}>", c.name, parents.join(", ")))
    }
    fn enclosing_class(&self, i: usize) -> Option<&'a crate::syntax::Class> {
        let f = self.f;
        if f.text.lang == Lang::Scala && i >= 2 && f.text.word(i - 1) == "." {
            let outer = f.text.name(i - 2);
            return f
                .classes
                .iter()
                .rev()
                .find(|c| simple(&c.name) == outer && c.body.contains(&i));
        }
        f.owner(i)
    }
    fn end_inner(&self, i: usize) -> Option<Site> {
        let f = self.f;
        let t = &f.text;
        if let Some(v) = &self.java
            && let Some((ty, static_)) = v.ty(f, i)
        {
            return Some(Site {
                ty,
                static_,
                mutable: None,
            });
        }
        if t.lang == Lang::Scala && t.word(i).starts_with('"') {
            let open = f.pair(i).unwrap_or(i);
            if let Some(j) = open.checked_sub(1)
                && f.interpolation(j)
                && !matches!(t.word(j), "s" | "f" | "raw")
            {
                return self.interpolator(j).map(|x| x.site);
            }
        }
        if let Some(ty) = self.value(t.word(i)) {
            return Some(Site::instance(ty));
        }
        match t.word(i) {
            "this" => {
                return self.implicit_receiver(i).or_else(|| {
                    let owner = self.enclosing_class(i)?;
                    if t.lang == Lang::Scala && simple(&owner.name).starts_with("$anonymous") {
                        return Some(self.anonymous(owner));
                    }
                    if t.lang == Lang::Scala && owner.flags.contains(Flags::OBJECT) {
                        return Some(Site::class(&owner.name));
                    }
                    Some(if t.lang == Lang::Java {
                        Site::instance(&owner.name)
                    } else {
                        Site::owner(owner)
                    })
                });
            }
            "super" => {
                let owner = self.enclosing_class(i)?;
                if t.lang == Lang::Scala && simple(&owner.name).starts_with("$anonymous") {
                    let site = self.anonymous(owner);
                    return Some(Site::instance(*types::arguments(&site.ty).first()?));
                }
                if t.lang == Lang::Scala
                    && let Some(parent) = owner.parents.first()
                {
                    return Some(Site::instance(self.w.scoped_ty(
                        f,
                        owner.token,
                        &owner.name,
                        parent,
                    )));
                }
                return Some(Site::instance(
                    self.w.parents(f, &owner.name).first()?.clone(),
                ));
            }
            "++" | "--" if t.lang == Lang::Kotlin => return self.nested(f)?.end(i.checked_sub(1)?),
            "!!" | "!" if t.lang == Lang::Kotlin => {
                let mut site = self.nested(f)?.end(i.checked_sub(1)?)?;
                site.ty = site.ty.trim_end_matches('?').into();
                return Some(site);
            }
            "}" if t.lang != Lang::Java => {
                let open = f.pair(i)?;
                if t.lang == Lang::Scala
                    && let Some(c) = f.classes.iter().find(|c| {
                        c.token == open && c.body.start == open && c.flags.contains(Flags::LOCAL)
                    })
                {
                    return Some(self.anonymous(c));
                }
                // In try { ... } catch (...) { ... }?.f() the receiver
                // is the value of the whole conditional.
                if t.lang == Lang::Kotlin
                    && matches!(t.word(i + 1), "?." | ".")
                    && let Some((&(start, _), body)) =
                        f.bodies.range(..=(open, usize::MAX)).rev().take(64).find(
                            |&(&(start, end), body)| {
                                end == i + 1
                                    && matches!(t.word(start), "try" | "when")
                                    && matches!(body, crate::syntax::Body::Branches(_))
                            },
                        )
                {
                    return self
                        .nested(f)?
                        .expression_result(body, start)
                        .map(Site::instance);
                }
                let (method, _) = self.call_token(open)?;
                return self.read_site(method);
            }
            ")" => {
                let open = f.pair(i)?;
                if t.lang == Lang::Kotlin && matches!(t.word(open.wrapping_sub(1)), "!!" | "]") {
                    let next = self.nested(f)?;
                    let value = next.end(open - 1)?;
                    let args = next.arguments(open)?;
                    return next
                        .select(next.callable(open, &value), &args, Some(&value), &[], open)
                        .map(|c| Site::instance(c.result));
                }
                if let Some((method, _)) = self.call_token(open) {
                    // An unresolved call does not have the type of its argument.
                    return self.read_site(method);
                }
                // Keep Scala tuple delimiters when the tuple itself is a receiver.
                let range = if t.lang == Lang::Scala {
                    open..i + 1
                } else {
                    open + 1..i
                };
                return self.nested(f)?.expr(range).map(Site::instance);
            }
            "]" => {
                let open = f.pair(i)?;
                if t.lang == Lang::Kotlin
                    && let Some(span) = f.operator(open)
                    && span.end == i + 1
                    && let Some(found) = self.operator(open, span)
                {
                    return Some(found.site);
                }
                let xs = self.nested(f)?.end(open.checked_sub(1)?)?;
                if t.lang == Lang::Scala {
                    return Some(xs);
                }
                if t.lang == Lang::Kotlin
                    && matches!(
                        xs.ty.as_str(),
                        "java.lang.String" | "java.lang.CharSequence"
                    )
                {
                    return Some(Site::instance("char"));
                }
                let item = xs
                    .ty
                    .strip_suffix("[]")
                    .or_else(|| types::arguments(&xs.ty).last().copied())?;
                return Some(Site::instance(if t.lang == Lang::Kotlin {
                    calls::value(t.lang, item)
                } else {
                    item
                }));
            }
            _ => (),
        }
        self.read_site(i)
    }
    fn read_site(&self, i: usize) -> Option<Site> {
        let entity = self.nested(self.f)?.at(i)?;
        let mut site = entity.site;
        if self.f.text.lang == Lang::Kotlin
            && site.ty.trim_end_matches('?').ends_with("<?>")
            && !matches!(self.f.text.word(i + 1), "." | "?." | "::" | "[")
            && let Some(m) = entity.member
            && let Some(upper) = self.receiver_bound(&m)
        {
            site.ty = site.ty.replacen("<?>", &format!("<? extends {upper}>"), 1);
        }
        Some(site)
    }
    /// Recover the expected function argument for queries inside a lambda,
    /// including an implicit Kotlin 'it'. The enclosing call resolves the body
    /// with its own local bindings, avoiding recursion through this lookup.
    fn expected_function(&self, i: usize) -> Option<(usize, String, bool)> {
        self.expected_param(i, None).filter(|(_, ty, _)| {
            ty.starts_with("scala.Function")
                || ty.starts_with("scala.PartialFunction")
                || ty.starts_with("kotlin.jvm.functions.Function")
        })
    }
    pub(super) fn contextual_argument(&self, i: usize, end: usize) -> Option<String> {
        if (self.depth != 0 && (self.f.text.lang != Lang::Scala || self.depth > 6))
            || !matches!(self.f.text.word(end), "," | ")")
        {
            return None;
        }
        self.expected_param(i, Some(end)).map(|(_, ty, _)| ty)
    }
    fn expected_param(&self, i: usize, end: Option<usize>) -> Option<(usize, String, bool)> {
        let f = self.f;
        let t = &f.text;
        if t.lang == Lang::Java || !self.locals.is_empty() {
            return None;
        }
        let open = f.scala.placeholder(i).map(|p| p.0).or_else(|| {
            let mut list =
                end.is_some() || t.lang == Lang::Scala || t.word(i.wrapping_sub(1)) == "::";
            f.openers(i)
                .find(|&(j, k)| {
                    let brace = t.word(j) == "{";
                    if !(brace || list && t.word(j) == "(") {
                        return false;
                    }
                    if t.lang == Lang::Kotlin && brace {
                        if !matches!(
                            f.bodies.get(&(j, k + 1)),
                            Some(crate::syntax::Body::Lambda(..))
                        ) {
                            return false;
                        }
                        if t.word(j.wrapping_sub(1)) == "=" && self.annotation_at(k + 1).is_some() {
                            return true;
                        }
                        // A lambda inside parentheses belongs to the enclosing
                        // argument list, even when it is a named argument.
                        if matches!(t.word(j.wrapping_sub(1)), "," | "(" | "=") {
                            list = true;
                            return false;
                        }
                    }
                    self.call_token(j).is_some()
                })
                .map(|(open, _)| open)
        })?;
        if t.lang == Lang::Kotlin && t.word(open) == "{" && t.word(open.wrapping_sub(1)) == "=" {
            let (token, raw) = self.annotation_at(f.pair(open)? + 1)?;
            let ty = self.w.ty_at(f, token, raw);
            return Some((
                open,
                self.kotlin_sam(token, &ty).unwrap_or(ty),
                types::receiver_function(raw),
            ));
        }
        let (call, _) = self.call_token(open)?;
        if t.lang == Lang::Kotlin
            && !matches!(t.word(call), "this" | "super")
            && matches!(
                t.word(call.wrapping_sub(1)),
                "fun" | "class" | "object" | ":" | "interface"
            )
        {
            return None;
        }
        let child = self.nested(f)?;
        let m = if end.is_some() && self.depth != 0 {
            // In a nested call the parent may still be evaluating this
            // very argument. Only a unique declaration can constrain it.
            let count = f.arguments(open, false)?.len();
            let m = unique(child.signatures(call).into_iter().filter(|m| {
                let n = m.m.args.len().saturating_sub(m.hidden(t.lang));
                count == n
                    || m.m.flags.contains(Flags::VARARGS)
                    || m.m.params.iter().any(|p| {
                        p.optional || p.implicit || p.passing == crate::syntax::Passing::Repeated
                    })
            }))?;
            if !m.m.types.is_empty() {
                return None;
            }
            m
        } else {
            let resolved = child.at(call)?;
            if t.lang == Lang::Kotlin
                && t.word(open) == "{"
                && resolved
                    .member
                    .as_ref()
                    .is_none_or(|m| m.m.flags.contains(Flags::TYPE_ALIAS))
            {
                return self
                    .kotlin_sam(call, &resolved.site.ty)
                    .map(|ty| (open, ty, false));
            }
            resolved.member?
        };
        let params = m.m.signature().0;
        let mut start = open;
        let mut index = params.len().checked_sub(1)?;
        if t.lang == Lang::Scala {
            // Recover the argument's ordinal across curried lists, including
            // placeholder sections inside an argument of a nested call.
            let mut first = open;
            let mut group = 0;
            let skip = m.hidden(t.lang);
            index = skip;
            while first > 0 && t.word(first - 1) == ")" {
                first = f.pair(first - 1)?;
                index += f.arguments(first, false)?.len();
                group += 1;
            }
            if group > 0
                && let Some(n) = m.m.params.iter().skip(skip).position(|p| p.group == group)
            {
                index = skip + n;
            }
        }
        if t.word(open) == "(" {
            let args = f.arguments(open, false)?;
            let n = args.iter().position(|arg| arg.contains(&i))?;
            if end.is_some_and(|last| last != args[n].end) {
                return None;
            }
            let a = args[n].start;
            start = a.saturating_sub(1);
            index = if t.word(a + 1) == "=" {
                (0..params.len()).find(|&j| m.param_name(j) == Some(t.word(a)))?
            } else if t.lang == Lang::Scala {
                index + n
            } else {
                m.hidden(t.lang) + n
            };
        }
        let param = params.get(index)?;
        let ty = m
            .source
            .map_or_else(|| param.clone(), |src| self.w.ty_at(src, m.m.token, param));
        if t.lang == Lang::Scala
            && m.m
                .params
                .get(index)
                .is_some_and(|p| p.passing == crate::syntax::Passing::ByName)
            && let Some(value) = types::arguments(&ty).first()
        {
            return Some((start, types::scala_value(value).into(), false));
        }
        let extension = m.m.params.get(index).is_some_and(|p| p.extension);
        Some((start, self.kotlin_sam(call, &ty).unwrap_or(ty), extension))
    }

    fn lambda_input(&self, i: usize) -> Option<String> {
        let t = &self.f.text;
        let annotated = if t.lang == Lang::Scala
            && let Some(b) = self.f.local(i)
            && b.token == i
            && b.parameter
            && b.ty == "?"
            && let Some(target) = self.annotated_target(b.scope.end)
            && target.starts_with("scala.Function")
        {
            let mut j = i;
            while j >= 2 && t.word(j - 1) == "," && id(t.word(j - 2)) {
                j -= 2
            }
            Some((j.saturating_sub(1), target, false))
        } else {
            None
        };
        let (open, ty, extension) = annotated.or_else(|| self.expected_function(i))?;
        let index = usize::from(extension)
            + if t.word(i) == "it" && self.f.binding(i).is_none()
                || t.lang == Lang::Kotlin && self.f.binding(i).is_some_and(|b| b.component != 0)
            {
                0
            } else if t.word(i) == "_" {
                self.f.scala.placeholder(i)?.1
            } else {
                (open + 1..i).filter(|&j| t.word(j) == ",").count()
            };
        let mut inputs = types::arguments(&ty);
        inputs.pop()?;
        if t.lang == Lang::Scala
            && inputs.len() == 1
            && inputs[0].starts_with("scala.Tuple")
            && (t.word(i.wrapping_sub(1)) == "," || t.word(i + 1) == ",")
            && self.w.languages(&self.f.uri).0.starts_with('3')
        {
            inputs = types::arguments(inputs[0]);
        }
        let item = inputs.get(index)?.trim_start_matches("? super ");
        if t.lang == Lang::Kotlin {
            if item == "?" {
                return Some("java.lang.Object?".into());
            }
            if base(item) == "java.util.Map$Entry" && item.contains('?') {
                return types::kotlin_entry(item);
            }
        }
        Some(calls::value(t.lang, item).into())
    }

    pub(super) fn iteration_item(&self, ty: &str) -> Option<String> {
        let f = self.f;
        if let Some(item) = ty.strip_suffix("[]") {
            return Some(if f.text.lang == Lang::Kotlin && item == "?" {
                "java.lang.Object?".into()
            } else {
                item.into()
            });
        }
        if f.text.lang == Lang::Kotlin && types::base(ty) == "java.util.Map" {
            return types::kotlin_entry(ty);
        }
        let item = match ty {
            "kotlin.ranges.IntRange" | "kotlin.ranges.IntProgression" => "int",
            "kotlin.ranges.LongRange" | "kotlin.ranges.LongProgression" => "long",
            "kotlin.ranges.CharRange"
            | "kotlin.ranges.CharProgression"
            | "java.lang.String"
            | "java.lang.CharSequence" => "char",
            _ => {
                let parents: &[&str] = if f.text.lang == Lang::Scala {
                    &[
                        "scala.collection.IterableOnce",
                        "scala.collection.TraversableOnce",
                        "scala.Option",
                    ]
                } else {
                    &[
                        "java.lang.Iterable",
                        "kotlin.sequences.Sequence",
                        "java.util.Iterator",
                    ]
                };
                let supertype = parents.iter().find_map(|p| self.w.supertype(f, ty, p))?;
                let item = types::arguments(&supertype)
                    .first()?
                    .trim_start_matches("? extends ");
                if f.text.lang == Lang::Kotlin && item == "?" {
                    return Some("java.lang.Object?".into());
                }
                return Some(calls::value(f.text.lang, item).into());
            }
        };
        Some(item.into())
    }
    pub(super) fn binding(&self, b: &'a Binding, i: usize) -> Entity<'a> {
        let f = self.f;
        let mut ty = if f.text.lang != Lang::Java
            && let Some((_, _, name)) = self.w.type_alias(f, b.token, &b.ty)
        {
            name
        } else {
            self.w.ty_at(f, b.token, &b.ty)
        };
        if matches!(ty.as_str(), "?" | "var")
            && !b.value.is_empty()
            && (b.token == i || b.value.end <= i)
        {
            if let Some(t) = self.nested(f).and_then(|r| r.expr(b.value.clone())) {
                ty = if matches!(
                    (f.text.lang, f.text.word(b.value.start.wrapping_sub(1))),
                    (Lang::Kotlin, "in") | (Lang::Scala, "<-") | (Lang::Java, ":")
                ) {
                    self.iteration_item(&t)
                        .or_else(|| {
                            self.w
                                .variable_bounds(f, b.token, &t)?
                                .into_iter()
                                .find_map(|bound| self.iteration_item(&bound))
                        })
                        .unwrap_or(ty)
                } else {
                    t
                };
            }
        } else if ty == "?"
            && f.text.lang == Lang::Scala
            && let Some(pattern) = self.matched(b.token)
        {
            ty.clone_from(&pattern.ty);
        } else if ty == "?"
            && b.value.is_empty()
            && let Some(inferred) = self.lambda_input(b.token)
        {
            ty = inferred;
        } else if types::nullable(&b.ty) && !ty.ends_with('?') {
            ty.push('?')
        }
        if let Some((inferred, false)) = self.java.as_ref().and_then(|v| v.ty(f, i)) {
            ty = inferred
        }
        if b.component != 0 && b.ty == "?" {
            ty = self
                .component_type(b.token, &ty, b.component)
                .unwrap_or_else(|| "?".into());
        }
        let property = b
            .parameter
            .then(|| f.declared_method(b.token))
            .flatten()
            .filter(|m| m.flags.contains(Flags::PROPERTY));
        let site = if property.is_some_and(|m| !m.stable_field()) {
            Site::instance(ty)
        } else {
            self.refined(i, ty)
        };
        let mut entity = Entity::simple(site, Some((f, b.token)));
        if f.text.lang == Lang::Kotlin {
            entity.site.mutable = types::mutability(&b.ty);
            if b.ty == "?"
                && !b.value.is_empty()
                && f.text.word(b.value.end - 1) == ")"
                && base(&entity.site.ty).starts_with("java.util.")
            {
                entity.site.mutable = self
                    .nested(f)
                    .and_then(|r| r.end(b.value.end - 1))
                    .filter(|s| s.ty == entity.site.ty)
                    .and_then(|s| s.mutable);
            }
        }
        // A primary constructor property remains a class member inside
        // the body, even when accessed through the lexical parameter.
        if f.text.lang != Lang::Java
            && let Some(m) = property
        {
            entity.member = Some(Member {
                source: Some(f),
                m: m.clone(),
            });
        }
        entity
    }
    fn refined(&self, i: usize, mut ty: String) -> Site {
        use crate::syntax::Fact;
        if self.f.text.lang == Lang::Kotlin {
            match self.f.refinement(i) {
                Some(Fact::NonNull) => ty.truncate(ty.trim_end_matches('?').len()),
                Some(Fact::Is(name)) => {
                    let mut cast = self.smart_cast(i, &ty, name);
                    if types::nullable(name) && !cast.ends_with('?') {
                        cast.push('?');
                    }
                    // For a type parameter the test provides an additional
                    // bound, as in "T : Sized" tested against a Named value.
                    if cast != ty
                        && (self.f.type_variable(i, &ty).is_some()
                            || ty.contains('<')
                                && cast.contains('<')
                                && self.w.convertible(self.f, i, &cast, &ty, 0).is_none())
                    {
                        cast.push_str(" & ");
                        cast.push_str(&ty);
                    }
                    ty = cast;
                }
                Some(Fact::Null) if self.f.type_variable(i, &ty).is_some() => {
                    ty = format!("kotlin.Nothing? & {ty}")
                }
                _ => (),
            }
        }
        Site::instance(ty)
    }
    fn smart_cast(&self, i: usize, ty: &str, name: &str) -> String {
        let cast = self.w.ty_at(self.f, i, name);
        if cast == "java.util.RandomAccess" && ty.contains('<')
            || base(ty) != base(&cast) && self.w.supertype(self.f, ty, base(&cast)).is_some()
        {
            return ty.into();
        }
        if (!cast.contains('<')
            || types::arguments(&cast).iter().all(|&s| s == "?")
                && self.w.supertype(self.f, &cast, base(ty)).is_some())
            && ty.contains('<')
            && self.w.parameters(self.f, base(&cast)).len() == types::arguments(ty).len()
        {
            format!("{}<{}>", base(&cast), types::arguments(ty).join(", "))
        } else {
            cast
        }
    }
    pub(super) fn method_result(&self, src: &'a File, m: &Method) -> Option<String> {
        let infer = || self.nested(src)?.inferred_result(m);
        // Same-file methods may refer to a contextual lambda parameter.
        if src.uri == self.f.uri && !self.locals.is_empty() {
            return infer();
        }
        self.memo(
            &self.traversal.inferred,
            (&src.uri, m.token),
            256,
            String::as_str,
            infer,
        )
    }
    pub fn inferred_result(&self, m: &Method) -> Option<String> {
        let f = self.f;
        if f.text.lang == Lang::Scala
            && let Some(pattern) = self.matched(m.token)
        {
            return Some(pattern.ty.clone());
        }
        let mut body = if m.body.is_empty() {
            f.methods
                .iter()
                .find(|x| x.token == m.token && !x.body.is_empty())?
                .body
                .clone()
        } else {
            m.body.clone()
        };
        if f.text.lang != Lang::Java && f.bodies.contains_key(&(body.start, body.end)) {
            return self.expr(body);
        }
        if matches!(f.text.word(body.start), "{" | "=") {
            body.start += 1;
            if f.text.word(body.end - 1) == "}" {
                body.end -= 1
            }
            body = f.tail(body);
        }
        let ty = self.expr(body)?;
        if f.text.lang == Lang::Kotlin
            && !m.flags.intersects(Flags::PRIVATE | Flags::LOCAL)
            && simple(&ty).starts_with("$anonymous")
        {
            // A public declaration exposes the supertype. A local
            // binding or private property retains the object's members.
            return self.w.parents(f, &ty).into_iter().next();
        }
        Some(ty)
    }
    fn declared(&self, src: &'a File, token: usize, name: &str) -> Option<Entity<'a>> {
        if let Some(c) = src.classes.iter().find(|c| {
            c.token == token
                && (!c.flags.contains(Flags::FACADE)
                    || simple(&c.name) == name && src.text.word(token) != name)
        }) {
            return Some(Entity::simple(Site::class(&c.name), Some((src, token))));
        }
        if let Some(m) = src.declared_method(token) {
            let mut ty = self.w.scoped_ty(src, m.token, &m.owner, &m.result);
            if ty == "?"
                && let Some(v) = self.method_result(src, m)
            {
                ty = v
            }
            return Some(Entity::member(
                Member {
                    source: Some(src),
                    m: m.clone(),
                },
                ty,
            ));
        }
        if let Some(b) = src.local(token).filter(|b| b.token == token) {
            return Some(self.nested(src)?.binding(b, token));
        }
        None
    }
    fn compiled(&self, i: usize) -> Option<Entity<'a>> {
        let v = self.java.as_ref()?;
        let f = self.f;
        if let Some(c) = v.call(f, i) {
            let mut m = if let Some((src, token)) = c.span.and_then(|span| v.location(self.w, span))
            {
                if let Some(generated) = src.methods.iter().find(|m| {
                    m.token == token
                        && m.flags.contains(Flags::LOMBOK)
                        && m.name == c.name
                        && m.args.len() == c.args.len()
                        && m.owner == c.owner.replace('$', ".")
                }) {
                    Member {
                        source: Some(src),
                        m: generated.clone(),
                    }
                } else {
                    let entity = self.declared(src, token, c.name)?;
                    let Some(member) = entity.member else {
                        let mut e = entity;
                        e.site.static_ = false;
                        return Some(e);
                    };
                    member
                }
            } else {
                let bin = self.w.libraries(f).declared(&c.owner)?;
                let (args, _) = crate::binary::descriptor(c.descriptor)?;
                let m = bin.members.iter().find(|m| {
                    !m.field()
                        && (m.name == c.name || m.flags.contains(Flags::CTOR) && c.name == "<init>")
                        && m.args == args
                })?;
                Member {
                    source: None,
                    m: m.clone(),
                }
            };
            m.m.generic = Some((c.args, c.result.clone()));
            return Some(Entity::member(m, c.result));
        }
        if let Some((owner, _, ty, span)) = v.field(f, i) {
            if let Some((src, token)) = v.location(self.w, span)
                && let Some(mut entity) = self.declared(src, token, f.text.word(i))
            {
                entity.site = Site::instance(ty);
                return Some(entity);
            }
            if let Some(bin) = self.w.libraries(f).declared(&owner)
                && let Some(m) = bin
                    .members
                    .iter()
                    .find(|m| m.field() && m.name == f.text.word(i))
            {
                return Some(Entity::member(
                    Member {
                        source: None,
                        m: m.clone(),
                    },
                    ty,
                ));
            }
        }
        let decl = v.definition(self.w, f, i).filter(|(src, token)| {
            src.text.lang != Lang::Java || src.text.word(*token) == f.text.word(i)
        });
        if decl.is_none()
            && f.type_token(i)
            && let Some(name) = v.type_name(f, self.f.name_start(i), i)
        {
            if let Some((_, src, tok)) = self.w.source(f, &name.replace('$', ".")) {
                return self.declared(src, tok, f.text.word(i));
            }
            if self.w.contains(f, &name) {
                return Some(Entity::simple(Site::class(name), None));
            }
        }
        let (src, token) = decl?;
        let mut e = self.declared(src, token, f.text.word(i))?;
        if !e.site.static_
            && let Some((ty, static_)) = v.ty(f, i)
        {
            e.site = Site {
                ty,
                static_,
                mutable: None,
            }
        }
        Some(e)
    }

    // Java accepts redundant type witnesses on non-generic methods.
    // Generic overloads must match the arity and every substituted bound.
    pub(super) fn witness_methods(&self, at: usize, methods: &mut Vec<Member<'a>>) {
        let start = self.f.java_witness(at);
        if start == at {
            return;
        }
        let args = self.generic_list(start, at - 1);
        methods.retain_mut(|member| {
            let m = &member.m;
            if m.field() || args.is_empty() {
                return false;
            }
            if m.types.is_empty() {
                return true;
            }
            if m.types.len() != args.len() {
                return false;
            }
            let env = m
                .types
                .iter()
                .zip(&args)
                .map(|(p, t)| (p.name.clone(), t.clone()))
                .collect();
            let mut method = m.instantiate(&env);
            for (p, arg) in method.types.iter().zip(&args) {
                for bound in &p.bounds {
                    let ty = member.source.map_or_else(
                        || bound.clone(),
                        |src| self.w.scoped_ty(src, m.token, &m.owner, bound),
                    );
                    if self.w.convertible(self.f, at, arg, &ty, 0).is_none() {
                        return false;
                    }
                }
            }
            method.types.clear();
            member.m = method;
            true
        });
    }

    fn generic_list(&self, open: usize, close: usize) -> Vec<String> {
        let ty = self.spell(open..close + 1);
        types::arguments(&ty)
            .iter()
            .map(|arg| {
                let t = self.w.ty_at(self.f, open, arg);
                let lang = self.f.text.lang;
                match lang {
                    Lang::Kotlin if types::nullable(arg) => format!("{t}?"),
                    Lang::Kotlin | Lang::Scala => types::argument(lang, &t).into(),
                    Lang::Java => t,
                }
            })
            .collect()
    }
    pub fn call_token(&self, open: usize) -> Option<(usize, Vec<String>)> {
        let t = &self.f.text;
        let mut i = open.checked_sub(1)?;
        if self.f.scala.non_call(open) && self.f.operator(i).is_none() {
            return None;
        }
        if t.lang == Lang::Kotlin && t.word(open) == "{" && t.word(i).ends_with('@') {
            i = i.checked_sub(1)?;
        }
        if t.lang == Lang::Scala || t.lang == Lang::Kotlin && t.word(open) == "{" {
            while t.word(i) == ")" {
                i = self.f.pair(i)?.checked_sub(1)?
            }
        }
        let mut explicit = vec![];
        if matches!(t.word(i), ">" | "]") {
            let start = if t.word(i) == "]" {
                self.f.pair(i)?
            } else {
                self.f.open_angle(i)?
            };
            explicit = self.generic_list(start, i);
            i = start.checked_sub(1)?;
        }
        if !id(t.name(i))
            && !(t.lang == Lang::Scala
                && (self.f.operator(i).is_some() || t.word(i.wrapping_sub(1)) == "."))
            || matches!(
                (t.lang, t.word(i)),
                (Lang::Kotlin, "when") | (Lang::Java, "switch")
            )
            || matches!(
                t.word(i),
                "return"
                    | "if"
                    | "while"
                    | "for"
                    | "catch"
                    | "throw"
                    | "else"
                    | "try"
                    | "do"
                    | "finally"
            )
        {
            return None;
        }
        Some((i, explicit))
    }
    fn after_label(&self, i: usize) -> usize {
        let t = &self.f.text;
        i + usize::from(t.lang == Lang::Kotlin && t.word(i).ends_with('@') && t.word(i + 1) == "{")
    }
    pub(super) fn open(&self, i: usize) -> (Option<usize>, Vec<String>) {
        let t = &self.f.text;
        let start = self.after_label(i + 1);
        if t.lang == Lang::Kotlin
            && t.word(i) == "context"
            && t.kotlin.iter().any(|(feature, span)| {
                *feature == crate::text::Feature::Context && span.start() == t.tokens[i].start()
            })
        {
            return (None, vec![]);
        }
        if t.lang == Lang::Scala && self.f.scala.type_use(i) == Some(false) {
            return (None, vec![]);
        }
        let call = |j| {
            if self.f.scala.non_call(j) {
                return false;
            }
            if t.word(j) == "(" {
                return true;
            }
            if t.word(j) != "{" || t.lang == Lang::Java {
                return false;
            }
            if t.lang == Lang::Kotlin {
                // In "fun f(): List<T> { ... }" the block belongs to
                // the declaration, not a trailing lambda on List<T>.
                let mut k = i;
                while k >= 2 && t.word(k - 1) == "." {
                    k -= 2
                }
                if self.f.type_token(i)
                    || matches!(
                        t.word(k.wrapping_sub(1)),
                        ":" | "class" | "object" | "interface" | "is" | "as" | "as?" | "typealias"
                    )
                {
                    return false;
                }
            }
            true
        };
        if call(start) {
            return (Some(start), vec![]);
        }
        if t.lang == Lang::Scala
            && t.word(start) == "["
            && let Some(end) = self.f.pair(start)
        {
            return (
                call(end + 1).then_some(end + 1),
                self.generic_list(start, end),
            );
        }
        if matches!(t.word(start), "<" | "[") {
            let end = (start + 1..(start + 96).min(t.tokens.len()))
                .find(|&j| matches!(t.word(j), "(" | ";" | "{" | "="));
            if let Some(end) = end
                && call(end)
                && let Some((id, types)) = self.call_token(end)
                && id == i
            {
                return (Some(end), types);
            }
        }
        (None, vec![])
    }
    fn arguments(&self, open: usize) -> Option<Vec<Argument<'a>>> {
        let f = self.f;
        let t = &f.text;
        let mut next = open;
        let mut args = vec![];
        for group in 0..64 {
            let close = f.pair(next)?;
            let block = t.word(next) == "{";
            let range = if block {
                std::iter::once(next..close + 1).collect()
            } else {
                f.arguments(next, false)?
            };
            for mut arg in self.args(range) {
                if t.lang == Lang::Scala {
                    arg.group = group;
                }
                arg.trailing = block && t.lang == Lang::Kotlin;
                args.push(arg);
            }
            next = self.after_label(close + 1);
            if f.scala.non_call(next)
                || t.word(next) == "{" && f.classes.iter().any(|c| c.body.start == next)
            {
                break;
            }
            match (t.lang, t.word(next)) {
                (Lang::Scala, "(" | "{") => (),
                (Lang::Kotlin, "{") if !block => (),
                _ => break,
            }
        }
        Some(args)
    }
    fn qualified(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        if f.text.lang == Lang::Scala && i >= 2 && f.text.word(i - 1) == "#" && f.type_token(i) {
            let outer = self.spell(f.name_start(i - 2)..i - 1);
            return self.class(i, &qualified(&outer, f.text.name(i)));
        }
        let start = self.f.name_start(i);
        if start == i {
            return None;
        }
        self.class(i, &self.spell(start..i + 1)).or_else(|| {
            // Path-dependent inner classes use the stable value's type.
            let f = self.f;
            if f.text.lang != Lang::Scala || f.scala.type_use(i).is_none() {
                return None;
            }
            let receiver = self.receiver(i)?;
            let outer = base(&receiver.ty).trim_end_matches('$');
            self.class(i, &qualified(outer, f.text.name(i)))
        })
    }
    pub fn receiver(&self, i: usize) -> Option<Site> {
        let t = &self.f.text;
        let i = self.f.java_witness(i);
        if i < 2
            || !matches!(t.word(i - 1), "." | "?." | "::")
            || t.lang == Lang::Scala && t.word(i - 1) == "::"
        {
            return None;
        }
        let j = if i >= 3 && t.word(i - 2) == "?" {
            i - 3
        } else {
            i - 2
        };
        // Unqualified super sees all directly inherited mixins. The
        // rightmost one has priority in Scala's linearization.
        if t.lang == Lang::Scala
            && t.word(j) == "super"
            && let Some(owner) = self.enclosing_class(j)
            && owner.parents.len() > 1
        {
            let parents = owner
                .parents
                .iter()
                .map(|p| self.w.scoped_ty(self.f, owner.token, &owner.name, p))
                .collect::<Vec<_>>();
            return Some(Site::instance(parents.join(" with ")));
        }
        if t.lang == Lang::Kotlin && t.word(i - 1) == "::" && t.word(j) == ">" {
            let (start, _) = self.call_token(i - 1)?;
            let raw = self.spell(self.f.name_start(start)..i - 1);
            return Some(Site::class(self.w.ty_at(self.f, start, &raw)));
        }
        let mut site = self.nested(self.f)?.end(j).or_else(|| {
            // The final cast and type-test operations on Any are independent
            // of the type of the preceding match, block or invocation.
            (t.lang == Lang::Scala
                && matches!(t.word(i), "isInstanceOf" | "asInstanceOf")
                && (matches!(t.word(j), "}" | ")" | "]") || id(t.word(j))))
            .then(|| Site::instance("scala.Any"))
        })?;
        if t.lang == Lang::Java {
            site.ty = self.w.reference_type(self.f, j, site.ty);
        }
        if t.lang == Lang::Kotlin
            && (t.word(i - 1) == "?." || j + 2 < i)
            && types::nullable(&site.ty)
        {
            site.ty.pop();
        }
        Some(site)
    }
    fn extensions(&self, at: usize, name: Option<&str>, site: &Site) -> Vec<Member<'a>> {
        let f = self.f;
        if f.text.lang == Lang::Java {
            return vec![];
        }
        if f.text.lang == Lang::Scala {
            return self
                .scala_candidates(at, [site.ty.as_str()], true, name)
                .into_iter()
                .map(|(_, m)| m)
                .filter(|item| {
                    let Some(t) = &item.m.receiver else {
                        return false;
                    };
                    let ty = item
                        .source
                        .map_or_else(|| t.clone(), |src| self.w.ty(src, t));
                    self.w.conversion(f, &site.ty, &ty).is_some() || !item.m.types.is_empty()
                })
                .collect();
        }
        let projected;
        let site = if let Some((primary, '&', _)) = types::compound(&site.ty) {
            projected = Site::instance(primary);
            &projected
        } else {
            site
        };
        let mut items = vec![];
        for (src, m) in self.w.exported(f, name) {
            if let Some(ty) = &m.receiver
                && src.text.lang == Lang::Kotlin
                && self.w.visible(f, &src.uri)
                && (f.imports_member(at, src, m, name.unwrap_or(&m.name))
                    || !m.static_()
                        && !m.flags.contains(Flags::LOCAL)
                        && name.is_none_or(|n| n == m.name)
                        && self.receivers(at).any(|s| types::base(&s.ty) == m.owner))
                && self.applicable(at, &site.ty, &self.w.ty(src, ty), m)
                && self.w.accessible(f, at, Some(src), m)
            {
                items.push(Member {
                    source: Some(src),
                    m: m.clone(),
                });
            }
        }
        items.extend(self.binary_facades(at, name, Some(site)));
        items
    }
    pub fn on_site(&self, at: usize, site: &Site) -> Vec<Member<'a>> {
        let mut values = self.w.members(self.f, at, site, false, false);
        values.extend(self.extensions(at, None, site));
        if self.f.text.lang == Lang::Scala {
            values.extend(self.view_members(at, site, None));
        }
        values
    }
    fn import_site(&self, imp: &crate::syntax::Import, path: &str) -> Option<Site> {
        let f = self.f;
        if let Some(owner) = self.w.selection_owner(f, imp.span.start, path) {
            return Some(if f.text.lang == Lang::Scala && owner.ends_with('$') {
                Site::instance(owner)
            } else {
                Site::class(owner)
            });
        }
        if f.text.lang == Lang::Scala {
            self.value_owner(imp, path)
        } else {
            None
        }
    }
    fn imported(&self, i: usize, call: bool, write: bool, reference: bool) -> Vec<Member<'a>> {
        let f = self.f;
        let name = f.text.name(i);
        let mut results = vec![];
        let mut seen = HashSet::new();
        let explicit =
            f.text.lang == Lang::Kotlin && f.imports.iter().any(|imp| f.import_name(imp) == name);
        for imp in &f.imports {
            if explicit && f.import_name(imp) != name {
                continue;
            }
            if f.text.lang == Lang::Java && !imp.static_
                || f.text.lang == Lang::Scala && !(imp.span.end..imp.scope_end).contains(&i)
            {
                continue;
            }
            let Some((owner, last)) = imp.path.rsplit_once('.') else {
                continue;
            };
            let member =
                if matches!(last, "*" | "_") || last == "given" && f.text.lang == Lang::Scala {
                    name
                } else if f.import_name(imp) == name {
                    last
                } else {
                    continue;
                };
            if !seen.insert((owner, member, last == "given")) {
                continue;
            }
            if let Some(site) = self.import_site(imp, owner) {
                results.extend(
                    self.w
                        .select_members(f, i, &site, false, false, Some(member))
                        .into_iter()
                        .filter(|m| {
                            m.matches(f.text.lang, member, call, write, reference)
                                && match last {
                                    "given" => m.m.flags.contains(Flags::IMPLICIT),
                                    "*" | "_" => !m.m.flags.contains(Flags::GIVEN),
                                    _ => true,
                                }
                        }),
                );
            }
        }
        if f.text.lang != Lang::Java {
            let key = f
                .imports_at(i)
                .find(|imp| imp.alias.is_some() && f.import_name(imp) == name)
                .map_or(name, |imp| simple(&imp.path));
            if let Some(entries) = self.w.exports.get(key) {
                for (src, index) in entries {
                    let m = &src.methods[*index];
                    if m.receiver.is_none()
                        && self.w.accessible(f, i, Some(src), m)
                        && matches!(m.origin, Origin::Declared | Origin::Generated)
                        && (reference || call != m.field() || f.text.lang == Lang::Scala)
                        && self.w.visible(f, &src.uri)
                        && f.imports_member(i, src, m, name)
                    {
                        results.push(Member {
                            source: Some(src),
                            m: m.clone(),
                        })
                    }
                }
            }
        }
        if results.is_empty()
            && f.text.lang == Lang::Scala
            && f.pkg != "scala"
            && !f.imports_at(i).any(|s| {
                s.path.starts_with("scala.Predef.")
                    && simple(&s.path) == name
                    && f.import_name(s) != name
            })
        {
            results.extend(
                self.w
                    .select_members(f, i, &Site::class("scala.Predef"), false, false, Some(name))
                    .into_iter()
                    .filter(|m| m.matches(Lang::Scala, name, call, write, reference)),
            );
        }
        results.extend(
            self.binary_facades(i, Some(name), None)
                .into_iter()
                .filter(|x| x.matches(f.text.lang, x.exposed(f.text.lang), call, write, reference)),
        );
        results
    }
    pub(super) fn enclosing_type(
        &self,
        i: usize,
        site: Option<&Site>,
        outer: &str,
    ) -> Option<String> {
        if let Some(s) = site.filter(|s| !s.static_) {
            return self.w.supertype(self.f, &s.ty, outer);
        }
        self.f
            .classes
            .iter()
            .rev()
            .filter(|c| c.body.contains(&i))
            .find_map(|c| self.w.supertype(self.f, &Site::owner(c).ty, outer))
    }
    fn constructor(&self, i: usize, entity: &Entity<'a>) -> Vec<Member<'a>> {
        let site = &entity.site;
        let t = &self.f.text;
        if t.lang == Lang::Scala
            && t.word(i.wrapping_sub(1)) != "new"
            && self.f.scala.type_use(i) != Some(true)
        {
            let applies = self
                .w
                .select_members(self.f, i, site, false, false, Some("apply"))
                .into_iter()
                .filter(|m| m.m.name == "apply")
                .collect::<Vec<_>>();
            if !applies.is_empty() {
                return applies;
            }
            let converted = self.view_members(i, site, Some("apply"));
            if !converted.is_empty() {
                return converted;
            }
            // Type and term namespaces can both contain the same name,
            // as in Enumeration.Value. A method wins in term position.
            let methods = self.lookup(i, true, self.receiver(i).as_ref());
            if methods
                .iter()
                .any(|m| !m.m.args.is_empty() || m.m.flags.contains(Flags::EMPTY_CLAUSE))
            {
                return methods;
            }
        }
        let mut ctors = self.w.members(self.f, i, site, false, true);
        if ctors.is_empty()
            && t.lang == Lang::Kotlin
            && let Some(sam) = self.kotlin_sam(i, &site.ty)
        {
            ctors.push(Member {
                source: entity.decl.map(|d| d.0),
                m: Method {
                    owner: site.ty.clone(),
                    token: entity.decl.map_or(usize::MAX, |d| d.1),
                    name: simple(&site.ty).into(),
                    flags: Flags::PUBLIC | Flags::CTOR,
                    args: vec![sam],
                    result: site.ty.clone(),
                    origin: Origin::Generated,
                    ..Default::default()
                },
            })
        }
        ctors
    }
    fn lookup(&self, i: usize, call: bool, site: Option<&Site>) -> Vec<Member<'a>> {
        let items = self.lookup_inner(i, call, site);
        // An instance-dependent companion is exposed through a nullary
        // accessor on its enclosing class. Apply its factory method.
        if call
            && self.f.text.lang == Lang::Scala
            && let [accessor] = items.as_slice()
            && accessor.source.is_none()
            && accessor.m.args.is_empty()
            && accessor.m.result.ends_with('$')
        {
            let raw = accessor.m.signature().1;
            let module = Site::instance(types::nested_instance(raw).unwrap_or_else(|| raw.into()));
            let apply = self.callable(i, &module);
            if !apply.is_empty() {
                return apply;
            }
        }
        items
    }
    fn lookup_inner(&self, i: usize, call: bool, site: Option<&Site>) -> Vec<Member<'a>> {
        let f = self.f;
        let t = &f.text;
        let ref_ = t.lang != Lang::Scala && t.word(i.wrapping_sub(1)) == "::";
        let write = t.word(i + 1) == "=";
        let name = t.name(i);
        let matches = |m: &Member| m.matches(t.lang, name, call, write, ref_);
        if let Some(site) = site {
            if call
                && t.lang == Lang::Kotlin
                && name == "invoke"
                && site.ty.starts_with("kotlin.jvm.functions.Function")
            {
                return self.callable(i, site);
            }
            let mut items: Vec<_> = self
                .w
                .select_members(f, i, site, false, false, Some(name))
                .into_iter()
                .filter(matches)
                .collect();
            if items.is_empty()
                && site.static_
                && t.lang == Lang::Kotlin
                && (ref_
                    || self
                        .w
                        .class_flags(f, &site.ty)
                        .is_some_and(|flags| flags.contains(Flags::OBJECT)))
            {
                return self.lookup(
                    i,
                    call,
                    Some(&Site::instance(types::mapped(Lang::Kotlin, &site.ty))),
                );
            }
            if items.is_empty() || call && t.lang != Lang::Scala {
                items.extend(
                    self.extensions(i, Some(name), site)
                        .into_iter()
                        .filter(|x| {
                            t.lang == Lang::Scala
                                || x.matches(t.lang, x.exposed(t.lang), call, write, ref_)
                        }),
                );
            }
            if items.is_empty() && t.lang == Lang::Scala {
                items.extend(
                    self.view_members(i, site, Some(name))
                        .into_iter()
                        .filter(matches),
                );
            }
            return items;
        }
        if t.lang == Lang::Kotlin && t.word(i.wrapping_sub(1)) == "." {
            return self.qualified_members(i, call);
        }
        if i > 0 && (matches!(t.word(i - 1), "." | "?.") || ref_ && t.lang != Lang::Kotlin) {
            return vec![];
        }
        if t.lang != Lang::Java {
            let mut scope = 0;
            let mut local = Vec::new();
            for (start, m) in f.local_functions(i) {
                if start < scope
                    || m.alias.as_deref().unwrap_or(&m.name) != name
                    || m.receiver.is_some()
                {
                    continue;
                }
                if start > scope {
                    scope = start;
                    local.clear()
                }
                let item = Member {
                    source: Some(f),
                    m: m.clone(),
                };
                if matches(&item) {
                    local.push(item)
                }
            }
            if !local.is_empty() {
                return local;
            }
        }
        for recv in self.receivers(i) {
            let items = self.lookup(i, call, Some(&recv));
            if !items.is_empty() {
                return items;
            }
        }
        for c in f
            .classes
            .iter()
            .rev()
            // Top-level Kotlin functions are indexed by name in imported().
            .filter(|c| {
                if c.flags.contains(Flags::FACADE) {
                    t.lang != Lang::Kotlin
                } else {
                    c.span.contains(&i)
                }
            })
        {
            let site = if t.lang == Lang::Scala && simple(&c.name).starts_with("$anonymous") {
                self.anonymous(c)
            } else {
                Site::instance(&c.name)
            };
            let items: Vec<_> = self
                .w
                .select_members(f, i, &site, true, false, Some(name))
                .into_iter()
                .filter(matches)
                .collect();
            if !items.is_empty() {
                return items;
            }
        }
        self.imported(i, call, write, ref_)
    }
    /// JVM functions, Scala arrays, and user-defined apply/invoke methods
    /// share call syntax. Keep the reference on the value being invoked.
    pub(super) fn callable(&self, i: usize, site: &Site) -> Vec<Member<'a>> {
        let lang = self.f.text.lang;
        let ty = site.ty.as_str();
        let name = match lang {
            Lang::Scala => "apply",
            Lang::Kotlin => "invoke",
            Lang::Java => return vec![],
        };
        let (args, ret) = if lang == Lang::Scala && (ty.ends_with("[]") || ty == "java.lang.String")
        {
            (vec!["int".into()], ty.strip_suffix("[]").unwrap_or("char"))
        } else if ty.starts_with("kotlin.jvm.functions.Function")
            || ty.starts_with("kotlin.reflect.KFunction")
            || ty.starts_with("kotlin.reflect.KProperty")
            || ty.starts_with("kotlin.reflect.KMutableProperty")
            || ty.starts_with("scala.Function")
        {
            let mut types = types::arguments(ty);
            let Some(result) = types.pop() else {
                return vec![];
            };
            (
                types
                    .into_iter()
                    .map(|t| {
                        let t = t
                            .strip_prefix("scala.$byname<")
                            .and_then(|t| t.strip_suffix('>'))
                            .unwrap_or(t);
                        calls::value(lang, t.trim_start_matches("? super ")).to_owned()
                    })
                    .collect(),
                calls::value(lang, result.trim_start_matches("? extends ")),
            )
        } else {
            return self
                .w
                .select_members(self.f, i, site, false, false, Some(name))
                .into_iter()
                .filter(|m| m.m.name == name && !m.m.field())
                .collect();
        };
        vec![Member {
            source: None,
            m: Method {
                name: name.into(),
                owner: base(ty).into(),
                flags: Flags::PUBLIC,
                args,
                result: ret.into(),
                ..Default::default()
            },
        }]
    }

    fn variable(&self, i: usize) -> Option<&'a Binding> {
        let f = self.f;
        if f.text.lang == Lang::Scala
            && f.scala.type_use(i).is_some()
            && !f.scala.patterns.contains_key(&i)
        {
            return None;
        }
        f.binding(i)
            .filter(|b| {
                // A nested object's property shadows outer constructor
                // parameters for reads. Calls can still invoke the outer value.
                if f.text.lang != Lang::Kotlin || !b.parameter || f.text.word(i + 1) == "(" {
                    return true;
                }
                let Some(c) = f.owner(i) else { return true };
                if c.span.start <= b.token
                    && b.token < c.body.start
                    && f.declared_method(b.token).is_none()
                    && f.enclosing_methods(i)
                        .any(|m| !m.flags.intersects(Flags::CTOR | Flags::FIELD))
                {
                    // Plain primary constructor parameters do not shadow
                    // inherited properties in member functions.
                    return false;
                }
                if c.body.start <= b.token
                    || c.span.start <= b.token
                        && !f.enclosing_methods(i).any(|m| {
                            !m.flags.intersects(Flags::CTOR | Flags::FIELD)
                                || m.field()
                                    && (m.token + 1..m.body.start).any(|n| f.text.word(n) == "get")
                        })
                    || c.span.start > b.token
                        && !f
                            .declared_method(b.token)
                            .is_some_and(|m| m.flags.contains(Flags::PROPERTY))
                {
                    return true;
                }
                !f.methods.iter().any(|m| {
                    m.owner == c.name
                        && m.field()
                        && m.name == f.text.word(i)
                        && m.token != b.token
                        && !m.body.contains(&i)
                })
            })
            .or_else(|| {
                if f.text.lang != Lang::Kotlin
                    || !matches!(f.text.word(i.wrapping_sub(1)), "." | "?.")
                    || f.text.word(i + 1) != "("
                {
                    return None;
                }
                f.local(i).filter(|b| types::receiver_function(&b.ty))
            })
    }

    fn invoke(&self, i: usize, mut value: Entity<'a>) -> Entity<'a> {
        if self.f.text.lang != Lang::Java
            && self.f.text.word(i + 1) == "("
            && !self.f.scala.non_call(i + 1)
        {
            let methods = self.callable(i, &value.site);
            if !methods.is_empty()
                && let Some(mut args) = self.arguments(i + 1)
            {
                if self.f.text.lang == Lang::Kotlin
                    && methods[0].m.args.len() == args.len() + 1
                    && self
                        .variable(i)
                        .is_some_and(|b| types::receiver_function(&b.ty))
                    && let Some(site) = self
                        .receiver(i)
                        .or_else(|| self.implicit_receiver(i))
                        .or_else(|| self.f.owner(i).map(|c| Site::instance(&c.name)))
                {
                    args.insert(
                        0,
                        Argument {
                            ty: Some(site.ty),
                            ..Argument::default()
                        },
                    );
                }
                if let Some(call) = self.select(methods, &args, Some(&value.site), &[], i) {
                    value.site.ty = call.result;
                    value.issue = call.issue;
                    value.precise = call.precise;
                }
            }
        }
        value
    }

    pub fn signatures(&self, i: usize) -> Vec<Member<'a>> {
        let word = self.f.text.word(i);
        let explicit = matches!(word, "super" | "this");
        if self.f.text.lang == Lang::Scala
            && word == "this"
            && let Some(site) = self.end(i)
        {
            if self.f.enclosing_methods(i).next().is_some_and(|m| {
                m.flags.contains(Flags::CTOR)
                    && self.f.text.word(m.token) == "this"
                    && (m.body.start..i).all(|j| matches!(self.f.text.word(j), "{" | "="))
            }) {
                return self
                    .w
                    .members(self.f, i, &Site::class(base(&site.ty)), false, true)
                    .into_iter()
                    .filter(|m| {
                        !m.source.is_some_and(|src| {
                            src.uri == self.f.uri && (m.m.span.contains(&i) || m.m.token >= i)
                        })
                    })
                    .collect();
            }
            return self.callable(i, &site);
        }
        if (self.f.text.lang == Lang::Java && (explicit || self.f.type_token(i))
            || self.f.text.lang == Lang::Kotlin
                && explicit
                && self.f.text.word(i.wrapping_sub(1)) == ":")
            && let Some(name) = self
                .compiled(i)
                .and_then(|e| e.member)
                .filter(|m| m.m.flags.contains(Flags::CTOR))
                .map(|m| m.m.owner)
                .or_else(|| {
                    if explicit {
                        let owner = self.f.owner(i)?;
                        Some(if word == "super" {
                            owner.parents.first().map_or_else(
                                || "java.lang.Object".to_owned(),
                                |p| self.w.ty(self.f, p),
                            )
                        } else {
                            owner.name.clone()
                        })
                    } else {
                        self.java
                            .as_ref()?
                            .type_name(self.f, self.f.name_start(i), i)
                    }
                })
        {
            return self
                .w
                .members(self.f, i, &Site::class(name), false, true)
                .into_iter()
                .filter(|m| {
                    word != "this"
                        || !m
                            .source
                            .is_some_and(|src| src.uri == self.f.uri && m.m.span.contains(&i))
                })
                .collect();
        }
        if self.f.text.lang != Lang::Java
            && let Some(b) = self.variable(i)
        {
            return self.callable(i, &self.binding(b, i).site);
        }
        if let Some(e) = self
            .qualified(i)
            .or_else(|| self.class(i, self.f.text.word(i)))
        {
            let ctors = self.constructor(i, &e);
            if !ctors.is_empty() {
                return ctors;
            }
        }
        let mut methods = self.lookup(i, true, self.receiver(i).as_ref());
        self.witness_methods(i, &mut methods);
        methods
    }
    fn import_symbol(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        let name = f.text.word(i);
        let imp = f
            .imports
            .iter()
            .find(|s| s.span.contains(&i) && (simple(&s.path) == name || s.alias == Some(i)))?;
        if let Some(ty) = self.class(i, &imp.path) {
            return Some(ty);
        }
        if let Some((src, j, ty)) = self.w.type_alias(f, i, &imp.path) {
            return Some(Entity::simple(Site::instance(ty), Some((src, j))));
        }
        if let Some(m) = self.w.binary_alias(f, i, &imp.path) {
            let ty = m.result.clone();
            return Some(Entity::member(Member { source: None, m }, ty));
        }
        let (owner, last) = imp.path.rsplit_once('.')?;
        let mut members = vec![];
        if let Some(site) = self.import_site(imp, owner) {
            if f.text.lang == Lang::Scala
                && !site.static_
                && last.starts_with(char::is_uppercase)
                && let Some(nested) = self.class(i, &qualified(base(&site.ty), last))
            {
                return Some(nested);
            }
            members.extend(
                self.w
                    .select_members(f, i, &site, false, false, Some(last))
                    .into_iter()
                    .filter(|x| x.m.name == last),
            );
        }
        if let Some(entries) = self.w.exports.get(last) {
            for (src, index) in entries {
                if src.pkg == owner
                    && self.w.visible(f, &src.uri)
                    && self.w.accessible(f, i, Some(src), &src.methods[*index])
                {
                    members.push(Member {
                        source: Some(src),
                        m: src.methods[*index].clone(),
                    })
                }
            }
        }
        let m = members.first()?;
        if members
            .iter()
            .skip(1)
            .any(|x| x.source.is_none() || x.m.owner != m.m.owner || x.m.token != m.m.token)
        {
            return None;
        }
        let ty = self.w.ty(m.source.unwrap_or(f), m.m.signature().1);
        Some(Entity::member(m.clone(), ty))
    }

    pub(super) fn annotation_owner(&self, open: usize) -> Option<String> {
        let t = &self.f.text;
        let mut start = open.checked_sub(1)?;
        if !id(t.word(start)) {
            return None;
        }
        while start >= 2 && t.word(start - 1) == "." && id(t.word(start - 2)) {
            start -= 2;
        }
        if start == 0 || t.word(start - 1) != "@" {
            return None;
        }
        self.w.class_name(self.f, &self.spell(start..open))
    }

    fn named_argument(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        if f.text.word(i + 1) != "=" || !matches!(f.text.word(i.wrapping_sub(1)), "(" | ",") {
            return None;
        }
        let (open, _) = f.openers(i).find(|&(j, _)| f.text.word(j) == "(")?;
        if f.text.lang == Lang::Java {
            let site = Site::instance(self.annotation_owner(open)?);
            let name = f.text.word(i);
            let m = self
                .w
                .select_members(f, i, &site, false, false, Some(name))
                .into_iter()
                .find(|m| m.m.name == name && m.m.args.is_empty() && !m.m.field())?;
            let ty = m.source.map_or_else(
                || m.m.signature().1.into(),
                |src| self.w.ty(src, m.m.signature().1),
            );
            return Some(Entity::member(m, ty));
        }
        let (method, _) = self.call_token(open)?;
        let caller = self.nested(f)?.at(method)?;
        let item = caller.member?;
        let src = item.source?;
        let param = item
            .m
            .params
            .iter()
            .find(|p| src.text.word(p.token) == f.text.word(i))?;
        self.nested(src)?.declared(src, param.token, f.text.word(i))
    }

    fn operator(&self, i: usize, span: &Range<usize>) -> Option<Entity<'a>> {
        let f = self.f;
        let r = self.nested(f)?;
        let op = f.text.word(i);
        if op == "=" {
            return None;
        }
        let (mut receiver, mut arg) = (span.start..i, i + 1..span.end);
        let scala = f.text.lang == Lang::Scala;
        let reversed = if scala {
            op.ends_with(':')
        } else {
            matches!(op, "in" | "!in")
        };
        if reversed {
            std::mem::swap(&mut receiver, &mut arg)
        }
        let site = Site::instance(r.expr(receiver)?);
        if site.ty == "?" {
            return None;
        }
        if scala {
            let methods = r.lookup(i, true, Some(&site));
            if methods.is_empty() {
                return None;
            }
            // A single tuple parameter can absorb a right-hand argument list.
            let args = if !reversed
                && f.text.word(arg.start) == "("
                && f.pair(arg.start) == Some(arg.end - 1)
            {
                let parts = f.arguments(arg.start, false)?;
                if parts.len() != 1
                    && methods.iter().all(|m| {
                        m.m.args.len().saturating_sub(m.m.contexts()) == 1
                            && !m
                                .m
                                .params
                                .iter()
                                .any(|p| p.passing == crate::syntax::Passing::Repeated)
                    })
                {
                    std::iter::once(arg).collect()
                } else {
                    parts
                }
            } else {
                std::iter::once(arg).collect()
            };
            let args = r.args(args);
            let mut best = r.select(methods, &args, Some(&site), &[], i)?;
            if best.issue.is_some()
                && let Some(view) = r.view_call(i, &site, op, &args, &[])
            {
                best = view;
            }
            return Some(Entity::selected(best));
        }
        let ranges = if op == "[" {
            let mut indices = f.arguments(i, false)?;
            let end = f.pair(i)? + 1;
            if end < span.end && f.text.word(end) == "=" {
                indices.push(end + 1..span.end);
            }
            indices
        } else {
            std::iter::once(arg).collect()
        };
        // An applicable member takes priority over extensions. In
        // particular a[i] and i+1 need not inspect every imported plus/get.
        let name = f.operator_name(i);
        let matches = |m: &Member| m.matches(Lang::Kotlin, name, true, false, false);
        let methods =
            r.w.select_members(f, i, &site, false, false, Some(name))
                .into_iter()
                .filter(matches)
                .collect();
        let args = r.args(ranges);
        let mut selected = r.select(methods, &args, Some(&site), &[], i);
        if selected
            .as_ref()
            .is_none_or(|m| m.issue.is_some() || types::nullable(&site.ty))
        {
            let extensions = r
                .extensions(i, Some(name), &site)
                .into_iter()
                .filter(|m| !m.m.field())
                .collect();
            if let Some(ext) = r.select(extensions, &args, Some(&site), &[], i)
                && (selected.is_none() || ext.issue.is_none())
            {
                selected = Some(ext)
            }
        }
        let best = selected?;
        let mut e = Entity::selected(best);
        if e.issue.is_none()
            && let Some(m) = &e.member
        {
            let named = op == f.operator_name(i);
            let flag = if named { Flags::INFIX } else { Flags::OPERATOR };
            if types::nullable(&site.ty) && !m.m.accepts_nullable_receiver() {
                e.issue = Some("Nullable receiver requires a safe call or a null check".into());
            } else if m.lang() == Lang::Kotlin
                && !m.m.flags.intersects(flag | Flags::OVERRIDE)
                && m.m.origin == Origin::Declared
            {
                let kind = if named { "infix" } else { "operator" };
                e.issue = Some(format!("{} needs the {kind} modifier", m.m.name));
            }
        }
        e.precise &= e.issue.is_none();
        Some(e)
    }

    pub fn at(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        let t = &f.text;
        let name = t.word(i);
        if t.lang == Lang::Scala
            && f.scala
                .patterns
                .get(&i)
                .is_some_and(|p| matches!(p.kind, crate::syntax::scala::Kind::Extract(_)))
        {
            let mut symbol = self.extractor(i)?;
            if let Some(pattern) = self.matched(i) {
                symbol.issue = pattern.issue.clone();
                symbol.precise = symbol.issue.is_none();
            }
            return Some(symbol);
        }
        if let Some(span) = f.operator(i) {
            return self.operator(i, span);
        }
        if !id(name)
            && !(t.lang == Lang::Scala
                && (f.declared_method(i).is_some() || t.word(i.wrapping_sub(1)) == "."))
            && !name.starts_with('\x60')
        {
            return None;
        }
        if t.lang == Lang::Kotlin {
            if name == "class" && i >= 2 && t.word(i - 1) == "::" {
                return self.class_literal(i);
            }
            if t.word(i.wrapping_sub(1)) == "::" {
                return self.reference_value(i);
            }
            if matches!(name, "this" | "super")
                && t.word(i.wrapping_sub(1)) == ":"
                && t.word(i + 1) == "("
            {
                let args = self.nested(f)?.arguments(i + 1)?;
                let explicit: Vec<_> = if name == "this" {
                    f.owner(i)?
                        .declared_types()
                        .iter()
                        .map(|p| p.name.clone())
                        .collect()
                } else {
                    types::arguments(&self.end(i)?.ty)
                        .into_iter()
                        .map(str::to_owned)
                        .collect()
                };
                return self
                    .select(self.signatures(i), &args, None, &explicit, i)
                    .map(Entity::selected);
            }
            if name == "this" {
                return self.end(i).map(|site| Entity::simple(site, None));
            }
            if t.word(i.wrapping_sub(1)) == "this@" {
                return self.labeled_this(i);
            }
        }
        if t.lang == Lang::Scala
            && matches!(name, "this" | "super")
            && f.declared_method(i).is_none()
        {
            let site = self.end(i)?;
            if name == "this" && t.word(i + 1) == "(" {
                let args = self.nested(f)?.arguments(i + 1)?;
                return self
                    .select(self.signatures(i), &args, Some(&site), &[], i)
                    .map(Entity::selected);
            }
            let decl = if name == "this" {
                Some((f, self.enclosing_class(i)?.token))
            } else {
                self.w
                    .source(f, base(&site.ty))
                    .map(|(_, src, token)| (src, token))
            };
            return Some(Entity::simple(site, decl));
        }
        if f.interpolation(i) {
            return self.interpolator(i);
        }
        if let Some(p) = f.type_parameter(i) {
            return Some(Entity::simple(Site::instance(&p.name), Some((f, p.token))));
        }
        if let Some(e) = self.declared(f, i, name) {
            return Some(e);
        }
        if let Some(e) = self.import_symbol(i).or_else(|| self.named_argument(i)) {
            return Some(e);
        }
        if t.lang == Lang::Java
            && f.type_token(i)
            && t.word(i.wrapping_sub(1)) == "."
            && f.type_variable(i, t.word(f.name_start(i))).is_some()
        {
            return None;
        }
        // The parentheses of @Name(...) contain annotation arguments, not
        // a constructor invocation. Preserve the type for navigation.
        if t.lang == Lang::Java
            && t.word(f.name_start(i).wrapping_sub(1)) == "@"
            && let Some(annotation) = self.qualified(i).or_else(|| self.class(i, name))
        {
            return Some(annotation);
        }
        if let Some(e) = self.compiled(i) {
            return Some(e);
        }
        if let Some((token, ty)) = self
            .locals
            .get(&(t.name(i), if name == "_" { i } else { 0 }))
            && !(matches!(t.word(i.wrapping_sub(1)), "." | "?.")
                || t.lang != Lang::Scala && t.word(i.wrapping_sub(1)) == "::")
        {
            return Some(self.invoke(
                i,
                Entity::simple(self.refined(i, ty.clone()), Some((f, *token))),
            ));
        }
        if let Some(b) = self.variable(i) {
            let local = self.binding(b, i);
            if t.lang != Lang::Kotlin
                || !matches!(t.word(i + 1), "<" | "{" | "(")
                || self.open(i).0.is_none()
                || !self.callable(i, &local.site).is_empty()
            {
                return Some(self.invoke(i, local));
            }
        }
        if t.lang == Lang::Kotlin
            && name == "field"
            && t.word(i.wrapping_sub(1)) != "."
            && let Some(m) = f.methods.iter().find(|m| {
                m.field()
                    && m.span.contains(&i)
                    && (m.token + 1..i)
                        .any(|j| matches!(t.word(j), "get" | "set") && t.word(j + 1) == "(")
            })
        {
            return self.declared(f, m.token, &m.name);
        }
        if (t.lang == Lang::Kotlin && name == "it"
            || t.lang == Lang::Scala
                && name == "_"
                && !matches!(t.word(i.wrapping_sub(1)), "." | ":" | "case"))
            && let Some(ty) = self.lambda_input(i)
        {
            return Some(Entity::simple(self.refined(i, ty), None));
        }
        let name = t.name(i);
        let (open, explicit) = self.open(i);
        let path;
        let start = if t.lang == Lang::Scala && name.starts_with(char::is_uppercase) {
            self.f.name_start(i)
        } else {
            i
        };
        let key = if start != i {
            path = self.spell(start..i + 1);
            &path
        } else {
            name
        };
        let expanded = || {
            f.pair(i + 1)
                .filter(|_| matches!(t.word(i + 1), "<" | "["))
                .map(|end| self.w.ty_at(f, i, &self.spell(start..end + 1)))
        };
        // Scala type aliases belong to the type namespace. A term with
        // the same name denotes its value or companion instead.
        let alias =
            t.lang == Lang::Kotlin || t.lang == Lang::Scala && f.scala.type_use(i).is_some();
        if alias && let Some((s, j, mut ty)) = self.w.type_alias(f, i, key) {
            if let Some(applied) = expanded() {
                ty = applied;
            } else if let Some(end) =
                open.filter(|_| t.lang == Lang::Kotlin && !explicit.is_empty())
            {
                ty = self.w.ty(f, &self.spell(i..end));
            } else if let Some(open) = open
                && let Some(applied) =
                    self.alias_call(i, open, &ty, &s.type_formals(j).collect::<Vec<_>>())
            {
                ty = applied;
            }
            return Some(Entity::simple(Site::instance(ty), Some((s, j))));
        }
        if alias
            && (name.starts_with(char::is_uppercase) || t.word(i + 1) == "<")
            && let Some(m) = self.w.binary_alias(f, i, key)
        {
            let ty = expanded()
                .or_else(|| {
                    self.alias_call(
                        i,
                        open?,
                        &m.result,
                        &m.types.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                    )
                })
                .unwrap_or_else(|| m.result.clone());
            return Some(Entity::member(Member { source: None, m }, ty));
        }
        if t.lang == Lang::Scala
            && !alias
            && open.is_none()
            && t.word(i.wrapping_sub(1)) != "."
            && let Some(value) = self.package_value(i, name)
        {
            return Some(value);
        }
        let reference = t.lang != Lang::Scala && t.word(i.wrapping_sub(1)) == "::";
        let write = t.word(i + 1) == "=";
        let class = self.qualified(i).or_else(|| {
            if reference || i >= 1 && matches!(t.word(i - 1), "." | "?.") {
                None
            } else {
                self.class(i, name)
            }
        });
        // A member is a closer binding than the package object of a
        // same-named subpackage. Try the package only after local lookup.
        let (class, package) = match class {
            Some(c)
                if c.site.ty.ends_with(".package")
                    && simple(&c.site.ty) != name
                    && open.is_none() =>
            {
                (None, Some(c))
            }
            other => (other, None),
        };
        if let Some(c) = &class
            && open.is_none()
        {
            let mut site = c.site.clone();
            if t.lang == Lang::Kotlin
                && !f.type_token(i)
                && !matches!(t.word(i + 1), "." | "::" | "?.")
                && let Some((src, _)) = c.decl
                && let Some(companion) = src.classes.iter().find(|class| {
                    class.flags.contains(Flags::COMPANION)
                        && class.name.rsplit_once('.').is_some_and(|p| p.0 == site.ty)
                })
            {
                site = Site::instance(&companion.name);
            }
            if t.lang == Lang::Scala && t.word(start.wrapping_sub(1)) == "new" {
                site.static_ = false;
                if !explicit.is_empty() {
                    site.ty = format!("{}<{}>", site.ty, explicit.join(", "));
                } else {
                    let n = self.w.parameters(f, &site.ty).len();
                    if n > 0 {
                        let head = &site.ty;
                        site.ty =
                            format!("{head}<{}>", vec!["scala.runtime.Nothing$"; n].join(", "));
                        if let Some(target) = self.target_type(i, true)
                            && let Some(ty) = self.empty_collection(&site.ty, &target)
                        {
                            site.ty = ty
                        }
                    }
                }
            }
            let mut value = Entity::simple(site, c.decl);
            if t.lang == Lang::Scala
                && !alias
                && c.decl.is_none()
                && t.word(i.wrapping_sub(1)) != "."
            {
                value.member = self.default_value(i, name, &value.site.ty);
            }
            return Some(value);
        }
        let site = self.receiver(i);
        let class = class.or_else(|| {
            if t.lang == Lang::Java || open.is_none() || !name.starts_with(char::is_uppercase) {
                return None;
            }
            let recv = site.as_ref().filter(|s| !s.static_)?;
            let find = |owner: &str| {
                let nested = qualified(base(owner), name);
                let (_, src, token) = self.w.source(f, &nested)?;
                src.classes
                    .iter()
                    .any(|c| c.name == nested && c.inner.is_some())
                    .then(|| Entity::simple(Site::class(nested), Some((src, token))))
            };
            find(&recv.ty).or_else(|| {
                self.w
                    .ancestors(f, &recv.ty, "")
                    .iter()
                    .find_map(|ty| find(ty))
            })
        });
        let members = if let Some(c) = &class {
            self.constructor(i, c)
        } else {
            self.lookup(i, open.is_some(), site.as_ref())
        };
        // An explicitly called Java getter is a method, even when generated by
        // Lombok. Apply the result only when lookup fell back to a property.
        let property_call =
            members.is_empty() && class.is_none() && open.is_some() && t.lang != Lang::Java;
        let members =
            if members.is_empty() && class.is_some() && open.is_some() && t.lang == Lang::Kotlin {
                self.imported(i, true, false, false)
            } else if property_call {
                self.lookup(i, false, site.as_ref())
                    .into_iter()
                    .filter(|m| m.m.field() || m.m.origin == Origin::Getter)
                    .collect()
            } else {
                members
            };
        if members.is_empty() {
            if self.depth == 0
                && t.lang == Lang::Scala
                && open.is_none()
                && matches!(t.word(i + 1), ")" | "," | "}" | "_")
                && let Some((_, ty, _)) = self.expected_function(i)
                && let Some((member, value)) = self.function_value(i, &ty)
            {
                return Some(Entity::member(member, value));
            }
            if package.is_some() {
                return package;
            }
            return class.map(|mut c| {
                c.site.static_ = false;
                c
            });
        }
        if reference && members.len() != 1 {
            return None;
        }
        let mut args = if let Some(open) = open {
            self.arguments(open)?
        } else {
            vec![]
        };
        if write
            && open.is_none()
            && members
                .iter()
                .all(|m| !m.m.field() && m.m.args.len() == m.hidden(t.lang) + 1)
        {
            let rhs = i + 2;
            let ty = if let Some(span) = f.operator(i + 1) {
                self.nested(f)?.expr(rhs..span.end)
            } else {
                self.value(t.word(rhs))
            };
            args.push(Argument {
                ty,
                ..Argument::default()
            })
        }
        let implicit = if site.is_none() && members.iter().any(|m| m.m.receiver.is_some()) {
            self.receivers(i).find(|site| {
                members.iter().any(|member| {
                    member.m.receiver.as_ref().is_some_and(|ty| {
                        let ty = member
                            .source
                            .map_or_else(|| ty.clone(), |src| self.w.ty(src, ty));
                        self.applicable(i, &site.ty, &ty, &member.m)
                    })
                })
            })
        } else {
            None
        };
        let mut best = self.select(
            members,
            &args,
            site.as_ref().or(implicit.as_ref()),
            &explicit,
            i,
        )?;
        if t.lang == Lang::Scala
            && best.issue.is_some()
            && open.is_some()
            && let Some((receiver, method)) = match &class {
                Some(c) if best.member.m.name == "apply" => Some((&c.site, "apply")),
                Some(_) => None,
                None => site.as_ref().map(|s| (s, name)),
            }
            && let Some(view) = self.view_call(i, receiver, method, &args, &explicit)
        {
            best = view;
        }
        if t.lang == Lang::Kotlin
            && site.is_none()
            && open.is_some()
            && class.is_none()
            && best.issue.is_some()
        {
            for outer in self.receivers(i).skip(1) {
                if let Some(other) = self.select(
                    self.lookup(i, true, Some(&outer)),
                    &args,
                    Some(&outer),
                    &explicit,
                    i,
                ) && other.issue.is_none()
                {
                    best = other;
                    break;
                }
            }
        }
        // An implicit receiver or constructor wins only if applicable.
        // Kotlin can fall through to a top-level overload of the same name.
        if t.lang == Lang::Kotlin
            && site.is_none()
            && open.is_some()
            && best.issue.is_some()
            && (implicit.is_some()
                || class.is_some()
                || best.member.source.is_some_and(|s| s.uri == f.uri))
            && let Some(other) = self.select(
                self.imported(i, true, false, false),
                &args,
                None,
                &explicit,
                i,
            )
            && other.issue.is_none()
        {
            best = other;
        }
        if reference {
            best.issue = None;
            best.precise = true
        }
        if t.lang != Lang::Java
            && open.is_some()
            && best.member.m.args.is_empty()
            && (best.issue.is_some()
                || best.member.m.field()
                || property_call && best.member.m.origin == Origin::Getter)
        {
            let value = Site::instance(&best.result);
            let methods = self.callable(i, &value);
            if let Some(call) = self.select(methods, &args, Some(&value), &explicit, i) {
                best.result = call.result;
                best.issue = call.issue;
                best.precise = call.precise;
            }
        }
        if t.lang == Lang::Scala
            && best.member.m.flags.contains(Flags::LOCAL)
            && let Some(key) = f.forward_reference(i, best.member.m.token)
        {
            best.issue = Some(format!(
                "Forward reference to {name} crosses initialization of {key}"
            ));
            best.precise = false;
        }
        if t.lang == Lang::Kotlin && !write && best.member.m.stable_field() {
            best.result = self.refined(i, best.result).ty;
        }
        if t.lang == Lang::Kotlin
            && write
            && open.is_none()
            && let Some(param) = best.params.first()
            && best.member.property(t.lang, true).as_deref() == Some(name)
        {
            best.result = param.clone();
        }
        if t.lang == Lang::Kotlin && site.is_some() {
            if t.word(i.wrapping_sub(1)) == "?." || t.word(i.wrapping_sub(2)) == "?" {
                if !best.result.ends_with('?') {
                    best.result.push('?')
                }
            } else if site.as_ref().is_some_and(|s| types::nullable(&s.ty))
                && !best.member.m.accepts_nullable_receiver()
            {
                best.issue = Some("Nullable receiver requires a safe call or a null check".into());
            }
        }
        Some(Entity::selected(best))
    }
}
