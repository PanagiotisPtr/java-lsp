//! Interpret method postconditions without executing the method body.
use super::*;

/// A private helper may return null outright, or only in the null case
/// of a specific argument. Ignore returns in lambdas and local classes.
pub(super) fn inferred(f: &File) -> BTreeMap<usize, Option<usize>> {
    let t = &f.text;
    let mut out = BTreeMap::new();
    let Some(tree) = t.tree.get() else { return out };
    for m in f
        .methods
        .iter()
        .filter(|m| !m.field() && m.flags.contains(Flags::PRIVATE))
    {
        for i in m
            .body
            .clone()
            .filter(|&i| t.word(i) == "return" && t.word(i + 1) == "null" && t.word(i + 2) == ";")
        {
            let start = t.tokens[i].bytes().start;
            let mut node = tree
                .root_node()
                .named_descendant_for_byte_range(start, start + 6);
            let mut param = None;
            while let Some(n) = node {
                match n.kind() {
                    "lambda_expression" | "class_body" => break,
                    "method_declaration" => {
                        if t.index(n.start_byte()) == m.span.start {
                            out.entry(m.token)
                                .and_modify(|p| {
                                    if *p != param {
                                        *p = None
                                    }
                                })
                                .or_insert(param);
                        }
                        break;
                    }
                    "if_statement"
                        if n.child_by_field_name("consequence")
                            .is_some_and(|v| v.byte_range().contains(&start)) =>
                    {
                        if let Some(c) = n.child_by_field_name("condition") {
                            let j = t.index(c.start_byte()) + 1;
                            if t.word(j + 1) == "=="
                                && t.word(j + 2) == "null"
                                && t.word(j + 3) == ")"
                            {
                                param = f
                                    .binding(j)
                                    .and_then(|v| m.params.iter().position(|p| p.token == v.token));
                            }
                        }
                    }
                    _ => (),
                }
                node = n.parent();
            }
        }
    }
    out
}

fn spec<'a>(item: &'a Member<'_>) -> Option<&'a str> {
    let m = &item.m;
    if m.owner == "java.util.Objects" {
        return match m.name.as_str() {
            "requireNonNull" => Some(if m.args.len() == 1 {
                "null -> fail; _ -> param1"
            } else {
                "null,_ -> fail; _,_ -> param1"
            }),
            "requireNonNullElse" => Some("null,null -> fail; _,_ -> !null"),
            "requireNonNullElseGet" => Some("_,_ -> !null"),
            "isNull" => Some("null -> true; !null -> false"),
            "nonNull" => Some("null -> false; !null -> true"),
            _ => None,
        };
    }
    if let Some(text) = &m.contract {
        return Some(text);
    }
    let f = item.source?;
    let token = [
        "org.jetbrains.annotations.Contract",
        "org.springframework.lang.Contract",
    ]
    .iter()
    .find_map(|name| f.annotated(m.span.start..m.token, name))?;
    f.attribute(token, "value")
}

