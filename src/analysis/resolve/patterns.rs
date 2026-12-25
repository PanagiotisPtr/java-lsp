//! Resolve pattern variables from the scrutinee, never by calling apply
//! with the names being introduced. The same logic handles val patterns
//! and the cases of a partial function.
use super::*;
use crate::syntax::scala::{Input, Kind};
use types::{Substitutions, arguments, replace};

#[derive(Default, Clone)]
pub(super) struct Matched {
    pub(super) ty: String,
    fields: Vec<String>,
    pub(super) issue: Option<String>,
}

impl<'a> Resolver<'a> {
    /// The left side of an extractor pattern is a stable path. A
    /// parameter, local val or field can supply unapply just like an object.
    pub(super) fn extractor(&self, i: usize) -> Option<Entity<'a>> {
        let f = self.f;
        if let Some(b) = self.variable(i) {
            return Some(self.binding(b, i));
        }
        let name = f.text.name(i);
        if let Some(e) = self.qualified(i).or_else(|| self.class(i, name)) {
            return Some(e);
        }
        let site = self.receiver(i);
        let fields = self.lookup(i, false, site.as_ref());
        self.select(fields, &[], site.as_ref(), &[], i)
            .map(Entity::selected)
    }

    fn pattern_input(&self, i: usize, input: &Input) -> Option<String> {
        match input {
            Input::Value(span) => self.expr(span.clone()),
            Input::Argument(open) => {
                if let Some((_, ty)) = self.locals.get(&("case", *open)) {
                    return Some(ty.clone());
                }
                let (_, ty, _) = self.expected_function(i)?;
                Some(
                    arguments(&ty)
                        .first()?
                        .trim_start_matches("? super ")
                        .into(),
                )
            }
            Input::Field(outer, index) => {
                let result = self.matched(*outer)?;
                result.fields.get(*index).cloned()
            }
            Input::Catch => Some("java.lang.Throwable".into()),
            Input::Expected(end) => {
                let t = self.annotated_target(*end)?;
                match base(&t) {
                    "scala.Function1" | "scala.PartialFunction" => {
                        arguments(&t).first().map(|s| s.to_string())
                    }
                    _ => None,
                }
            }
        }
    }

    pub(super) fn matched(&self, i: usize) -> Option<Rc<Matched>> {
        let f = self.f;
        let p = f.scala.patterns.get(&i)?;
        if self.locals.is_empty()
            && let Some(result) = self.scope.patterns.borrow().get(&i)
        {
            return Some(result.clone());
        }
        let r = self.nested(f)?;
        // A capture and its nested pattern share the scrutinee. Resolve
        // the narrower result first, so long partial functions are analysed once.
        let mut ty = if let Kind::Capture(inner) = p.kind
            && let Some(value) = r.matched(inner)
        {
            value.ty.clone()
        } else {
            r.pattern_input(i, &p.input).unwrap_or_else(|| "?".into())
        };
        let mut fields = Vec::new();
        let mut issue = None;
        match p.kind {
            Kind::Binder | Kind::Capture(_) => (),
            Kind::Tuple(arity) => {
                if ty == "java.lang.Object" && arity <= 1024 {
                    fields.resize(arity, "java.lang.Object".into());
                    ty = format!("scala.Tuple{arity}<{}>", fields.join(", "));
                } else {
                    fields = arguments(&ty).into_iter().map(str::to_owned).collect();
                }
            }
            Kind::Cons => {
                fields.push(r.iteration_item(&ty)?);
                fields.push(ty.clone())
            }
            Kind::Extract(arity) => {
                let name = f.text.word(i);
                let value = r.extractor(i)?;
                let (target, components, repeated) = r.extract(i, &value.site, &ty, arity)?;
                if !repeated && components.len() != arity {
                    issue = Some(format!(
                        "{name} extracts {} values, found {arity}",
                        components.len()
                    ))
                }
                ty = target;
                fields = components;
                if repeated && let Some(last) = fields.last().cloned() {
                    fields.resize(arity.min(1024), last)
                }
            }
        }
        let result = Rc::new(Matched {
            ty: types::scala_value(&ty).into(),
            fields,
            issue,
        });
        if self.locals.is_empty() && self.scope.patterns.borrow().len() < 1024 {
            self.scope.patterns.borrow_mut().insert(i, result.clone());
        }
        Some(result)
    }

    // Infer A in Some[A] from Option[String], including cases where the
    // extractor's type arguments occur inside a generic parent.
    fn narrowed(&self, owner: &str, input: &str) -> String {
        if owner == base(input) {
            return input.into();
        }
        let params = self.w.parameters(self.f, owner);
        if params.is_empty() {
            return owner.into();
        }
        let vars: Vec<_> = params.iter().map(|p| p.name.as_str()).collect();
        let ty = format!("{owner}<{}>", vars.join(", "));
        let mut env = Substitutions::new();
        if input.contains('<')
            && let Some(parent) = self.w.supertype(self.f, &ty, base(input))
        {
            self.infer(&parent, input, &vars, &mut env, 0);
            for p in &params {
                if !parent.split(|c| !ident(c)).any(|w| w == p.name) {
                    let bound = p.bounds.first().map_or_else(
                        || "java.lang.Object".into(),
                        |t| {
                            self.w.source(self.f, owner).map_or_else(
                                || t.clone(),
                                |(_, src, _)| self.w.ty_at(src, p.token, t),
                            )
                        },
                    );
                    env.entry(p.name.clone()).or_insert(bound);
                }
            }
        }
        replace(&ty, &env)
    }

    fn extract(
        &self,
        i: usize,
        site: &Site,
        input: &str,
        arity: usize,
    ) -> Option<(String, Vec<String>, bool)> {
        let f = self.f;
        let w = self.w;
        let owner = base(&site.ty);
        let target = self.narrowed(owner, input);
        // The companion may precede the case class in the same file.
        let source = w.source(f, owner);
        let info = source.and_then(|(_, src, _)| {
            src.classes
                .iter()
                .find(|c| c.name == owner && c.flags.contains(Flags::DATA))
                .map(|c| (src, c.token))
        });
        // Prefer primary constructor parameters to erased tuple fields in
        // Scala 2, and to Scala 3's identity extractor for a case class.
        let generated = site.static_
            && (info.is_some()
                || source.is_none()
                    && w.libraries(f).declared(owner).is_some_and(|c| {
                        c.api(Lang::Scala)
                            .iter()
                            .any(|m| m.name == "copy" && base(m.signature().1) == owner)
                    }));
        let mut fallback = None;
        if generated {
            // The product extractor exposes fields even when construction
            // itself is protected or private.
            let ctors = if let Some((src, token)) = info
                && let Some(m) = src
                    .methods
                    .iter()
                    .find(|m| m.token == token && m.flags.contains(Flags::CTOR))
            {
                let env = types::bind(&w.parameters(f, owner), &target);
                vec![Member {
                    source: Some(src),
                    m: m.specialize(&env),
                }]
            } else {
                w.members(f, i, &Site::class(&target), false, true)
            };
            let ctor = ctors
                .iter()
                .find(|m| info.is_some_and(|(_, j)| m.m.token == j))
                .or_else(|| ctors.first())?;
            let fields = ctor
                .m
                .signature()
                .0
                .iter()
                .enumerate()
                .take_while(|(j, _)| ctor.m.params.get(*j).is_none_or(|p| p.group == 0))
                .map(|(_, ty)| {
                    ctor.source.map_or_else(
                        || ty.clone(),
                        |src| w.scoped_ty(src, ctor.m.token, owner, ty),
                    )
                })
                .collect::<Vec<_>>();
            let repeated = ctor
                .m
                .params
                .get(fields.len().wrapping_sub(1))
                .is_some_and(|p| p.passing == crate::syntax::Passing::Repeated);
            let matches = fields.len() == arity || repeated;
            fallback = Some((target, fields, repeated));
            if matches && (base(input) == owner || input == "?") {
                return fallback;
            }
        }
        // A companion may also provide a broader extractor, for instance
        // DecimalType.unapply(DataType) returning boolean alongside the
        // product extractor for the concrete DecimalType.
        let Some(extractor) = ["unapply", "unapplySeq"].into_iter().find_map(|name| {
            w.select_members(f, i, site, false, false, Some(name))
                .into_iter()
                .filter(|m| m.m.name == name && !m.m.args.is_empty())
                .filter_map(|m| {
                    let first = m.m.signature().0.first()?;
                    let arg = m.source.map_or_else(
                        || first.clone(),
                        |src| w.scoped_ty(src, m.m.token, owner, first),
                    );
                    if generated && (m.m.origin == Origin::Generated || base(&arg) == owner) {
                        return None;
                    }
                    let rank = if base(&arg) == base(input) {
                        0
                    } else if w.conversion(f, input, &arg).is_some() {
                        1
                    } else if generated && input != "?" {
                        return None;
                    } else {
                        2
                    };
                    Some((rank, m))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, m)| m)
        }) else {
            return fallback;
        };
        let qualify = |ty: &str| {
            extractor.source.map_or_else(
                || ty.into(),
                |src| w.scoped_ty(src, extractor.m.token, owner, ty),
            )
        };
        let m = &extractor.m;
        let (args, ret) = m.signature();
        let mut env = Substitutions::new();
        let vars = m.types.iter().map(|t| t.name.as_str()).collect::<Vec<_>>();
        let formal = qualify(args.first()?);
        self.infer(&formal, input, &vars, &mut env, 0);
        // Matching x @ Extractor(...) first tests the scrutinee against
        // unapply's formal parameter. A successful match refines x too.
        let narrowed = replace(&formal, &env);
        let input = if base(input) != base(&narrowed)
            && !vars.contains(&narrowed.as_str())
            && (matches!(input, "?" | "java.lang.Object")
                || w.supertype(f, &narrowed, base(input)).is_some())
        {
            &narrowed
        } else {
            input
        };
        let result = replace(&qualify(ret), &env);
        let payload = match base(&result) {
            "scala.Option" | "scala.Some" => *arguments(&result).first()?,
            "boolean" => return Some((input.into(), vec![], false)),
            _ if m.name == "unapplySeq" => &result,
            _ => return None,
        };
        if m.name == "unapplySeq" {
            // The extracted items need not have the input element type.
            // A Regex, for example, extracts Strings from a CharSequence.
            let item = self
                .iteration_item(payload)
                .filter(|t| t != "?" && !vars.contains(&t.as_str()))
                .or_else(|| self.iteration_item(input))?;
            return Some((input.into(), vec![item], true));
        }
        let fields = if base(payload).starts_with("scala.Tuple") {
            arguments(payload).into_iter().map(str::to_owned).collect()
        } else {
            vec![payload.into()]
        };
        Some((input.into(), fields, false))
    }
}
