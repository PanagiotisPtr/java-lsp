//! Decode the source-language information absent from JVM descriptors.
//! Malformed or unknown optional metadata must not hide valid class members.
mod builtins;
use super::{BinaryClass, Flags, Method};
use crate::syntax::{Origin, Param, TypeParam};
pub(super) use builtins::fragment;

// JVM erasures indexed by StringTableTypes.Record.predefined_index.
#[rustfmt::skip]
const KOTLIN_JVM:&[&str]=&[
    "java.lang.Object","java.lang.Void","void","java.lang.Throwable","java.lang.Number",
    "byte","double","float","int","long","short","boolean","char",
    "java.lang.CharSequence","java.lang.String","java.lang.Comparable","java.lang.Enum","java.lang.Object[]",
    "byte[]","double[]","float[]","int[]","long[]","short[]","boolean[]","char[]",
    "java.lang.Cloneable","java.lang.annotation.Annotation",
    "java.lang.Iterable","java.lang.Iterable","java.util.Collection","java.util.Collection",
    "java.util.List","java.util.List","java.util.Set","java.util.Set","java.util.Map","java.util.Map",
    "java.util.Map$Entry","java.util.Map$Entry","java.util.Iterator","java.util.Iterator",
    "java.util.ListIterator","java.util.ListIterator",
];

#[derive(Default)]
pub(super) struct Metadata {
    pub kind: u32,
    pub version: Vec<u32>,
    pub data: String,
    pub strings: Vec<String>,
    pub tasty: bool,
    pub contract: Option<std::sync::Arc<str>>,
}

fn unpack(text: &str) -> Vec<u8> {
    let (mut value, mut bits) = (0u16, 0);
    let mut result = Vec::with_capacity(text.len());
    for c in text.chars() {
        value |= ((c as u16).wrapping_sub(1) & 127) << bits;
        bits += 7;
        if bits >= 8 {
            result.push(value as u8);
            value >>= 8;
            bits -= 8;
        }
    }
    result
}

/// Match source parameters to an erased JVM overload. A full package match
/// outranks a simple name so java.util.Map and scala.collection.Map can
/// carry different default arguments. Leave ties untouched.
pub(super) fn scala_overload<'a>(
    mut methods: impl Iterator<Item = (usize, &'a Method)>,
    params: impl Iterator<Item = (crate::syntax::Passing, Option<String>)>,
    result: impl FnOnce() -> Option<String>,
) -> Option<usize> {
    use crate::{
        syntax::{Passing, simple},
        types::base,
    };
    let (first, m) = methods.next()?;
    let Some(next) = methods.next() else {
        return Some(first);
    };
    let params: Vec<_> = params.collect();
    let result = result();
    let mut best = None;
    let mut score = 0;
    for (index, m) in [(first, m), next].into_iter().chain(methods) {
        let mut rank = 1;
        for ((passing, ty), jvm) in params.iter().zip(&m.args) {
            let Some(name) = ty.as_deref().map(base) else {
                continue;
            };
            let head = simple(name);
            let ok = match passing {
                Passing::Repeated => simple(jvm) == "Seq",
                Passing::ByName => simple(jvm) == "Function0",
                Passing::Value => {
                    head == simple(jvm)
                        || simple(jvm)
                            .rsplit_once('$')
                            .is_some_and(|(_, nested)| nested == head)
                        || head == "Array" && jvm.ends_with("[]")
                }
            };
            if ok {
                rank += 2 + usize::from(name == jvm);
            } else if jvm != "java.lang.Object" {
                rank = 0;
                break;
            }
        }
        // An erased trait forwarder can share the entire parameter
        // descriptor of a declaration with a more specific result.
        if rank > 0 {
            rank = 2 * rank
                + usize::from(
                    result
                        .as_deref()
                        .is_some_and(|ty| simple(base(ty)) == simple(&m.result)),
                );
        }
        if rank >= score {
            best = (rank > score).then_some(index);
            score = rank;
        }
    }
    best
}

