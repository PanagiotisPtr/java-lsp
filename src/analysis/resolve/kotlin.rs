//! Kotlin receivers, destructuring, function references and package facades.
use super::*;

impl<'a> Resolver<'a> {
    /// Kotlin reads a raw Java return through the erased upper bounds.
    /// Use stars inside recursive bounds such as Enum<E : Enum<E>>.
    pub(in crate::analysis) fn kotlin_raw(&self, ty: &str) -> Option<String> {
        let owner = ty.trim_end_matches("[]");
        let mut params = self.w.parameters(self.f, owner);
        if params.is_empty() {
            return None;
        }
        let source = self.w.source(self.f, owner).map(|(_, f, _)| f);
        if source.is_some_and(|f| f.text.lang == Lang::Java) {
            for p in &mut params {
                if p.bounds.is_empty() {
                    p.bounds.push("java.lang.Object".into());
                }
            }
        }
        let stars = params
            .iter()
            .map(|p| (p.name.clone(), "?".into()))
            .collect();
        let mapped = (owner.starts_with("java.util.") || owner == "java.lang.Iterable")
            && types::mutability(simple(owner)).is_some();
        let bounds = params
            .iter()
            .map(|p| {
                if mapped {
                    return Some("java.lang.Object?".into());
                }
                types::captured_read(Lang::Kotlin, &p.name, &params, &stars, |p, b| {
                    source.map_or_else(|| b.into(), |f| self.w.ty_at(f, p.token, b))
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(format!(
            "{owner}<{}>{}",
            bounds.join(", "),
            &ty[owner.len()..]
        ))
    }

    // A generic extension can return a capture of the receiver's star.
    // Approximate that capture by its upper bound when reading the result.
    pub(super) fn receiver_bound(&self, member: &Member<'_>) -> Option<String> {
        let m = &member.m;
        let receiver = m.receiver.as_ref()?;
        let key = *types::arguments(&m.result).first()?;
        let index = types::arguments(receiver).iter().position(|&k| k == key)?;
        let src = member.source.unwrap_or(self.f);
        if let Some(b) = m.types.iter().find(|p| p.name == key)?.bounds.first() {
            return Some(self.w.ty_at(src, m.token, b));
        }
        let ty = self.w.ty(src, receiver);
        let owner = base(&ty);
        let params = self.w.parameters(src, owner);
        let bound = params.get(index)?.bounds.first()?;
        let decl = self.w.source(src, owner).map_or(src, |(_, f, _)| f);
        Some(self.w.ty(decl, bound))
    }
    // Only the final expression is constrained. In particular, a
    // receiver in "return f().size" does not return the size's type.
    pub(super) fn kotlin_target(&self, at: usize, end: usize) -> Option<String> {
        let f = self.f;
        let t = &f.text;
        let start = self.f.name_start(at);
        if t.word(end) == "}"
            && let Some(open) = f.pair(end)
            && matches!(f.bodies.get(&(open,end+1)),Some(crate::syntax::Body::Lambda(_,last)) if last.end==end)
            && let Some((_, signature, _)) = self.expected_function(at)
            && types::arguments(&signature).last() == Some(&"kotlin.Unit")
        {
            return Some("void".into());
        }
        if matches!(
            t.word(end),
            "." | "?." | "[" | "+" | "-" | "*" | "/" | "==" | "!=" | "?:" | "as" | "is"
        ) {
            return None;
        }
        // An assignment to an inferred local or property still supplies
        // a target for empty factories on its right hand side.
        if start >= 2
            && t.word(start - 1) == "="
            && f.operator(start - 1).is_some_and(|r| r.end == end)
        {
            return self.nested(f)?.at(start - 2).map(|lhs| lhs.site.ty);
        }
        // An empty factory can occur on either side of a conditional.
        // Do not make two empty factories depend on each other.
        let first = t.word(end) == "else";
        if (first || t.word(start.wrapping_sub(1)) == "else")
            && t.word(at + 1) == "("
            && (!first || t.word(at + 2) == ")")
            && let Some(other) = f
                .bodies
                .range(..=(start, usize::MAX))
                .rev()
                .take(32)
                .find_map(|(_, body)| {
                    let crate::syntax::Body::Branches(arms) = body else {
                        return None;
                    };
                    let [yes, no] = arms.as_slice() else {
                        return None;
                    };
                    let (current, other) = if first { (yes, no) } else { (no, yes) };
                    (current.start == start && current.end == end).then_some(other)
                })
            && (!first || other.len() > 3)
        {
            return self.nested(f)?.expr(other.clone());
        }
        if t.word(start.wrapping_sub(1)) == "return" {
            let m = f.enclosing_methods(at).next()?;
            return (m.result != "?").then(|| self.w.ty_at(f, m.token, &m.result));
        }
        None
    }
    /// Infer alias arguments in the expanded constructor's signature.
    /// Keep the source location of the alias itself for navigation.
    pub(super) fn alias_call(
        &self,
        at: usize,
        open: usize,
        ty: &str,
        formals: &[&str],
    ) -> Option<String> {
        if self.f.text.lang != Lang::Kotlin || !ty.contains('<') || formals.is_empty() {
            return None;
        }
        if self.f.pair(open)? > open + 1
            && let Some(nested) = self.nested(self.f)
        {
            let owner = base(ty);
            let name = Site::class(owner);
            let ctors = self.w.members(self.f, at, &name, false, true);
            if !ctors.is_empty()
                && let Some(args) = nested.arguments(open)
                && let Some(c) = nested.select(ctors, &args, Some(&name), &[], at)
                && c.issue.is_none()
                && !c.result.contains('?')
                && base(&c.result) == owner
            {
                let mut env = types::Substitutions::new();
                self.infer(ty, &c.result, formals, &mut env, 0);
                if !env.is_empty() {
                    return Some(types::replace(ty, &env));
                }
            }
        }
        let target = self.target_type(at, true)?;
        self.factory_result(ty, formals, &target)
    }
    /// A fresh factory or aliased constructor may have no inputs from
    /// which to infer its element type. Project its return through the
    /// required bound before matching parameters (e.g. Set<T> as Collection<in T>).
    pub(in crate::analysis) fn kotlin_factory(
        &self,
        span: &Range<usize>,
        actual: &str,
        target: &str,
    ) -> Option<String> {
        let f = self.f;
        let t = &f.text;
        if span.len() < 3
            || t.word(span.start + 1) != "("
            || f.pair(span.start + 1)? + 1 != span.end
            || !target.contains(['<', '['])
            || !actual.contains(['<', '['])
            || actual == target
        {
            return None;
        }
        let (pattern, vars);
        let member;
        if let Some((src, i, ty)) = self.w.type_alias(f, span.start, t.word(span.start)) {
            vars = src.type_formals(i).collect::<Vec<_>>();
            pattern = ty;
        } else {
            member = if span.len() == 3 || actual.ends_with("[]") {
                self.nested(f)?.at(span.start)?.member?.m
            } else {
                self.w.binary_alias(f, span.start, t.word(span.start))?
            };
            vars = member
                .types
                .iter()
                .filter(|p| {
                    span.len() == 3
                        || !member
                            .args
                            .iter()
                            .any(|a| a.split(|c| !ident(c)).any(|w| w == p.name))
                })
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>();
            pattern = actual.to_owned();
        }
        if vars.is_empty() || pattern != actual {
            return None;
        }
        self.factory_result(actual, &vars, target)
    }
    fn factory_result(&self, pattern: &str, vars: &[&str], target: &str) -> Option<String> {
        let f = self.f;
        let projected = if target.ends_with("[]") && pattern.ends_with("[]") {
            pattern.to_owned()
        } else {
            self.w.supertype(f, pattern, base(target))?
        };
        let mut env = types::Substitutions::new();
        self.infer(&projected, target, vars, &mut env, 0);
        if env.is_empty() {
            return None;
        }
        for t in env.values_mut() {
            if let Some(v) = t
                .strip_prefix("? super ")
                .or_else(|| t.strip_prefix("? extends "))
            {
                *t = v.to_owned()
            }
        }
        Some(types::replace(pattern, &env))
    }
    /// Recover the functional signature of a Java SAM or Kotlin fun
    /// interface after substituting its type arguments. Ignore methods
    /// that every Java object already implements, e.g. Comparator.equals.
    pub(in crate::analysis) fn kotlin_sam(&self, at: usize, ty: &str) -> Option<String> {
        let f = self.f;
        let name = types::base(ty);
        if f.text.lang != Lang::Kotlin
            || name.starts_with("kotlin.jvm.functions.Function")
            || !self.w.class_flags(f, name)?.contains(Flags::INTERFACE)
        {
            return None;
        }
        if let Some((_, src, _)) = self.w.source(f, name) {
            if src.text.lang == Lang::Kotlin
                && !self.w.class_flags(f, name)?.contains(Flags::FUN_INTERFACE)
            {
                return None;
            }
        } else if let Some(class) = self.w.libraries(f).declared(name)
            && class.flags.contains(Flags::KOTLIN)
            && !class.flags.contains(Flags::FUN_INTERFACE)
        {
            return None;
        }
        let mut members = self
            .w
            .members(f, at, &Site::instance(ty), false, false)
            .into_iter()
            .filter(|v| {
                let m = &v.m;
                m.flags.contains(Flags::ABSTRACT)
                    && !m.static_()
                    && !m.field()
                    && !matches!(
                        (m.name.as_str(), m.args.len()),
                        ("equals", 1) | ("hashCode" | "toString", 0)
                    )
            });
        let item = members.next()?;
        if members.next().is_some() || !item.m.types.is_empty() {
            return None;
        }
        let (args, ret) = item.m.signature();
        let types = args
            .iter()
            .map(String::as_str)
            .chain([ret])
            .map(|s| {
                let t = item
                    .source
                    .map_or_else(|| s.to_owned(), |src| self.w.ty_at(src, item.m.token, s));
                types::argument(Lang::Kotlin, &t).to_owned()
            })
            .collect::<Vec<_>>();
        Some(format!(
            "kotlin.jvm.functions.Function{}<{}>",
            args.len(),
            types.join(", ")
        ))
    }
    pub(in crate::analysis) fn kotlin_join(
        &self,
        at: usize,
        a: &str,
        b: &str,
        branch: &Range<usize>,
    ) -> String {
        if a == b || b == "kotlin.Nothing" {
            return a.into();
        }
        if a == "kotlin.Nothing" {
            return b.into();
        }
        if let Some(ty) = self.kotlin_factory(branch, b, a)
            && ty == a
        {
            return ty;
        }
        let nullable = types::nullable(a) || types::nullable(b) || a == "null" || b == "null";
        let mut ty = match (a, b) {
            ("null", t) | (t, "null") => t.into(),
            _ if branch.len() == 1
                && crate::syntax::integer(self.f.text.word(branch.start), false)
                    .is_some_and(|n| calls::fits(n, b, calls::value(Lang::Kotlin, a)))
                || self.w.convertible(self.f, at, b, a, 0).is_some() =>
            {
                a.into()
            }
            _ if self.w.convertible(self.f, at, a, b, 0).is_some() => b.into(),
            _ => self.join(a.trim_end_matches('?'), b.trim_end_matches('?'), 0),
        };
        if nullable && !ty.ends_with('?') {
            ty.push('?')
        }
        ty
    }
    /// Only covariant receiver positions supply a lower bound. E.g.
    /// Array<out E> can be copied into an Array<Any?>, while assigning
    /// through a MutableList<E> must keep E fixed.
    pub(in crate::analysis) fn receiver_lower_bound(recv: &str, var: &str) -> bool {
        let args = types::arguments(recv);
        args.iter().any(|a| {
            a.strip_prefix("out ")
                .or_else(|| a.strip_prefix("? extends "))
                == Some(var)
        }) || matches!(
            base(recv).rsplit('.').next(),
            Some("List" | "Set" | "Collection" | "Iterable" | "Iterator" | "Sequence" | "Map")
        ) && args.last() == Some(&var)
            && types::mutability(recv) != Some(true)
    }
    pub(super) fn delegate(&self, at: usize, ty: &str) -> Option<String> {
        let f = self.f;
        let site = Site::instance(ty);
        let mut methods = self
            .w
            .select_members(f, at, &site, false, false, Some("getValue"));
        methods.retain(|m| m.m.name == "getValue" && m.m.flags.contains(Flags::OPERATOR));
        methods.extend(
            self.extensions(at, Some("getValue"), &site)
                .into_iter()
                .filter(|m| m.m.flags.contains(Flags::OPERATOR)),
        );
        let arg = |ty: &str| Argument {
            ty: Some(ty.into()),
            ..Default::default()
        };
        let args = [
            arg(f.owner(at).map_or("null", |c| &c.name)),
            arg("kotlin.reflect.KProperty<?>"),
        ];
        if let Some(choice) = self.select(methods, &args, Some(&site), &[], at)
            && choice.issue.is_none()
        {
            return Some(calls::value(Lang::Kotlin, &choice.result).to_owned());
        }
        // Built-in delegates may still be visible while indexing stdlib.
        let args = types::arguments(ty);
        match base(ty) {
            "kotlin.Lazy"
            | "kotlin.properties.ReadOnlyProperty"
            | "kotlin.properties.ReadWriteProperty"
            | "java.util.Map" => Some(calls::value(Lang::Kotlin, args.last()?).into()),
            _ => None,
        }
    }

    pub(super) fn labeled_this(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        let name = f.text.word(i);
        if let Some(m) = f
            .enclosing_methods(i)
            .find(|m| m.name == name && m.receiver.is_some())
        {
            return Some(Entity::simple(
                Site::instance(self.w.ty_at(f, m.token, m.receiver.as_deref()?)),
                Some((f, m.token)),
            ));
        }
        let c = f
            .classes
            .iter()
            .rev()
            .find(|c| c.span.contains(&i) && simple(&c.name) == name)?;
        Some(Entity::simple(Site::instance(&c.name), Some((f, c.token))))
    }

    pub(super) fn class_literal(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        let t = &f.text;
        let key = t.word(i - 2);
        let value = if key == ">" {
            let (start, _) = self.call_token(i - 1)?;
            self.w
                .ty_at(f, start, &self.spell(self.f.name_start(start)..i - 1))
        } else if let Some(p) = f.type_variable(i, key) {
            p.name.clone()
        } else {
            let site = self.receiver(i).or_else(|| {
                key.strip_prefix("Function")?
                    .parse::<u8>()
                    .ok()
                    .filter(|n| *n <= 22)?;
                let ty = format!("kotlin.jvm.functions.{key}");
                self.w.contains(f, &ty).then(|| Site::class(ty))
            })?;
            let ty = types::boxed(types::mapped(Lang::Kotlin, site.ty.trim_end_matches('?')));
            let count = if !ty.contains(['<', '[']) {
                self.w.parameters(f, ty).len()
            } else {
                0
            };
            if count != 0 {
                format!("{ty}<{}>", vec!["?"; count].join(", "))
            } else {
                ty.to_owned()
            }
        };
        Some(Entity::simple(
            Site::instance(format!("kotlin.reflect.KClass<{value}>")),
            None,
        ))
    }
    pub(in crate::analysis) fn component_type(
        &self,
        at: usize,
        ty: &str,
        component: u16,
    ) -> Option<String> {
        let index = component.checked_sub(1)? as usize;
        let result = match base(ty) {
            "kotlin.Pair"
            | "kotlin.Triple"
            | "kotlin.collections.Map.Entry"
            | "java.util.Map.Entry"
            | "java.util.Map$Entry" => *types::arguments(ty).get(index)?,
            "kotlin.collections.IndexedValue" => match index {
                0 => "int",
                1 => *types::arguments(ty).first()?,
                _ => return None,
            },
            _ => {
                let name = format!("component{component}");
                let site = Site::instance(ty);
                let items = self
                    .w
                    .select_members(self.f, at, &site, false, false, Some(&name))
                    .into_iter()
                    .filter(|m| m.m.name == name)
                    .collect();
                return self
                    .select(items, &[], Some(&site), &[], at)
                    .map(|c| c.result);
            }
        };
        Some(calls::value(Lang::Kotlin, result.trim_start_matches("? extends ")).into())
    }

    pub(in crate::analysis) fn implicit_receiver(&self, at: usize) -> Option<Site> {
        self.receivers(at).next()
    }
    // A local extension can be declared inside a receiver lambda and
    // vice versa. Keep both candidates in the order of lexical nesting.
    pub(super) fn receivers(&self, at: usize) -> impl Iterator<Item = Site> {
        let f = self.f;
        let mut sites = Vec::new();
        if f.text.lang == Lang::Kotlin {
            for m in f
                .enclosing_methods(at)
                .filter(|m| m.receiver.is_some())
                .take(8)
            {
                let Some(raw) = m.receiver.as_deref() else {
                    continue;
                };
                let mut site = Site::instance(self.w.ty_at(f, m.token, raw));
                site.mutable = types::mutability(raw);
                sites.push((m.token, site));
            }
            if let Some((i, ty)) = self.locals.get(&("this", 0)) {
                sites.push((*i, Site::instance(ty)));
            } else {
                let mut pos = at;
                while sites.len() < 8
                    && let Some((open, ty, ext)) = self.expected_function(pos)
                {
                    if ext && let Some(receiver) = types::arguments(&ty).first() {
                        sites.push((
                            open,
                            Site::instance(receiver.trim_start_matches("? super ")),
                        ));
                    }
                    if open >= pos {
                        break;
                    }
                    pos = open;
                }
            }
            for c in f
                .classes
                .iter()
                .rev()
                .filter(|c| !c.flags.contains(Flags::FACADE) && c.body.contains(&at))
                .take(8)
            {
                sites.push((c.token, Site::owner(c)));
                if let Some(companion) = f.classes.iter().find(|k| {
                    k.flags.contains(Flags::COMPANION)
                        && k.name
                            .rsplit_once('.')
                            .is_some_and(|(owner, _)| owner == c.name)
                        && !k.body.contains(&at)
                }) {
                    sites.push((c.token.saturating_sub(1), Site::owner(companion)));
                }
            }
            sites.sort_unstable_by_key(|(i, _)| std::cmp::Reverse(*i));
            if let Some((start, site)) = sites.first_mut() {
                for name in f.receiver_casts(at, *start) {
                    site.ty = self.smart_cast(at, &site.ty, name);
                }
            }
        }
        sites.into_iter().map(|(_, site)| site)
    }
    pub(in crate::analysis) fn kotlin_context(&self, at: usize, needed: &str) -> usize {
        let f = self.f;
        let t = &f.text;
        let fits = |ty: &str| self.w.conversion(f, ty, needed).is_some();
        for j in (2..at).rev() {
            if t.word(j) != "{" || t.word(j - 1) != ")" || f.pair(j).is_some_and(|end| end < at) {
                continue;
            }
            let Some(open) = f.pair(j - 1) else { continue };
            if !matches!(t.word(open.wrapping_sub(1)), "with" | "context") {
                continue;
            }
            let Some(child) = self.nested(f) else { break };
            let count = f
                .arguments(open, false)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|arg| child.expr(arg))
                .filter(|s| fits(s))
                .count();
            if count != 0 {
                return count;
            }
        }
        for m in f.enclosing_methods(at) {
            let count = m
                .args
                .iter()
                .take(m.contexts())
                .chain(&m.receiver)
                .filter(|s| fits(&self.w.ty(f, s)))
                .count();
            if count != 0 {
                return count;
            }
        }
        usize::from(f.owner(at).is_some_and(|c| fits(&c.name)))
    }

    pub(super) fn applicable(&self, at: usize, actual: &str, receiver: &str, m: &Method) -> bool {
        let mut pattern = base(receiver);
        let actual = actual.trim_end_matches('?');
        let receiver = receiver.trim_end_matches('?');
        if let Some(element) = receiver.strip_suffix("[]") {
            if !actual.ends_with("[]") {
                return self
                    .w
                    .variable_bounds(self.f, at, actual)
                    .is_some_and(|bounds| {
                        bounds
                            .iter()
                            .any(|b| b.ends_with("[]") && self.applicable(at, b, receiver, m))
                    });
            }
            pattern = element;
        }
        if m.types.iter().any(|t| t.name == pattern) {
            return !receiver.ends_with("[]")
                || actual
                    .strip_suffix("[]")
                    .is_some_and(|s| types::boxed(s) == s);
        }
        if receiver.ends_with("[]") {
            return actual == receiver;
        }
        self.w.convertible(self.f, at, actual, pattern, 0).is_some()
    }
    pub(super) fn binary_facades(
        &self,
        at: usize,
        name: Option<&str>,
        site: Option<&Site>,
    ) -> Vec<Member<'a>> {
        let f = self.f;
        if f.text.lang != Lang::Kotlin {
            return vec![];
        }
        let mut items = vec![];
        let mut visit = |(class, i): &KotlinMethod| {
            let m = &class.api(Lang::Kotlin)[*i];
            if match (site, &m.receiver) {
                (Some(s), Some(ty)) => !s.static_ && self.applicable(at, &s.ty, ty, m),
                (None, None) => true,
                _ => false,
            } {
                items.push(Member {
                    source: None,
                    m: m.clone(),
                });
            }
        };
        if let Some(key) = name {
            let mut cache = self.scope.kotlin.borrow_mut();
            if let Some(set) = cache.get(key) {
                set.iter().for_each(visit);
            } else {
                let mut set = Vec::new();
                self.facades(None, name, |m| {
                    visit(m);
                    set.push(m.clone())
                });
                if cache.len() < 1024 && set.len() <= 256 && key.len() <= 512 {
                    cache.insert(key.into(), set);
                }
            }
        } else {
            self.facades(None, None, visit);
        }
        items
    }

    pub(super) fn qualified_members(&self, i: usize, call: bool) -> Vec<Member<'a>> {
        let f = self.f;
        let t = &f.text;
        let start = self.f.name_start(i);
        if start == i || f.local(start).is_some() {
            return vec![];
        }
        let pkg = self.spell(start..i - 1);
        let name = t.word(i);
        let mut results = self
            .w
            .exported(f, Some(name))
            .filter(|(src, m)| {
                src.pkg == pkg
                    && m.name == name
                    && m.static_()
                    && m.receiver.is_none()
                    && !m.flags.contains(Flags::LOCAL)
                    && m.origin == Origin::Declared
                    && call != m.field()
                    && self.w.visible(f, &src.uri)
                    && self.w.accessible(f, i, Some(src), m)
            })
            .map(|(src, m)| Member {
                source: Some(src),
                m: m.clone(),
            })
            .collect::<Vec<_>>();
        self.facades(Some(&pkg), Some(name), |(cls, j)| {
            let m = &cls.api(Lang::Kotlin)[*j];
            if m.receiver.is_none() && call != m.field() {
                results.push(Member {
                    source: None,
                    m: m.clone(),
                })
            }
        });
        results
    }
    fn facades(
        &self,
        qualified: Option<&str>,
        name: Option<&str>,
        mut visit: impl FnMut(&KotlinMethod),
    ) {
        let f = self.f;
        let libs = self.w.libraries(f);
        let mut checked = HashSet::new();
        let mut add = |pkg: &str, key: Option<&str>| {
            if !checked.insert((pkg.to_owned(), key.map(str::to_owned))) {
                return;
            }
            let Some(index) = libs.kotlin(pkg) else {
                return;
            };
            for method @ (class, i) in index.functions(key) {
                let m = &class.api(Lang::Kotlin)[*i];
                if self.w.source(f, &m.owner).is_some()
                    || class.source.as_deref().is_some_and(|file| {
                        self.w
                            .exports
                            .get(m.alias.as_ref().unwrap_or(&m.name))
                            .is_some_and(|declarations| {
                                declarations.iter().any(|(src, _)| {
                                    src.pkg == pkg
                                        && src.uri.rsplit('/').next() == Some(file)
                                        && self.w.visible(f, &src.uri)
                                })
                            })
                    })
                    || !self.w.binary_visible(f, &m.owner)
                {
                    continue;
                }
                visit(method);
            }
        };
        if let Some(pkg) = qualified {
            add(pkg, name);
            return;
        }
        for imp in &f.imports {
            let Some((pkg, last)) = imp.path.rsplit_once('.') else {
                continue;
            };
            if last == "*" {
                add(pkg, name)
            } else if name.is_none_or(|s| f.import_name(imp) == s) {
                add(pkg, Some(last));
            }
        }
        add(&f.pkg, name);
        for pkg in f.implicit_packages() {
            add(pkg, name);
        }
    }

    /// A callable reference has both an invocation result and its own
    /// reflective function or property type. Keep the chosen member for
    /// navigation, even when the expected parameter is a plain function.
    pub(super) fn reference_value(&self, i: usize) -> Option<Entity<'a>> {
        let (choice, receiver) = self.kotlin_reference(i, None, self.receiver(i))?;
        let m = &choice.member.m;
        let kind = if m.field() || m.origin == Origin::Getter {
            if m.field() && !m.flags.contains(Flags::FINAL) {
                "KMutableProperty"
            } else {
                "KProperty"
            }
        } else {
            "KFunction"
        };
        let mut parts = receiver.into_iter().collect::<Vec<_>>();
        let count = choice
            .params
            .len()
            .saturating_sub(usize::from(m.receiver.is_some()));
        parts.extend_from_slice(&choice.params[..count]);
        let arity = parts.len();
        parts.push(choice.result);
        let args = parts
            .iter()
            .map(|t| types::argument(Lang::Kotlin, t))
            .collect::<Vec<_>>()
            .join(", ");
        let mut entity = Entity::member(
            choice.member,
            format!("kotlin.reflect.{kind}{arity}<{args}>"),
        );
        entity.precise = choice.precise;
        Some(entity)
    }

