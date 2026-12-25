//! Last-resort Java API view. Keep overloads together and the class's own
//! declarations ahead of static forwarders and inherited trait methods.
use super::*;
use crate::{syntax::TypeParam, text::identifier};
use std::collections::{BTreeMap, BTreeSet};

fn params(s: &mut String, types: &[TypeParam]) {
    if types.is_empty() {
        return;
    }
    s.push('<');
    for (i, p) in types.iter().enumerate() {
        if i != 0 {
            s.push_str(", ")
        }
        s.push_str(&p.name);
        let mut sep = " extends ";
        for b in &p.bounds {
            if b != "java.lang.Object" {
                s.push_str(sep);
                s.push_str(b);
                sep = " & ";
            }
        }
    }
    s.push('>');
}

fn visible(m: &Method) -> bool {
    let n = &m.name;
    m.flags
        .intersects(Flags::PROTECTED | Flags::PUBLIC | Flags::INLINE_ONLY)
        && (!m.flags.contains(Flags::SYNTHETIC)
            || m.flags.intersects(Flags::INLINE_ONLY | Flags::TYPE_ALIAS))
        && !matches!(
            n.as_str(),
            "MODULE$" | "$VALUES" | "$assertionsDisabled" | "serialVersionUID"
        )
        && !n.contains("$$")
        && !n.contains("$default$")
        && !n.ends_with("$default")
        && !n.starts_with("$anonfun$")
        && !n.starts_with("access$")
        && !n.ends_with("$annotations")
}

fn declaration(owner: &str, m: &Method) -> String {
    let mut s = String::from("    ");
    let (args, ret) = m.signature();
    s.push_str(if m.flags.contains(Flags::TYPE_ALIAS) {
        if m.flags.contains(Flags::SCALA) {
            "/* Scala type alias */ public "
        } else {
            "/* Kotlin typealias */ public "
        }
    } else if m.flags.contains(Flags::INLINE_ONLY) {
        "/* Kotlin inline */ private "
    } else if m.flags.contains(Flags::PROTECTED) {
        "protected "
    } else {
        "public "
    });
    if m.static_() {
        s.push_str("static ")
    }
    if m.flags.contains(Flags::FINAL) {
        s.push_str("final ")
    }
    if !m.field() && !m.types.is_empty() {
        params(&mut s, &m.types);
        s.push(' ')
    }
    let ctor = m.flags.contains(Flags::CTOR);
    if ctor {
        s.push_str(simple(owner))
    } else {
        let name = if m.name.contains('-') {
            m.alias.as_deref().unwrap_or(&m.name)
        } else {
            &m.name
        };
        let _ = write!(s, "{ret} {}", name.replace('-', "$"));
    }
    if !m.field() {
        let mut used = BTreeSet::new();
        s.push('(');
        for (i, ty) in args.iter().enumerate() {
            if i > 0 {
                s.push_str(", ")
            }
            if i + 1 == args.len()
                && m.flags.contains(Flags::VARARGS)
                && let Some(prefix) = ty.strip_suffix("[]")
            {
                s.push_str(prefix);
                s.push_str("...");
            } else {
                s.push_str(ty)
            }
            s.push(' ');
            let name = m
                .params
                .get(i)
                .and_then(|p| p.name.as_deref())
                .filter(|n| !n.contains('$') && identifier(n, Lang::Java) && used.insert(*n));
            if let Some(name) = name {
                s.push_str(name)
            } else {
                let _ = write!(s, "arg{i}");
            }
        }
        s.push(')');
        if !m.throws.is_empty() {
            s.push_str(" throws ");
            s.push_str(&m.throws.join(", "));
        }
    }
    s.push_str(if ctor { " {}" } else { ";" });
    s
}

