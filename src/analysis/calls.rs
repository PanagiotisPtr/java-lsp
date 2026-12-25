//! Candidate applicability for Kotlin, Scala and partially typed Java. The
//! complete Java path gets its overload decisions from the compiler.
use super::*;
use crate::syntax::Passing;
use std::ops::Range;
use types::boxed;
use types::{Substitutions, arguments, base, replace};

#[derive(Clone, Default)]
pub(super) struct Argument<'a> {
    pub name: Option<&'a str>,
    pub ty: Option<String>,
    pub group: u8,
    pub trailing: bool,
    pub literal: Option<Range<usize>>,
    pub span: Range<usize>,
    pub method: Option<usize>,
    pub spread: bool,
    pub integer: Option<i128>,
}
pub(super) struct Choice<'a> {
    pub member: Member<'a>,
    pub result: String,
    pub issue: Option<String>,
    pub precise: bool,
    cost: u32,
    pub(super) params: Vec<String>,
    inferred: Substitutions,
}
pub(super) fn value(lang: Lang, ty: &str) -> &str {
    if lang == Lang::Scala {
        types::scala_value(ty)
    } else {
        unbox(ty)
    }
}
fn unbox(s: &str) -> &str {
    match s {
        "java.lang.Character" => "char",
        "java.lang.Byte" => "byte",
        "java.lang.Short" => "short",
        "java.lang.Integer" => "int",
        "java.lang.Long" => "long",
        "java.lang.Float" => "float",
        "java.lang.Double" => "double",
        "java.lang.Boolean" => "boolean",
        _ => types::scala_value(s),
    }
}
fn widen(from: &str, to: &str) -> Option<u32> {
    if from == to {
        return Some(0);
    }
    let steps: &[&str] = match from {
        "byte" => &["short", "int", "long", "float", "double"],
        "char" | "short" => &["int", "long", "float", "double"],
        "int" => &["long", "float", "double"],
        "long" => &["float", "double"],
        "float" => &["double"],
        _ => &[],
    };
    steps.iter().position(|&n| n == to).map(|i| i as u32 + 1)
}

pub(super) fn fits(value: i128, from: &str, to: &str) -> bool {
    match (from, to) {
        ("int", "byte") => i8::try_from(value).is_ok(),
        ("int", "short") => i16::try_from(value).is_ok(),
        ("int", "long") => i64::try_from(value).is_ok(),
        ("kotlin.UInt", "kotlin.UByte") => u8::try_from(value).is_ok(),
        ("kotlin.UInt", "kotlin.UShort") => u16::try_from(value).is_ok(),
        ("kotlin.UInt", "kotlin.ULong") => u64::try_from(value).is_ok(),
        _ => false,
    }
}

impl Method {
    pub(super) fn accepts_nullable_receiver(&self) -> bool {
        self.receiver.as_ref().is_some_and(|r| {
            types::nullable(r)
                || self
                    .types
                    .iter()
                    .any(|t| t.name == *r && t.bounds.iter().all(|b| types::nullable(b)))
        })
    }
}
impl World {
    pub(super) fn conversion(&self, f: &File, actual: &str, expected: &str) -> Option<u32> {
        self.convertible(f, usize::MAX, actual, expected, 0)
    }
    pub(super) fn convertible(
        &self,
        f: &File,
        at: usize,
        actual: &str,
        expected: &str,
        depth: usize,
    ) -> Option<u32> {
        if actual == expected {
            return Some(0);
        }
        if depth >= 12
            || matches!(actual, "?" | "var" | "")
            || matches!(expected, "?" | "var" | "" | "*")
        {
            return Some(40);
        }
        let a = actual.trim_end_matches(['?', '!']);
        let e = expected.trim_end_matches(['?', '!']);
        if a == e {
            return Some(0);
        }
        if matches!(
            (f.text.lang, a),
            (
                Lang::Scala,
                "scala.runtime.Nothing$" | "scala.Nothing" | "Nothing"
            ) | (Lang::Kotlin, "kotlin.Nothing" | "Nothing")
        ) && !types::nullable(actual)
        {
            return Some(1);
        }
        if f.text.lang != Lang::Java && (a.contains(['|', '&', '(']) || e.contains(['|', '&', '(']))
        {
            // Check every required intersection part independently. A & B
            // can satisfy X & Y without either part satisfying both bounds.
            let pairs = if types::compound(e).is_some_and(|(_, op, _)| op == '&') {
                [(e, a, false), (a, e, true)]
            } else {
                [(a, e, true), (e, a, false)]
            };
            for (s, other, lhs) in pairs {
                let convert = |part: &str| {
                    if lhs {
                        self.convertible(f, at, part, other, depth + 1)
                    } else {
                        self.convertible(f, at, other, part, depth + 1)
                    }
                };
                if let Some((x, op, y)) = types::compound(s) {
                    if lhs == (op == '|') {
                        return Some(convert(x)?.max(convert(y)?));
                    }
                    return convert(x)
                        .into_iter()
                        .chain(convert(y))
                        .min()
                        .map(|n| n + 1);
                }
                if let Some(inner) = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                    return convert(inner);
                }
            }
        }
        // Type variables can be nested inside a variant type argument.
        // Check the caller's upper and lower bounds at that position too.
        if at != usize::MAX && depth < 8 && f.text.lang != Lang::Java {
            if let Some(bounds) = self.variable_bounds(f, at, a) {
                for b in bounds {
                    if b != a
                        && let Some(n) = self.convertible(f, at, &b, e, depth + 1)
                    {
                        return Some(n + 3);
                    }
                }
            }
            if f.text.lang == Lang::Scala
                && !e.contains(['.', '<', '['])
                && let Some(p) = f.type_variable(at, e)
                && let Some(b) = &p.lower
            {
                let t = self.ty_at(f, p.token, b);
                if t != e
                    && let Some(n) = self.convertible(f, at, a, &t, depth + 1)
                {
                    return Some(n + 3);
                }
            }
        }
        if f.text.lang == Lang::Scala && e == "void" && depth == 0 && at != usize::MAX {
            // Scala may discard an expression's value in a Unit context.
            return Some(32);
        }
        if f.text.lang == Lang::Scala
            && a == "void"
            && matches!(
                e,
                "java.lang.Void" | "scala.runtime.BoxedUnit" | "scala.Unit"
            )
        {
            return Some(0);
        }
        if f.text.lang == Lang::Kotlin && e == "kotlin.Nothing" {
            return (types::nullable(expected) && actual == "null").then_some(1);
        }
        if actual == "null" {
            return (boxed(e) == e && !(f.text.lang == Lang::Scala && types::scala_value(e) != e))
                .then_some(1);
        }
        if let Some(sub) = e.strip_prefix("? extends ") {
            return self.convertible(f, at, a, sub, depth + 1);
        }
        if let Some(sup) = e.strip_prefix("? super ") {
            return self.convertible(f, at, sup, a, depth + 1);
        }
        let from = unbox(a);
        let to = unbox(e);
        if from == to {
            return Some(8);
        }
        if f.text.lang != Lang::Kotlin
            && (to == e || f.text.lang == Lang::Scala && to == types::scala_value(e))
            && let Some(n) = widen(from, to)
        {
            return Some(n + if from != a { 8 } else { 0 });
        }
        if let Some(t) = e.strip_suffix("[]") {
            let item = a.strip_suffix("[]")?;
            // Scala arrays are invariant and no JVM array conversion
            // widens primitives. Java reference arrays are covariant.
            if f.text.lang == Lang::Scala {
                return if t == "?" {
                    Some(1)
                } else {
                    (types::scala_value(item) == types::scala_value(t)).then_some(0)
                };
            }
            if boxed(item) != item || boxed(t) != t {
                return None;
            }
            if f.text.lang == Lang::Kotlin && t == "?" {
                return Some(1);
            }
            return self.convertible(f, at, item, t, depth + 1);
        }
        let head = base(e);
        if head == "java.lang.Object" && a != "void" {
            return Some(if boxed(a) == a { 6 } else { 14 });
        }
        if head == "java.lang.Number" && boxed(from) != from && !matches!(from, "char" | "boolean")
        {
            return Some(if from != a { 3 } else { 11 });
        }
        if a.ends_with("[]") {
            return matches!(head, "java.lang.Cloneable" | "java.io.Serializable").then_some(3);
        }
        let sub = self.supertype(f, boxed(a), head)?;
        let dest = arguments(e);
        let src = arguments(&sub);
        let cost = u32::from(base(a) != head) * 2 + u32::from(boxed(a) != a) * 8;
        if dest.is_empty() || src.is_empty() {
            return Some(cost);
        }
        if dest.len() != src.len() {
            return None;
        }
        // Kotlin function inputs are contravariant and the result is
        // covariant, including on the JVM FunctionN interfaces.
        let function =
            f.text.lang == Lang::Kotlin && head.starts_with("kotlin.jvm.functions.Function");
        let last = dest.len() - 1;
        let params = if function {
            vec![]
        } else {
            self.parameters(f, head)
        };
        for (i, (a, e)) in src.into_iter().zip(dest).enumerate() {
            if a == e || e == "?" || e == "*" {
                continue;
            }
            let variance = if function {
                if i == last { 1 } else { -1 }
            } else {
                params.get(i).map_or(0, |p| p.variance)
            };
            // Numeric widening and boxing convert expressions, not type
            // arguments. Even a covariant List[Int] is not a List[Long].
            if f.text.lang == Lang::Scala
                && variance != 0
                && !e.starts_with('?')
                && (types::scala_value(a) != a || types::scala_value(e) != e)
            {
                let (sub, sup) = if variance < 0 { (e, a) } else { (a, e) };
                if matches!(sub, "scala.runtime.Nothing$" | "scala.Nothing" | "Nothing")
                    || matches!(sup, "java.lang.Object" | "scala.AnyVal" | "scala.Any")
                    || at != usize::MAX
                        && f.type_variable(at, sup)
                            .and_then(|p| p.lower.as_deref().map(|b| self.ty_at(f, p.token, b)))
                            .is_some_and(|lower| {
                                types::scala_value(sub) == types::scala_value(&lower)
                            })
                {
                    continue;
                }
                return None;
            }
            if e.starts_with('?')
                || variance == 1
                || f.text.lang == Lang::Kotlin
                    && matches!(
                        head,
                        "java.util.List"
                            | "java.util.Set"
                            | "java.util.Collection"
                            | "java.lang.Iterable"
                    )
            {
                self.convertible(f, at, a, e, depth + 1)?;
            } else if variance == -1 {
                self.convertible(f, at, e, a, depth + 1)?;
            } else {
                return None;
            }
        }
        Some(cost)
    }
}