impl Metadata {
    pub fn apply(self, c: &mut BinaryClass, owner: &str) {
        let flags = if self.kind != 0 || !self.version.is_empty() {
            if let Some(version) = self.version.first() {
                c.metadata = Some(format!(
                    "Kotlin {version}.{}",
                    self.version.get(1).copied().unwrap_or(0)
                ));
            }
            self.kotlin(c, owner);
            // Kotlin marks reified functions synthetic. Expose only methods
            // confirmed by the metadata, and only on the Kotlin surface.
            if c.members.iter().any(|m| m.flags.contains(Flags::SYNTHETIC)) {
                if c.surface.is_empty()
                    && c.members
                        .iter()
                        .any(|m| m.flags.contains(Flags::SYNTHETIC | Flags::INLINE_ONLY))
                {
                    c.surface.clone_from(&c.members);
                }
                c.surface.retain(|m| {
                    !m.flags.contains(Flags::SYNTHETIC) || m.flags.contains(Flags::INLINE_ONLY)
                });
                c.members.retain(|m| !m.flags.contains(Flags::SYNTHETIC));
            }
            Flags::KOTLIN
        } else if self.tasty || c.source.as_deref().is_some_and(|s| s.ends_with(".scala")) {
            scala_defaults(c);
            if self.tasty {
                c.metadata = Some("Scala 3".into());
            } else if !self.data.is_empty() {
                c.pickle = Some(unpack(&self.data));
            }
            Flags::SCALA
        } else {
            return;
        };
        for m in c.members.iter_mut().chain(&mut c.surface) {
            m.flags |= flags
        }
        c.flags |= flags;
    }

