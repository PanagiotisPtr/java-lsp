//! Kotlin's compiler-provided members don't have corresponding .class files.
//! The JVM standard library distributes their PackageFragment in a separate
//! protobuf resource. Keep it out of the Java and Scala class paths.
use super::{BinaryClass, Classifiers, Flags, Method, Param, Proto};
use crate::{
    syntax::{TypeParam, simple},
    text::Lang,
    types,
};
use std::{collections::HashMap, sync::Arc};

pub(super) fn jvm(name: &str) -> String {
    if name == "kotlin.Array" {
        return "java.lang.Object[]".into();
    }
    types::kotlin_function(name).unwrap_or_else(|| types::mapped(Lang::Kotlin, name).into())
}

pub(in crate::binary) fn fragment(bytes: &[u8]) -> Option<HashMap<String, Arc<BinaryClass>>> {
    let count = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    if !(1..=16).contains(&count) {
        return None;
    }
    let package = Proto(bytes.get(4 + 4 * count..)?);
    let strings = package
        .node(1)?
        .nodes(1)
        .map(|p| {
            let s = std::str::from_utf8(p.0).ok()?;
            (s.len() <= 1024).then(|| s.to_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    let mut names = vec![];
    for q in package.node(2)?.nodes(1) {
        let short = strings.get(q.num(2)?)?;
        let name = match q.num(1) {
            Some(i) if i <= i32::MAX as usize => format!("{}.{short}", names.get(i)?),
            _ => short.clone(),
        };
        if names.len() > 1024 || name.len() > 512 {
            return None;
        }
        names.push(name);
    }
    let mut result = HashMap::new();
    let mut classifiers = Classifiers {
        strings: &strings,
        classes: &[],
        qualified: &names,
        table: vec![],
    };
    for (owner, body) in package
        .nodes(4)
        .filter_map(|m| Some((names.get(m.num(3)?)?.as_str(), m)))
        .chain([("kotlin.LibraryKt", package.node(3)?)])
    {
        let name = simple(owner);
        let source = match name {
            "LibraryKt" => "Library",
            "Byte" | "Short" | "Int" | "Long" | "Float" | "Double" => "Primitives",
            "Boolean" | "Char" | "Number" | "String" | "CharSequence" | "Array" | "Any" => name,
            s if s.ends_with("Array") => "Arrays",
            _ => continue,
        };
        let Some(table) = body.node(30) else { continue };
        classifiers.table = table.nodes(1).take(2048).collect();
        let c = classifiers.declarations(owner, body, source)?;
        result.insert(owner.into(), Arc::new(c));
    }
    Some(result)
}

impl Classifiers<'_> {
    fn declarations(&self, owner: &str, body: Proto, source: &str) -> Option<BinaryClass> {
        let top = source == "Library";
        let flags = Flags::KOTLIN | Flags::PUBLIC;
        let mut class = BinaryClass {
            flags: if top { flags | Flags::FACADE } else { flags },
            source: Some(format!("{source}.kt")),
            ..Default::default()
        };
        let mut ids = Vec::new();
        let string = |id| self.strings.get(id).cloned();
        let parameter = |p: Proto| Some((p.num(1)?, string(p.num(2)?)?));
        if !top {
            for arg in body.nodes(5) {
                let (id, name) = parameter(arg)?;
                ids.push((id, name.clone()));
                class.types.push(TypeParam {
                    name,
                    ..Default::default()
                });
            }
        }
        let visible = ids.len();
        for (k, _, entry) in body.fields() {
            let Some(entry) = entry else { continue };
            let (ctor, property, tag) = match (top, k) {
                (true, 3) | (false, 9) => (false, false, 9),
                (false, 8) => (true, false, 1),
                (false, 10) => (false, true, 11),
                _ => continue,
            };
            if (entry.num(tag).unwrap_or(6) >> 1) & 7 != 3 {
                continue;
            }
            let name = if ctor {
                simple(owner).into()
            } else {
                string(entry.num(2)?)?
            };
            let mut method = Method {
                owner: owner.into(),
                name,
                flags,
                ..Default::default()
            };
            ids.truncate(visible);
            if !ctor && !property {
                for arg in entry.nodes(4) {
                    let (id, name) = parameter(arg)?;
                    ids.push((id, name.clone()));
                    method.types.push(TypeParam {
                        name,
                        ..Default::default()
                    });
                }
            }
            let ty = |i| self.expand(*self.table.get(i)?, &ids, &mut 128, 0);
            if !ctor && !property {
                method.flags |= entry.operator_flags();
            }
            if top {
                method.flags |= Flags::STATIC;
            }
            if ctor {
                method.flags |= Flags::CTOR;
                method.result = owner.into();
            } else {
                method.result = ty(entry.num(if property { 9 } else { 7 })?)?;
            }
            if property {
                method.flags |= Flags::FIELD | Flags::PROPERTY;
            } else {
                if !ctor && let Some(receiver) = entry.num(8).and_then(ty) {
                    method.receiver = Some(receiver.clone());
                    method.args.push(receiver);
                    method.params.push(Param::default());
                }
                for p in entry.nodes(if ctor { 2 } else { 6 }) {
                    if p.num(6).is_some() {
                        method.flags |= Flags::VARARGS;
                    }
                    let value = ty(p.num(5)?)?;
                    method.params.push(Param {
                        name: string(p.num(2)?),
                        optional: p.num(1).unwrap_or(0) & 2 != 0,
                        nullable: Some(
                            types::nullable(&value) || ids.iter().any(|(_, name)| name == &value),
                        ),
                        ..Default::default()
                    });
                    method.args.push(value);
                }
            }
            class.members.push(method);
        }
        Some(class)
    }
}