impl<'a> Resolver<'a> {
    pub(super) fn infer(
        &self,
        pattern: &str,
        actual: &str,
        vars: &[&str],
        env: &mut Substitutions,
        depth: u8,
    ) {
        let lang = self.f.text.lang;
        if vars.is_empty() || depth > 16 || matches!(actual, "null" | "?" | "") {
            return;
        }
        let actual = if lang == Lang::Kotlin
            && !vars.contains(&pattern)
            && let Some((first, '&', _)) = types::compound(actual)
        {
            first
        } else {
            actual
        };
        let (pattern, actual) = ["? extends ", "? super "]
            .into_iter()
            .find_map(|prefix| {
                pattern
                    .strip_prefix(prefix)
                    .map(|p| (p, actual.strip_prefix(prefix).unwrap_or(actual)))
            })
            .unwrap_or((pattern, actual));
        let (pattern, actual) = if lang == Lang::Kotlin && types::nullable(pattern) {
            (pattern.trim_end_matches('?'), actual.trim_end_matches('?'))
        } else {
            (pattern, actual)
        };
        if vars.contains(&pattern) {
            let t = types::argument(
                lang,
                if lang == Lang::Kotlin {
                    actual
                } else {
                    actual.trim_end_matches('?')
                },
            );
            env.entry(pattern.into()).or_insert_with(|| t.into());
        } else if let Some(item) = pattern.strip_suffix("[]") {
            if let Some(a) = actual.strip_suffix("[]") {
                if lang != Lang::Java && a == "?" && vars.contains(&item) {
                    env.entry(item.into()).or_insert_with(|| "?".into());
                } else {
                    self.infer(item, a, vars, env, depth + 1)
                }
            }
        } else if pattern.contains('<') {
            // Match the corresponding supertype before pairing type arguments.
            // Function2<A, B, R> implements Function<R>. A concrete iterator
            // may not itself have any type parameters.
            let projected = if base(actual) != base(pattern) {
                self.w.supertype(self.f, actual, base(pattern))
            } else {
                None
            };
            let args = arguments(projected.as_deref().unwrap_or(actual));
            for (p, a) in arguments(pattern).into_iter().zip(args) {
                if lang != Lang::Java && a == "?" && vars.contains(&p) {
                    env.entry(p.into()).or_insert_with(|| "?".into());
                } else {
                    self.infer(p, a, vars, env, depth + 1);
                }
            }
        }
    }
    pub fn args(&self, ranges: Vec<Range<usize>>) -> Vec<Argument<'a>> {
        let t = &self.f.text;
        ranges
            .into_iter()
            .map(|mut r| {
                let mut name = None;
                if t.lang == Lang::Scala && r.len() > 1 && t.word(r.start) == "using" {
                    r.start += 1;
                }
                if t.lang != Lang::Java && r.len() >= 3 && t.word(r.start + 1) == "=" {
                    name = Some(t.word(r.start));
                    r.start += 2
                }
                let mut spread = false;
                if t.lang == Lang::Scala && r.len() >= 2 && t.word(r.end - 1) == "*" {
                    spread = true;
                    r.end -= if r.len() >= 4 && t.word(r.end - 2) == "_" && t.word(r.end - 3) == ":"
                    {
                        3
                    } else {
                        1
                    };
                } else if t.lang == Lang::Kotlin && t.word(r.start) == "*" {
                    spread = true;
                    r.start += 1;
                }
                let eta = t.lang == Lang::Scala
                    && r.len() > 1
                    && t.word(r.end - 1) == "_"
                    && id(t.word(r.end - 2));
                if eta {
                    r.end -= 1
                }
                let mut delayed = t.lang != Lang::Java && t.word(r.start) == "{"
                    || t.lang == Lang::Scala && self.f.scala.inputs(r.clone()).next().is_some();
                if !delayed && t.lang != Lang::Java {
                    let mut i = r.start;
                    while i < r.end {
                        let word = t.word(i);
                        if t.lang == Lang::Scala && word == "=>"
                            || t.lang == Lang::Kotlin
                                && word == "::"
                                && i + 2 == r.end
                                && t.word(i + 1) != "class"
                        {
                            delayed = true;
                            break;
                        }
                        if matches!(word, "(" | "[" | "{" | "\u{24}{") {
                            i = self.f.pair(i).unwrap_or(i);
                        }
                        i += 1;
                    }
                }
                Argument {
                    name,
                    spread,
                    integer: if t.lang != Lang::Java
                        && (r.len() == 1 || r.len() == 2 && matches!(t.word(r.start), "-" | "+"))
                    {
                        crate::syntax::integer(
                            t.word(r.end - 1),
                            r.len() == 2 && t.word(r.start) == "-",
                        )
                    } else {
                        None
                    },
                    ty: if delayed || eta {
                        None
                    } else {
                        self.expr(r.clone())
                    },
                    method: (t.lang == Lang::Scala
                        && !r.is_empty()
                        && (id(t.word(r.end - 1)) || t.word(r.end - 1) == ")"))
                        .then(|| r.end - 1),
                    literal: delayed.then(|| r.clone()),
                    span: r,
                    ..Default::default()
                }
            })
            .collect()
    }
    /// Check a function literal against one overload. An argument from the
    /// previous list may have fixed its input type, as in f("s")(_.length).
    fn literal(
        &self,
        mut body: Range<usize>,
        expected: &str,
        extension: bool,
        free: impl Fn(&str) -> bool,
        overloaded: bool,
        cost: &mut u32,
    ) -> Option<String> {
        let f = self.f;
        let t = &f.text;
        let open = body.start;
        let original = body.clone();
        let mut params = f.scala.inputs(body.clone()).collect::<Vec<_>>();
        if t.word(body.start) == "{" && f.pair(body.start) == body.end.checked_sub(1) {
            body.start += 1;
            body.end -= 1;
        }
        let mut r = self.nested(f)?;
        let mut i = body.start;
        let mut arrow = None;
        while i < body.end {
            match t.word(i) {
                "=>" | "->" if (t.lang == Lang::Scala) == (t.word(i) == "=>") => {
                    arrow = Some(i);
                    break;
                }
                "[" | "(" | "{" | "\u{24}{" => i = f.pair(i)?,
                _ => (),
            }
            i += 1;
        }
        let head = base(expected);
        let function = head.starts_with("scala.Function")
            || head == "scala.PartialFunction"
            || head.starts_with("kotlin.jvm.functions.Function");
        if !function {
            if t.lang != Lang::Scala || arrow.is_some() || !params.is_empty() {
                return None;
            }
            // A block argument to a by-name value is evaluated as an
            // expression. Type arguments of the value are not parameters.
            return r.expr(original);
        }
        let reference = t.lang == Lang::Kotlin && t.word(body.end.wrapping_sub(2)) == "::";
        let mut case = false;
        let destructured = t.lang == Lang::Kotlin && t.word(body.start) == "(";
        if let Some(arrow) = arrow {
            // In "_ => ..." the underscore belongs to the explicit
            // parameter list. In "_ + _" each denotes a different input.
            params.clear();
            case = t.lang == Lang::Scala && t.word(body.start) == "case";
            let first = body.start + usize::from(case);
            if t.word(first) == "(" {
                params.extend(f.arguments(first, true)?.into_iter().map(|r| r.start));
            } else if first < arrow && id(t.word(first)) {
                params.push(first);
                if !case {
                    params.extend((first..arrow).filter(|&i| t.word(i) == ",").map(|i| i + 1));
                }
            }
            body.start = arrow + 1;
        }
        let mut args = arguments(expected);
        let output = args.pop()?.trim_start_matches("? extends ");
        let inputs = if extension && !reference {
            let (receiver, rest) = args.split_first()?;
            r.locals.insert(
                ("this", 0),
                (body.start, receiver.trim_start_matches("? super ").into()),
            );
            rest
        } else {
            args.as_slice()
        };
        // Scala 3 can adapt a multi-parameter lambda to a function
        // taking one tuple. A matching FunctionN overload still wins.
        let tuple = if params.len() > 1
            && inputs.len() == 1
            && !case
            && arrow.is_some()
            && t.lang == Lang::Scala
            && self.w.languages(&f.uri).0.starts_with('3')
        {
            if inputs[0].starts_with("scala.Tuple") {
                Some(arguments(inputs[0]))
            } else if overloaded && free(inputs[0]) && params.iter().all(|i| t.word(i + 1) == ":") {
                Some(vec![inputs[0]; params.len()])
            } else {
                None
            }
        } else {
            None
        };
        let inputs = tuple.as_deref().unwrap_or(inputs);
        let params_empty = params.is_empty();
        let mut referred = None;
        let mut annotated = Vec::new();
        if reference {
            let site = if body.len() == 2 {
                None
            } else {
                Some(r.receiver(body.end - 1)?)
            };
            let (target, _) = r.kotlin_reference(body.end - 1, Some(expected), site)?;
            if target.issue.is_some() {
                return Some(format!(
                    "incompatible callable reference to {}",
                    target.member.m.name
                ));
            }
            if !target.precise {
                return None;
            }
            referred = Some(target.result);
        } else if t.lang == Lang::Scala
            && params.is_empty()
            && arrow.is_none()
            && !inputs.is_empty()
            && body.start < body.end
            && id(t.word(body.end - 1))
            && let Some((_, ty)) = r.function_value(body.end - 1, expected)
        {
            return Some(ty);
        } else if params.is_empty()
            && arrow.is_none()
            && t.lang == Lang::Kotlin
            && inputs.len() == 1
        {
            r.locals.insert(
                ("it", 0),
                (body.start, inputs[0].trim_start_matches("? super ").into()),
            );
        } else if destructured && inputs.len() == 1 && arrow.is_some() {
            let item = inputs[0].trim_start_matches("? super ");
            for (index, p) in params.into_iter().enumerate() {
                if t.word(p) == "_" {
                    continue;
                }
                let ty = self.component_type(p, item, (index + 1).try_into().ok()?)?;
                r.locals.insert((t.word(p), 0), (p, ty));
            }
        } else if case && inputs.len() == 1 {
            r.locals.insert(
                ("case", open),
                (open, inputs[0].trim_start_matches("? super ").into()),
            );
        } else {
            if params.len() != inputs.len() {
                return Some(format!("function with {} parameters", params.len()));
            }
            for (index, (p, ty)) in params.into_iter().zip(inputs).enumerate() {
                let name = t.word(p);
                let mut input = value(t.lang, ty.trim_start_matches("? super ")).to_owned();
                if t.lang == Lang::Scala && t.word(p + 1) == ":" {
                    let mut end = p + 2;
                    while end < body.end && !matches!(t.word(end), "," | ")" | "=>" | "}") {
                        if matches!(t.word(end), "[" | "(") {
                            end = f.pair(end)?
                        }
                        end += 1;
                    }
                    let explicit = self.w.ty_at(f, p, &r.spell(p + 2..end));
                    // An explicit lambda parameter can be the only constraint
                    // on a generic overload, e.g. udf((x: Int) => x + 1).
                    if !input.split(|c| !ident(c)).any(&free)
                        && self.w.conversion(f, &input, &explicit).is_none()
                    {
                        return Some(format!("function with parameter {explicit}"));
                    }
                    annotated.push((index, explicit.clone()));
                    input = explicit;
                }
                r.locals
                    .insert((name, if name == "_" { p } else { 0 }), (p, input));
            }
        }
        if t.lang != Lang::Kotlin || t.word(body.start) != "return" {
            body = f.tail(body);
        }
        // Kotlin coerces an ordinary lambda's final expression to Unit
        // when the parameter requires it. Body diagnostics run separately.
        let result = referred.or_else(|| match f.bodies.get(&(original.start, original.end)) {
            _ if t.lang == Lang::Kotlin && output == "kotlin.Unit" => Some("void".into()),
            Some(crate::syntax::Body::Lambda(_, last)) => {
                if last.is_empty() {
                    Some("void".into())
                } else {
                    r.expr(last.clone())
                }
            }
            Some(_) if t.lang == Lang::Kotlin || case || arrow.is_none() && params_empty => {
                r.expr(original)
            }
            _ => r.expr(body.clone()),
        })?;
        let mut applied = tuple
            .as_deref()
            .unwrap_or(&args)
            .iter()
            .map(|s| s.trim_start_matches("? super "))
            .collect::<Vec<_>>();
        for (i, t) in &annotated {
            applied[*i] = types::argument(Lang::Scala, t);
        }
        let packed;
        if tuple.is_some() {
            *cost += 4;
            packed = format!("scala.Tuple{}<{}>", applied.len(), applied.join(", "));
            applied = vec![&packed];
        }
        let adapted;
        let result = if t.lang == Lang::Scala
            && let Some(view) = self.sequence_view(&result, output)
        {
            adapted = view;
            &adapted
        } else {
            &result
        };
        applied.push(
            if t.lang == Lang::Scala
                && output != result
                && self.fresh_value(&body, result, output, 0)
                || t.lang == Lang::Kotlin
                    && body.len() <= 2
                    && !body.is_empty()
                    && (body.len() == 1 || matches!(t.word(body.start), "-" | "+"))
                    && crate::syntax::integer(t.word(body.end - 1), t.word(body.start) == "-")
                        .is_some_and(|n| fits(n, result, unbox(output)))
                || matches!(
                    output,
                    "java.lang.Void" | "kotlin.Unit" | "scala.runtime.BoxedUnit"
                )
            {
                output
            } else {
                types::argument(t.lang, result)
            },
        );
        Some(format!("{head}<{}>", applied.join(", ")))
    }

    pub fn select(
        &self,
        items: Vec<Member<'a>>,
        args: &[Argument],
        site: Option<&Site>,
        explicit: &[String],
        at: usize,
    ) -> Option<Choice<'a>> {
        let mut best: Option<Choice> = None;
        let mut ambiguous = false;
        let overloaded = items.len() > 1;
        for member in items {
            let group = member.m.params.last().map_or(0, |p| p.group);
            let split = if args.last().is_some_and(|a| a.group > group) {
                args.partition_point(|a| a.group <= group)
            } else {
                args.len()
            };
            let mut item = self.score(member, &args[..split], site, explicit, at, overloaded);
            // Once all the parameter lists have been applied, subsequent
            // lists invoke the result, as in rows(i)(j) or make()(arg).
            if split < args.len()
                && item.issue.is_none()
                && let Some(nested) = self.nested(self.f)
            {
                let value = Site::instance(&item.result);
                let mut tail = args[split..].to_vec();
                for a in &mut tail {
                    a.group -= group + 1;
                }
                let methods = self.callable(at, &value);
                if let Some(next) = nested.select(methods, &tail, Some(&value), &[], at) {
                    item.result = next.result;
                    item.precise &= next.precise;
                    item.issue = next.issue;
                    item.cost += next.cost;
                } else {
                    item.precise = false;
                    if item.result != "?" {
                        item.cost += 10000;
                        item.issue = Some(format!("{} does not take arguments", item.result));
                    }
                }
            }
            if let Some(prev) = &best {
                if item.cost > prev.cost {
                    continue;
                }
                if item.cost == prev.cost {
                    if prev.member.decl().is_some_and(|(file, token)| {
                        item.member
                            .decl()
                            .is_some_and(|(f, i)| f.uri == file.uri && i == token)
                    }) {
                        continue;
                    }
                    let more = |a: &Choice, b: &Choice| {
                        // When only a trailing implicit clause differs,
                        // compare the supplied arguments and defining owners.
                        let inputs = |c: &Choice| {
                            if self.f.text.lang == Lang::Scala
                                && args.len() < c.params.len()
                                && c.member.m.params.len() == c.params.len()
                                && c.member.m.params[args.len()..].iter().all(|p| p.implicit)
                            {
                                args.len()
                            } else {
                                c.params.len()
                            }
                        };
                        let n = inputs(a);
                        n == inputs(b)
                            && a.params[..n]
                                .iter()
                                .zip(&b.params)
                                .all(|(x, y)| self.w.conversion(self.f, x, y).is_some())
                            && (self.f.text.lang != Lang::Kotlin
                                || self.at_least_as_bounded(&a.member, &b.member))
                    };
                    match (more(prev, &item), more(&item, prev)) {
                        (true, false) => continue,
                        (false, true) => (),
                        (true, true)
                            if self.f.text.lang == Lang::Scala
                                && item.member.m.owner != prev.member.m.owner
                                && self
                                    .w
                                    .supertype(self.f, &item.member.m.owner, &prev.member.m.owner)
                                    .is_some() => {}
                        (true, true)
                            if self.f.text.lang != Lang::Java
                                && item.member.m.receiver.is_none()
                                && prev.member.m.receiver.is_none()
                                && item.member.m.owner != prev.member.m.owner
                                && self
                                    .w
                                    .supertype(self.f, &prev.member.m.owner, &item.member.m.owner)
                                    .is_some() =>
                        {
                            continue;
                        }
                        (true, true)
                            if self.f.text.lang == Lang::Kotlin
                                && item.member.m.types.len() != prev.member.m.types.len()
                                && (item.member.m.types.is_empty()
                                    || prev.member.m.types.is_empty()
                                    || item.params.iter().zip(&prev.params).all(|(a, b)| {
                                        a == b
                                            || a.replace("? extends ", "")
                                                == b.replace("? extends ", "")
                                    })) =>
                        {
                            // Prefer the overload with a concrete parameter
                            // where the other needs an extra type variable.
                            if prev.member.m.types.len() < item.member.m.types.len() {
                                continue;
                            }
                        }
                        _ => {
                            ambiguous = true;
                            continue;
                        }
                    }
                }
            }
            ambiguous = false;
            best = Some(item);
        }
        let mut best = best?;
        if ambiguous {
            if best.precise {
                best.issue = Some(format!(
                    "Ambiguous overload for {}",
                    best.member.exposed(self.f.text.lang)
                ));
            }
            best.precise = false;
        }
        if best.result == "?"
            && let Some(src) = best.member.source
            && let Some(ty) = self.method_result(src, &best.member.m)
        {
            // The body is typed in the declaration's scope. Instantiate
            // both method parameters and inherited class arguments only
            // after choosing the overload whose body we need.
            let m = &best.member.m;
            if let Some(owner) = src
                .owner(m.token)
                .filter(|c| !c.types.is_empty() && c.name == m.owner)
                && let Some(recv) = site
                    .map(|s| s.ty.as_str())
                    .or_else(|| self.f.owner(at).map(|c| c.name.as_str()))
                && let Some(parent) = self.w.supertype(self.f, recv, &owner.name)
            {
                for (key, t) in types::bind(&owner.types, &parent) {
                    if !m.types.iter().any(|p| p.name == key) {
                        best.inferred.entry(key).or_insert(t);
                    }
                }
            }
            best.result = if best.inferred.is_empty() {
                ty
            } else {
                let t = replace(&ty, &best.inferred);
                if t == ty {
                    ty
                } else {
                    value(self.f.text.lang, &t).to_owned()
                }
            }
        }
        Some(best)
    }

    fn score(
        &self,
        member: Member<'a>,
        args: &[Argument],
        site: Option<&Site>,
        explicit: &[String],
        at: usize,
        overloaded: bool,
    ) -> Choice<'a> {
        let m = &member.m;
        let src = member.source.unwrap_or(self.f);
        let lang = self.f.text.lang;
        let kind = member.lang();
        let qual = |t: &str| {
            if member.source.is_some() {
                if lang == Lang::Scala
                    && kind == Lang::Scala
                    && let Some(alias) = src.opaque(t)
                    && (src.uri != self.f.uri || self.f.owner(at).is_none_or(|c| c.name != m.owner))
                {
                    return alias;
                }
                let ty = self.w.scoped_ty(src, m.token, &m.owner, t);
                if kind == Lang::Scala
                    && lang != Lang::Scala
                    && let Some((left, op, _)) = types::compound(&ty)
                {
                    return if op == '|' {
                        "java.lang.Object".into()
                    } else {
                        left.into()
                    };
                }
                ty
            } else if lang == Lang::Scala
                && let Some(nested) = types::nested_instance(t)
            {
                nested
            } else {
                t.into()
            }
        };
        let (raw, result) = m.signature();
        let skip = member.hidden(lang);
        let params: Vec<_> = raw.iter().skip(skip).map(|t| qual(t)).collect();
        let mut env = Substitutions::new();
        let mut cost = if lang == Lang::Kotlin && m.flags.contains(Flags::LOW_PRIORITY) {
            512
        } else {
            0
        };
        // Scala can adapt a list of arguments to a single tuple only
        // after ordinary overloads. Repeated and named arguments keep
        // their original syntax.
        let tuple;
        let args = if lang == Lang::Scala
            && (2..=22).contains(&args.len())
            && params.len() == 1
            && !m.flags.contains(Flags::VARARGS)
            && !m
                .params
                .get(skip)
                .is_some_and(|p| p.passing == Passing::Repeated)
            && args
                .iter()
                .all(|a| a.ty.is_some() && a.name.is_none() && !a.spread && a.group == 0)
        {
            let parts = args
                .iter()
                .filter_map(|a| a.ty.as_deref().map(|t| types::argument(lang, t)))
                .collect::<Vec<_>>();
            tuple = Argument {
                ty: Some(format!("scala.Tuple{}<{}>", parts.len(), parts.join(", "))),
                span: args[0].span.start..args.last().unwrap().span.end,
                ..Default::default()
            };
            cost += 256;
            std::slice::from_ref(&tuple)
        } else {
            args
        };
        // The JVM has extra members on mapped Kotlin types. Prefer an
        // applicable Kotlin extension over a Java-only fallback.
        if lang == Lang::Kotlin
            && kind == Lang::Java
            && !m.static_()
            && overloaded
            && (matches!(
                m.owner.as_str(),
                "java.lang.String"
                    | "java.lang.CharSequence"
                    | "java.lang.Double"
                    | "java.lang.Float"
                    | "java.lang.Throwable"
                    | "java.lang.Iterable"
            ) || m.owner.starts_with("java.util.")
                && matches!(
                    m.name.as_str(),
                    "removeLast"
                        | "removeFirst"
                        | "getFirst"
                        | "getLast"
                        | "forEach"
                        | "containsKey"
                ))
            && !matches!(
                m.name.as_str(),
                "subSequence" | "compareTo" | "toString" | "equals" | "hashCode" | "length"
            )
        {
            cost += 256;
        }
        let mut issue = None;
        let mut precise = true;
        let ctor =
            m.flags.contains(Flags::CTOR) || m.origin == Origin::Generated && m.name == "apply";
        let class = if ctor {
            self.w.parameters(self.f, &m.owner)
        } else {
            vec![]
        };
        let mut declared = class.len();
        if ctor
            && kind != Lang::Java
            && !class.is_empty()
            && let Some(n) = src
                .classes
                .iter()
                .find(|c| c.name == m.owner)
                .and_then(|c| c.inner)
            && let Some((outer, _)) = m.owner.rsplit_once('.')
        {
            declared = n.min(class.len());
            let actual = self.enclosing_type(at, site, outer);
            let enclosing = src.classes.iter().find(|c| c.name == outer);
            let captured = enclosing
                .zip(actual.as_ref())
                .map(|(c, ty)| types::bind(&c.types, ty));
            for p in &class[declared..] {
                let t = captured
                    .as_ref()
                    .and_then(|env| env.get(&p.name))
                    .unwrap_or(&p.name);
                env.insert(p.name.clone(), t.clone());
            }
        }
        let vars: Vec<_> = class[..declared]
            .iter()
            .chain(&m.types)
            .map(|p| p.name.as_str())
            .collect();
        for (var, ty) in vars.iter().zip(explicit) {
            env.insert((*var).into(), ty.clone());
        }
        if !explicit.is_empty() && vars.len() != explicit.len() {
            issue = Some("Wrong number of type arguments".into());
        }
        // The expected result can determine a lambda's input before
        // evaluating it. An explicit type argument always takes precedence.
        let array_result = result.ends_with("[]")
            || result.starts_with("Array[")
            || result.starts_with("scala.Array[");
        if lang == Lang::Scala
            && !vars.is_empty()
            && explicit.is_empty()
            && !ctor
            && (args
                .iter()
                .any(|a| a.literal.is_some() || a.method.is_some() && a.ty.is_none())
                || array_result
                || !args.is_empty()
                    && m.params.iter().any(|p| p.implicit)
                    && vars.iter().any(|v| {
                        !params
                            .iter()
                            .zip(&m.params)
                            .any(|(t, p)| !p.implicit && t.split(|c| !ident(c)).any(|x| x == *v))
                    }))
            && result.contains(['<', '['])
            && let Some(target) = self.target_type(
                at,
                array_result
                    || args
                        .iter()
                        .zip(&params)
                        .any(|(a, p)| a.ty.is_none() && vars.contains(&p.as_str())),
            )
        {
            let pattern = qual(result);
            if base(&pattern) == base(&target) || pattern.ends_with("[]") && target.ends_with("[]")
            {
                self.infer(&pattern, &target, &vars, &mut env, 0);
            } else if target.contains('<')
                && let Some(view) = self.w.supertype(self.f, &pattern, base(&target))
            {
                // Some(_.length) may be the result of an Option[String => Int] method.
                self.infer(&view, &target, &vars, &mut env, 0);
            }
        }
        if ctor
            && lang == Lang::Kotlin
            && explicit.is_empty()
            && declared > 0
            && let Some(target) = self.target_type(at, true).filter(|s| s.contains('<'))
        {
            let pattern = format!("{}<{}>", m.owner, vars[..declared].join(", "));
            if let Some(view) = self.w.supertype(self.f, &pattern, base(&target)) {
                self.infer(&view, &target, &vars, &mut env, 0);
                env.retain(|name, _| {
                    !args.iter().zip(&params).any(|(arg, param)| {
                        arg.literal.is_none() && param.split(|c| !ident(c)).any(|x| x == name)
                    })
                });
            }
        }
        if lang == Lang::Kotlin
            && explicit.is_empty()
            && !vars.is_empty()
            && !ctor
            && (result.contains(['<', '['])
                || vars.contains(&result)
                    && !m
                        .receiver
                        .as_ref()
                        .is_some_and(|r| r.split(|c| !ident(c)).any(|x| x == result)))
            && args.iter().zip(&params).all(|(a, ty)| {
                a.literal.is_some()
                    || m.receiver.is_none()
                        && (!ty.split(|c| !ident(c)).any(|x| vars.contains(&x))
                            || ty.ends_with("[]")
                                && (kind == Lang::Java
                                    || a.span.len() >= 3
                                        && self.f.text.word(a.span.start + 1) == "("))
            })
            && let Some(target) = self.target_type(at, true)
        {
            let pattern = qual(result);
            // An expected type can constrain an input-only variable.
            // When the lambda itself produces R, infer the narrower
            // result from its body unless the context discards it.
            if vars.contains(&result)
                && !target.starts_with('?')
                && (target == "void"
                    || !params.iter().any(|p| arguments(p).last() == Some(&result)))
                || base(&pattern) == base(&target)
                || pattern.ends_with("[]") && target.ends_with("[]")
            {
                self.infer(&pattern, &target, &vars, &mut env, 0);
            } else if args.is_empty()
                && m.receiver.is_none()
                && target.contains('<')
                && let Some(projected) = self.w.supertype(self.f, &pattern, base(&target))
            {
                self.infer(&projected, &target, &vars, &mut env, 0);
            }
        }
        if let Some(recv) = &m.receiver
            && let Some(site) = site
        {
            if lang == Lang::Kotlin
                && let (Some(actual), Some(needed)) = (
                    site.mutable,
                    m.kotlin
                        .receiver_mutable
                        .or_else(|| types::mutability(recv)),
                )
                && actual != needed
            {
                if needed {
                    issue = Some(format!("{} requires a mutable receiver", m.name))
                } else {
                    cost += 1
                }
            }
            let ty = qual(recv);
            // Infer an extension's type arguments from the matching upper
            // bound on the caller's type variable. Keep the variable itself
            // for unconstrained receivers such as T.apply.
            let bound = if lang == Lang::Kotlin && ty.contains(['<', '[']) {
                self.w
                    .variable_bounds(self.f, at, &site.ty)
                    .and_then(|bounds| {
                        bounds.into_iter().find(|b| {
                            ty.ends_with("[]") && b.ends_with("[]")
                                || self.w.conversion(self.f, b, base(&ty)).is_some()
                        })
                    })
            } else {
                None
            };
            let actual = bound.as_ref().unwrap_or(&site.ty);
            let actual = if lang == Lang::Kotlin && types::nullable(recv) {
                actual.trim_end_matches('?')
            } else {
                actual
            };
            self.infer(&ty, actual, &vars, &mut env, 0);
            cost += 30;
            if let Some(distance) = self
                .w
                .convertible(self.f, at, actual, &replace(&ty, &env), 0)
            {
                cost += distance;
                precise &= distance < 40;
            } else {
                issue = Some(format!("{} is not an extension of {}", m.name, site.ty));
            }
        }
        for (i, t) in raw.iter().take(member.contexts(lang)).enumerate() {
            let needed = replace(&qual(t), &env);
            let name = member.param_name(i);
            let explicit = args.iter().find(|a| name.is_some() && a.name == name);
            let context = if let Some(arg) = explicit {
                arg.ty.as_ref().map_or(0, |ty| {
                    usize::from(self.w.conversion(self.f, ty, &needed).is_some())
                })
            } else {
                self.kotlin_context(at, &needed)
            };
            match context {
                1 => (),
                0 => {
                    issue = Some(format!(
                        "No context argument of type {needed} for {}",
                        m.name
                    ))
                }
                _ => {
                    issue = Some(format!(
                        "Ambiguous context arguments of type {needed} for {}",
                        m.name
                    ))
                }
            }
        }
        let mut seen = vec![false; params.len()];
        let mut deferred = Vec::new();
        let varargs = (kind == Lang::Kotlin && lang == Lang::Kotlin)
            .then(|| {
                m.params
                    .iter()
                    .skip(skip)
                    .position(|p| p.passing == Passing::Repeated)
            })
            .flatten()
            .or_else(|| {
                m.flags
                    .contains(Flags::VARARGS)
                    .then(|| params.len().checked_sub(1))
                    .flatten()
            });
        let scala = kind == Lang::Scala && lang == Lang::Scala;
        let passing = |i: usize| {
            m.params
                .get(i + skip)
                .filter(|_| scala)
                .map_or(Passing::Value, |p| p.passing)
        };
        let offset = if scala && skip != 0 {
            m.params.get(skip).map_or(0, |p| p.group)
        } else {
            0
        };
        let grouped = scala && m.params.last().is_some_and(|p| p.group > offset);
        let mut next = 0;
        for (i, arg) in args.iter().enumerate() {
            if arg.name.is_some()
                && (0..member.contexts(lang)).any(|j| member.param_name(j) == arg.name)
            {
                continue;
            }
            let in_group = |j: usize| {
                !grouped
                    || m.params
                        .get(j + skip)
                        .is_some_and(|p| p.group.saturating_sub(offset) == arg.group)
            };
            let index = match arg.name {
                Some(name) => (0..params.len())
                    .find(|&j| in_group(j) && member.param_name(j + skip) == Some(name))
                    .unwrap_or(usize::MAX),
                None if arg.trailing => params.len().wrapping_sub(1),
                None if let Some(tail) = varargs => i.min(tail),
                None if scala => (next..params.len())
                    .find(|&j| in_group(j))
                    .unwrap_or(usize::MAX),
                None => i,
            };
            let Some(param) = params.get(index) else {
                issue = Some(if let Some(n) = arg.name {
                    format!("Unknown parameter {n}")
                } else {
                    format!(
                        "{} expects {} arguments, found {}",
                        m.name,
                        params.len(),
                        args.len()
                    )
                });
                break;
            };
            let mode = passing(index);
            let repeated = mode == Passing::Repeated;
            let tail = repeated || varargs == Some(index);
            next = index + usize::from(!tail);
            if seen[index] && (!tail || arg.name.is_some()) {
                issue = Some("Argument supplied more than once".into());
                break;
            }
            seen[index] = true;
            if arg.spread && !tail {
                issue = Some("Spread arguments require a repeated parameter".into());
            }
            let mut p = param.as_str();
            if !arg.spread && mode != Passing::Value {
                p = arguments(p)
                    .first()
                    .copied()
                    .map_or("?", |v| value(lang, v));
                if repeated {
                    cost += 16;
                }
            }
            let sam;
            if arg.literal.is_some()
                && let Some(s) = self.kotlin_sam(at, p)
            {
                sam = s;
                p = &sam;
                cost += 2;
            }
            let delayed;
            let actual = if let Some(r) = &arg.literal {
                // A lower bound can supply a lambda's inputs before
                // its body is typed, as in reduce[B >: A]((B,B) => B).
                let mut bounds = None;
                if scala
                    && p.starts_with("scala.Function")
                    && explicit.is_empty()
                    && m.types.iter().any(|v| v.lower.is_some())
                {
                    let mut inputs = arguments(p);
                    inputs.pop();
                    for var in &m.types {
                        if !env.contains_key(&var.name)
                            && inputs.contains(&var.name.as_str())
                            && let Some(bound) = var.lower.as_deref()
                        {
                            let lower = replace(&qual(bound), &env);
                            bounds
                                .get_or_insert_with(|| env.clone())
                                .insert(var.name.clone(), types::argument(lang, &lower).into());
                        }
                    }
                }
                // In Scala, f: A => IterableOnce[B] is more specific
                // than f: A => BS with an implicit view of BS.
                if scala
                    && p.starts_with("scala.Function")
                    && let Some(&v) = arguments(p).last()
                    && vars.contains(&v)
                    && !env.contains_key(v)
                {
                    cost += 1;
                }
                let literal = |subst: &Substitutions, cost: &mut u32| {
                    self.literal(
                        r.clone(),
                        &replace(p, subst),
                        lang == Lang::Kotlin
                            && m.params.get(index + skip).is_some_and(|p| p.extension),
                        |n| vars.contains(&n) && !subst.contains_key(n),
                        overloaded,
                        cost,
                    )
                };
                let initial_cost = cost;
                let mut typed = literal(bounds.as_ref().unwrap_or(&env), &mut cost);
                // A fold's initial value gives a lower bound on the
                // accumulator. Retype the lambda if its result widens it.
                if lang == Lang::Kotlin
                    && explicit.is_empty()
                    && let Some(actual) = &typed
                    && let Some((&key, &out)) = arguments(p).last().zip(arguments(actual).last())
                    && let Some(old) = env.get(key)
                    && old != out
                    && !matches!(out, "?" | "kotlin.Unit" | "java.lang.Void")
                    && !m
                        .receiver
                        .as_ref()
                        .is_some_and(|r| r.split(|c| !ident(c)).any(|w| w == key))
                    && self.w.convertible(self.f, at, old, out, 0).is_some()
                {
                    env.insert(key.into(), out.into());
                    cost = initial_cost;
                    typed = literal(&env, &mut cost);
                }
                delayed = typed;
                delayed.as_ref()
            } else if p.starts_with("scala.Function0<")
                && let (Some(actual), Some(i)) = (&arg.ty, arg.method)
                && !actual.starts_with("scala.Function0")
                && self.unapplied_thunk(i)
            {
                delayed = Some(format!(
                    "scala.Function0<{}>",
                    types::argument(lang, actual)
                ));
                delayed.as_ref()
            } else if arg.ty.is_none()
                && (p.starts_with("scala.Function")
                    || env.get(p).is_some_and(|s| s.starts_with("scala.Function")))
                && let Some(i) = arg.method.filter(|&i| self.f.text.word(i) != ")")
            {
                delayed = self.function_value(i, &replace(p, &env)).map(|(_, ty)| ty);
                delayed.as_ref()
            } else {
                arg.ty.as_ref()
            };
            let Some(actual) = actual else {
                cost += 40;
                precise = false;
                continue;
            };
            if varargs == Some(index)
                && !arg.spread
                && !(lang == Lang::Kotlin && arg.name.is_some())
                && (!actual.ends_with("[]") || i != index || lang == Lang::Kotlin)
            {
                p = p.strip_suffix("[]").unwrap_or(p);
                if i == index {
                    cost += 64
                }
            }
            let spread;
            let actual = if lang == Lang::Scala
                && kind == Lang::Java
                && arg.spread
                && varargs == Some(index)
                && let Some(item) = p.strip_suffix("[]")
                && let Some(seq) =
                    self.w
                        .supertype(self.f, actual, self.w.scala_alias(self.f, "Seq"))
                && let [element] = arguments(&seq).as_slice()
            {
                p = item;
                spread = types::scala_value(element).to_owned();
                &spread
            } else {
                actual
            };
            let empty;
            let actual = if lang == Lang::Scala
                && actual.contains("scala.runtime.Nothing$")
                && let Some(i) = arg.method
                && (self.f.text.word(i) == "empty"
                    || self.f.text.word(arg.span.start) == "new"
                        && self.f.name_start(i) == arg.span.start + 1
                    || self.f.text.word(i) == ")"
                        && self.f.pair(i) == i.checked_sub(1)
                        && i >= 2
                        && id(self.f.text.word(i - 2)))
            {
                // In opt.getOrElse(Map.empty), B >: A constrains the
                // invariant key even before the argument fixes B.
                let lower = m
                    .types
                    .iter()
                    .find(|t| t.name == p && !env.contains_key(p))
                    .and_then(|v| v.lower.as_deref())
                    .map(qual);
                let target = replace(lower.as_deref().unwrap_or(p), &env);
                empty = self.empty_collection(actual, &target);
                empty.as_ref().unwrap_or(actual)
            } else if lang == Lang::Kotlin
                && actual.contains(['<', '['])
                && arg.span.len() >= 3
                && self.f.text.word(arg.span.start + 1) == "("
            {
                let bound = m
                    .types
                    .iter()
                    .find(|t| t.name == p)
                    .and_then(|v| v.bounds.first())
                    .map(|b| qual(b));
                empty = self.kotlin_factory(
                    &arg.span,
                    actual,
                    &replace(bound.as_deref().unwrap_or(p), &env),
                );
                if bound.is_some() && empty.is_some() {
                    deferred.push(param.as_str())
                }
                empty.as_ref().unwrap_or(actual)
            } else {
                actual
            };
            let wrapped = (lang == Lang::Scala)
                .then(|| self.sequence_view(actual, p))
                .flatten();
            let actual = if let Some(converted) = &wrapped {
                cost += 50;
                converted
            } else {
                actual
            };
            if lang == Lang::Kotlin
                && explicit.is_empty()
                && let Some(receiver) = &m.receiver
            {
                let (key, ty) = p
                    .strip_suffix("[]")
                    .zip(actual.strip_suffix("[]"))
                    .unwrap_or((p, actual.as_str()));
                if let Some(old) = env.get(key)
                    && old != ty
                    && !matches!(ty, "?" | "null")
                    && (m.kotlin.array_out && receiver.strip_suffix("[]") == Some(key)
                        || m.kotlin.receiver_mutable != Some(true)
                            && Self::receiver_lower_bound(receiver, key))
                    && self.w.convertible(self.f, at, old, ty, 0).is_some()
                {
                    env.insert(key.into(), types::argument(lang, ty).into());
                }
            }
            if !vars.is_empty() {
                let arg = actual.as_str();
                let actual = if lang == Lang::Kotlin
                    && m.params
                        .get(index + skip)
                        .is_some_and(|p| p.nullable == Some(true))
                {
                    arg.trim_end_matches('?')
                } else {
                    arg
                };
                // A free Kotlin type variable can be nullable even if
                // the parameter itself is spelled T. Join null with the
                // other arguments, keeping explicit and receiver types fixed.
                if lang == Lang::Kotlin
                    && kind == Lang::Kotlin
                    && explicit.is_empty()
                    && (actual == "null"
                        || types::nullable(actual)
                        || env.get(p).is_some_and(|t| t == "kotlin.Nothing?"))
                    && m.types
                        .iter()
                        .any(|t| t.name == p && t.bounds.iter().all(|b| types::nullable(b)))
                    && !m
                        .receiver
                        .as_ref()
                        .is_some_and(|r| r.split(|c| !ident(c)).any(|x| x == p))
                {
                    let ty = env
                        .entry(p.into())
                        .or_insert_with(|| "kotlin.Nothing?".into());
                    if ty == "kotlin.Nothing?" && actual != "null" {
                        *ty = types::argument(lang, actual.trim_end_matches('?')).into()
                    }
                    if !types::nullable(ty) {
                        ty.push('?')
                    }
                } else if lang == Lang::Kotlin
                    && args[i].literal.is_some()
                    && p.starts_with("kotlin.jvm.functions.Function")
                    && let (Some(&pattern), Some(&output)) =
                        (arguments(p).last(), arguments(actual).last())
                {
                    // Input types came from the expected type itself. Process
                    // the result first so those placeholders cannot pin it.
                    self.infer(pattern, output, &vars, &mut env, 0);
                    self.infer(p, actual, &vars, &mut env, 0);
                } else if (repeated || lang == Lang::Kotlin && tail)
                    && explicit.is_empty()
                    && !env.is_empty()
                    && !(lang == Lang::Kotlin
                        && m.receiver
                            .as_ref()
                            .is_some_and(|r| r.split(|c| !ident(c)).any(|x| x == p)))
                {
                    let mut extra = Substitutions::new();
                    self.infer(p, actual, &vars, &mut extra, 0);
                    for (key, t) in extra {
                        if let Some(old) = env.get_mut(&key) {
                            if *old != t {
                                *old = self.join(old, &t, 0)
                            }
                        } else {
                            env.insert(key, t);
                        }
                    }
                } else {
                    self.infer(p, actual, &vars, &mut env, 0);
                }
            }
            if lang == Lang::Kotlin
                && explicit.is_empty()
                && vars.len() > 1
                && let Some(v) = m.types.iter().find(|t| t.name == p && !t.bounds.is_empty())
            {
                for bound in &v.bounds {
                    let pattern = qual(bound);
                    if !pattern.contains('<') {
                        continue;
                    }
                    let caller = self
                        .w
                        .variable_bounds(self.f, at, actual)
                        .and_then(|b| b.into_iter().find(|ty| base(ty) == base(&pattern)));
                    if let Some(ty) = caller {
                        self.infer(&pattern, &ty, &vars, &mut env, 0);
                    }
                }
            }
            let expected = replace(p, &env);
            let nullable = m
                .params
                .get(index + skip)
                .and_then(|v| v.nullable)
                .or_else(|| {
                    (lang == Lang::Kotlin
                        && kind == Lang::Java
                        && (actual == "null" || types::nullable(actual))
                        && self.w.contract_flags(&member).non_null_api())
                    .then_some(false)
                })
                .or_else(|| {
                    (kind == Lang::Kotlin && member.source.is_some())
                        .then(|| m.args.get(index + skip).is_some_and(|s| types::nullable(s)))
                });
            if lang == Lang::Kotlin
                && nullable == Some(false)
                && !types::nullable(&expected)
                && !raw.get(index + skip).is_some_and(|s| types::nullable(s))
                && (actual == "null" || types::nullable(actual))
            {
                issue = Some(format!("{} requires a non-null {expected}", m.name));
            } else if lang == Lang::Scala
                && kind == Lang::Java
                && p.strip_suffix("[]").is_some_and(|t| vars.contains(&t))
                && actual
                    .strip_suffix("[]")
                    .is_some_and(|t| boxed(types::scala_value(t)) != types::scala_value(t))
            {
                // Java T[] erases to a reference array. Boxing each element
                // would change the identity and runtime type of the array.
                issue = Some(format!(
                    "{} expects a reference array, found {actual}",
                    m.name
                ));
            } else if arg.integer.is_some_and(|n| {
                if lang == Lang::Scala {
                    actual == "int"
                        && match expected.as_str() {
                            "byte" | "short" => fits(n, actual, &expected),
                            "char" => u16::try_from(n).is_ok(),
                            _ => false,
                        }
                } else {
                    fits(n, actual, &expected)
                }
            }) {
                cost += 2;
            } else if let Some(c) = self.w.convertible(self.f, at, actual, &expected, 0) {
                if !(lang == Lang::Kotlin
                    && kind == Lang::Kotlin
                    && unbox(actual) == unbox(&expected))
                {
                    cost += c;
                }
                precise &= c < 40;
            } else if scala
                && !vars.is_empty()
                && explicit.is_empty()
                && (1..=32).contains(&i)
                && i == index
                && arg.group == 0
                && !tail
                && issue.is_none()
                && let Some(proof) =
                    self.wider_arguments(at, &args[..i], &params, p, actual, &vars, &env)
            {
                env = proof;
                cost += 3;
            } else if lang == Lang::Scala && self.fresh_value(&arg.span, actual, &expected, 0) {
                cost += 2;
            } else if lang == Lang::Scala
                && self
                    .views(at, actual, Some(&expected), false)
                    .iter()
                    .any(|(_, _, ty)| {
                        if self.w.conversion(self.f, ty, &expected).is_some() {
                            return true;
                        }
                        if vars.is_empty() || base(ty) != base(&expected) {
                            return false;
                        }
                        let mut proof = env.clone();
                        self.infer(p, ty, &vars, &mut proof, 0);
                        if self.w.conversion(self.f, ty, &replace(p, &proof)).is_some() {
                            env = proof;
                            true
                        } else {
                            false
                        }
                    })
            {
                cost += 50;
            } else if expected.len() == 1
                && expected.starts_with(char::is_uppercase)
                && !vars.contains(&expected.as_str())
            {
                precise = false;
                cost += 40
            } else {
                issue = Some(format!(
                    "{} expects {expected}, found {actual}",
                    member.exposed(lang)
                ))
            }
        }
        if scala {
            for var in &m.types {
                if let Some(bound) = &var.lower {
                    let lower = replace(&qual(bound), &env);
                    let inferred = env.entry(var.name.clone()).or_insert_with(|| lower.clone());
                    // The result of getOrElse[B >: A] must accommodate both
                    // the supplied default and the Option's original value.
                    if *inferred == lower {
                        continue;
                    }
                    if self.w.conversion(self.f, inferred, &lower).is_some() {
                        if explicit.is_empty() {
                            *inferred = lower;
                        } else if self.w.conversion(self.f, &lower, inferred).is_none() {
                            issue =
                                Some(format!("{inferred} does not satisfy lower bound {lower}"));
                        }
                    } else if explicit.is_empty()
                        && self.w.contains(self.f, base(inferred))
                        && self.w.contains(self.f, base(&lower))
                        && self.w.conversion(self.f, &lower, inferred).is_none()
                    {
                        *inferred = self.join(inferred, &lower, 0);
                    }
                } else if args.is_empty()
                    && (m.name == "empty"
                        || m.params.iter().any(|p| p.passing == Passing::Repeated))
                {
                    env.entry(var.name.clone())
                        .or_insert_with(|| "scala.runtime.Nothing$".into());
                }
            }
        }
        for (i, provided) in seen.into_iter().enumerate() {
            if provided {
                continue;
            }
            let param = m.params.get(i + skip);
            if passing(i) == Passing::Repeated || varargs == Some(i) {
                cost += 64;
                continue;
            }
            if kind == lang && param.is_some_and(|p| p.optional) {
                cost += 2;
                continue;
            }
            if kind == Lang::Scala && lang == Lang::Scala && param.is_some_and(|p| p.implicit) {
                cost += 1;
                let ty = replace(&params[i], &env);
                if base(&ty) == "scala.collection.generic.CanBuildFrom"
                    && let Some(site) = site
                    && site.ty.ends_with("[]")
                    && let [_, element, to] = arguments(&ty).as_slice()
                    && vars.contains(to)
                {
                    env.insert((*to).into(), format!("{}[]", types::scala_value(element)));
                    continue;
                }
                if let Err(message) = self.implicit(at, &ty, &vars, &mut env) {
                    issue = Some(message)
                }
                continue;
            }
            issue.get_or_insert_with(|| {
                format!(
                    "{} expects {} arguments, found {}",
                    m.name,
                    params.len(),
                    args.len()
                )
            });
        }
        for key in deferred {
            if let Some(ty) = env.get(key) {
                env.insert(key.into(), replace(ty, &env));
            }
        }
        for p in &m.types {
            if let Some(t) = env.get(&p.name) {
                for b in &p.bounds {
                    let bound = replace(&qual(b), &env);
                    if lang == Lang::Kotlin
                        && kind == Lang::Kotlin
                        && types::nullable(t)
                        && !types::nullable(b)
                        || self.w.convertible(self.f, at, t, &bound, 0).is_none()
                    {
                        issue = Some(format!("{t} does not satisfy bound {bound}"))
                    }
                }
            }
        }
        // The input keeps the star projection. Reads of a captured type
        // variable have the declared upper bound, or Any? by default.
        let mut result = if ctor {
            m.owner.clone()
        } else {
            replace(&qual(result), &env)
        };
        if lang == Lang::Kotlin
            && kind == Lang::Java
            && !ctor
            && !result.contains(['<', '?'])
            && !vars.contains(&m.signature().1)
            && (result.contains('.') || result.starts_with(char::is_uppercase))
            && let Some(raw) = self.kotlin_raw(&result)
        {
            result = raw;
        }
        if lang != Lang::Java
            && result.starts_with('?')
            && let Some(bound) =
                types::captured_read(lang, m.signature().1, &m.types, &env, |_, b| qual(b))
        {
            result = bound;
        }
        if lang == Lang::Kotlin
            && result.ends_with("<?>")
            && let [key] = arguments(m.signature().1).as_slice()
            && env.get(*key).is_some_and(|t| t == "?")
            && let [param] = self.w.parameters(self.f, base(&result)).as_slice()
            && param.variance == 1
            && let Some(bound) = types::captured_read(lang, key, &m.types, &env, |_, b| qual(b))
        {
            result = format!("{}<{bound}>", base(&result));
        }
        if ctor && !class.is_empty() {
            let a = class
                .iter()
                .map(|p| {
                    env.get(&p.name).map_or(
                        if lang == Lang::Scala && args.is_empty() {
                            "scala.runtime.Nothing$"
                        } else {
                            "?"
                        },
                        String::as_str,
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            result = format!("{}<{a}>", m.owner)
        }
        if lang == Lang::Scala {
            if base(&result) == "scala.Array"
                && let [item] = arguments(&result).as_slice()
            {
                result = format!("{}[]", types::scala_value(item));
            }
            if args.is_empty()
                && explicit.is_empty()
                && !vars.is_empty()
                && result.contains("scala.runtime.Nothing$")
                && let Some(target) = self.target_type(at, true)
                && let Some(t) = self.empty_collection(&result, &target)
            {
                result = t
            }
            let item = result.trim_end_matches("[]");
            let unwrapped = types::scala_value(item);
            if item != unwrapped {
                result = format!("{unwrapped}{}", &result[item.len()..]);
            }
        } else if lang == Lang::Kotlin
            && (vars.contains(&m.signature().1)
                || m.owner == "kotlin.Array" && kind == Lang::Kotlin
                || m.owner == "java.util.Map$Entry"
                    && matches!(m.name.as_str(), "getKey" | "getValue"))
            && (!m.flags.contains(Flags::NULLABLE)
                || args.iter().any(|a| a.ty.as_deref() == Some(unbox(&result))))
        {
            result = unbox(&result).into();
        }
        if ctor && lang == Lang::Kotlin && m.owner.starts_with("kotlin.") {
            if m.owner == "kotlin.Array"
                && let Some(item) = arguments(&result).first()
            {
                result = format!("{}[]", boxed(item));
            } else {
                result = types::mapped(lang, &result).to_owned();
            }
        }
        if (kind == Lang::Kotlin && types::nullable(m.signature().1)
            || lang == Lang::Kotlin && m.flags.contains(Flags::NULLABLE))
            && !result.ends_with('?')
        {
            result.push('?')
        }
        // An ordinary member shadows an extension only on a receiver
        // it can consume. Prefer an applicable nullable extension over
        // the member of its non-null counterpart.
        if lang == Lang::Kotlin
            && site.is_some_and(|s| {
                types::nullable(&s.ty)
                    || overloaded
                        && m.owner == "kotlin.Any"
                        && m.name == "toString"
                        && (self.f.text.word(at.wrapping_sub(1)) == "?."
                            && s.ty.starts_with("java.lang.")
                            || !matches!(
                                self.f.refinement(at.saturating_sub(2)),
                                Some(crate::syntax::Fact::NonNull)
                            ) && self
                                .f
                                .type_variable(at, &s.ty)
                                .is_some_and(|p| p.bounds.iter().all(|b| types::nullable(b))))
            })
            && !m.accepts_nullable_receiver()
        {
            cost += 1000;
        }
        // For an invalid call still prefer a declaration of the right
        // arity. Its result keeps dependent expressions meaningful.
        if issue.is_some() {
            cost += 10000;
            if varargs.is_none() && params.len() != args.len() {
                cost += 256
            }
        }
        precise &= issue.is_none();
        let mut params: Vec<_> = params.iter().map(|p| replace(p, &env)).collect();
        if lang == Lang::Kotlin
            && let Some(recv) = &m.receiver
        {
            params.push(replace(&qual(recv), &env));
        }
        let mut member = member;
        if !env.is_empty() {
            member.m = member.m.instantiate(&env)
        }
        Choice {
            member,
            inferred: if result == "?" {
                env
            } else {
                Substitutions::new()
            },
            result,
            cost,
            params,
            issue,
            precise,
        }
    }
    fn at_least_as_bounded(&self, a: &Member, b: &Member) -> bool {
        if a.m.types.len() != b.m.types.len() {
            return true;
        }
        let qual = |m: &Member, ty: &String| {
            m.source
                .map_or_else(|| ty.clone(), |src| self.w.ty(src, ty))
        };
        a.m.types.iter().zip(&b.m.types).all(|(x, y)| {
            y.bounds.iter().all(|sup| {
                let sup = qual(b, sup);
                sup == "java.lang.Object"
                    || x.bounds
                        .iter()
                        .any(|sub| self.w.conversion(self.f, &qual(a, sub), &sup).is_some())
            })
        })
    }

    // A later argument can widen a type inferred from an earlier one.
    // Recheck the whole prefix, so an invariant parameter such as Cell[A]
    // still pins A, while List[A] allows a supertype of its elements.
    #[allow(clippy::too_many_arguments)]
    fn wider_arguments(
        &self,
        at: usize,
        prefix: &[Argument<'_>],
        params: &[String],
        p: &str,
        actual: &str,
        vars: &[&str],
        env: &Substitutions,
    ) -> Option<Substitutions> {
        let mut more = Substitutions::new();
        self.infer(p, actual, vars, &mut more, 0);
        if more.is_empty() {
            return None;
        }
        let mut proof = env.clone();
        proof.extend(more);
        let accepts = |a: &str, b: &str| {
            self.w
                .convertible(self.f, at, a, &replace(b, &proof), 0)
                .is_some_and(|n| n < 40)
        };
        if proof != *env
            && accepts(actual, p)
            && prefix.iter().zip(params).all(|(arg, ty)| {
                arg.name.is_none() && arg.ty.as_ref().is_some_and(|a| accepts(a, ty))
            })
        {
            Some(proof)
        } else {
            None
        }
    }
    /// A target type can determine the element type *during* construction.
    /// Once the same value has been bound to a variable its type is fixed.
    fn fresh_value(&self, r: &Range<usize>, actual: &str, expected: &str, depth: u8) -> bool {
        if depth >= 6 || r.len() < 3 || !actual.contains('<') || !expected.contains('<') {
            return false;
        }
        let f = self.f;
        let t = &f.text;
        let name = base(actual);
        let mut elements = None;
        let fresh = if name.starts_with("scala.Tuple") {
            (t.word(r.start) == "("
                && f.pair(r.start) == Some(r.end - 1)
                && f.arguments(r.start, false).is_some_and(|a| a.len() > 1))
                || f.operators
                    .iter()
                    .any(|(i, s)| s == r && t.word(*i) == "->")
        } else {
            t.word(r.end - 1) == ")"
                && f.pair(r.end - 1).is_some_and(|open| {
                    let ctor = t.word(open.wrapping_sub(1));
                    if open > r.start
                        && name.starts_with("scala.")
                        && simple(name) == ctor
                        && matches!(
                            ctor,
                            "Some"
                                | "Option"
                                | "Iterator"
                                | "List"
                                | "Seq"
                                | "Vector"
                                | "Set"
                                | "IndexedSeq"
                        )
                    {
                        elements = Some(open);
                        true
                    } else {
                        false
                    }
                })
        };
        if !fresh {
            return false;
        }
        let Some(value) = self.w.supertype(f, actual, base(expected)) else {
            return false;
        };
        let got = arguments(&value);
        let want = arguments(expected);
        !got.is_empty()
            && got.len() == want.len()
            && got.into_iter().zip(want).all(|(a, b)| {
                a == b
                    || (types::scala_value(a) != a || types::scala_value(b) != b)
                        && self.w.conversion(f, a, b).is_some_and(|n| n < 40)
                    // The expected element type can also trigger a view,
                    // e.g. Some(1L) where an Option[BigInt] is expected.
                    || self.views(r.start, types::scala_value(a), Some(b), false)
                        .iter().any(|(_, _, ty)| self.w.conversion(f, ty, b).is_some_and(|n| n < 40))
                    || elements
                        .and_then(|open| f.arguments(open, false))
                        .is_some_and(|args| {
                            !args.is_empty()
                                && args
                                    .iter()
                                    .all(|arg| self.fresh_value(arg, a, b, depth + 1))
                        })
            })
    }

    pub(super) fn implicit(
        &self,
        at: usize,
        ty: &str,
        vars: &[&str],
        env: &mut Substitutions,
    ) -> Result<(), String> {
        let params = arguments(ty);
        if base(ty) == "scala.Function1"
            && let [from, to] = params.as_slice()
        {
            // Implicit function evidence can be supplied by conformance
            // itself (Predef.$conforms), or by a collection conversion.
            let view = self.sequence_view(from, to);
            let actual = view.as_deref().unwrap_or(from);
            let mut proof = env.clone();
            self.infer(to, actual, vars, &mut proof, 0);
            if self
                .w
                .conversion(self.f, actual, &replace(to, &proof))
                .is_some()
            {
                *env = proof;
                return Ok(());
            }
        }
        if base(ty).ends_with("$less$colon$less")
            && let [from, to] = params.as_slice()
        {
            let from = if *from == "scala.runtime.Null$" {
                "null"
            } else {
                from
            };
            // For a collection of pairs, toMap requests evidence A <:< (K,V).
            // Infer the key and value before checking the subtype relation.
            let mut proof = env.clone();
            self.infer(to, from, vars, &mut proof, 0);
            if self
                .w
                .conversion(self.f, from, &replace(to, &proof))
                .is_some()
            {
                *env = proof;
                return Ok(());
            }
        }
        let found = self.implicit_count(at, ty, vars, env);
        let provided = matches!(
            simple(base(ty))
                .rsplit('$')
                .find(|s| !s.is_empty())
                .unwrap_or(""),
            "ClassTag" | "Manifest" | "TypeTag" | "DummyImplicit" | "ValueOf"
        ) || matches!(
            simple(base(ty)),
            "Ordering" | "Numeric" | "Integral" | "Fractional" | "Equiv"
        ) && arguments(ty).first().is_some_and(|s| {
            matches!(
                simple(s),
                "String"
                    | "Int"
                    | "Char"
                    | "Integer"
                    | "Long"
                    | "Double"
                    | "Float"
                    | "Short"
                    | "Character"
                    | "Byte"
                    | "Boolean"
            )
        });
        if found > 1 {
            Err(format!("Ambiguous implicit values for {ty}"))
        } else if found == 1 || provided {
            Ok(())
        } else {
            Err(format!("Missing implicit value of type {ty}"))
        }
    }
}