    fn kotlin(&self, c: &mut BinaryClass, owner: &str) -> Option<()> {
        let buf = if let Some(data) = self.data.strip_prefix('\0') {
            data.chars().map(|c| c as u8).collect()
        } else {
            unpack(self.data.trim_start_matches('\u{ffff}'))
        };
        let mut bytes = buf.as_slice();
        // JVM metadata omits descriptors that can be reconstructed from
        // classifiers. Expand the standard classifier table only up to the
        // actual number of strings, even for malformed run lengths.
        let mut classes = vec![];
        for record in Proto(chunk(&mut bytes, false)?).nodes(1) {
            let item = record
                .num(2)
                .filter(|&i| i < KOTLIN_JVM.len())
                .map(|i| i as u8);
            let count = record
                .num(1)
                .unwrap_or(1)
                .min(self.strings.len() - classes.len());
            classes.resize(classes.len() + count, item);
        }
        let mut methods =
            std::collections::HashMap::<String, std::collections::HashMap<usize, Vec<usize>>>::new(
            );
        for (i, m) in c.members.iter().enumerate().filter(|(_, m)| !m.field()) {
            let name = if m.flags.contains(Flags::CTOR) {
                "<init>"
            } else {
                &m.name
            };
            methods
                .entry(name.into())
                .or_default()
                .entry(m.args.len())
                .or_default()
                .push(i);
        }
        let msg = Proto(bytes);
        let string = |i| self.strings.get(i).map(String::as_str);
        let types = Classifiers {
            classes: &classes,
            strings: &self.strings,
            qualified: &[],
            table: vec![],
        };
        let (func, prop) = if self.kind == 1 {
            let flags = msg.num(1).unwrap_or(6);
            if flags & (1 << 14) != 0 {
                c.flags |= Flags::FUN_INTERFACE;
            }
            if flags & (1 << 10) != 0 {
                c.flags |= Flags::DATA
            }
            match (flags >> 6) & 7 {
                5 => c.flags |= Flags::OBJECT,
                6 => c.flags |= Flags::OBJECT | Flags::COMPANION,
                _ => (),
            }
            for p in msg.nodes(5) {
                if let Some(name) = p.num(2).and_then(string)
                    && let Some(t) = c.types.iter_mut().find(|t| t.name == name)
                {
                    p.bounds(t);
                    t.variance = match p.num(4) {
                        Some(0) => -1,
                        Some(1) => 1,
                        _ => 0,
                    };
                }
            }
            (9, 10)
        } else {
            c.flags |= Flags::FACADE;
            for a in msg.nodes(5) {
                if let Some(alias) = types.alias(a, owner) {
                    c.aliases.push(alias);
                }
            }
            (3, 4)
        };
        // Overloaded JVM methods can even differ only in their result type.
        // Kotlin omits a descriptor when it follows from the source types.
        let find = |members: &[Method],
                    name: &str,
                    arity: usize,
                    signature: Option<Proto>,
                    inferred: &dyn Fn() -> Option<Vec<String>>| {
            let indices = methods.get(name)?.get(&arity)?;
            if let [only] = indices[..] {
                return Some(only);
            }
            let descriptor = signature
                .and_then(|s| s.num(2))
                .and_then(string)
                .and_then(super::descriptor);
            let result = descriptor.as_ref().map(|p| p.1.as_str());
            let fallback;
            let args = if let Some((args, _)) = &descriptor {
                args
            } else {
                fallback = inferred()?;
                &fallback
            };
            indices.iter().copied().find(|&i| {
                &members[i].args == args && result.is_none_or(|r| r == members[i].result)
            })
        };
        let mut overrides = vec![];
        for f in msg
            .nodes(func)
            .chain(msg.nodes(8).filter(|_| self.kind == 1))
        {
            let ctor = f.num(2).is_none();
            let name = if ctor {
                "<init>"
            } else {
                let Some(s) = f.num(2).and_then(string) else {
                    continue;
                };
                s
            };
            let signature = f.node(100);
            let jvm_name = signature
                .and_then(|s| s.num(1))
                .and_then(string)
                .unwrap_or(name);
            let receiver = f.node(5).is_some() || f.num(8).is_some();
            let params: Vec<_> = f.nodes(if ctor { 2 } else { 6 }).collect();
            let contexts: Vec<_> = if ctor { vec![] } else { f.nodes(13).collect() };
            let prefix = contexts.len() + usize::from(receiver);
            let arity = params.len() + prefix;
            let Some(index) = find(&c.members, jvm_name, arity, signature, &|| {
                contexts
                    .iter()
                    .filter_map(|v| v.node(3))
                    .chain(f.node(5))
                    .chain(params.iter().filter_map(|v| v.node(3)))
                    .map(|t| types.class(t))
                    .collect()
            }) else {
                continue;
            };
            let m = &mut c.members[index];
            if (f.num(if ctor { 1 } else { 9 }).unwrap_or(6) >> 1) & 7 != 3 {
                m.flags.remove(Flags::INLINE_ONLY);
            } else if m.flags.contains(Flags::SYNTHETIC) {
                m.flags |= Flags::INLINE_ONLY;
            }
            if !ctor {
                m.flags |= f.operator_flags();
            }
            // The JVM encodes both unconstrained T and T : Any with
            // an Object bound. Only the former admits nullable arguments.
            for (p, t) in f.nodes(4).zip(&mut m.types) {
                if p.num(2).and_then(string) == Some(&t.name) {
                    p.bounds(t);
                }
            }
            if name != jvm_name {
                m.alias = Some(name.into())
            }
            m.kotlin.result_mutable = f.node(3).and_then(|t| types.mutable(t));
            if receiver {
                if let Some(t) = f.node(5) {
                    m.kotlin.receiver_mutable = types.mutable(t);
                    m.kotlin.array_out = types.predefined(t) == Some(17)
                        && t.node(2).is_some_and(|a| a.num(1) == Some(1));
                }
                m.receiver = m.signature().0.get(contexts.len()).cloned();
                if f.node(5).is_some_and(|t| t.num(3) == Some(1))
                    && let Some(ty) = &mut m.receiver
                {
                    ty.push('?');
                }
            }
            // The JVM erases inline value classes to their underlying
            // types. Keep their source names for Kotlin overload selection.
            let erased = |t: Proto| {
                types.class(t).is_some_and(|s| {
                    s != "java.lang.Object"
                        && s != "java.lang.Void"
                        && value_class(&s, "java.lang.Object")
                })
            };
            let nullable_items = f.node(3).is_some_and(|t| t.nullable_items(0));
            if nullable_items
                || name != jvm_name && jvm_name.contains('-')
                || m.receiver.as_deref() == Some("java.lang.Object")
                    && f.node(5).is_some_and(erased)
                || m.signature().1 == "java.lang.Object" && f.node(3).is_some_and(erased)
                || m.signature().1 == "java.lang.Void"
            {
                let ids = msg
                    .nodes(5)
                    .filter(|_| self.kind == 1)
                    .chain(f.nodes(4))
                    .filter_map(|p| Some((p.num(1)?, string(p.num(2)?)?.into())))
                    .collect::<Vec<_>>();
                let original = |t: Proto, jvm: &str| {
                    types
                        .expand(t, &ids, &mut 128, 0)
                        .filter(|s| value_class(s, jvm))
                };
                let (args, ret) = m.signature();
                let mut args = args.to_vec();
                let ret = ret.to_owned();
                for (i, t) in contexts
                    .iter()
                    .filter_map(|p| p.node(3))
                    .chain(f.node(5))
                    .chain(params.iter().filter_map(|p| p.node(3)))
                    .enumerate()
                {
                    if let Some(arg) = args.get_mut(i)
                        && let Some(k) = original(t, arg)
                    {
                        *arg = k;
                        if receiver && i == contexts.len() {
                            m.receiver = Some(arg.clone())
                        }
                    }
                }
                let ret = f
                    .node(3)
                    .and_then(|t| {
                        if nullable_items {
                            types.expand(t, &ids, &mut 128, 0)
                        } else {
                            original(t, &ret)
                        }
                    })
                    .unwrap_or(ret);
                overrides.push((index, args, ret));
            }
            m.params.resize(arity, Param::default());
            for (p, value) in m.params.iter_mut().zip(contexts) {
                p.name = value.num(2).and_then(string).map(str::to_owned);
                p.implicit = true;
                p.nullable = value.node(3).map(|t| t.num(3) == Some(1));
            }
            for (p, value) in m.params.iter_mut().skip(prefix).zip(params) {
                p.name = value.num(2).and_then(string).map(str::to_owned);
                p.extension = value.node(3).is_some_and(|t| {
                    t.nodes(100).any(|a| {
                        a.num(1).and_then(string).is_some_and(|s| {
                            matches!(
                                s,
                                "Lkotlin/ExtensionFunctionType;" | "kotlin/ExtensionFunctionType"
                            )
                        })
                    })
                });
                p.optional = value.num(1).unwrap_or(0) & 2 != 0;
                if value.node(4).is_some() || value.num(6).is_some() {
                    p.passing = crate::syntax::Passing::Repeated;
                }
                p.nullable = value.node(3).map(|t| t.num(3) == Some(1));
            }
            if f.node(3).is_some_and(|t| t.num(3) == Some(1)) {
                m.flags |= Flags::NULLABLE
            }
        }
        for p in msg.nodes(prop) {
            let Some(name) = p.num(2).and_then(string) else {
                continue;
            };
            let Some(signature) = p.node(100) else {
                continue;
            };
            for (id, kind) in [(3, Origin::Getter), (4, Origin::Setter)] {
                let Some(sig) = signature.node(id) else {
                    continue;
                };
                let Some(jvm) = sig.num(1).and_then(string) else {
                    continue;
                };
                let receiver = p.node(5);
                let arity = usize::from(receiver.is_some()) + id - 3;
                let Some(index) = find(&c.members, jvm, arity, Some(sig), &|| {
                    receiver
                        .into_iter()
                        .chain(p.node(3).filter(|_| id == 4))
                        .map(|t| types.class(t))
                        .collect()
                }) else {
                    continue;
                };
                let m = &mut c.members[index];
                m.alias = Some(name.into());
                m.origin = kind;
                m.kotlin.result_mutable = p.node(3).and_then(|t| types.mutable(t));
                if let Some(recv) = receiver {
                    m.kotlin.receiver_mutable = types.mutable(recv);
                    m.receiver = m.signature().0.first().cloned();
                    if recv.num(3) == Some(1)
                        && let Some(ty) = &mut m.receiver
                    {
                        ty.push('?')
                    }
                }
                if kind == Origin::Getter && p.node(3).is_some_and(|t| t.num(3) == Some(1)) {
                    m.flags |= Flags::NULLABLE;
                }
            }
        }
        if !overrides.is_empty() {
            c.surface = c.members.clone();
            for (i, args, ret) in overrides {
                c.surface[i].generic = Some((args, ret))
            }
        }
        Some(())
    }
}

