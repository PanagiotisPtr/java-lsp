//! Expected types and result expressions shared by Kotlin and Scala.
use super::*;
use types::arguments;

impl<'a> Resolver<'a> {
    pub(in crate::analysis) fn target_type(&self, at: usize, argument: bool) -> Option<String> {
        let f = self.f;
        let mut end = at + 1;
        for _ in 0..16 {
            if !matches!(f.text.word(end), "(" | "{") || f.scala.non_call(end) {
                break;
            }
            end = f.pair(end)? + 1;
        }
        if let Some(target) = self.annotated_target(end) {
            return Some(target);
        }
        // The builder operators return this.type. A type annotation on
        // the expression constrains a freshly created empty receiver.
        if f.text.lang == Lang::Scala
            && matches!(f.text.word(end), "+=" | "++=")
            && let Some(op) = f.operator(end)
            && f.text.word(op.start) == "new"
            && op.start + 1 == f.name_start(at)
        {
            return self.annotated_target(op.end);
        }
        let kotlin = f.text.lang == Lang::Kotlin;
        if argument
            && (!kotlin
                || end > at + 1 && matches!(f.text.word(at.wrapping_sub(1)), "(" | "," | "="))
            && let Some(target) = self.contextual_argument(at, end)
        {
            return Some(target);
        }
        if kotlin {
            self.kotlin_target(at, end)
        } else {
            None
        }
    }
    // A type annotation constrains the final expression of a block and
    // every arm of a match or conditional. Build that map once per file.
    pub(in crate::analysis) fn annotated_target(&self, end: usize) -> Option<String> {
        let (i, t) = self.annotation_at(end)?;
        Some(self.w.ty_at(self.f, i, t))
    }

    pub(super) fn annotation_at(&self, end: usize) -> Option<(usize, &'a str)> {
        use crate::syntax::Body;
        let f = self.f;
        let targets = self.scope.expected.get_or_init(|| {
            let mut out = HashMap::new();
            let methods = f
                .methods
                .iter()
                .map(|m| (m.body.clone(), m.token, m.result.as_str()));
            let vars = f
                .vars
                .iter()
                .map(|b| (b.value.clone(), b.token, b.ty.as_str()));
            let writes = f.operators.iter().filter_map(|(op, r)| {
                if f.text.lang != Lang::Kotlin || f.text.word(*op) != "=" || *op == 0 {
                    return None;
                }
                let tok = op - 1;
                let rhs = op + 1..r.end;
                if let Some(b) = f.binding(tok) {
                    return Some((rhs, b.token, b.ty.as_str()));
                }
                if r.start != tok && f.text.word(r.start) != "this" {
                    return None;
                }
                let owner = &f.owner(tok)?.name;
                let m = f
                    .methods
                    .iter()
                    .find(|m| m.field() && m.name == f.text.word(tok) && m.owner == *owner)?;
                Some((rhs, m.token, m.result.as_str()))
            });
            let ascriptions = f.bodies.values().filter_map(|b| match b {
                Body::Ascribed(r, t) => Some((r.clone(), r.start, t.as_str())),
                _ => None,
            });
            let mut todo = vec![];
            for (r, token, ty) in methods.chain(vars).chain(writes).chain(ascriptions) {
                if r.is_empty()
                    || matches!(ty, "?" | "var" | "void" | "")
                    || ty == "Unit" && f.text.lang != Lang::Kotlin
                {
                    continue;
                }
                todo.push(r);
                while let Some(body) = todo.pop() {
                    if body.is_empty() {
                        continue;
                    }
                    let start = body.start
                        + usize::from(
                            f.text.lang == Lang::Kotlin && f.text.word(body.start) == "return",
                        );
                    match f.bodies.get(&(start, body.end)) {
                        Some(Body::Result(v)) => todo.push(v.clone()),
                        Some(Body::Branches(arms)) => {
                            if f.text.lang == Lang::Scala
                                && f.text.word(start) == "{"
                                && f.text.word(start + 1) == "case"
                            {
                                out.insert(body.end, (token, ty));
                            }
                            todo.extend(arms.iter().cloned());
                        }
                        Some(Body::Yield(..) | Body::Ascribed(..) | Body::Mixin(..)) => (),
                        Some(Body::Lambda(..)) | None => {
                            out.insert(body.end, (token, ty));
                        }
                    }
                }
            }
            out
        });
        targets.get(&end).copied()
    }