impl<'a> Inspect<'a> {
    pub(super) fn postcondition(
        &mut self,
        item: &Member<'a>,
        name: Node<'a>,
        args: &[(Node<'a>, State)],
        env: &mut Flow,
        result: &mut State,
    ) {
        let Some(spec) = spec(item) else { return };
        'clauses: for clause in spec.split(';').take(64) {
            let Some((inputs, out)) = clause.split_once("->") else {
                continue;
            };
            let mut possible = None;
            let mut tests = inputs.split(',').map(str::trim).filter(|s| !s.is_empty());
            for (arg, val) in args {
                let test = tests.next();
                let (yes, no) = match test {
                    Some("_") => continue,
                    Some("null") => (Null::Yes, Null::No),
                    Some("!null") => (Null::No, Null::Yes),
                    Some("true" | "false") => {
                        let needed = test == Some("true");
                        if let Some(known) = val.constant.or_else(|| match arg.kind() {
                            "true" => Some(true),
                            "false" => Some(false),
                            _ => None,
                        }) {
                            if known != needed {
                                continue 'clauses;
                            }
                        } else if possible
                            .replace((*arg, *val, Null::Unknown, Some(!needed)))
                            .is_some()
                        {
                            continue 'clauses;
                        }
                        continue;
                    }
                    _ => continue 'clauses,
                };
                if val.null == no {
                    continue 'clauses;
                }
                if val.null != yes && possible.replace((*arg, *val, no, None)).is_some() {
                    continue 'clauses;
                }
            }
            if tests.next().is_some() {
                continue;
            }
            let out = out.trim();
            // If all but one input matched, reaching a different outcome
            // excludes the remaining input. This also handles saved guards.
            if let Some((arg, v, excluded, predicate)) = possible {
                if let Some(truth) = predicate {
                    if out == "fail" {
                        self.assume(arg, truth, env, 0);
                    }
                } else if out == "fail" {
                    self.refine(arg, excluded, env)
                } else if matches!(out, "true" | "false")
                    && let Some(value) = v.value
                {
                    let mut g = result.guard.filter(|g| g.value == value).unwrap_or(Guard {
                        value,
                        yes: Null::Unknown,
                        no: Null::Unknown,
                    });
                    if out == "true" {
                        g.no = excluded
                    } else {
                        g.yes = excluded
                    }
                    result.guard = Some(g);
                } else if out == "null" && v.null.risk() {
                    result.null = Null::Maybe;
                }
                continue;
            }
            match out {
                "fail" => {
                    self.warn(
                        name.byte_range(),
                        "DataFlowIssue",
                        "This call always fails according to its method contract",
                        None,
                    );
                    env.done = true;
                }
                "null" => result.null = Null::Yes,
                "!null" | "new" | "this" => result.null = Null::No,
                "true" | "false" => result.constant = Some(out == "true"),
                s if s.starts_with("param") => {
                    if let Some((_, v)) = s[5..]
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| args.get(i.checked_sub(1)?))
                    {
                        *result = *v;
                        if item.m.owner == "java.util.Objects" {
                            result.null = Null::No
                        }
                    }
                }
                _ => (),
            }
            break;
        }
    }
}

impl<'a> Inspect<'a> {
    fn add_nonnull(&self, header: Range<usize>, ty: &str, title: &'static str) -> Option<Fix> {
        let t = &self.r.f.text;
        let mut start = header.start;
        let mut text = "@org.jetbrains.annotations.NotNull ";
        if ty.ends_with("[]") && self.type_use("org.jetbrains.annotations.NotNull") {
            // Annotate the outer array dimension, never the component type.
            start = header.end;
            while start >= header.start + 2 && t.word(start - 1) == "]" && t.word(start - 2) == "["
            {
                start -= 2;
            }
            if start == header.end {
                return None;
            }
            text = " @org.jetbrains.annotations.NotNull ";
        }
        let j = t.tokens.get(start)?.bytes().start;
        self.fix(j..j, title, text)
    }

