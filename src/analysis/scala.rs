//! Context parameters and extension lookup share Scala's lexical, import and
//! companion scopes. The JVM bridge has a separate, ordinary parameter list.
use super::*;
use crate::syntax::Import;
use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use types::{arguments, base};

/// The declaration key keeps lexical block IDs for shadowing. Neither
/// those IDs nor JVM operator escapes are part of Scala's source spelling.
pub(super) fn unscoped(name: &str) -> Cow<'_, str> {
    if !name.contains("$local") {
        return name.into();
    }
    name.split('.')
        .filter(|part| {
            !part
                .strip_prefix("$local")
                .is_some_and(|id| id.parse::<usize>().is_ok())
        })
        .collect::<Vec<_>>()
        .join(".")
        .into()
}

pub(super) fn label(lang: Lang, text: &str) -> Cow<'_, str> {
    if lang != Lang::Scala || !text.contains('$') {
        return text.into();
    }
    let text = unscoped(text);
    crate::syntax::scala::decode(&text)
        .map(Cow::Owned)
        .unwrap_or(text)
}

#[derive(Default)]
pub(super) struct Scope<'a> {
    imported: RefCell<HashMap<usize, Rc<Vec<Member<'a>>>>>,
    active: RefCell<BTreeSet<String>>,
    predef: OnceCell<Vec<Member<'a>>>,
    index: OnceCell<Index<'a>>,
}

type Inherited<'a> = HashMap<(&'a str, usize), Vec<(u8, Member<'a>)>>;

/// Import paths and source declarations do not change between occurrences
/// on a snapshot. Check lexical extent at the point of use.
#[derive(Default)]
struct Index<'a> {
    paths: HashMap<String, Vec<&'a Import>>,
    dynamic: Vec<(&'a Import, &'a str)>,
    classes: BTreeMap<String, crate::binary::ScalaContext>,
    inherited: RefCell<Inherited<'a>>,
    lexical: Vec<(&'a File, &'a Method)>,
    companions: HashMap<&'a str, Vec<(&'a File, &'a Method)>>,
}