fn value_class(ty: &str, jvm: &str) -> bool {
    ty != jvm
        && ty.contains('.')
        && !ty.starts_with("kotlin.jvm.functions.")
        && !jvm.contains('<')
        && !matches!(ty, "kotlin.Array" | "kotlin.Unit")
}

struct Classifiers<'a> {
    classes: &'a [Option<u8>],
    strings: &'a [String],
    qualified: &'a [String],
    table: Vec<Proto<'a>>,
}
impl Classifiers<'_> {
    fn predefined(&self, ty: Proto) -> Option<u8> {
        *self.classes.get(ty.num(6)?)?
    }
    fn mutable(&self, ty: Proto) -> Option<bool> {
        // The JVM metadata table alternates read-only and mutable
        // Kotlin collection classifiers starting at Iterable.
        self.predefined(ty)
            .filter(|i| (28..=43).contains(i))
            .map(|i| i % 2 == 1)
    }
    fn class(&self, ty: Proto) -> Option<String> {
        let key = ty.num(6)?;
        if !self.qualified.is_empty() {
            return Some(builtins::jvm(self.qualified.get(key)?));
        }
        if let Some(i) = self.predefined(ty) {
            return Some(KOTLIN_JVM[usize::from(i)].to_owned());
        }
        let name = self.strings.get(key)?;
        let name = name
            .strip_prefix('L')
            .and_then(|n| n.strip_suffix(';'))
            .unwrap_or(name);
        (!name.is_empty()).then(|| builtins::jvm(&name.replace('/', ".")))
    }
    fn alias(&self, a: Proto, owner: &str) -> Option<Method> {
        if (a.num(1).unwrap_or(6) >> 1) & 7 != 3 {
            return None;
        }
        let name = self.strings.get(a.num(2)?)?.clone();
        let mut ids = Vec::new();
        let mut types = Vec::new();
        for p in a.nodes(3) {
            let key = self.strings.get(p.num(2)?)?.clone();
            ids.push((p.num(1)?, key.clone()));
            types.push(crate::syntax::TypeParam {
                name: key,
                ..Default::default()
            })
        }
        let result = self.expand(a.node(6)?, &ids, &mut 256, 0)?;
        Some(Method {
            name,
            result,
            owner: owner.into(),
            types,
            flags: Flags::KOTLIN | Flags::TYPE_ALIAS | Flags::STATIC | Flags::PUBLIC | Flags::FIELD,
            ..Default::default()
        })
    }
    fn expand(
        &self,
        ty: Proto,
        ids: &[(usize, String)],
        budget: &mut usize,
        depth: u8,
    ) -> Option<String> {
        *budget = budget.checked_sub(1)?;
        if depth >= 24 {
            return None;
        }
        let mut s = if let Some(id) = ty.num(7) {
            ids.iter().find(|(i, _)| *i == id)?.1.clone()
        } else if let Some(name) = ty.num(9) {
            self.strings.get(name)?.clone()
        } else if self.predefined(ty) == Some(1) {
            // The predefined classifier is Kotlin's bottom type. An
            // explicit reference to java.lang.Void has its own string.
            "kotlin.Nothing".into()
        } else {
            self.class(ty)?
        };
        let mut args = vec![];
        for arg in ty.nodes(2) {
            let mode = arg.num(1).unwrap_or(2);
            if mode == 3 {
                args.push("?".into());
                continue;
            }
            let inner = arg
                .node(2)
                .or_else(|| self.table.get(arg.num(3)?).copied())?;
            let t = self.expand(inner, ids, budget, depth + 1)?;
            let prefix = match mode {
                0 => "? super ",
                1 => "? extends ",
                _ => "",
            };
            args.push(format!("{prefix}{}", crate::types::boxed(&t)));
        }
        if !args.is_empty() {
            if s == "java.lang.Object[]" && args.len() == 1 {
                s = format!("{}[]", args[0].trim_start_matches("? extends "))
            } else {
                s.push('<');
                s.push_str(&args.join(", "));
                s.push('>')
            }
        }
        if ty.num(3) == Some(1) {
            if depth > 0 && crate::types::boxed(&s) != s {
                s = crate::types::boxed(&s).into()
            }
            s.push('?')
        }
        Some(s)
    }
}

