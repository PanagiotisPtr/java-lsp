//! Source-level Scala 2 signatures complement the erased JVM descriptors.
//! Pickle entries are length delimited and referenced by index.
use super::{
    BinaryClass, Flags,
    metadata::{chunk, nat},
};
use crate::{
    syntax::{Origin, Param, Passing, simple},
    text::Lang,
    types,
};

pub(super) fn apply(
    mut bytes: &[u8],
    c: &mut BinaryClass,
    full: &str,
    libs: Option<&super::Libraries>,
) -> Option<()> {
    let major = nat(&mut bytes, true)?;
    let minor = nat(&mut bytes, true)?;
    if major != 5 {
        return None;
    }
    c.metadata = Some(format!("Scala 2 (pickle {major}.{minor})"));
    let count = nat(&mut bytes, true)?;
    if count > bytes.len() / 2 || count > 250_000 {
        return None;
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let (&tag, mut rest) = bytes.split_first()?;
        entries.push((tag, chunk(&mut rest, true)?));
        bytes = rest;
    }
    let entries = Entries {
        items: entries,
        legacy: libs.is_some_and(|libs| libs.contains("scala.collection.GenTraversableOnce")),
    };
    let symbol = |i: usize| {
        let (tag, mut info) = *entries.get(i)?;
        if !(4..=8).contains(&tag) {
            return None;
        }
        let name = std::str::from_utf8(entries.get(nat(&mut info, true)?)?.1).ok()?;
        let owner = nat(&mut info, true)?;
        let flags = nat(&mut info, true)?;
        let mut ty = nat(&mut info, true)?;
        let mut within = None;
        if (3..=10).contains(&entries.get(ty)?.0) {
            let mut symbol = entries[ty].1;
            within = nat(&mut symbol, true)
                .and_then(|i| entries.get(i))
                .and_then(|(_, data)| std::str::from_utf8(data).ok());
            ty = nat(&mut info, true)?
        }
        Some((name, owner, flags, ty, within))
    };
    let module = full.ends_with('$');
    let short = simple(full.trim_end_matches('$'));
    // An enclosing pickle can contain several identically named
    // objects. Match every owner component without splitting escaped
    // identifiers such as $colon$colon into separate path components.
    let owns = |mut i: usize| {
        let mut path = short;
        for _ in 0..32 {
            let Some((decl, parent, _, _, _)) = symbol(i) else {
                return false;
            };
            if decl == path {
                return !entries.get(parent).is_some_and(|(tag, _)| *tag == 6);
            }
            let Some(prefix) = path.strip_suffix(decl).and_then(|s| s.strip_suffix('$')) else {
                return false;
            };
            path = prefix;
            i = parent;
        }
        false
    };
    let mut macros = vec![];
    let mut overrides = vec![];
    let mut load_budget = 16;
    for (i, (tag, data)) in entries.iter().enumerate() {
        if *tag == 19 {
            let mut list = *data;
            if let Some(owner) = nat(&mut list, true)
                && let Some((_, _, flags, _, _)) = symbol(owner)
                && owns(owner)
                && (flags & 0x400 != 0) == module
            {
                parents(&entries, list, c);
            }
            continue;
        }
        if !matches!(*tag, 4 | 5 | 8) {
            continue;
        }
        let Some((name, owner, flags, mut ty, within)) = symbol(i) else {
            continue;
        };
        let Some((_, _, class_flags, _, _)) = symbol(owner) else {
            continue;
        };
        let object = class_flags & 0x400 != 0;
        if entries.get(owner)?.0 != 6 || module && !object || !owns(owner) {
            continue;
        }
        // ALIASsym declarations may be the only content of the mirror.
        // A POLYtpe precedes the result with its type-parameter list.
        if *tag == 5 {
            if !module && flags & 7 == 0 && within.is_none() {
                let mut params = vec![];
                if let Some(&(21, mut data)) = entries.get(ty) {
                    ty = nat(&mut data, true)?;
                    while !data.is_empty() {
                        params.push(symbol(nat(&mut data, true)?)?.0.to_owned())
                    }
                }
                if let Some(t) = render(&entries, ty, 0, &mut 256) {
                    let mut alias = super::scala_alias(full, name, t, params);
                    alias.flags.set(Flags::STATIC, object);
                    c.aliases.push(alias)
                }
            }
            continue;
        }
        if *tag == 4 {
            if let Some(t) = c.types.iter_mut().find(|t| t.name == name) {
                t.variance = match (flags >> 16) & 3 {
                    1 => 1,
                    2 => -1,
                    _ => 0,
                };
            }
            continue;
        }
        if flags & 512 == 0 {
            continue;
        }
        let mut group = 0;
        let mut empty = false;
        let mut args = vec![];
        let mut lower = vec![];
        let mut variables = vec![];
        for _ in 0..16 {
            let (kind, mut data) = *entries.get(ty)?;
            if !matches!(kind, 20..=22) {
                break;
            }
            ty = nat(&mut data, true)?;
            if kind != 21 {
                empty = data.is_empty()
            }
            while !data.is_empty() {
                let Some((p, _, bits, info, _)) = symbol(nat(&mut data, true)?) else {
                    break;
                };
                if kind == 21 {
                    variables.push(p);
                    if let Some(&(17, mut bounds)) = entries.get(info)
                        && let Some(bound) =
                            nat(&mut bounds, true).and_then(|i| reference(&entries, i))
                        && bound.0 != "Nothing"
                    {
                        lower.push((p, types::mapped(Lang::Scala, bound.0)));
                    }
                    continue;
                }
                let head = reference(&entries, info).map_or("", |t| t.0);
                let passing = match head {
                    "<repeated>" => Passing::Repeated,
                    "<byname>" => Passing::ByName,
                    _ if bits & (1 << 16) != 0 => Passing::ByName,
                    _ => Passing::Value,
                };
                args.push((
                    Param {
                        name: Some(p.into()),
                        group,
                        passing,
                        implicit: bits & 1 != 0,
                        optional: bits & (1 << 25) != 0,
                        ..Default::default()
                    },
                    info,
                ));
                if args.len() > 255 {
                    return None;
                }
            }
            if kind != 21 {
                group += 1;
            }
        }
        let mut candidates = c.members.iter().enumerate().filter(|(_, m)| {
            !m.field()
                && (m.name == name || name == "<init>" && m.flags.contains(Flags::CTOR))
                && m.args.len() == args.len()
                && m.static_() == (object && !module)
        });
        let Some((first, _)) = candidates.next() else {
            // Public def macros such as StringContext.s are erased entirely.
            // Expose the pickled signature to Scala only. Never run a macro.
            if flags & 0x8006 == 0x8000
                && within.is_none()
                && macros.len() < 256
                && let Some(result) = render(&entries, ty, 0, &mut 96)
                && let Some(parameters) = args
                    .iter()
                    .map(|(p, j)| {
                        if p.passing == Passing::Value {
                            return render(&entries, *j, 0, &mut 96);
                        }
                        let (_, mut nested) = reference(&entries, *j)?;
                        let t = render(&entries, nat(&mut nested, true)?, 1, &mut 96)?;
                        let owner = if p.passing == Passing::Repeated {
                            entries.mapped("Seq")
                        } else {
                            "scala.Function0"
                        };
                        Some(format!("{owner}<{t}>"))
                    })
                    .collect::<Option<Vec<_>>>()
            {
                let mut m = crate::syntax::Method {
                    owner: full.into(),
                    name: name.into(),
                    result,
                    args: parameters,
                    params: args.into_iter().map(|(p, _)| p).collect(),
                    types: variables
                        .into_iter()
                        .map(|name| crate::syntax::TypeParam {
                            name: name.into(),
                            ..Default::default()
                        })
                        .collect(),
                    token: usize::MAX,
                    flags: Flags::SCALA | Flags::PUBLIC,
                    ..Default::default()
                };
                m.flags.set(Flags::STATIC, object && !module);
                macros.push(m);
            }
            continue;
        };
        let overloads = std::iter::once((first, &c.members[first])).chain(candidates);
        let source_types = args.iter().map(|(p, info)| {
            let ty = render(&entries, *info, 0, &mut 96).or_else(|| {
                reference(&entries, *info).map(|(head, _)| entries.mapped(head).into())
            });
            (p.passing, ty)
        });
        let Some(index) = super::metadata::scala_overload(overloads, source_types, || {
            render(&entries, ty, 0, &mut 96)
        }) else {
            continue;
        };
        let m = &mut c.members[index];
        m.scala_declared = true;
        if let Some(qualifier) = within {
            m.within = crate::syntax::scala::within(&m.owner, qualifier);
            if m.within != 0 {
                m.flags |= Flags::QUALIFIED
            }
        }
        m.flags.set(Flags::EMPTY_CLAUSE, empty);
        m.params = args.iter().map(|(p, _)| p.clone()).collect();
        if flags & 1 != 0 {
            m.flags |= Flags::IMPLICIT;
        }
        if flags & (1 << 27) != 0 {
            m.origin = if name.ends_with("_$eq") {
                Origin::Setter
            } else {
                Origin::Getter
            };
            m.alias = Some(name.trim_end_matches("_$eq").into());
        }
        for (key, bound) in lower {
            if let Some(param) = m.types.iter_mut().find(|p| p.name == key) {
                param.lower = Some(bound.into());
            }
        }
        // An implicit conversion into a value class may erase its
        // wrapper and return its underlying field in the JVM descriptor.
        if m.flags.contains(Flags::IMPLICIT)
            && !m.args.is_empty()
            && m.params.iter().skip(1).all(|p| p.implicit)
            && let Some(ret) = render(&entries, ty, 0, &mut 96)
            && types::base(&ret) != m.result
            && libs.is_some_and(|libs| libs.contains(types::base(&ret)))
        {
            if m.types.is_empty() {
                m.types = variables
                    .iter()
                    .map(|name| crate::syntax::TypeParam {
                        name: (*name).into(),
                        ..Default::default()
                    })
                    .collect();
            }
            let mut parameters = m.signature().0.to_vec();
            if m.args[0] == m.result
                && let Some(input) = render(&entries, args[0].1, 0, &mut 96)
            {
                parameters[0] = input;
            }
            overrides.push((index, parameters, ret));
            continue;
        }
        let (raw, result) = m.signature();
        let mut refine = |i: usize, jvm: &str| {
            specialize(&entries, i, jvm, false, 0).or_else(|| {
                let libs = libs?;
                if !jvm.contains("java.lang.Object")
                    || reference(&entries, i)?.0 == simple(types::base(jvm))
                {
                    return None;
                }
                libs.alias_signature(
                    render(&entries, i, 0, &mut 96)?,
                    Some(jvm),
                    &mut load_budget,
                )
            })
        };
        let mut changed = None;
        for (j, ((_, info), v)) in args.iter().zip(raw).enumerate() {
            if let Some(t) = refine(*info, v) {
                changed.get_or_insert_with(|| raw.to_vec())[j] = t;
            }
        }
        let result = match *entries.get(ty)? {
            (13, data) if nat(&mut &*data, true) == Some(owner) => Some("this.type".into()),
            _ => refine(ty, result),
        };
        if changed.is_some() || result.is_some() {
            overrides.push((
                index,
                changed.unwrap_or_else(|| raw.to_vec()),
                result.unwrap_or_else(|| m.signature().1.into()),
            ));
        }
    }
    if !overrides.is_empty() || !macros.is_empty() {
        c.surface = c.members.clone();
        c.surface.extend(macros);
        for (i, args, ret) in overrides {
            c.surface[i].generic = Some((args, ret));
        }
    }
    Some(())
}