fn shorten(name: &str, body: &str) -> String {
    let pkg = name.rsplit_once('.').map_or("", |p| p.0);
    let mut imports = BTreeSet::new();
    let mut names = BTreeMap::from([(simple(name).to_owned(), name.to_owned())]);
    let body = types::map_names(body, |ty, s| {
        let (package, local) = ty.rsplit_once('.').unwrap();
        let short = local.replace('$', ".");
        let outer = short.split('.').next().unwrap();
        let qualified = format!("{package}.{outer}");
        if ty == name {
            s.push_str(simple(name));
        } else if names
            .entry(outer.to_owned())
            .or_insert_with(|| qualified.clone())
            != &qualified
        {
            s.push_str(&ty.replace('$', "."));
        } else {
            if package != "java.lang" && package != pkg {
                imports.insert(qualified);
            }
            s.push_str(&short);
        }
    });
    let mut s = String::from("// JVM declarations. Source code is unavailable.\n");
    if !pkg.is_empty() {
        let _ = writeln!(s, "package {pkg};\n");
    }
    if !imports.is_empty() {
        for import in imports {
            let _ = writeln!(s, "import {import};");
        }
        s.push('\n');
    }
    s.push_str(&body);
    s
}

pub(super) fn outline(name: &str, class: &BinaryClass) -> String {
    let mut body = String::new();
    let flags = class.flags;
    if flags.contains(Flags::PUBLIC) {
        body.push_str("public ")
    }
    let interface = flags.contains(Flags::INTERFACE);
    let kind = if flags.contains(Flags::ANNOTATION) {
        "@interface"
    } else if interface {
        "interface"
    } else if flags.contains(Flags::ENUM) {
        "enum"
    } else if flags.contains(Flags::FINAL) {
        "final class"
    } else if flags.contains(Flags::ABSTRACT) {
        "abstract class"
    } else {
        "class"
    };
    let _ = write!(body, "{kind} {}", simple(name));
    params(&mut body, &class.types);
    let mut sep = if interface {
        " extends "
    } else {
        " implements "
    };
    for (i, parent) in class.parents.iter().enumerate() {
        if parent == "java.lang.Object"
            || flags.contains(Flags::ANNOTATION)
            || i == 0 && flags.contains(Flags::ENUM)
        {
            continue;
        }
        if i == 0 && !interface {
            body.push_str(" extends ")
        } else {
            body.push_str(sep);
            sep = ", "
        }
        body.push_str(parent);
    }
    body.push_str(" {\n");
    if flags.contains(Flags::ENUM) {
        let constants = class
            .members
            .iter()
            .filter(|m| m.field() && m.flags.contains(Flags::ENUM))
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>();
        let _ = writeln!(body, "    {};", constants.join(", "));
    }
    let synthetic = class
        .api(Lang::Kotlin)
        .iter()
        .filter(|m| m.flags.contains(Flags::SYNTHETIC));
    let scala = class.members.iter().any(|m| m.scala_declared);
    let mut groups: [Vec<&Method>; 5] = Default::default();
    for m in class
        .members
        .iter()
        .chain(synthetic)
        .chain(&class.aliases)
        .filter(|m| visible(m))
    {
        if m.field() && m.flags.contains(Flags::ENUM) {
            continue;
        }
        let group = if m.field() {
            0
        } else if m.flags.contains(Flags::CTOR) {
            1
        } else if m.static_() {
            3
        } else if scala && !m.scala_declared {
            4
        } else {
            2
        };
        groups[group].push(m);
    }
    let mut previous = None;
    let mut seen = BTreeSet::new();
    for (i, items) in groups.into_iter().enumerate() {
        for m in items {
            let text = declaration(name, m);
            if !seen.insert(text.clone()) {
                continue;
            }
            if previous.is_some_and(|(group, method)| i != group || i >= 2 && m.name != method) {
                body.push('\n')
            }
            if i == 4 && previous.is_none_or(|(group, _)| group != 4) {
                body.push_str("    // JVM forwarders\n");
            }
            let _ = writeln!(body, "{text}");
            previous = Some((i, m.name.as_str()));
        }
    }
    body.push_str("}\n");
    shorten(name, &body)
}