// Protobuf uses little-endian varints. Scala 2 pickles use big-endian groups.
pub(super) fn nat(data: &mut &[u8], big: bool) -> Option<usize> {
    let mut value = 0;
    for shift in (0..usize::BITS).step_by(7) {
        let (&b, rest) = data.split_first()?;
        *data = rest;
        let part = (b & 127) as usize;
        value = if big {
            (value << 7) | part
        } else {
            value | (part << shift)
        };
        if b & 128 == 0 {
            return Some(value);
        }
    }
    None
}
pub(super) fn chunk<'a>(data: &mut &'a [u8], big: bool) -> Option<&'a [u8]> {
    let n = nat(data, big)?;
    let (head, tail) = data.split_at_checked(n)?;
    *data = tail;
    Some(head)
}

#[derive(Clone, Copy)]
struct Proto<'a>(&'a [u8]);
impl<'a> Proto<'a> {
    fn operator_flags(self) -> Flags {
        let bits = self.num(9).unwrap_or(6);
        let mut flags = Flags::empty();
        flags.set(Flags::OPERATOR, bits & (1 << 8) != 0);
        flags.set(Flags::INFIX, bits & (1 << 9) != 0);
        flags
    }
    fn nullable_items(self, depth: usize) -> bool {
        depth < 16
            && self
                .nodes(2)
                .filter_map(|a| a.node(2))
                .any(|t| t.num(3) == Some(1) || t.nullable_items(depth + 1))
    }
    fn fields(self) -> impl Iterator<Item = (usize, usize, Option<Self>)> {
        let mut data = self.0;
        std::iter::from_fn(move || {
            let id = nat(&mut data, false)?;
            let mut num = 0;
            let block = match id & 7 {
                0 => {
                    num = nat(&mut data, false)?;
                    None
                }
                1 => {
                    data = data.get(8..)?;
                    None
                }
                2 => Some(Self(chunk(&mut data, false)?)),
                5 => {
                    data = data.get(4..)?;
                    None
                }
                _ => return None,
            };
            Some((id >> 3, num, block))
        })
    }
    fn bounds(self, param: &mut TypeParam) {
        if self.node(6).is_some() {
            return;
        }
        if self.node(5).is_none() && param.bounds == ["java.lang.Object"] {
            param.bounds.clear();
        }
        for (b, bound) in self.nodes(5).zip(&mut param.bounds) {
            if b.num(3) == Some(1) {
                bound.push('?');
            }
        }
    }