    pub(in crate::analysis) fn expression_result(
        &self,
        body: &crate::syntax::Body,
        at: usize,
    ) -> Option<String> {
        use crate::syntax::Body;
        match body {
            Body::Ascribed(_, ty) => Some(self.w.ty_at(self.f, at, ty)),
            Body::Mixin(call, ty) => {
                let mut parent = self.w.ty_at(self.f, at, ty);
                if let Some(i) = call
                    && let Some(value) = self.end(*i)
                    && let Some((first, '&', rest)) = types::compound(&parent)
                    && base(&value.ty) == base(first)
                {
                    parent = format!("{} & {rest}", value.ty);
                }
                Some(parent)
            }
            Body::Result(r) if r.is_empty() => Some("void".into()),
            Body::Result(r) => self.expr(r.clone()),
            Body::Lambda(params, last) => {
                let lang = self.f.text.lang;
                let mut args = Vec::with_capacity(params.len() + 1);
                for &i in params {
                    let t = self
                        .f
                        .local(i)
                        .map_or_else(|| "?".into(), |v| self.w.ty_at(self.f, i, &v.ty));
                    args.push(types::argument(lang, &t).to_owned());
                }
                let result = if last.is_empty() {
                    "void".into()
                } else {
                    self.expr(last.clone())?
                };
                args.push(types::argument(lang, &result).to_owned());
                let pkg = if lang == Lang::Kotlin {
                    "kotlin.jvm.functions"
                } else {
                    "scala"
                };
                Some(format!(
                    "{pkg}.Function{}<{}>",
                    params.len(),
                    args.join(", ")
                ))
            }
            Body::Branches(cases) => {
                let mut out: Option<String> = None;
                // Keep the fallback case when limiting work on generated matches.
                let (last, rest) = cases.split_last()?;
                for r in rest.iter().take(63).chain([last]) {
                    if let Some(mut t) = self.expr(r.clone()).filter(|t| t != "?") {
                        // A handler value (catch recover) contributes the
                        // result of applying it to the thrown exception.
                        if self.f.text.lang == Lang::Scala
                            && self.f.text.word(at) == "try"
                            && self.f.text.word(r.start.wrapping_sub(1)) == "catch"
                            && self.f.text.word(r.start) != "{"
                            && let Some(p) = self.w.supertype(self.f, &t, "scala.PartialFunction")
                            && let [_, output] = arguments(&p).as_slice()
                        {
                            t = types::scala_value(output).into()
                        }
                        out = Some(match out {
                            Some(ref old) if self.f.text.lang == Lang::Kotlin => {
                                self.kotlin_join(at, old, &t, r)
                            }
                            Some(ref old) => self.join(old, &t, 0),
                            None => t,
                        });
                    }
                }
                out
            }
            Body::Yield(from, body) => {
                // for (x <- xs) yield e is an ordinary map selection. Keep the
                // receiver's collection family, variance and builder evidence.
                let site = Site::instance(self.expr(from.clone())?);
                let item = self.iteration_item(&site.ty)?;
                let result = self.expr(body.clone())?;
                let function = format!(
                    "scala.Function1<{}, {}>",
                    types::argument(Lang::Scala, &item),
                    types::argument(Lang::Scala, &result)
                );
                let mut methods =
                    self.w
                        .select_members(self.f, at, &site, false, false, Some("map"));
                if methods.is_empty() {
                    methods = self.view_members(at, &site, Some("map"))
                }
                let arg = calls::Argument {
                    ty: Some(function),
                    ..Default::default()
                };
                self.select(methods, &[arg], Some(&site), &[], at)
                    .map(|c| c.result)
            }
        }
    }

    /// The lower bounds contributed by the arguments of a repeated
    /// parameter are joined, not fixed by whichever argument came first.
    pub(in crate::analysis) fn join(&self, a: &str, b: &str, depth: usize) -> String {
        let w = self.w;
        let f = self.f;
        if f.text.lang == Lang::Kotlin && depth < 5 && a != b && a.len() + b.len() < 4096 {
            // Different instantiations of an invariant class have an
            // out-projected common type. Ignore erasure when joining them.
            let name = base(a);
            if name == base(b) && a.contains('<') && b.contains('<') {
                let left = arguments(a);
                let right = arguments(b);
                if left.len() == right.len() && !left.is_empty() {
                    let args = left
                        .into_iter()
                        .zip(right)
                        .map(|(x, y)| {
                            if x == y {
                                return x.to_owned();
                            }
                            if x == "?" || y == "?" {
                                return "?".into();
                            }
                            let joined = self.join(
                                x.trim_start_matches("? extends "),
                                y.trim_start_matches("? extends "),
                                depth + 1,
                            );
                            if joined == "java.lang.Object" {
                                "?".into()
                            } else {
                                format!("? extends {joined}")
                            }
                        })
                        .collect::<Vec<_>>();
                    return format!("{name}<{}>", args.join(", "));
                }
            }
        }
        if a == b || w.conversion(f, b, a).is_some() {
            return a.into();
        }
        if w.conversion(f, a, b).is_some() {
            return b.into();
        }
        if depth < 5 && a.len() + b.len() < 4096 {
            let mut queue = std::collections::VecDeque::from([a.to_owned()]);
            let mut seen = BTreeSet::new();
            while let Some(left) = queue.pop_front() {
                let name = base(&left);
                if matches!(
                    name,
                    "java.lang.Object"
                        | "scala.Product"
                        | "java.io.Serializable"
                        | "java.util.RandomAccess"
                        | "scala.Serializable"
                ) || left.len() > 4096
                    || !seen.insert(name.to_owned())
                {
                    continue;
                }
                if seen.len() > 20 {
                    break;
                }
                if let Some(right) = w.supertype(f, b, name) {
                    // A class can list both a parent and a narrower
                    // trait or interface common to the two branches.
                    if queue.iter().take(16).any(|p| {
                        !seen.contains(base(p))
                            && w.supertype(f, p, name).is_some()
                            && w.supertype(f, b, base(p)).is_some()
                    }) {
                        continue;
                    }
                    let xs = arguments(&left);
                    let ys = arguments(&right);
                    let vars = w.parameters(f, name);
                    if !xs.is_empty()
                        && xs.len() == ys.len()
                        && xs.len() == vars.len()
                        && (name == base(a) && name == base(b)
                            || xs
                                .iter()
                                .zip(&ys)
                                .zip(&vars)
                                .all(|((x, y), p)| x == y || p.variance == 1))
                    {
                        let args = xs
                            .into_iter()
                            .zip(ys)
                            .zip(&vars)
                            .map(|((x, y), p)| {
                                if x != y && p.variance != 1 {
                                    "?".into()
                                } else {
                                    self.join(x, y, depth + 1)
                                }
                            })
                            .collect::<Vec<_>>();
                        return format!("{name}<{}>", args.join(", "));
                    }
                    if left == right {
                        return left;
                    }
                }
                queue.extend(w.parents(f, &left));
            }
        }
        "java.lang.Object".into()
    }
}
