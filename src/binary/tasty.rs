//! Scala 3 TASTy 28. Read definition headers and skip term bodies using the
//! documented tag categories. The JVM descriptor remains authoritative.
use super::{BinaryClass, Flags, Method, metadata::scala_overload};
use crate::syntax::{Origin, Param, Passing};
use crate::{text::Lang, types};

#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }
    fn nat(&mut self) -> Option<usize> {
        let mut n = 0usize;
        for _ in 0..10 {
            let b = self.take(1)?[0];
            n = (n << 7) | ((b & 127) as usize);
            if b & 128 != 0 {
                return Some(n);
            }
        }
        None
    }
    fn chunk(&mut self) -> Option<Self> {
        let n = self.nat()?;
        Some(Self(self.take(n)?))
    }
    fn term(&mut self) -> Option<(u8, Self)> {
        let tag = self.take(1)?[0];
        let mut kind = tag;
        loop {
            match kind {
                0..=59 => break,
                60..=89 => {
                    self.nat()?;
                    break;
                }
                90..=109 => kind = self.take(1)?[0],
                110..=127 => {
                    self.nat()?;
                    kind = self.take(1)?[0]
                }
                _ => return Some((tag, self.chunk()?)),
            }
        }
        Some((tag, Self(&[])))
    }
    fn mods(mut self) -> u64 {
        let mut result = 0;
        while let Some((tag, _)) = self.term() {
            if tag < 60 {
                result |= 1u64 << tag
            }
        }
        result
    }
}

pub(super) fn apply(bytes: &[u8], class: &mut BinaryClass, owner: &str, path: &str) -> Option<()> {
    let mut r = Reader(bytes);
    if r.take(4)? != [0x5c, 0xa1, 0xab, 0x1f] || r.nat()? != 28 {
        return None;
    }
    let minor = r.nat()?;
    r.nat()?;
    let compiler = std::str::from_utf8(r.chunk()?.0).ok()?;
    r.take(16)?;
    let mut table = r.chunk()?;
    let mut names: Vec<&str> = vec![];
    while !table.0.is_empty() {
        let tag = table.take(1)?[0];
        let mut data = table.chunk()?;
        names.push(if tag == 1 {
            std::str::from_utf8(data.0).ok()?
        } else if tag == 23 {
            *names.get(data.nat()?)?
        } else {
            ""
        });
    }
    while !r.0.is_empty() {
        let key = *names.get(r.nat()?)?;
        let section = r.chunk()?;
        if key == "ASTs" {
            let mut trees = Trees {
                names: &names,
                owner,
                section,
                extra: vec![],
                opaque: vec![],
                overrides: vec![],
            };
            trees.definitions(section, class, 0, path, false)?;
            if !trees.extra.is_empty() || !trees.overrides.is_empty() {
                class.surface = class.members.clone();
                for (index, m) in trees.overrides {
                    class.surface[index] = m;
                }
                class.surface.extend(trees.extra);
            }
            class.metadata = Some(format!("{compiler} (TASTy 28.{minor})"));
            return Some(());
        }
    }
    None
}

// Source signatures can differ from JVM signatures even for a public
// forwarder. Keep only the differences while walking the tree.
struct Trees<'a> {
    names: &'a [&'a str],
    owner: &'a str,
    section: Reader<'a>,
    extra: Vec<Method>,
    opaque: Vec<&'a str>,
    overrides: Vec<(usize, Method)>,
}
impl<'a> Trees<'a> {
    fn passing(&self, mut value: Reader<'a>) -> Option<Passing> {
        // Generated apply methods can share the constructor's annotated
        // parameter type. Bound reference chains in damaged inputs.
        for _ in 0..16 {
            if !matches!(value.0.first(), Some(60 | 61)) {
                break;
            }
            value.take(1)?;
            value = Reader(self.section.0.get(value.nat()?..)?);
        }
        match value.term()? {
            (93 | 94, _) => Some(Passing::ByName),
            (153 | 154, mut annotation) => {
                annotation.term()?;
                let name = self.ty(annotation, false, 0)?;
                (crate::syntax::simple(&name) == "Repeated").then_some(Passing::Repeated)
            }
            _ => None,
        }
    }