    fn num(self, key: usize) -> Option<usize> {
        self.fields()
            .find_map(|(k, n, b)| (k == key && b.is_none()).then_some(n))
    }
    fn nodes(self, key: usize) -> impl Iterator<Item = Self> {
        self.fields()
            .filter_map(move |(k, _, b)| if k == key { b } else { None })
    }
    fn node(self, key: usize) -> Option<Self> {
        self.nodes(key).next()
    }
}

// Scala 3 can place HASDEFAULT on the method as a whole. A generated
// getter identifies the parameter, including in an overloaded method set.
fn scala_defaults(class: &mut BinaryClass) {
    for index in 0..class.members.len() {
        let m = &class.members[index];
        let Some((name, n)) = m.name.rsplit_once("$default$") else {
            continue;
        };
        let Some(i) = n.parse::<usize>().ok().and_then(|n| n.checked_sub(1)) else {
            continue;
        };
        let mut candidates = class
            .members
            .iter()
            .enumerate()
            .filter(|(_, f)| f.name == name && f.args.get(i) == Some(&m.result));
        if let Some((j, _)) = candidates.next()
            && candidates.next().is_none()
        {
            let f = &mut class.members[j];
            f.params.resize(f.args.len(), Param::default());
            f.params[i].optional = true;
        }
    }
}

// Kotlin JVM PackageParts short_class_name entries in META-INF/*.kotlin_module.
// Keep only class names, and defer function signatures until package lookup.
pub(super) fn facades(bytes: &[u8], out: &mut Vec<String>) -> Option<()> {
    let count = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    if !(2..=16).contains(&count) {
        return None;
    }
    let major = u32::from_be_bytes(bytes.get(4..8)?.try_into().ok()?);
    let minor = u32::from_be_bytes(bytes.get(8..12)?.try_into().ok()?);
    let header = 4 + count * 4 + if (major, minor) >= (1, 4) { 4 } else { 0 };
    for group in Proto(bytes.get(header..)?).nodes(1) {
        let Some(pkg) = group.node(1).and_then(|b| std::str::from_utf8(b.0).ok()) else {
            continue;
        };
        if pkg.len() > 1024 {
            continue;
        }
        for entry in group.nodes(2) {
            let name = std::str::from_utf8(entry.0).ok()?;
            if !name.is_empty() && name.len() < 1024 && out.len() < 16384 {
                out.push(crate::syntax::qualified(pkg, name))
            }
        }
    }
    Some(())
}
