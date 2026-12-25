//! Shared operations on JVM source signatures. Preserve type arguments until
//! erasure is required for dispatch, including variance in Kotlin and Scala.
use crate::{
    syntax::{Method, TypeParam},
    text::{Lang, ident},
};
use std::collections::BTreeMap;

pub type Substitutions = BTreeMap<String, String>;

/// A bare question mark is an unknown type or wildcard, never evidence of nullability.
pub fn nullable(ty: &str) -> bool {
    ty.len() > 1 && ty.ends_with('?') && (!ty.contains("->") || arrow(ty).is_none())
}

/// Rewrite type paths, preserving generic delimiters, array suffixes and varargs.
pub fn map_names(ty: &str, mut lookup: impl FnMut(&str, &mut String)) -> String {
    let mut result = String::with_capacity(ty.len());
    let mut start = 0;
    for (i, c) in ty.char_indices().chain([(ty.len(), '\0')]) {
        if ident(c) || c == '.' {
            continue;
        }
        let token = &ty[start..i];
        let word = token.trim_end_matches('.');
        if word.contains('.') {
            lookup(word, &mut result)
        } else {
            result.push_str(word)
        }
        result.push_str(&token[word.len()..]);
        if c != '\0' {
            result.push(c)
        }
        start = i + c.len_utf8();
    }
    result
}

pub fn base(ty: &str) -> &str {
    let name = ty.trim().trim_end_matches(['?', '!']);
    let name = match name.as_bytes().first() {
        Some(b'?' | b'o' | b'i' | b'_') => {
            ["? extends ", "? super ", "out ", "in ", "_ <: ", "_ >: "]
                .iter()
                .find_map(|s| name.strip_prefix(s))
                .unwrap_or(name)
        }
        _ => name,
    };
    open(name).map_or(name, |n| name[..n].trim_end())
}
#[inline]
fn open(name: &str) -> Option<usize> {
    name.as_bytes()
        .iter()
        .position(|&b| matches!(b, b'<' | b'['))
}

pub fn arguments(ty: &str) -> Vec<&str> {
    generic_parts(ty).0
}
/// Return any nested member type following the closing bracket.
pub fn generic_parts(ty: &str) -> (Vec<&str>, &str) {
    let Some(open) = open(ty) else {
        return (vec![], "");
    };
    let mut args = Vec::new();
    let mut start = open + 1;
    let mut nested = 0usize;
    // All delimiters are ASCII. Only slice at their byte positions.
    for (n, &ch) in ty.as_bytes()[start..].iter().enumerate() {
        let i = n + open + 1;
        if ch == b'>' && (matches!(ty.as_bytes()[i - 1], b'-' | b'=') || ty[..i].ends_with("=>"))
            || matches!(ch, b'<' | b'>') && ty.as_bytes().get(i + 1) == Some(&b':')
        {
            continue;
        }
        if nested == 0 && matches!(ch, b',' | b'>' | b']') {
            if start < i {
                args.push(ty[start..i].trim())
            }
            if ch != b',' {
                return (args, &ty[i + 1..]);
            }
            start = i + 1;
        } else if matches!(ch, b'<' | b'[' | b'(') {
            nested += 1
        } else if matches!(ch, b'>' | b']' | b')') {
            nested = nested.saturating_sub(1)
        }
    }
    (args, "")
}
/// Store a nested JVM class with the same argument order as the
/// source resolver. Outer[A].Inner[B] captures A after its own B.
pub fn nested_instance(ty: &str) -> Option<String> {
    if !ty.contains(">.") {
        return None;
    }
    let (outer, tail) = generic_parts(ty);
    let name = tail.strip_prefix('.')?;
    let (mut inner, rest) = generic_parts(name);
    inner.extend(outer);
    Some(format!(
        "{}${}<{}>{rest}",
        base(ty),
        base(name),
        inner.join(", ")
    ))
}