    fn formals(&self, r: &mut Reader<'_>) -> Option<Vec<String>> {
        let mut params = vec![];
        while r.0.first() == Some(&133) {
            let (_, mut p) = r.term()?;
            let name = *self.names.get(p.nat()?)?;
            if params.len() >= 32 || name.len() > 256 {
                return None;
            }
            params.push(name.to_owned());
        }
        Some(params)
    }
    fn path(&self, mut r: Reader<'_>, depth: u8) -> Option<String> {
        if depth >= 16 {
            return None;
        }
        let tag = r.take(1)?[0];
        let index = r.nat()?;
        if matches!(tag, 60 | 61) {
            return self.path(Reader(self.section.0.get(index..)?), depth + 1);
        }
        let name = *self.names.get(index)?;
        if name.is_empty() || name.len() > 256 {
            return None;
        }
        match tag {
            64 | 65 => Some(name.into()),
            112 | 115 => Some(crate::syntax::qualified(&self.path(r, depth + 1)?, name)),
            _ => None,
        }
    }

    fn ty(&self, mut r: Reader<'_>, wrap: bool, depth: u8) -> Option<String> {
        if depth >= 16 {
            return None;
        }
        let mut read = r;
        let (tag, mut body) = r.term()?;
        read.take(1)?;
        match tag {
            60 | 61 => self.ty(Reader(self.section.0.get(read.nat()?..)?), wrap, depth + 1),
            90 => Some("this.type".into()),
            101 => self.ty(read, wrap, depth + 1).filter(|s| s == "this.type"),
            93 | 94 => Some(format!(
                "scala.Function0<{}>",
                self.ty(read, true, depth + 1)?
            )),
            95 => self.ty(read, wrap, depth + 1),
            136 | 153 | 154 => self.ty(body, wrap, depth + 1),
            171 => {
                let params = self.formals(&mut body)?;
                let result = self.ty(body, true, depth + 1)?;
                Some(format!("[{}] =>> {result}", params.join(", ")))
            }
            176 => {
                body.nat()?;
                self.ty(body, wrap, depth + 1)
            }
            111 | 113 | 117 => {
                let name = *self.names.get(read.nat()?)?;
                if name.is_empty() || name.len() > 1024 {
                    return None;
                }
                // SELECTtpt of a refinement is the Scala 2 spelling
                // of a type lambda accepted by the Scala 3 compiler.
                if tag == 113 && read.0.first() == Some(&160) {
                    let (_, mut refined) = read.term()?;
                    refined.term()?;
                    if let (131, mut definition) = refined.term()?
                        && *self.names.get(definition.nat()?)? == name
                    {
                        return self.ty(definition, wrap, depth + 1);
                    }
                }
                if self.opaque.contains(&name) {
                    return Some(format!("{}.{name}", self.owner));
                }
                if matches!(name, "|" | "&") {
                    return Some(name.into());
                }
                // Reconstruct SELECTtpt chains before considering aliases.
                // Otherwise both java.util.Map and scala.collection.Map
                // would be interpreted as the default immutable Map.
                let ty = types::mapped(Lang::Scala, name);
                if matches!(tag, 113 | 117)
                    && let Some(prefix) = self.path(read, 0)
                    && (ty == name
                        || !matches!(prefix.as_str(), "scala" | "scala.Predef" | "scala.package"))
                {
                    return Some(crate::syntax::qualified(&prefix, name));
                }
                if ty != name {
                    return Some(
                        if wrap {
                            types::argument(Lang::Scala, ty)
                        } else {
                            ty
                        }
                        .to_owned(),
                    );
                }
                if tag == 111
                    && let Some(s) = self.ty(read, wrap, depth + 1)
                {
                    return Some(s);
                }
                Some(name.to_string())
            }
            // TYPEBOUNDStpt, as in Array[?]. A wildcard is still
            // an array element after the JVM erases Array to Object.
            164 => Some("?".into()),
            161 | 162 | 165 | 167 => {
                let head = match tag {
                    165 => "&".into(),
                    167 => "|".into(),
                    _ => {
                        let s = self.ty(body, false, depth + 1)?;
                        body.term()?;
                        s
                    }
                };
                let op = matches!(head.as_str(), "|" | "&");
                let mut args = vec![];
                let mut size = head.len();
                while !body.0.is_empty() {
                    let arg = self.ty(body, !op || wrap, depth + 1)?;
                    size += arg.len();
                    if size > 4096 || args.len() > 64 {
                        return None;
                    }
                    args.push(arg);
                    body.term()?;
                }
                Some(if op {
                    args.join(&format!(" {head} "))
                } else {
                    format!("{head}<{}>", args.join(", "))
                })
            }
            _ => None,
        }
    }