struct Entries<'a> {
    items: Vec<(u8, &'a [u8])>,
    legacy: bool,
}
impl<'a> std::ops::Deref for Entries<'a> {
    type Target = [(u8, &'a [u8])];
    fn deref(&self) -> &Self::Target {
        &self.items
    }
}
impl Entries<'_> {
    fn mapped<'s>(&self, name: &'s str) -> &'s str {
        // Unqualified Seq became immutable in Scala 2.13. Pickles
        // retain the package alias even inside parent type arguments.
        match name {
            "Seq" if self.legacy => "scala.collection.Seq",
            "IndexedSeq" if self.legacy => "scala.collection.IndexedSeq",
            _ => types::mapped(Lang::Scala, name),
        }
    }
}
fn reference<'a>(entries: &Entries<'a>, index: usize) -> Option<(&'a str, &'a [u8])> {
    let (id, data) = target(entries, index)?;
    let (_, mut sym) = *entries.get(id)?;
    let name = std::str::from_utf8(entries.get(nat(&mut sym, true)?)?.1).ok()?;
    Some((name, data))
}

fn target<'a>(entries: &Entries<'a>, mut i: usize) -> Option<(usize, &'a [u8])> {
    for _ in 0..8 {
        let (tag, mut data) = *entries.get(i)?;
        match tag {
            42 | 48 => i = nat(&mut data, true)?,
            16 => {
                nat(&mut data, true)?;
                return Some((nat(&mut data, true)?, data));
            }
            _ => return None,
        }
    }
    None
}