impl File {
    pub(super) fn interpolation(&self, i: usize) -> bool {
        let t = &self.text;
        t.lang == Lang::Scala
            && t.word(i + 1).starts_with('"')
            && t.tokens[i].end() == t.tokens[i + 1].start()
            && t.word(i.wrapping_sub(1)) != "$"
            && id(t.word(i))
    }
}
impl<'a> Resolver<'a> {
    // Aliases such as Seq and Map denote a stable value in term
    // position. Keep the companion site for subsequent selections.
    pub(super) fn default_value(&self, i: usize, name: &str, ty: &str) -> Option<Member<'a>> {
        let f = self.f;
        let (pkg, _) = ty.rsplit_once('.')?;
        if ty != self.w.scala_alias(f, name)
            || f.imports_at(i).any(|s| {
                f.import_name(s) == name
                    || matches!(s.path.rsplit_once('.'),Some((path,"*"|"_")) if path==pkg)
            })
        {
            return None;
        }
        ["scala.Predef", "scala.package"]
            .into_iter()
            .find_map(|owner| {
                let bin = self.w.libraries(f).declared(owner)?;
                let m = bin.api(Lang::Scala).iter().find(|m| {
                    m.name == name && m.args.is_empty() && m.result.strip_suffix('$') == Some(ty)
                })?;
                Some(Member {
                    source: None,
                    m: m.clone(),
                })
            })
    }

    /// The compiler infers invariant arguments of an empty collection
    /// from its expected type. Covariant positions still infer Nothing.
    pub(super) fn empty_collection(&self, ty: &str, target: &str) -> Option<String> {
        const NOTHING: &str = "scala.runtime.Nothing$";
        if ty.strip_suffix("[]") == Some(NOTHING) {
            return target.ends_with("[]").then(|| target.to_string());
        }
        let head = base(target);
        let mut args = arguments(ty);
        let wanted = arguments(target);
        if wanted.len() != args.len() || args.is_empty() || !args.contains(&NOTHING) {
            return None;
        }
        self.w.supertype(self.f, ty, head)?;
        let params = self.w.parameters(self.f, head);
        for (i, (a, b)) in args.iter_mut().zip(wanted).enumerate() {
            if *a == NOTHING && params.get(i).is_none_or(|p| p.variance <= 0) {
                *a = b
            }
        }
        Some(format!("{}<{}>", base(ty), args.join(", ")))
    }

    /// Infer a function with no expected type, either from annotated
    /// parameters or an unambiguous method value ending in underscore.
    pub(super) fn scala_function(&self, span: std::ops::Range<usize>) -> Option<String> {
        let f = self.f;
        let t = &f.text;
        let (mut params, output) = if t.word(span.end - 1) == "_" {
            let at = span.end.checked_sub(2)?;
            let target = unique(
                self.signatures(at)
                    .into_iter()
                    .filter(|m| !m.m.field() && m.m.types.is_empty()),
            )?;
            let qualify = |s: &str| {
                target
                    .source
                    .map_or_else(|| s.to_owned(), |src| self.w.ty_at(src, target.m.token, s))
            };
            let (params, ret) = target.m.signature();
            let ret = if ret == "?" {
                self.method_result(target.source?, &target.m)?
            } else {
                qualify(ret)
            };
            (
                params
                    .iter()
                    .map(|s| types::argument(Lang::Scala, &qualify(s)).to_owned())
                    .collect::<Vec<_>>(),
                ret,
            )
        } else {
            let end = f.pair(span.start)?;
            let mut params = vec![];
            for arg in f.arguments(span.start, true)? {
                let b = f.local(arg.start)?;
                if b.ty == "?" {
                    return None;
                }
                let ty = self.w.ty_at(f, b.token, &b.ty);
                params.push(types::argument(Lang::Scala, &ty).to_owned());
            }
            (params, self.expr(end + 2..span.end)?)
        };
        let count = params.len();
        params.push(types::argument(Lang::Scala, &output).to_owned());
        Some(format!("scala.Function{count}<{}>", params.join(", ")))
    }

    fn scala_index(&self) -> Index<'a> {
        let f = self.f;
        let mut index = Index::default();
        for imp in &f.imports {
            let Some((path, _)) = imp.path.rsplit_once('.') else {
                continue;
            };
            let class = self.w.selection_owner(f, imp.span.start, path);
            if let Some(owner) = &class {
                if !index.classes.contains_key(owner)
                    && self.w.source(f, owner).is_none()
                    && self.w.binary_visible(f, owner)
                    && let Some(bin) = self.w.libraries(f).scala_context(owner)
                {
                    index.classes.insert(owner.clone(), bin);
                }
            } else {
                index.dynamic.push((imp, path));
            }
            index.paths.entry(path.to_owned()).or_default().push(imp);
            let expanded = class.unwrap_or_else(|| qualified(&f.pkg, path));
            if expanded != path {
                index.paths.entry(expanded).or_default().push(imp);
            }
        }
        for (src, m) in self.w.exported(f, None) {
            if src.text.lang != Lang::Scala
                || m.flags.contains(Flags::LOCAL)
                || !(m.flags.contains(Flags::IMPLICIT) || m.receiver.is_some())
                || !self.w.visible(f, &src.uri)
            {
                continue;
            }
            let top = m.owner.ends_with("$package");
            let path = if top { &src.pkg } else { &m.owner };
            if src.uri == f.uri || top && src.pkg == f.pkg || index.paths.contains_key(path) {
                index.lexical.push((src, m));
            } else {
                index.companions.entry(&m.owner).or_default().push((src, m));
            }
        }
        index
    }

    pub(super) fn scala_candidates<'s>(
        &self,
        at: usize,
        types: impl IntoIterator<Item = &'s str>,
        extensions: bool,
        name: Option<&str>,
    ) -> Vec<(u8, Member<'a>)> {
        let f = self.f;
        let index = self.scope.scala.index.get_or_init(|| self.scala_index());
        let mut result = vec![];
        let matches = |m: &Method| {
            if extensions {
                m.receiver.is_some()
            } else {
                m.flags.contains(Flags::IMPLICIT)
            }
        };
        // An implicit view may be declared by either companion.
        let mut companions = BTreeSet::new();
        for ty in types {
            companions.insert(base(ty));
            if let Some((owner, _)) = base(ty).split_once('$')
                && owner.ends_with(".package")
            {
                companions.insert(owner);
            }
            companions.extend(arguments(ty).into_iter().map(base));
        }
        // In Scala 2 the package object of a type (including each type
        // argument) also contributes implicits. Scala 3 drops this rule.
        let mut packages = BTreeSet::new();
        if !self.w.languages(&f.uri).0.starts_with('3') {
            for &ty in &companions {
                if let Some((pkg, _)) = ty.rsplit_once('.')
                    && !pkg.starts_with("java.")
                {
                    let owner = qualified(pkg, "package");
                    if self.w.contains(f, &owner) {
                        packages.insert(owner);
                    }
                }
            }
            companions.extend(packages.iter().map(String::as_str));
        }
        let in_scope = |m: &Method, src: Option<&File>| {
            let owner = &m.owner;
            let top = owner.ends_with("$package");
            let path = if top {
                owner.rsplit_once('.').map_or("", |x| x.0)
            } else {
                owner
            };
            let lexical = src.is_some_and(|s| {
                s.uri == f.uri
                    && s.classes
                        .iter()
                        .any(|c| c.name == *owner && c.span.contains(&at))
            });
            let implicit = companions.contains(owner.as_str());
            let named = name.is_none_or(|n| m.name == n);
            let visible = ((lexical || top && f.pkg == path) && named)
                || index.paths.get(path).is_some_and(|list| {
                    list.iter().any(|imp| {
                        (imp.span.end..imp.scope_end).contains(&at)
                            && match simple(&imp.path) {
                                "*" | "_" => !m.flags.contains(Flags::GIVEN) && named,
                                "given" => m.flags.contains(Flags::IMPLICIT),
                                key => {
                                    key == m.name
                                        && f.import_name(imp) != "_"
                                        && name.is_none_or(|n| n == f.import_name(imp))
                                }
                            }
                    })
                });
            ((visible || implicit && named) && self.w.accessible(f, at, src, m))
                .then_some(if visible { 0 } else { 64 })
        };
        let other = companions
            .iter()
            .filter_map(|&ty| index.companions.get(ty))
            .flatten();
        for (_, m) in f.local_functions(at) {
            if matches(m) && name.is_none_or(|key| m.name == key) {
                result.push((
                    0,
                    Member {
                        source: Some(f),
                        m: m.clone(),
                    },
                ));
            }
        }
        let mut add = |source: Option<&'a File>, m: &Method, depth: u8| {
            if matches(m)
                && let Some(rank) = in_scope(m, source)
            {
                result.push((
                    rank + depth.min(63),
                    Member {
                        source,
                        m: m.clone(),
                    },
                ));
            }
        };
        for &(src, m) in index.lexical.iter().chain(other) {
            add(Some(src), m, 0);
        }
        let mut visit = |items: &[(u8, Method)]| {
            for (depth, m) in items {
                add(None, m, *depth)
            }
        };
        for bin in index.classes.values() {
            visit(bin)
        }
        for &path in &companions {
            if let Some(owner) = self.w.class_name(f, path)
                && !index.classes.contains_key(&owner)
                && self.w.source(f, &owner).is_none()
                && self.w.binary_visible(f, &owner)
                && let Some(bin) = self.w.libraries(f).scala_context(&owner)
            {
                visit(&bin);
            }
        }
        // Enclosing templates and companions can inherit implicit methods
        // from the same parent trait. Keep instance and module scopes apart.
        let mut cache = index.inherited.borrow_mut();
        let lexical = |c: &crate::syntax::Class| c.span.contains(&at);
        for path in companions.iter().copied().chain(
            index
                .paths
                .keys()
                .map(String::as_str)
                .filter(|s| !companions.contains(*s)),
        ) {
            if !self.w.classes.contains_key(path) {
                continue;
            }
            if let Some((_, src, _)) = self.w.source(f, path)
                && let Some(c) = src
                    .classes
                    .iter()
                    .find(|c| c.name == path && c.flags.contains(Flags::OBJECT))
                && !(src.uri == f.uri && lexical(c))
            {
                for (depth, m) in self.parent_context(&mut cache, src, c) {
                    add(m.source, &m.m, *depth);
                }
            }
        }
        for c in f
            .classes
            .iter()
            .filter(|c| lexical(c) && !c.parents.is_empty())
        {
            for (depth, item) in self.parent_context(&mut cache, f, c) {
                if matches(&item.m)
                    && name.is_none_or(|n| item.m.name == n)
                    && self.w.accessible(f, at, item.source, &item.m)
                {
                    result.push((*depth, item.clone()));
                }
            }
        }
        drop(cache);
        if !extensions {
            for &(imp, path) in &index.dynamic {
                if !(imp.span.end..imp.scope_end).contains(&at) {
                    continue;
                }
                let key = simple(&imp.path);
                let implicit = self.value_import(imp, path);
                for m in implicit.iter() {
                    if (matches!(key, "*" | "_") && !m.m.flags.contains(Flags::GIVEN)
                        || key == "given"
                        || m.m.name == key)
                        && !result.iter().any(|(_, v)| {
                            v.m.owner == m.m.owner && v.m.name == m.m.name && v.m.args == m.m.args
                        })
                    {
                        result.push((0, m.clone()));
                    }
                }
            }
        }
        result
    }

    fn parent_context<'c>(
        &self,
        cache: &'c mut Inherited<'a>,
        src: &'a File,
        c: &crate::syntax::Class,
    ) -> &'c [(u8, Member<'a>)] {
        let key = (src.uri.as_str(), c.token);
        if cache.len() >= 256 {
            return cache.get(&key).map_or(&[], Vec::as_slice);
        }
        cache
            .entry(key)
            .or_insert_with(|| self.inherited_context(src, c))
    }

    fn inherited_context(&self, src: &File, c: &crate::syntax::Class) -> Vec<(u8, Member<'a>)> {
        let w = self.w;
        let f = self.f;
        let mut out = vec![];
        let mut pending: Vec<_> = c
            .parents
            .iter()
            .map(|p| (w.ty_at(src, c.token, p), 1u8))
            .collect();
        let mut seen = BTreeSet::new();
        while let Some((ty, depth)) = pending.pop() {
            if depth > 63
                || ty.len() > 16384
                || seen.len() >= 64
                || !seen.insert(base(&ty).to_owned())
            {
                continue;
            }
            let bin;
            let (source, methods) = if let Some((_, src, _)) = w.source(f, base(&ty)) {
                (Some(src), src.methods.as_slice())
            } else if !ty.starts_with("java.")
                && w.binary_visible(f, base(&ty))
                && let Some(b) = w.libraries(f).declared(base(&ty))
            {
                bin = b;
                (None, bin.api(Lang::Scala))
            } else {
                continue;
            };
            let env = types::bind(&w.parameters(f, base(&ty)), &ty);
            for m in methods {
                if m.owner == base(&ty)
                    && !m.static_()
                    && !m
                        .flags
                        .intersects(Flags::PRIVATE | Flags::LOCAL | Flags::CTOR)
                    && (m.flags.contains(Flags::IMPLICIT) || m.receiver.is_some())
                {
                    let mut m = m.specialize(&env);
                    m.owner.clone_from(&c.name);
                    out.push((depth, Member { source, m }));
                }
            }
            pending.extend(w.parents(f, &ty).into_iter().map(|p| (p, depth + 1)));
        }
        out
    }

    /// Imports may start at a stable value such as a method parameter.
    /// Resolve the prefix at the import, before the import itself takes effect.
    pub(super) fn value_owner(&self, imp: &Import, path: &str) -> Option<Site> {
        let start = imp.span.start + 1;
        let f = self.f;
        let head = f.text.word(start);
        let last = start + 2 * path.matches('.').count();
        if last < imp.span.end
            && simple(path) == f.text.word(last)
            && (f.binding(start).is_some()
                || head == "this"
                || f.methods
                    .iter()
                    .any(|m| m.name == head && m.args.is_empty()))
        {
            self.nested(f)
                .and_then(|r| r.end(last))
                .filter(|s| !s.static_)
        } else {
            None
        }
    }
    fn value_import(&self, imp: &crate::syntax::Import, path: &str) -> Rc<Vec<Member<'a>>> {
        let start = imp.span.start + 1;
        if let Some(items) = self.scope.scala.imported.borrow().get(&start) {
            return items.clone();
        }
        let f = self.f;
        let site = self.value_owner(imp, path);
        let items: Rc<Vec<_>> = Rc::new(site.map_or_else(Vec::new, |s| {
            self.w
                .members(f, start, &s, false, false)
                .into_iter()
                .filter(|m| m.m.flags.contains(Flags::IMPLICIT))
                .collect()
        }));
        if self.scope.scala.imported.borrow().len() < 128 {
            self.scope
                .scala
                .imported
                .borrow_mut()
                .insert(start, items.clone());
        }
        items
    }

    fn implicit_bindings(&self, at: usize, functions: bool, mut visit: impl FnMut(usize, &str)) {
        let f = self.f;
        let accepts = |t: &str| {
            !functions
                || t.contains("=>")
                || t.contains("$colon$")
                || t.contains("Function1")
                || t.contains("Conversion")
        };
        for m in f.enclosing_methods(at) {
            for (p, t) in m.params.iter().zip(&m.args) {
                if p.implicit && t != "?" && accepts(t) {
                    visit(m.body.end, &self.w.ty_at(f, m.token, t))
                }
            }
        }
        for b in &f.vars {
            if !b.parameter
                && b.scope.contains(&at)
                && accepts(&b.ty)
                && (b.token.saturating_sub(3)..b.token).any(|j| f.text.word(j) == "implicit")
            {
                let t = if b.ty != "?" {
                    self.w.ty_at(f, b.token, &b.ty)
                } else if b.value.end <= at
                    && let Some(v) = self.nested(f).and_then(|r| r.expr(b.value.clone()))
                {
                    v
                } else {
                    continue;
                };
                // Locals in the same block start at different tokens
                // but leave scope at the same closing delimiter.
                visit(b.scope.end, &t)
            }
        }
    }

    /// Scala permits a single implicit conversion when a type is incompatible
    /// or lacks the requested member. Resolve its evidence in the same scope.
    pub(super) fn views(
        &self,
        at: usize,
        ty: &str,
        target: Option<&str>,
        singleton: bool,
    ) -> Vec<(u8, String, String)> {
        if matches!(ty, "?" | "null" | "void" | "") {
            return vec![];
        }
        let f = self.f;
        let mut views = Vec::new();
        // Evidence can be a value, including T <:< F[A] with a
        // higher-kinded bound on F. Its result exposes the bound's API.
        self.implicit_bindings(at, true, |_, t| {
            let name = base(t);
            if (name == "scala.Conversion"
                || name == "scala.Function1" && !self.w.languages(&f.uri).0.starts_with('3')
                || name.ends_with("$less$colon$less")
                || name.ends_with("$eq$colon$eq"))
                && let [input, result] = arguments(t).as_slice()
                && input != result
                && *result != ty
                && *result != "?"
                && self
                    .w
                    .conversion(f, ty, input)
                    .is_some_and(|cost| cost < 40)
            {
                views.push((0, (*input).to_owned(), (*result).to_owned()))
            }
        });
        // The implicit scope includes companions of base classes too.
        // Look up their names without traversing unrelated type arguments.
        let parents = self.w.ancestors(f, ty, "");
        let types = std::iter::once(ty).chain(target).chain(
            parents
                .iter()
                .map(|s| base(s))
                .filter(|n| !n.starts_with("java.")),
        );
        let local = self.scala_candidates(at, types, false, None);
        let standard = self.scope.scala.predef.get_or_init(|| {
            let mut out = vec![];
            let libs = self.w.libraries(f);
            for name in [
                "scala.Predef$",
                "scala.LowPriorityImplicits",
                "scala.LowPriorityImplicits2",
            ] {
                if let Some(c) = libs.declared(name) {
                    for m in c.api(Lang::Scala) {
                        if m.flags.contains(Flags::IMPLICIT | Flags::PUBLIC) && !m.args.is_empty() {
                            out.push(Member {
                                source: None,
                                m: m.clone(),
                            });
                        }
                    }
                }
            }
            out
        });
        // Predef's generic array helpers are erased to Object. Considering
        // them on every missing member is both slow and wrong for non-arrays.
        let predefined = standard.iter().filter(|item| {
            let (params, ret) = item.m.signature();
            let input = &params[0];
            if input == ret {
                return false;
            }
            if input == "java.lang.Object" || input.ends_with("[]") {
                return ty.ends_with("[]");
            }
            base(input) == base(ty)
        });
        for item in local.iter().map(|(_, m)| m).chain(predefined) {
            let m = &item.m;
            let (params, ret) = m.signature();
            if params.is_empty()
                || m.params.first().is_some_and(|p| p.implicit)
                || params.len() > 1
                    && (params.len() != m.params.len() || !m.params[1..].iter().all(|p| p.implicit))
            {
                continue;
            }
            // The erased Object[] input of a reference-only wrapper
            // cannot consume a primitive array. An unconstrained Array[A]
            // instead erases to Object.
            if m.args.first().is_some_and(|s| s == "java.lang.Object[]")
                && ty.strip_suffix("[]").is_some_and(|e| types::boxed(e) != e)
            {
                continue;
            }
            let qualify = |t: &str| {
                item.source
                    .map_or_else(|| t.into(), |s| self.w.ty_at(s, m.token, t))
            };
            let mut input = qualify(&params[0]);
            // Source companions and classes share an owner. A conversion
            // on Factory.type must not enable methods on new Factory().
            if item.source.is_some()
                && input == ty
                && params[0].ends_with(".type") != singleton
                && self.w.source(f, ty).is_some()
            {
                continue;
            }
            if m.params
                .first()
                .is_some_and(|p| p.passing == crate::syntax::Passing::ByName)
                && let Some(inner) = arguments(&input).first()
            {
                input = types::scala_value(inner).to_owned()
            }
            let vars = m.types.iter().map(|p| p.name.as_str()).collect::<Vec<_>>();
            let mut env = types::Substitutions::new();
            self.infer(&input, ty, &vars, &mut env, 0);
            let input = types::replace(&input, &env);
            let ret = qualify(ret);
            // The input can bind the collection constructor while the
            // expected Factory supplies only its element type.
            if let Some(target) = target
                && env.len() < vars.len()
                && base(&ret) == base(target)
            {
                self.infer(&ret, target, &vars, &mut env, 0);
            }
            let result = types::replace(&ret, &env);
            if input == result
                || result == ty
                || result == "?"
                || views.iter().any(|(_, _, v)| v == &result)
                || self
                    .w
                    .conversion(f, ty, &input)
                    .is_none_or(|cost| cost >= 40)
            {
                continue;
            }
            if params.iter().skip(1).all(|p| {
                let needed = types::replace(&qualify(p), &env);
                self.implicit(at, &needed, &vars, &mut env).is_ok()
            }) {
                let priority = match m.owner.as_str() {
                    "scala.Predef$" => 1,
                    "scala.LowPriorityImplicits" => 2 + u8::from(m.args[0] == "java.lang.Object"),
                    "scala.LowPriorityImplicits2" => 4,
                    _ => 0,
                };
                views.push((priority, input, types::replace(&result, &env)));
            }
        }
        views.sort_by_key(|v| v.0);
        views
    }

    /// A named overload may exist but reject all arguments. For an
    /// implicit receiver conversion, the argument's companion participates
    /// in search as well (for example Long divided by BigDecimal).
    pub(super) fn view_call(
        &self,
        at: usize,
        site: &Site,
        name: &str,
        args: &[calls::Argument],
        explicit: &[String],
    ) -> Option<calls::Choice<'a>> {
        let target = args.first()?.ty.as_deref()?;
        if matches!(target, "?" | "null" | "void") || target == site.ty && !site.static_ {
            return None;
        }
        let mut methods = self.converted_members(at, site, Some(name), Some(target));
        methods.retain(|m| m.matches(Lang::Scala, name, true, false, false));
        self.select(methods, args, Some(site), explicit, at)
            .filter(|m| m.issue.is_none())
    }

    pub(super) fn view_members(
        &self,
        at: usize,
        site: &Site,
        name: Option<&str>,
    ) -> Vec<Member<'a>> {
        if site.static_ {
            return self.converted_members(at, site, name, None);
        }
        // Predef's value classes erase to their receiver. Reconstruct
        // their Scala owner before trying the low-priority wrappers.
        let ty = &site.ty;
        let libs = self.w.libraries(self.f);
        let standard = if matches!(name, Some("->" | "→")) {
            Some(format!(
                "scala.Predef$ArrowAssoc<{}>",
                types::argument(Lang::Scala, ty)
            ))
        } else if types::boxed(ty) != ty && ty != "void" {
            Some(format!(
                "scala.runtime.Rich{}",
                simple(types::argument(Lang::Scala, ty))
            ))
        } else if let Some(element) = ty.strip_suffix("[]") {
            [
                "scala.collection.ArrayOps",
                "scala.collection.mutable.ArrayOps",
            ]
            .into_iter()
            .find(|key| libs.declared(key).is_some())
            .map(|key| format!("{key}<{}>", types::argument(Lang::Scala, element)))
        } else if ty == "java.lang.String" {
            [
                "scala.collection.StringOps",
                "scala.collection.immutable.StringOps",
            ]
            .into_iter()
            .find(|key| libs.declared(key).is_some())
            .map(str::to_owned)
        } else {
            None
        };
        let mut out = vec![];
        if let Some(converted) = standard {
            out = self
                .w
                .select_members(self.f, at, &Site::instance(converted), false, false, name);
            if name.is_some() && !out.is_empty() {
                return out;
            }
        }
        out.extend(self.converted_members(at, site, name, None));
        out
    }

    fn converted_members(
        &self,
        at: usize,
        site: &Site,
        name: Option<&str>,
        target: Option<&str>,
    ) -> Vec<Member<'a>> {
        let mut out = vec![];
        // Filter for conversions that expose the requested member first.
        // List => Buffer must beat Collection => Iterable for .asScala.
        let mut applicable = Vec::<(String, Vec<Member>)>::new();
        let mut last = 0;
        let narrower = |x: &str, y: &str| {
            types::base(x) != types::base(y)
                && self.w.supertype(self.f, x, types::base(y)).is_some()
        };
        let module;
        let ty = if !site.static_ || site.ty.ends_with('$') {
            &site.ty
        } else if let Some((_, src, _)) = self.w.source(self.f, &site.ty) {
            if !src
                .classes
                .iter()
                .any(|c| c.name == site.ty && c.flags.contains(Flags::OBJECT))
            {
                return out;
            }
            &site.ty
        } else if let Some(owner) = self.w.libraries(self.f).scala_module(&site.ty) {
            module = owner;
            &module
        } else {
            return out;
        };
        for (priority, input, ty) in self.views(at, ty, target, site.static_) {
            if name.is_some() && !applicable.is_empty() && priority > last {
                break;
            }
            last = priority;
            if name.is_some() && applicable.iter().any(|(prev, _)| narrower(prev, &input)) {
                continue;
            }
            let members =
                self.w
                    .select_members(self.f, at, &Site::instance(ty), false, false, name);
            if name.is_none() {
                out.extend(members)
            } else if !members.is_empty() {
                applicable.retain(|(prev, _)| !narrower(&input, prev));
                applicable.push((input, members));
            }
        }
        out.extend(applicable.into_iter().flat_map(|(_, m)| m));
        out
    }

    // Distinguish f and f(x) passed as thunks from f() and f(x)().
    // A parameterless Scala getter cannot be eta-expanded.
    pub(super) fn unapplied_thunk(&self, mut i: usize) -> bool {
        let f = self.f;
        let mut applied = 0;
        while f.text.word(i) == ")" {
            let Some(j) = f.pair(i).and_then(|j| j.checked_sub(1)) else {
                return false;
            };
            i = j;
            applied += 1;
        }
        let Some(m) = self.nested(f).and_then(|r| r.at(i)?.member) else {
            return false;
        };
        let lists = m.m.params.last().map_or(0, |p| usize::from(p.group) + 1);
        applied == lists
            && (m.m.flags.contains(Flags::EMPTY_CLAUSE)
                || m.lang() == Lang::Java && !m.m.field() && m.m.args.is_empty())
    }

    /// Eta-expand a method value using the input types from the expected
    /// function. This distinguishes 'xs.map(f)' from a no-argument call.
    pub(super) fn function_value(&self, i: usize, expected: &str) -> Option<(Member<'a>, String)> {
        let r = self.nested(self.f)?;
        let mut inputs = arguments(expected);
        inputs.pop()?;
        let args = inputs
            .iter()
            .map(|t| calls::Argument {
                ty: Some(types::scala_value(t).into()),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut methods = r.signatures(i);
        methods.retain(|m| !m.m.field());
        let target = r.select(methods, &args, r.receiver(i).as_ref(), &[], i)?;
        if !target.precise {
            return None;
        }
        inputs.push(types::argument(Lang::Scala, &target.result));
        Some((
            target.member,
            format!("{}<{}>", base(expected), inputs.join(", ")),
        ))
    }

    /// Array wrapping and (on 2.12) option2Iterable operate on the
    /// result of a lambda, before checking the enclosing function type.
    pub(super) fn sequence_view(&self, from: &str, to: &str) -> Option<String> {
        let target = base(to);
        if !matches!(
            target,
            "scala.collection.GenTraversableOnce"
                | "scala.collection.TraversableOnce"
                | "scala.collection.IterableOnce"
                | "scala.collection.Iterable"
                | "scala.collection.Seq"
        ) {
            return None;
        }
        let elem = if let Some(elem) = from.strip_suffix("[]") {
            types::argument(Lang::Scala, elem)
        } else if from == "java.lang.String" {
            "scala.Char"
        } else if target != "scala.collection.Seq"
            && matches!(base(from), "scala.Option" | "scala.Some" | "scala.None$")
            && self.w.languages(&self.f.uri).0.starts_with("2.12")
        {
            arguments(from)
                .first()
                .copied()
                .unwrap_or("scala.runtime.Nothing$")
        } else {
            return None;
        };
        Some(format!("{target}<{elem}>"))
    }

    pub(super) fn implicit_count(
        &self,
        at: usize,
        ty: &str,
        vars: &[&str],
        env: &mut types::Substitutions,
    ) -> usize {
        // A recursive implicit factory (such as an ordering derived
        // from another ordering) must make progress toward concrete evidence.
        if ty.len() > 4096
            || self.scope.scala.active.borrow().len() >= 8
            || !self.scope.scala.active.borrow_mut().insert(ty.to_owned())
        {
            return 0;
        }
        let found = self.find_implicit(at, ty, vars, env, None);
        self.scope.scala.active.borrow_mut().remove(ty);
        found
    }

    fn find_implicit(
        &self,
        at: usize,
        ty: &str,
        vars: &[&str],
        env: &mut types::Substitutions,
        inherited: Option<&BTreeSet<String>>,
    ) -> usize {
        let f = self.f;
        // An inferred type may have the same spelling as a caller's
        // variable. Once fixed, evidence search cannot infer it again.
        let free = vars
            .iter()
            .copied()
            .filter(|v| !env.contains_key(*v))
            .collect::<Vec<_>>();
        let solve = |actual: &str| {
            let mut inferred = types::Substitutions::new();
            self.infer(ty, actual, &free, &mut inferred, 0);
            let resolved = types::replace(ty, &inferred);
            self.w
                .conversion(f, actual, &resolved)
                .is_some_and(|c| c < 40)
                .then_some(inferred)
        };
        // Parameters and imports precede companion search. Within the
        // same scope prefer direct evidence over a generic factory.
        let mut solution = None;
        let mut found = 0;
        let nested = self.w.languages(&f.uri).0.starts_with('3');
        let mut rank = (u8::MAX, usize::MAX);
        let mut offer = |priority, scope, inferred| {
            let priority = (priority, if nested { scope } else { 0 });
            if priority < rank {
                rank = priority;
                found = 0;
            }
            if priority == rank {
                found += 1;
                solution = Some(inferred);
            }
        };
        self.implicit_bindings(at, false, |scope, t| {
            if let Some(s) = solve(t) {
                offer(0, scope, s)
            }
        });
        let candidates = if let Some(paths) = inherited {
            self.scala_candidates(at, paths.iter().map(String::as_str), false, None)
        } else {
            self.scala_candidates(at, [ty], false, None)
        };
        let mut bases: Vec<(String, u8, types::Substitutions)> = vec![];
        for (fallback, item) in candidates {
            if inherited.is_some_and(|paths| !paths.contains(&item.m.owner)) {
                continue;
            }
            // An implicit conversion def can be eta-expanded to supply
            // function evidence. Its trailing parameters still need proof.
            let (params, result) = item.m.signature();
            let function = item.m.args.len() != item.m.contexts();
            if function
                && (base(ty) != "scala.Function1"
                    || params.is_empty()
                    || item.m.params.len() != params.len()
                    || item.m.params[0].implicit
                    || !item.m.params[1..].iter().all(|p| p.implicit))
            {
                continue;
            }
            let mut actual = item.source.map_or_else(
                || result.to_owned(),
                |src| self.w.ty_at(src, item.m.token, result),
            );
            if actual == "?"
                && let Some(src) = item.source
            {
                // Implicit defs without result annotations need their RHS.
                // A missing type is never affirmative evidence of conformance.
                let Some(t) = self.method_result(src, &item.m) else {
                    continue;
                };
                actual = t
            }
            if function {
                let input = item.source.map_or_else(
                    || params[0].clone(),
                    |src| self.w.ty_at(src, item.m.token, &params[0]),
                );
                actual = format!(
                    "scala.Function1<{}, {}>",
                    types::argument(Lang::Scala, &input),
                    types::argument(Lang::Scala, &actual)
                );
            }
            // An implicit factory can solve an otherwise unconstrained
            // result parameter, as with Scala 2.12's CanBuildFrom.
            let mut factory = types::Substitutions::new();
            if !item.m.types.is_empty() {
                let factory_vars = item
                    .m
                    .types
                    .iter()
                    .map(|v| v.name.as_str())
                    .collect::<Vec<_>>();
                self.infer(&actual, ty, &factory_vars, &mut factory, 0);
                if item.m.types.iter().any(|p| {
                    factory.get(&p.name).is_some_and(|t| {
                        p.bounds.iter().any(|b| {
                            self.w
                                .conversion(f, t, &types::replace(b, &factory))
                                .is_none()
                        })
                    })
                }) {
                    continue;
                }
                actual = types::replace(&actual, &factory);
            }
            if let Some(inferred) = solve(&actual) {
                if !params.iter().skip(usize::from(function)).all(|arg| {
                    let param = item.source.map_or_else(
                        || arg.to_owned(),
                        |src| self.w.ty_at(src, item.m.token, arg),
                    );
                    let needed = types::replace(&param, &factory);
                    self.implicit(at, &needed, &[], &mut types::Substitutions::new())
                        .is_ok()
                }) {
                    continue;
                }
                let factory = !item.m.types.is_empty() || !item.m.args.is_empty();
                let priority = 2 * fallback + u8::from(factory);
                if inherited.is_some() {
                    // Ignore a less specific base only when a derived
                    // companion has actually supplied applicable evidence.
                    let owner = item.m.owner;
                    let extends = |a: &str, b: &str| a != b && self.w.supertype(f, a, b).is_some();
                    if bases.iter().any(|(a, _, _)| extends(a, &owner)) {
                        continue;
                    }
                    bases.retain(|(b, _, _)| !extends(&owner, b));
                    bases.push((owner, priority, inferred));
                } else {
                    offer(priority, usize::MAX, inferred);
                }
            }
        }
        for (_, priority, inferred) in bases {
            offer(priority, usize::MAX, inferred);
        }
        // Implicit scope includes base-class companions. A Map mapped
        // to non-pairs, for example, falls back to an Iterable builder.
        if found == 0 && inherited.is_none() {
            let mut paths = BTreeSet::new();
            for cls in std::iter::once(ty).chain(arguments(ty)).take(8) {
                for parent in self.w.ancestors(f, cls, "").iter().take(32) {
                    let owner = base(parent);
                    if !owner.starts_with("java.") {
                        paths.insert(owner.to_owned());
                    }
                }
            }
            if !paths.is_empty() {
                return self.find_implicit(at, ty, vars, env, Some(&paths));
            }
        }
        if found == 1
            && let Some(values) = solution
        {
            env.extend(values);
        }
        found
    }
}