    fn field(&mut self, name: &str, result: String, flags: Flags) {
        self.extra.push(Method {
            owner: self.owner.into(),
            name: name.into(),
            result,
            flags: flags
                | Flags::PUBLIC
                | Flags::SCALA
                | Flags::STATIC
                | Flags::FIELD
                | Flags::FINAL,
            token: usize::MAX,
            ..Method::default()
        })
    }

    fn override_type(&self, raw: Reader<'_>, jvm: &str) -> Option<String> {
        if self.opaque.is_empty()
            && !jvm.contains("java.lang.Object")
            && !matches!(raw.0.first(), Some(60 | 61 | 101 | 161 | 162 | 165 | 167))
        {
            return None;
        }
        let t = self.ty(raw, false, 0)?;
        if t == "this.type"
            || !jvm.contains('.') && types::base(&t) == jvm && t.contains('<')
            || t.contains(['|', '&'])
            || self
                .opaque
                .iter()
                .any(|name| t == format!("{}.{name}", self.owner))
        {
            return Some(t);
        }
        super::restore(jvm, &t, 0)
    }

    fn definitions(
        &mut self,
        mut reader: Reader<'a>,
        class: &mut BinaryClass,
        depth: u8,
        path: &str,
        module: bool,
    ) -> Option<()> {
        if depth > 64 {
            return None;
        }
        let mut given = None;
        while !reader.0.is_empty() {
            let before = reader;
            let (tag, mut body) = reader.term()?;
            // A trait can extend a class. That parent is absent from
            // the JVM interface list and only applies to Scala lookups.
            if matches!(tag, 111 | 113)
                && path.is_empty()
                && !module
                && class.flags.contains(Flags::INTERFACE)
                && let Some(parent) = self.ty(before, false, 0)
                && parent.contains('.')
                && !class
                    .supertypes(Lang::Scala)
                    .iter()
                    .any(|p| types::base(p) == parent)
            {
                class
                    .scala_parents
                    .get_or_insert_with(|| class.parents.clone())
                    .push(parent);
            }
            // A parent application's anonymous type constructor is
            // erased to a wildcard. Keep this refinement Scala-only.
            if tag == 162
                && path.is_empty()
                && class.parents.iter().any(|p| p.contains('?'))
                && let Some(t) = self.ty(before, false, 0)
                && t.contains("] =>> ")
                && let Some((index, parent)) = class.parents.iter().enumerate().find(|(_, p)| {
                    crate::syntax::simple(types::base(p)) == crate::syntax::simple(types::base(&t))
                })
            {
                let mut args = types::arguments(parent);
                for (jvm, source) in args.iter_mut().zip(types::arguments(&t)) {
                    if *jvm == "?" && source.contains("] =>> ") {
                        *jvm = source;
                    }
                }
                let recovered = format!("{}<{}>", types::base(parent), args.join(", "));
                class
                    .scala_parents
                    .get_or_insert_with(|| class.parents.clone())[index] = recovered;
            }
            if tag == 128 || tag == 156 {
                self.definitions(body, class, depth + 1, path, module)?;
                continue;
            }
            if !(129..=134).contains(&tag) || tag == 132 {
                continue;
            }
            let name = *self.names.get(body.nat()?)?;
            if name.is_empty() {
                continue;
            }
            if !path.is_empty() {
                // A nested module and its siblings can all declare the
                // same method. Descend only through the requested templates.
                if tag == 131
                    && let Some(rest) = path.strip_prefix(name)
                    && (rest.is_empty() || rest.starts_with('$'))
                    && let Some((156, template)) = body.term()
                {
                    self.definitions(
                        template,
                        class,
                        depth + 1,
                        rest.strip_prefix('$').unwrap_or(rest),
                        body.mods() & (1 << 19) != 0,
                    )?;
                }
                continue;
            }
            if tag == 131 {
                let rhs = body;
                if let Some((156, mut template)) = body.term() {
                    if given.take() == Some(name) {
                        while !template.0.is_empty() {
                            let before = template;
                            let (kind, _) = template.term()?;
                            if kind == 130 {
                                break;
                            }
                            if matches!(kind, 111 | 113 | 161 | 162)
                                && let Some(t) = self.ty(before, false, 0)
                            {
                                self.field(name, t, Flags::GIVEN | Flags::IMPLICIT);
                                break;
                            }
                        }
                    } else if depth <= 1 || name == crate::syntax::simple(self.owner) {
                        self.definitions(
                            template,
                            class,
                            depth + 1,
                            path,
                            body.mods() & (1 << 19) != 0,
                        )?
                    }
                } else if body.mods() & (1 << 35) != 0 {
                    self.opaque.push(name)
                } else if body.mods() & ((1 << 6) | (1 << 8)) == 0 && depth > 1 {
                    let mut params = vec![];
                    let mut value = rhs;
                    // LAMBDAtpt contains type params followed by the body.
                    if let Some((171, mut lambda)) = value.term() {
                        params = self.formals(&mut lambda)?;
                        value = lambda;
                    } else {
                        value = rhs
                    }
                    if let Some(t) = self.ty(value, false, 0) {
                        let mut alias = super::scala_alias(self.owner, name, t, params);
                        alias.flags.set(Flags::STATIC, module);
                        class.aliases.push(alias);
                    }
                }
                continue;
            }
            if tag == 133 {
                let mods = body.mods();
                if let Some(p) = class.types.iter_mut().find(|p| p.name == name) {
                    if mods & (1 << 28) != 0 {
                        p.variance = 1
                    }
                    if mods & (1 << 29) != 0 {
                        p.variance = -1
                    }
                }
                continue;
            }
            let mut params = vec![];
            let mut types = vec![];
            let mut group = 0;
            let mut empty = false;
            while matches!(body.0.first(), Some(133 | 134 | 45 | 46)) {
                let (kind, mut param) = body.term()?;
                empty = kind == 45;
                if matches!(kind, 45 | 46) {
                    group = u8::saturating_add(group, 1);
                }
                if kind == 134 {
                    let name = *self.names.get(param.nat()?)?;
                    let mods = param.mods();
                    types.push(param);
                    params.push(Param {
                        name: Some(name.into()),
                        group,
                        passing: self.passing(param).unwrap_or_default(),
                        implicit: mods & ((1 << 13) | (1 << 37)) != 0,
                        optional: mods & (1 << 31) != 0,
                        ..Param::default()
                    });
                }
            }
            let mods = body.mods();
            if tag == 129 && mods & (1 << 6) == 0 {
                if mods & (1 << 21) != 0 && mods & (1 << 12) != 0 {
                    self.field(name, self.owner.into(), Flags::ENUM);
                    continue;
                }
                if mods & (1 << 37) != 0 && mods & (1 << 19) != 0 {
                    given = Some(name);
                    continue;
                }
            }
            let overloads = class.members.iter().enumerate().filter(|(_, m)| {
                !m.field()
                    && (m.name == name || name == "<init>" && m.flags.contains(Flags::CTOR))
                    && m.args.len() == params.len()
            });
            let source_types = params
                .iter()
                .zip(&types)
                .map(|(p, raw)| (p.passing, self.ty(*raw, false, 0)));
            let Some(index) = scala_overload(overloads, source_types, || self.ty(body, false, 0))
            else {
                continue;
            };
            let m = &mut class.members[index];
            m.scala_declared = true;
            if tag == 134 || tag == 129 || mods & (1 << 26) != 0 {
                m.alias = Some(name.into());
                m.origin = Origin::Getter;
            }
            if mods & ((1 << 13) | (1 << 37)) != 0 {
                m.flags |= Flags::IMPLICIT
            }
            if mods & (1 << 37) != 0 {
                m.flags |= Flags::GIVEN
            }
            if mods & (1 << 36) != 0 {
                m.receiver = m.args.first().cloned()
            }
            for (p, old) in params.iter_mut().zip(&m.params) {
                p.optional |= old.optional
            }
            m.flags.set(Flags::EMPTY_CLAUSE, empty);
            m.params = params;
            let (args, ret) = m.signature();
            let result = self.override_type(body, ret).or_else(|| {
                // Implicit conversions into a value class can erase to
                // the input even when the TASTy result is a different type.
                if !m.flags.contains(Flags::IMPLICIT) || m.args.first() != Some(&m.result) {
                    return None;
                }
                let t = self.ty(body, false, 0)?;
                (types::base(&t) != m.result && t.contains('.')).then_some(t)
            });
            let mut replaced = None;
            for (i, (raw, ty)) in types.into_iter().zip(args).enumerate() {
                if let Some(t) = self.override_type(raw, ty) {
                    replaced.get_or_insert_with(|| args.to_vec())[i] = t
                }
            }
            if replaced.is_some() || result.is_some() {
                let mut src = m.clone();
                src.generic = Some((
                    replaced.unwrap_or_else(|| args.to_vec()),
                    result.unwrap_or_else(|| ret.to_owned()),
                ));
                if src.receiver.is_some() {
                    src.receiver = src.signature().0.first().cloned()
                }
                self.overrides.push((index, src));
            }
        }
        Some(())
    }
}