/// Source mixins can be absent from the JVM interface list. Restore them
/// in linearization order and keep the classfile parents for Java callers.
fn parents(entries: &Entries<'_>, mut list: &[u8], c: &mut BinaryClass) {
    let mut surface = Vec::new();
    let mut budget = 512;
    while !list.is_empty() {
        let Some(i) = nat(&mut list, true) else {
            return;
        };
        let Some(ty) = render(entries, i, 0, &mut budget) else {
            continue;
        };
        if !ty.contains('.') {
            continue;
        }
        surface.push(ty);
    }
    for p in &c.parents {
        // External pickle references do not distinguish a package
        // separator from a nested class. Prefer the JVM spelling when
        // the generic signatures otherwise agree.
        if p.contains('$')
            && let Some(alias) = surface.iter_mut().find(|t| **t == p.replace('$', "."))
        {
            alias.clone_from(p);
        } else if !surface.iter().any(|t| types::base(t) == types::base(p)) {
            surface.push(p.clone())
        }
    }
    if c.parents != surface {
        c.scala_parents = Some(surface)
    }
}

/// Decode a type where there is no corresponding Java generic argument,
/// for example CC[(A @uncheckedVariance, Int)]. Bound both depth and the
/// size of the expanded graph, including malformed cyclic references.
fn render(entries: &Entries<'_>, i: usize, depth: u8, budget: &mut usize) -> Option<String> {
    *budget = budget.checked_sub(1)?;
    if depth > 16 {
        return None;
    }
    if let Some(&(21, mut data)) = entries.get(i) {
        // POLYtpe in a parent argument is a type constructor, not a
        // method. Keep the formals for application at the use site.
        let body = render(entries, nat(&mut data, true)?, depth + 1, budget)?;
        let mut params = vec![];
        while !data.is_empty() {
            *budget = budget.checked_sub(1)?;
            let &(4, mut param) = entries.get(nat(&mut data, true)?)? else {
                return None;
            };
            let name = std::str::from_utf8(entries.get(nat(&mut param, true)?)?.1).ok()?;
            if name.len() > 256 || params.len() >= 32 {
                return None;
            }
            params.push(name);
        }
        return Some(format!("[{}] =>> {body}", params.join(", ")));
    }
    if let Some(&(18, mut list)) = entries.get(i) {
        // REFINEDtpe carries the synthetic class followed by its parents.
        nat(&mut list, true)?;
        let mut parents = Vec::new();
        let mut size = 0;
        while !list.is_empty() {
            let item = render(entries, nat(&mut list, true)?, depth + 1, budget)?;
            size += item.len() + 3;
            if size > 8192 {
                return None;
            }
            parents.push(item);
        }
        return (parents.len() > 1).then(|| parents.join(" & "));
    }
    let (mut symbol, mut children) = target(entries, i)?;
    let mut path = Vec::new();
    loop {
        let (tag, mut data) = *entries.get(symbol)?;
        if path.len() > 24 || !matches!(tag, 4..=7 | 9 | 10) {
            return None;
        }
        let part = std::str::from_utf8(entries.get(nat(&mut data, true)?)?.1).ok()?;
        if part.len() > 256 || part.starts_with('<') {
            return None;
        }
        path.push((part, tag));
        if tag == 4 || data.is_empty() {
            break;
        }
        symbol = nat(&mut data, true)?;
    }
    // Local classes share the outer pickle. Only class/module owners
    // introduce '$' in their JVM name. Packages and aliases keep dots.
    let mut name = String::new();
    let mut nested = false;
    for (part, tag) in path.into_iter().rev() {
        if !name.is_empty() {
            name.push(if nested && matches!(tag, 6 | 7) {
                '$'
            } else {
                '.'
            });
        }
        name.push_str(part);
        nested = matches!(tag, 6 | 7);
    }
    if name.starts_with("scala.package.") || name.starts_with("scala.Predef.") {
        let key = simple(&name);
        let mapped = entries.mapped(key);
        if mapped != key {
            name = mapped.into()
        }
    }
    let raw = entries.mapped(&name);
    let mut result = match raw {
        "scala.Nothing" => "scala.runtime.Nothing$",
        _ if depth != 0 => types::argument(Lang::Scala, raw),
        _ => raw,
    }
    .to_owned();
    if !children.is_empty() {
        result.push('<');
        while !children.is_empty() {
            let arg = render(entries, nat(&mut children, true)?, depth + 1, budget)?;
            if result.len() + arg.len() > 8192 {
                return None;
            }
            result.push_str(&arg);
            if !children.is_empty() {
                result.push_str(", ")
            }
        }
        result.push('>');
    }
    Some(result)
}