    pub(in crate::analysis) fn kotlin_reference(
        &self,
        i: usize,
        expected: Option<&str>,
        mut site: Option<Site>,
    ) -> Option<(calls::Choice<'a>, Option<String>)> {
        let name = self.f.text.word(i);
        let class = if let Some(s) = &site {
            (s.static_ && name.starts_with(char::is_uppercase))
                .then(|| self.class(i, &format!("{}.{name}", s.ty)))
                .flatten()
        } else {
            self.class(i, name)
        };
        let methods = if let Some(c) = class {
            self.constructor(i, &c)
        } else {
            self.lookup(i, true, site.as_ref())
        };
        if methods.is_empty() {
            return None;
        }
        let context = if expected.is_none() && (methods.len() > 1 || !methods[0].m.types.is_empty())
        {
            self.annotated_target(i + 1)
                .or_else(|| self.expected_function(i).map(|p| p.1))
        } else {
            None
        };
        let inputs = expected.or(context.as_deref()).map(types::arguments);
        let mut inputs = inputs.as_ref().and_then(|a| a.split_last().map(|p| p.1));

        // An unbound instance reference consumes the receiver as its
        // first parameter. A bound reference already supplies that value.
        let mut receiver = None;
        if let Some(s) = &mut site
            && s.static_
            && methods.iter().all(|m| {
                (m.m.receiver.is_some() || !m.m.static_()) && !m.m.flags.contains(Flags::CTOR)
            })
            && !self
                .w
                .class_flags(self.f, &s.ty)
                .is_some_and(|f| f.contains(Flags::OBJECT))
        {
            s.static_ = false;
            s.ty = types::mapped(Lang::Kotlin, &s.ty).into();
            if let Some(xs) = inputs {
                let (recv, rest) = xs.split_first()?;
                self.w
                    .conversion(self.f, recv.trim_start_matches("? super "), &s.ty)?;
                inputs = Some(rest)
            }
            receiver = Some(s.ty.clone());
        }
        let args = if let Some(xs) = inputs {
            xs.iter()
                .map(|t| Argument {
                    ty: Some(calls::value(Lang::Kotlin, t.trim_start_matches("? super ")).into()),
                    ..Default::default()
                })
                .collect::<Vec<_>>()
        } else {
            let [m] = methods.as_slice() else { return None };
            m.m.signature()
                .0
                .iter()
                .skip(m.hidden(Lang::Kotlin))
                .map(|t| Argument {
                    ty: Some(
                        m.source
                            .map_or_else(|| t.clone(), |src| self.w.ty_at(src, m.m.token, t)),
                    ),
                    ..Default::default()
                })
                .collect()
        };
        let choice = self.select(methods, &args, site.as_ref(), &[], i)?;
        Some((choice, receiver))
    }
}
