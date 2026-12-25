//! Match serialization hooks by declaration and effective contract.
//! An enum ignores these declarations. Externalizable and records use
//! replacement hooks but have their own field and stream protocols.
use super::*;

const SERIAL: &str = "java.io.Serial";

impl Inspect<'_> {
    pub(super) fn serial(&mut self, m: &Method) -> Option<()> {
        let w = self.r.w;
        let f = self.r.f;
        let t = &f.text;
        let ty = |ty: &str| w.ty_at(f, m.token, ty);
        let private = m.flags.contains(Flags::PRIVATE);
        let ordinary = match (m.name.as_str(), m.field()) {
            ("serialVersionUID", true) if m.static_() && m.stable_field() && m.result == "long" => {
                false
            }
            ("serialPersistentFields", true)
                if private
                    && m.static_()
                    && m.stable_field()
                    && ty(&m.result) == "java.io.ObjectStreamField[]" =>
            {
                true
            }
            ("writeReplace" | "readResolve", false)
                if m.args.is_empty() && ty(&m.result) == "java.lang.Object" =>
            {
                false
            }
            ("readObjectNoData", false) if private && m.args.is_empty() && m.result == "void" => {
                true
            }
            ("writeObject" | "readObject", false)
                if private && m.args.len() == 1 && m.result == "void" =>
            {
                let required = if m.name == "readObject" {
                    "java.io.ObjectInputStream"
                } else {
                    "java.io.ObjectOutputStream"
                };
                if ty(&m.args[0]) != required {
                    return None;
                }
                true
            }
            _ => return None,
        };
        let class = f.owner(m.token)?;
        if m.origin != Origin::Declared
            || w.libraries(f).release < 14
            || !w.contains(f, SERIAL)
            || class.flags.contains(Flags::ENUM)
            || !m.field()
                && (m.static_()
                    || m.flags.contains(Flags::ABSTRACT)
                    || class.flags.contains(Flags::INTERFACE))
            || ordinary
                && (class.flags.contains(Flags::RECORD)
                    || w.supertype(f, &m.owner, "java.io.Externalizable").is_some())
        {
            return None;
        }
        w.supertype(f, &m.owner, "java.io.Serializable")?;
        for i in m.span.start..m.token {
            if t.word(i) == "Serial"
                && t.word(f.name_start(i).wrapping_sub(1)) == "@"
                && self
                    .r
                    .java
                    .as_ref()?
                    .type_name(f, f.name_start(i), i)
                    .as_deref()
                    == Some(SERIAL)
            {
                return None;
            }
        }
        self.warn(
            t.tokens[m.token].bytes(),
            "MissingSerialAnnotation",
            &format!("{} can be annotated with @Serial", m.name),
            Some(Fix::Serial(m.token)),
        );
        Some(())
    }
}

pub(in crate::analysis) fn patch(w: &World, f: &File, token: usize) -> Option<refactor::Patch> {
    let t = &f.text;
    let m = f.declared_method(token)?;
    let at = t.tokens.get(m.span.start)?.start();
    let mut patch = refactor::Patch::default();
    let name = match w.visible_type(f, token, "Serial").as_deref() {
        Some(SERIAL) => "Serial",
        Some(_) => SERIAL,
        None => {
            patch = actions::import_patch(f, &f.import_edits(&[SERIAL])?, ["Serial"])?;
            "Serial"
        }
    };
    let indent = refactor::indent(t, at);
    let line = format!("{}{indent}", t.line_ending());
    let separator = if t.line_start(t.row(at)) + indent.len() == at {
        line.as_str()
    } else {
        " "
    };
    let label = format!("@{name}{separator}");
    // An annotation on a comma-separated declaration applies to every
    // declarator. Split at the adjacent commas without moving initializers.
    if m.field() {
        let mut group = f.methods.iter().filter(|v| v.field() && v.span == m.span);
        let first = group.next()?.token;
        if let Some(second) = group.next() {
            let span = t.token_bytes(&m.span)?;
            if f.documentation(token).is_some()
                || t.comments.iter().any(|c| span.contains(&c.start()))
            {
                return None;
            }
            let header = t.code(&(m.span.start..first));
            let mut split = |next: usize, annotation: &str| {
                let comma = next.checked_sub(1)?;
                if t.word(comma) != "," {
                    return None;
                }
                let range = t.tokens[comma].start()..t.tokens[next].start();
                patch
                    .edit(f, range, format!(";{separator}{annotation}{header} "))
                    .ok()
            };
            let after = std::iter::once(second)
                .chain(group)
                .find(|v| v.token > token);
            if let Some(after) = after {
                split(after.token, "")?;
            }
            if first != token {
                split(token, &label)?;
                return Some(patch);
            }
        }
    }
    patch.edit(f, at..at, &label).ok()?;
    Some(patch)
}