/// Refine only information lost to JVM erasure. Most named types are richer
/// in the classfile because aliases have already been expanded.
fn specialize(
    entries: &Entries<'_>,
    index: usize,
    jvm: &str,
    wrap: bool,
    depth: u8,
) -> Option<String> {
    if depth > 16 || jvm.len() > 8192 {
        return None;
    }
    if entries.get(index)?.0 == 18 {
        return render(entries, index, 0, &mut 96);
    }
    let (head, mut children) = reference(entries, index)?;
    if depth > 0 && head == "<byname>" && jvm.starts_with("scala.Function0<") {
        return Some(jvm.replacen("Function0", "$byname", 1));
    }
    // JVM erasure can lose both element arguments (Array[(T, Int)])
    // and a dimension (Array[Array[T]] erases to Object[]).
    if head == "Array"
        && let Some(element) = jvm.strip_suffix("[]")
    {
        let child = nat(&mut children, true)?;
        let ty = specialize(entries, child, element, false, depth + 1)?;
        return Some(format!("{ty}[]"));
    }
    if jvm == "java.lang.Object" {
        if head == "Array" {
            let (elem, _) = reference(entries, nat(&mut children, true)?)?;
            if entries.get(index)?.0 == 48 && elem.starts_with("_$") {
                return Some("?[]".into());
            }
            let ty = entries.mapped(elem);
            if ty != elem || elem.len() <= 3 && elem.starts_with(char::is_uppercase) {
                return Some(format!("{ty}[]"));
            }
        }
        let mapped = entries.mapped(head);
        if mapped != head && mapped != "java.lang.Object" {
            return Some(
                if wrap {
                    types::argument(Lang::Scala, mapped)
                } else {
                    mapped
                }
                .to_owned(),
            );
        }
    }
    if children.is_empty() {
        return None;
    }
    let arguments = types::arguments(jvm);
    if arguments.is_empty() && jvm == head {
        return render(entries, index, 0, &mut 96);
    }
    let mut updated = None;
    for (i, &arg) in arguments.iter().enumerate() {
        let child = nat(&mut children, true)?;
        if let Some(t) = specialize(entries, child, arg, true, depth + 1) {
            updated.get_or_insert_with(|| {
                arguments.iter().map(|s| s.to_string()).collect::<Vec<_>>()
            })[i] = t;
        }
    }
    Some(format!("{}<{}>", types::base(jvm), updated?.join(", ")))
}