    pub(super) fn signature(&mut self, m: &Method) {
        let w = self.r.w;
        let f = self.r.f;
        let t = &f.text;
        let scope = m.flags.scoped(self.defaults);
        let nonnull = m.flags.contains(Flags::NOT_NULL);
        if nonnull
            && scope.contains(Flags::NON_NULL_API)
            && let Some(at) = f.annotated(m.span.start..m.token, "org.springframework.lang.NonNull")
        {
            let mut j = at;
            while j >= 2 && t.word(j - 1) == "." {
                j -= 2
            }
            if let Some(span) = t.token_bytes(&(j.saturating_sub(1)..at + 1)) {
                self.warn(
                    span.clone(),
                    "NullableProblems",
                    "Non-null is already the package default",
                    self.fix(span, "Remove redundant nullability annotation", ""),
                );
            }
        }
        if !m.flags.contains(Flags::OVERRIDE)
            || m.flags
                .intersects(Flags::STATIC | Flags::PRIVATE | Flags::CTOR)
        {
            return;
        }

        let result = if m.flags.contains(Flags::NULLABLE) {
            Null::Maybe
        } else if nonnull || scope.non_null_api() {
            Null::No
        } else {
            Null::Unknown
        };
        let mut bad_parameters = BTreeSet::new();
        let mut missing = BTreeSet::new();
        let mut required = false;
        let annotations = "org.jetbrains.annotations.NotNull";
        let available = w.libraries(f).contains(annotations) || w.classes.contains_key(annotations);
        if m.name == "postVisitDirectory"
            && m.args.len() == 2
            && m.params.get(1).is_some_and(|p| p.nullable != Some(true))
            && w.supertype(f, &m.owner, "java.nio.file.FileVisitor")
                .is_some()
        {
            bad_parameters.insert(1);
        }
        if result != Null::No || !m.params.is_empty() {
            for ty in w.parents(f, &m.owner) {
                for parent in
                    w.select_members(f, m.token, &Site::instance(ty), true, false, Some(&m.name))
                {
                    let flags = w.contract_flags(&parent);
                    let (returns, inputs) = platform(&parent.m);
                    let returns = flags.contains(Flags::NOT_NULL)
                        || flags.non_null_api() && !flags.contains(Flags::NULLABLE)
                        || returns && (available || result == Null::Maybe);
                    if !returns
                        && !(available && !inputs.is_empty())
                        && !parent.m.params.iter().any(|p| p.nullable.is_some())
                    {
                        continue;
                    }
                    if !w.overrides(f, m, f, &parent) {
                        continue;
                    }
                    required |= returns;
                    if available {
                        missing.extend(inputs.iter().copied());
                    }
                    for (i, (a, b)) in m.params.iter().zip(&parent.m.params).enumerate() {
                        if b.nullable == Some(true) && a.nullable != Some(true) {
                            bad_parameters.insert(i);
                        } else if available && b.nullable == Some(false) {
                            missing.insert(i);
                        }
                    }
                }
            }
        }
        if required && result != Null::No && !primitive(&m.result) && m.result != "void" {
            self.warn(
                t.tokens[m.token].bytes(),
                "NullableProblems",
                "Overridden method promises a non-null result",
                if available && result == Null::Unknown {
                    self.add_nonnull(m.span.start..m.token, &m.result, "Add @NotNull to method")
                } else {
                    None
                },
            )
        }
        for i in missing {
            if let Some(p) = m.params.get(i)
                && !scope.non_null_api()
                && p.nullable.is_none()
                && !primitive(&m.args[i])
                && !bad_parameters.contains(&i)
            {
                let start = m.body.start + 1;
                // An immediate dereference documents the same precondition.
                if t.word(start) == "return"
                    && (start + 1..m.body.end)
                        .take_while(|&j| !matches!(t.word(j), "?" | "&&" | "||" | "->" | "{" | ";"))
                        .any(|j| {
                            t.word(j + 1) == "." && f.binding(j).is_some_and(|b| b.token == p.token)
                        })
                {
                    continue;
                }
                let at = t.tokens[p.token].bytes();
                let from = if i == 0 {
                    m.token + 1
                } else {
                    m.params[i - 1].token + 1
                };
                let start = (from..p.token)
                    .find(|j| t.word(*j) == if i == 0 { "(" } else { "," })
                    .map(|j| j + 1);
                let fix = start.and_then(|j| {
                    self.add_nonnull(j..p.token, &m.args[i], "Add @NotNull to parameter")
                });
                self.warn(
                    at,
                    "NullableProblems",
                    "Overridden parameter is annotated as non-null",
                    fix,
                );
            }
        }
        for i in bad_parameters {
            let p = &m.params[i];
            if p.nullable == Some(false) || scope.non_null_api() {
                self.warn(
                    t.tokens[p.token].bytes(),
                    "NullableProblems",
                    "Overridden method accepts null for this parameter",
                    None,
                );
            }
        }
    }
}

// Non-null result and parameter positions for JDK methods whose class
// files do not carry the contract. Called only on an inherited candidate.
fn platform(m: &Method) -> (bool, &'static [usize]) {
    match (m.owner.as_str(), m.name.as_str(), m.args.len()) {
        ("java.util.Map", "values" | "keySet" | "entrySet", 0)
        | (
            "java.lang.Iterable"
            | "java.util.Collection"
            | "java.util.AbstractCollection"
            | "java.util.Set",
            "iterator",
            0,
        )
        | ("java.lang.CharSequence", "toString", 0)
        | ("java.lang.CharSequence", "subSequence", 2)
        | ("java.lang.reflect.GenericArrayType", "getGenericComponentType", 0)
        | ("java.lang.reflect.ParameterizedType", "getActualTypeArguments" | "getRawType", 0)
        | ("java.lang.reflect.WildcardType", "getLowerBounds" | "getUpperBounds", 0) => (true, &[]),
        ("java.io.Reader", "read", 1 | 3)
        | ("java.io.Writer", "write", 1 | 3)
        | ("java.lang.Comparable", "compareTo", 1)
        | ("java.util.concurrent.ThreadFactory", "newThread", 1)
        | (
            "java.text.MessageFormat",
            "applyPattern" | "setFormats" | "setFormatsByArgumentIndex",
            1,
        ) => (false, &[0]),
        ("java.util.concurrent.Future", "get", 2) | ("java.text.Format", "parseObject", 2) => {
            (false, &[1])
        }
        ("java.text.Format", "format", 3) => (false, &[1, 2]),
        _ => (false, &[]),
    }
}