/// Commas in a function argument or tuple type belong to the innermost list.
pub fn components(params: &str) -> Vec<&str> {
    let mut depth = 0usize;
    let mut args = vec![];
    let mut start = 0;
    for (j, ch) in params.char_indices().chain([(params.len(), ',')]) {
        match ch {
            ',' if depth == 0 => {
                if start < j {
                    let p = params[start..j].trim();
                    let named = p
                        .split_once(':')
                        .filter(|(name, _)| name.trim().chars().all(ident));
                    args.push(named.map_or(p, |(_, ty)| ty.trim()));
                }
                start = j + 1;
            }
            '<' | '>' if params.as_bytes().get(j + 1) == Some(&b':') => (),
            '(' | '[' | '<' => depth += 1,
            '>' if params[..j].ends_with(['-', '=']) || params[..j].ends_with("=>") => (),
            ')' | ']' | '>' => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    args
}
pub fn receiver_function(ty: &str) -> bool {
    ty.split_once(".(").is_some_and(|(p, rest)| {
        !p.trim_start_matches('(').contains(['(', ')']) && rest.contains("->")
    })
}

/// Split at the outermost arrow. The receiver of an extension function
/// type is the first JVM argument. By-name parameters have no inputs.
pub fn function(ty: &str) -> Option<(Vec<&str>, &str)> {
    if !ty.contains('>') || !ty.contains("=>") && !ty.contains("->") {
        return None;
    }
    let mut ty = ty;
    // Unwrap a nullable function like ((Int) -> String)?. A nullable
    // return type such as (Int) -> String? belongs to the result.
    for _ in 0..8 {
        ty = ty.strip_prefix("suspend ").unwrap_or(ty).trim_start();
        if let Some(signature) = arrow(ty) {
            return Some(signature);
        }
        ty = ty
            .strip_prefix('(')?
            .trim_end_matches('?')
            .strip_suffix(')')?
            .trim();
        if components(ty).len() != 1 {
            return None;
        }
    }
    None
}

fn arrow(ty: &str) -> Option<(Vec<&str>, &str)> {
    let mut depth = 0usize;
    for (i, c) in ty.char_indices() {
        match c {
            '<' | '>' if ty.as_bytes().get(i + 1) == Some(&b':') => (),
            '(' | '[' | '<' => depth += 1,
            '>' if ty[..i].ends_with("=>")
                || ty[i..].starts_with(">>") && ty[..i].ends_with('=') => {}
            '>' if ty[..i].ends_with(['-', '=']) => {
                if depth != 0 {
                    continue;
                }
                let params = ty[..i - 1].trim();
                let result = ty[i + 1..].trim();
                let mut args = vec![];
                let params = if let Some(s) = params.strip_prefix("context(") {
                    let mut n = 0usize;
                    let close = s.find(|c| match c {
                        '(' => {
                            n += 1;
                            false
                        }
                        ')' if n == 0 => true,
                        ')' => {
                            n -= 1;
                            false
                        }
                        _ => false,
                    })?;
                    args.extend(components(&s[..close]));
                    s[close + 1..].trim_start()
                } else {
                    params
                };
                let params = if let Some((receiver, rest)) =
                    params.split_once(".(").filter(|(r, _)| !r.contains('('))
                {
                    args.push(receiver.trim());
                    &params[params.len() - rest.len() - 1..]
                } else {
                    params
                };
                if let Some(params) = params.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                    args.extend(components(params));
                } else if !params.is_empty() {
                    args.push(params);
                }
                return Some((args, result));
            }
            ')' | ']' | '>' => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    None
}
pub fn bind(params: &[TypeParam], actual: &str) -> Substitutions {
    if params.is_empty() {
        return Substitutions::new();
    }
    params
        .iter()
        .zip(arguments(actual))
        .map(|(p, a)| (p.name.clone(), a.into()))
        .collect()
}
pub fn replace(ty: &str, env: &Substitutions) -> String {
    substitute(ty, env, 0)
}
fn substitute(ty: &str, env: &Substitutions, depth: u8) -> String {
    if depth >= 16 {
        return "?".into();
    }
    if env.is_empty() {
        return ty.into();
    }
    if let Some(exact) = env.get(ty) {
        return exact.clone();
    }
    if ty.contains("] =>> ") {
        // A type lambda introduces a lexical scope. Its formals may
        // shadow class parameters but its body can still use free ones.
        if ty.starts_with('[')
            && let Some((head, body)) = ty.split_once("] =>> ")
        {
            let mut scoped = env.clone();
            for key in head[1..].split(',') {
                scoped.remove(key.trim());
            }
            return format!("{head}] =>> {}", substitute(body, &scoped, depth + 1));
        }
        let (args, tail) = generic_parts(ty);
        if !args.is_empty() && args.len() <= 64 && tail.is_empty() {
            let name = substitute(base(ty), env, depth + 1);
            let applied = args
                .into_iter()
                .map(|arg| substitute(arg, env, depth + 1))
                .collect::<Vec<_>>();
            return format!("{name}<{}>", applied.join(", "));
        }
    }
    let mut s = String::with_capacity(ty.len());
    let mut start = 0;
    for (end, c) in ty.char_indices().chain([(ty.len(), '\0')]) {
        if end < start || ident(c) {
            continue;
        }
        let word = &ty[start..end];
        if start > 0 && ty.as_bytes()[start - 1] == b'.'
            || c == '.' && !ty[end + 1..].starts_with('(')
        {
            s.push_str(word)
        } else if let Some(value) = env.get(word) {
            // Apply a higher-kinded argument such as [K,V] =>> View[(K,V)]
            // before substituting the enclosing method's own parameters.
            if matches!(c, '<' | '[')
                && let Some((params, body)) =
                    value.strip_prefix('[').and_then(|v| v.split_once("] =>> "))
            {
                let (args, tail) = generic_parts(&ty[end..]);
                if args.len() != params.split(',').count() || args.len() > 32 {
                    return "?".into();
                }
                let actual = params
                    .split(',')
                    .zip(args)
                    .map(|(key, arg)| (key.trim().into(), substitute(arg, env, depth + 1)))
                    .collect();
                s.push_str(&substitute(body, &actual, depth + 1));
                start = ty.len() - tail.len();
                continue;
            }
            s.push_str(value)
        } else {
            s.push_str(word)
        }
        if depth > 0 && s.len() > 16384 {
            return "?".into();
        }
        if end != ty.len() && !(c == '?' && s.ends_with('?')) {
            s.push(c)
        }
        start = end + c.len_utf8();
    }
    s
}
/// A read of a projected variable uses its upper bound. Follow dependent
/// bounds (A : B) without recursing on cycles in a malformed declaration.
pub fn captured_read(
    lang: Lang,
    raw: &str,
    params: &[TypeParam],
    env: &Substitutions,
    qualify: impl Fn(&TypeParam, &str) -> String,
) -> Option<String> {
    let mut key = raw.trim_end_matches('?');
    for _ in 0..params.len().min(12) {
        let p = params.iter().find(|p| p.name == key)?;
        let value = env.get(key)?;
        let mut upper = if let Some(t) = value.strip_prefix("? extends ") {
            t.strip_suffix(" & Any")
                .or_else(|| t.strip_suffix(" & java.lang.Object"))
                .unwrap_or(t)
                .to_owned()
        } else if value == "?" {
            let Some(bound) = p.bounds.first() else {
                return Some(
                    if lang == Lang::Scala {
                        "java.lang.Object"
                    } else {
                        "java.lang.Object?"
                    }
                    .into(),
                );
            };
            if env.get(bound).is_some_and(|s| s == "?") {
                key = bound;
                continue;
            }
            replace(&qualify(p, bound), env)
        } else {
            return None;
        };
        if nullable(raw) && !nullable(&upper) {
            upper.push('?');
        }
        return Some(upper);
    }
    None
}

pub fn erase(ty: &str) -> String {
    let mut result = base(ty).to_owned();
    for _ in 0..(ty.len() - ty.trim_end_matches("[]").len()) / 2 {
        result.push_str("[]")
    }
    result
}
impl Method {
    pub fn signature(&self) -> (&[String], &str) {
        self.generic
            .as_ref()
            .map_or((&self.args, &self.result), |(a, r)| (a, r))
    }
    pub fn instantiate(&self, env: &Substitutions) -> Self {
        let mut m = self.clone();
        if env.is_empty() {
            return m;
        }
        let (args, ret) = self.signature();
        for t in &mut m.types {
            if let Some(lower) = &mut t.lower {
                *lower = replace(lower, env);
            }
            for b in &mut t.bounds {
                *b = replace(b, env);
            }
        }
        for exception in &mut m.throws {
            *exception = replace(exception, env);
        }
        m.generic = Some((
            args.iter().map(|t| replace(t, env)).collect(),
            replace(ret, env),
        ));
        m
    }
    pub fn specialize(&self, env: &Substitutions) -> Self {
        if self.types.iter().any(|p| env.contains_key(&p.name)) {
            let mut env = env.clone();
            for p in &self.types {
                env.remove(&p.name);
            }
            self.instantiate(&env)
        } else {
            self.instantiate(env)
        }
    }
    // Java method type variables are local to the overload. T can mean
    // Number in one declaration and CharSequence in its neighbor.
    pub fn erased_arg(&self, ty: &str) -> String {
        let mut result = erase(ty);
        for _ in 0..self.types.len().min(64) {
            let name = result.trim_end_matches("[]");
            let Some(param) = self.types.iter().find(|p| p.name == name) else {
                break;
            };
            let bound = param.bounds.first().map_or("java.lang.Object", |s| base(s));
            result.replace_range(..name.len(), bound);
        }
        result
    }

    pub fn dispatch_key(&self, lang: Lang, erase_arg: impl Fn(&str) -> String) -> u64 {
        let (args, _) = self.signature();
        let erased: Vec<_> = args.iter().map(|t| erase_arg(t)).collect();
        // Scala exposes a public val and its accessor as one selection.
        crate::cache::hash((&self.name, lang != Lang::Scala && self.field(), erased))
    }
}

#[test]
fn function_types() {
    assert_eq!(
        function("((Int) -> String)?"),
        Some((vec!["Int"], "String"))
    );
    assert_eq!(function("(String) -> Int?"), Some((vec!["String"], "Int?")));
    assert_eq!(
        function("((String) -> Int) -> ((Int) -> Long)?"),
        Some((vec!["(String) -> Int"], "((Int) -> Long)?"))
    );
    assert_eq!(function("(String, Int => Int)"), None);
    assert_eq!(
        function("(List[_ <: T], F[_ >: A]) => R"),
        Some((vec!["List[_ <: T]", "F[_ >: A]"], "R"))
    );
    assert_eq!(arguments("F[_ <: T, _ >: A]"), ["_ <: T", "_ >: A"]);
    assert_eq!(
        function("context(A, B) X.(Int) -> R"),
        Some((vec!["A", "B", "X", "Int"], "R"))
    );
    assert_eq!(
        function("context(List<A>) () -> R"),
        Some((vec!["List<A>"], "R"))
    );
    assert!(!nullable("(T) -> R?"));
    assert!(nullable("((T) -> R?)?"));
}

#[test]
fn higher_kinded_substitutions_keep_bound_variables() {
    let owner = "Holder<X, [X, Y] =>> View<Pair<X, Pair<Y, Z>>>>";
    let args = Substitutions::from([("X".into(), "int".into()), ("Z".into(), "float".into())]);
    let specialized = replace(owner, &args);
    assert_eq!(
        specialized,
        "Holder<int, [X, Y] =>> View<Pair<X, Pair<Y, float>>>>"
    );
    let ctor = arguments(&specialized)[1];
    let env = Substitutions::from([
        ("F".into(), ctor.into()),
        ("A".into(), "java.lang.String".into()),
    ]);
    assert_eq!(
        replace("Option<F<A, B>>", &env),
        "Option<View<Pair<java.lang.String, Pair<B, float>>>>"
    );
    assert_eq!(replace("F<A>", &env), "?");
    assert_eq!(
        replace("F<A, F<B, C>>", &env),
        "View<Pair<java.lang.String, Pair<View<Pair<B, Pair<C, float>>>, float>>>"
    );
}

#[test]
fn nested_substitution_and_erasure() {
    let ty = "java.util.Map<T, java.util.List<? extends T[]>>[]";
    assert_eq!(base(ty), "java.util.Map");
    assert_eq!(arguments(ty), ["T", "java.util.List<? extends T[]>"]);
    assert_eq!(arguments("Map[K, List[V]]"), ["K", "List[V]"]);
    let env = Substitutions::from([("T".into(), "java.lang.Long".into())]);
    assert_eq!(
        replace(ty, &env),
        "java.util.Map<java.lang.Long, java.util.List<? extends java.lang.Long[]>>[]"
    );
    assert_eq!(erase(ty), "java.util.Map[]");
    assert_eq!(
        jvm_generics("Map<?, List<? extends T?[]>?>"),
        "Map<?, List<? extends T[]>>"
    );
    assert_eq!(replace("lib.T<T>", &env), "lib.T<java.lang.Long>");
}

/// A top-level Scala union or intersection. Operators in a nested type
/// argument belong to that argument.
pub fn compound(ty: &str) -> Option<(&str, char, &str)> {
    if !ty.contains(['|', '&']) && !ty.contains("with") {
        return None;
    }
    let mut depth = 0usize;
    let mut op = None;
    for (i, c) in ty.char_indices() {
        match c {
            '<' | '>' if ty.as_bytes().get(i + 1) == Some(&b':') => (),
            '(' | '[' | '<' => depth += 1,
            '>' if ty[..i].ends_with(['-', '=']) || ty[..i].ends_with("=>") => (),
            ')' | ']' | '>' => depth = depth.saturating_sub(1),
            'w' if depth == 0
                && ty[..i].ends_with(char::is_whitespace)
                && ty[i..]
                    .strip_prefix("with")
                    .is_some_and(|s| s.starts_with(char::is_whitespace)) =>
            {
                op = Some((ty[..i].trim(), '&', ty[i + 4..].trim()));
            }
            '&' | '|' if depth == 0 && i != 0 && i + 1 < ty.len() => {
                op = Some((ty[..i].trim(), c, ty[i + 1..].trim()));
                if c == '|' {
                    break;
                }
            }
            _ => (),
        }
    }
    op
}

/// Scala distinguishes Seq[Int] from Seq[java.lang.Integer]. An
/// unboxed Scala value type occupies an Object slot only at the JVM boundary.
pub fn argument(lang: Lang, ty: &str) -> &str {
    if lang == Lang::Kotlin && ty == "void" {
        return "kotlin.Unit";
    }
    if lang != Lang::Scala {
        return boxed(ty);
    }
    match ty {
        "void" => "scala.runtime.BoxedUnit",
        "int" => "scala.Int",
        "char" => "scala.Char",
        "boolean" => "scala.Boolean",
        "short" => "scala.Short",
        "byte" => "scala.Byte",
        "float" => "scala.Float",
        "long" => "scala.Long",
        "double" => "scala.Double",
        _ => boxed(ty),
    }
}
pub fn scala_value(ty: &str) -> &str {
    if ty == "scala.runtime.BoxedUnit" {
        return "void";
    }
    if ty.starts_with("scala.") {
        let v = mapped(Lang::Scala, ty);
        if boxed(v) != v {
            return v;
        }
    }
    ty
}
pub fn jvm_generics(ty: &str) -> std::borrow::Cow<'_, str> {
    if !ty.contains('?') && (!ty.contains("scala.") || !ty.contains('<')) {
        return std::borrow::Cow::Borrowed(ty);
    }
    let mut result = String::new();
    let mut start = 0;
    for (i, c) in ty.char_indices().chain([(ty.len(), '\0')]) {
        if ident(c) || c == '.' {
            continue;
        }
        let t = &ty[start..i];
        result.push_str(if t == "scala.$byname" {
            "scala.Function0"
        } else if t != "scala.runtime.BoxedUnit" && scala_value(t) != t {
            "java.lang.Object"
        } else {
            t
        });
        // Keep Java wildcards and strip Kotlin's nullable suffix.
        if i != ty.len() && !(c == '?' && (!t.is_empty() || ty[..i].ends_with(['>', ']']))) {
            result.push(c);
        }
        start = i + c.len_utf8();
    }
    std::borrow::Cow::Owned(result)
}

pub fn boxed(ty: &str) -> &str {
    match ty {
        "int" => "java.lang.Integer",
        "boolean" => "java.lang.Boolean",
        "long" => "java.lang.Long",
        "double" => "java.lang.Double",
        "float" => "java.lang.Float",
        "char" => "java.lang.Character",
        "short" => "java.lang.Short",
        "byte" => "java.lang.Byte",
        "void" => "java.lang.Void",
        _ => ty,
    }
}
/// Reading keys, values or entries from an out-projected Kotlin map
/// yields the upper bound. Keep the projections on the map for writes.
pub fn map_parts(ty: &str) -> Option<(&str, &str)> {
    let args = arguments(ty);
    let [key, value] = args.as_slice() else {
        return None;
    };
    Some((
        key.trim_start_matches("? extends "),
        // V in read-only Map<K, out V> is covariant.
        if *value == "?" {
            "java.lang.Object?"
        } else {
            value.trim_start_matches("? extends ")
        },
    ))
}
/// Read-only Map.Entry is covariant in both components.
pub fn kotlin_entry(ty: &str) -> Option<String> {
    let (k, v) = map_parts(ty)?;
    let k = if k == "?" { "java.lang.Object?" } else { k };
    Some(format!("java.util.Map$Entry<{k}, {v}>"))
}

pub fn kotlin_primitive(name: &str) -> Option<&'static str> {
    Some(match name {
        "int" => "kotlin.Int",
        "boolean" => "kotlin.Boolean",
        "long" => "kotlin.Long",
        "double" => "kotlin.Double",
        "float" => "kotlin.Float",
        "char" => "kotlin.Char",
        "short" => "kotlin.Short",
        "byte" => "kotlin.Byte",
        _ => return None,
    })
}
/// Kotlin maps both views to the same JVM interface. Java declarations
/// have a platform type and accept either view at the interop boundary.
pub fn mutability(ty: &str) -> Option<bool> {
    let raw = base(ty);
    let name = raw.strip_prefix("kotlin.collections.").unwrap_or(raw);
    matches!(
        name.trim_start_matches("Mutable"),
        "Map"
            | "List"
            | "Set"
            | "Collection"
            | "Iterable"
            | "Iterator"
            | "ListIterator"
            | "Map.Entry"
            | "Map.MutableEntry"
    )
    .then(|| name.starts_with("Mutable"))
}

pub fn kotlin_function(name: &str) -> Option<String> {
    let n = name
        .strip_prefix("kotlin.")
        .unwrap_or(name)
        .strip_prefix("Function")?;
    let n = n.parse::<u8>().ok()?;
    Some(if n > 22 {
        "kotlin.jvm.functions.FunctionN".into()
    } else {
        format!("kotlin.jvm.functions.Function{n}")
    })
}

pub fn mapped(lang: Lang, name: &str) -> &str {
    match (lang, name) {
        (Lang::Java, _) => name,
        (Lang::Kotlin, "BooleanArray" | "kotlin.BooleanArray") => "boolean[]",
        (Lang::Kotlin, "ByteArray" | "kotlin.ByteArray") => "byte[]",
        (Lang::Kotlin, "ShortArray" | "kotlin.ShortArray") => "short[]",
        (Lang::Kotlin, "IntArray" | "kotlin.IntArray") => "int[]",
        (Lang::Kotlin, "LongArray" | "kotlin.LongArray") => "long[]",
        (Lang::Kotlin, "FloatArray" | "kotlin.FloatArray") => "float[]",
        (Lang::Kotlin, "DoubleArray" | "kotlin.DoubleArray") => "double[]",
        (Lang::Kotlin, "CharArray" | "kotlin.CharArray") => "char[]",
        (_, "Int" | "kotlin.Int" | "scala.Int") => "int",
        (_, "Boolean" | "kotlin.Boolean" | "scala.Boolean") => "boolean",
        (_, "Short" | "kotlin.Short" | "scala.Short") => "short",
        (_, "Long" | "kotlin.Long" | "scala.Long") => "long",
        (_, "Char" | "kotlin.Char" | "scala.Char") => "char",
        (_, "Byte" | "kotlin.Byte" | "scala.Byte") => "byte",
        (_, "Double" | "kotlin.Double" | "scala.Double") => "double",
        (_, "Float" | "kotlin.Float" | "scala.Float") => "float",
        (_, "Unit" | "kotlin.Unit" | "scala.Unit") => "void",
        (_, "Any" | "AnyRef" | "kotlin.Any" | "scala.Any" | "scala.AnyRef") => "java.lang.Object",
        (_, "String" | "kotlin.String" | "scala.Predef.String") => "java.lang.String",
        (
            Lang::Kotlin,
            "Map.Entry"
            | "MutableMap.MutableEntry"
            | "kotlin.collections.Map.Entry"
            | "kotlin.collections.MutableMap.MutableEntry",
        ) => "java.util.Map$Entry",
        (Lang::Kotlin, "Annotation" | "kotlin.Annotation") => "java.lang.annotation.Annotation",
        (Lang::Kotlin, "Comparable" | "kotlin.Comparable") => "java.lang.Comparable",
        (Lang::Kotlin, "CharSequence" | "kotlin.CharSequence") => "java.lang.CharSequence",
        (Lang::Kotlin, "Throwable" | "kotlin.Throwable") => "java.lang.Throwable",
        (Lang::Kotlin, "Number" | "kotlin.Number") => "java.lang.Number",
        (Lang::Kotlin, "Enum" | "kotlin.Enum") => "java.lang.Enum",
        (
            Lang::Kotlin,
            "Iterator"
            | "MutableIterator"
            | "kotlin.collections.Iterator"
            | "kotlin.collections.MutableIterator",
        ) => "java.util.Iterator",
        (
            Lang::Kotlin,
            "ListIterator"
            | "MutableListIterator"
            | "kotlin.collections.ListIterator"
            | "kotlin.collections.MutableListIterator",
        ) => "java.util.ListIterator",
        (
            Lang::Kotlin,
            "Iterable"
            | "MutableIterable"
            | "kotlin.collections.Iterable"
            | "kotlin.collections.MutableIterable",
        ) => "java.lang.Iterable",
        (
            Lang::Kotlin,
            "List" | "MutableList" | "kotlin.collections.List" | "kotlin.collections.MutableList",
        ) => "java.util.List",
        (
            Lang::Kotlin,
            "Set" | "MutableSet" | "kotlin.collections.Set" | "kotlin.collections.MutableSet",
        ) => "java.util.Set",
        (
            Lang::Kotlin,
            "Map" | "MutableMap" | "kotlin.collections.Map" | "kotlin.collections.MutableMap",
        ) => "java.util.Map",
        (
            Lang::Kotlin,
            "Collection"
            | "MutableCollection"
            | "kotlin.collections.Collection"
            | "kotlin.collections.MutableCollection",
        ) => "java.util.Collection",
        (Lang::Scala, "Serializable") => "java.io.Serializable",
        (Lang::Scala, "NoSuchElementException") => "java.util.NoSuchElementException",
        (Lang::Scala, "Manifest") => "scala.reflect.Manifest",
        (Lang::Scala, "Left") => "scala.util.Left",
        (Lang::Scala, "Right") => "scala.util.Right",
        (Lang::Scala, "BigDecimal") => "scala.math.BigDecimal",
        (Lang::Scala, "BigInt") => "scala.math.BigInt",
        (Lang::Scala, "Integral") => "scala.math.Integral",
        (Lang::Scala, "Fractional") => "scala.math.Fractional",
        (Lang::Scala, "Ordered") => "scala.math.Ordered",
        (Lang::Scala, "PartialOrdering") => "scala.math.PartialOrdering",
        (Lang::Scala, "Ordering") => "scala.math.Ordering",
        (Lang::Scala, "Numeric") => "scala.math.Numeric",
        (Lang::Scala, "Equiv") => "scala.math.Equiv",
        (Lang::Scala, "Iterator") => "scala.collection.Iterator",
        (Lang::Scala, "TraversableOnce") => "scala.collection.TraversableOnce",
        (Lang::Scala, "IterableOnce") => "scala.collection.IterableOnce",
        (Lang::Scala, "Iterable") => "scala.collection.Iterable",
        (Lang::Scala, "BufferedIterator") => "scala.collection.BufferedIterator",
        (Lang::Scala, "StringBuilder") => "scala.collection.mutable.StringBuilder",
        (Lang::Scala, "Seq") => "scala.collection.immutable.Seq",
        (Lang::Scala, "IndexedSeq") => "scala.collection.immutable.IndexedSeq",
        (Lang::Scala, "Set") => "scala.collection.immutable.Set",
        (Lang::Scala, "Map") => "scala.collection.immutable.Map",
        (Lang::Scala, "Stream") => "scala.collection.immutable.Stream",
        (Lang::Scala, "LazyList") => "scala.collection.immutable.LazyList",
        (Lang::Scala, "Vector") => "scala.collection.immutable.Vector",
        (Lang::Scala, "Range") => "scala.collection.immutable.Range",
        (Lang::Scala, "Nil") => "scala.collection.immutable.Nil",
        (Lang::Scala, "List") => "scala.collection.immutable.List",
        (Lang::Scala, "Option" | "Some" | "Either") => match name {
            "Some" => "scala.Some",
            "Either" => "scala.util.Either",
            _ => "scala.Option",
        },
        _ => name,
    }
}
