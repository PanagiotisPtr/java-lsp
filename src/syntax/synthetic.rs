//! JVM entry points and compiler-provided members linked to their source.
use super::*;

pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |c| {
        format!("{}{}", c.to_uppercase(), chars.as_str())
    })
}
pub fn property_names(name: &str, boolean: bool) -> (String, String) {
    if boolean
        && let Some(s) = name.strip_prefix("is")
        && s.starts_with(char::is_uppercase)
    {
        return (name.into(), format!("set{s}"));
    }
    let base = capitalize(name);
    (format!("get{base}"), format!("set{base}"))
}

pub fn java_accessors(name: &str, ty: &str) -> (String, String) {
    if ty == "boolean" {
        let (getter, setter) = property_names(name, true);
        return (
            if getter == name {
                getter
            } else {
                format!("is{}", capitalize(name))
            },
            setter,
        );
    }
    property_names(name, false)
}

impl Method {
    fn bridge_receiver(&mut self) {
        if let Some(ty) = self.receiver.take() {
            let i = self.contexts();
            self.args.insert(i, ty);
            self.params.insert(
                i,
                Param {
                    token: self.token,
                    ..Param::default()
                },
            );
            self.origin = Origin::Bridge;
        }
    }
    pub(super) fn generated(
        &self,
        name: &str,
        origin: Origin,
        args: Vec<String>,
        result: &str,
    ) -> Self {
        Self {
            flags: self.flags
                & (Flags::ACCESS | Flags::STATIC | Flags::FINAL | Flags::EXPECT | Flags::ACTUAL),
            token: self.token,
            within: self.within,
            owner: self.owner.clone(),
            name: name.into(),
            args,
            result: result.into(),
            span: self.span.clone(),
            origin,
            ..Self::default()
        }
    }
}
impl File {
    pub fn annotation(&self, start: usize, end: usize, name: &str) -> Option<usize> {
        (start..end).find(|&i| {
            self.text.word(i) == name && i > 0 && matches!(self.text.word(i - 1), "@" | "." | ":")
        })
    }

    fn accessors(&self, m: &Method, out: &mut Vec<Method>) {
        let (get, set) = match self.text.lang {
            Lang::Kotlin if m.flags.contains(Flags::ANNOTATION) => {
                let mut getter = m.generated(&m.name, Origin::Getter, vec![], &m.result);
                getter.flags |= Flags::ANNOTATION;
                out.push(getter);
                return;
            }
            Lang::Kotlin => {
                if self.annotation(m.span.start, m.token, "JvmField").is_some()
                    || (m.span.start..m.token).any(|i| self.text.word(i) == "const")
                {
                    return;
                }
                let (mut get, mut set) = property_names(&m.name, true);
                for i in m.span.start..m.token {
                    if self.text.word(i) == "JvmName" && i >= 2 {
                        let jvm = self.text.word(i + 2).trim_matches('"');
                        match self.text.word(i - 2) {
                            "get" => get = jvm.into(),
                            "set" => set = jvm.into(),
                            _ => (),
                        }
                    }
                }
                (get, set)
            }
            Lang::Scala => (m.name.clone(), format!("{}_$eq", m.name)),
            Lang::Java => (m.name.clone(), String::new()),
        };
        let mut getter = m.generated(&get, Origin::Getter, m.args.clone(), &m.result);
        getter.types.clone_from(&m.types);
        out.push(getter);
        if !m.flags.contains(Flags::FINAL) && !set.is_empty() {
            let mut args = m.args.clone();
            args.push(m.result.clone());
            let mut setter = m.generated(&set, Origin::Setter, args, "void");
            setter.types.clone_from(&m.types);
            out.push(setter);
        }
        if self.text.lang == Lang::Scala
            && self
                .annotation(m.span.start, m.token, "BeanProperty")
                .is_some()
        {
            let (get, set) = property_names(&m.name, false);
            out.push(m.generated(&get, Origin::Getter, vec![], &m.result));
            if !m.flags.contains(Flags::FINAL) {
                out.push(m.generated(&set, Origin::Setter, vec![m.result.clone()], "void"))
            }
        }
    }

    fn kotlin(&self, m: &Method, out: &mut Vec<Method>) {
        let header = |name| self.annotation(m.span.start, m.token, name);
        let mut jvm = m.clone();
        let static_bridge = header("JvmStatic").is_some()
            || header("JvmField").is_some()
            || (m.span.start..m.token).any(|i| self.text.word(i) == "const");
        if static_bridge {
            if let Some(owner) = self
                .owner(m.token)
                .filter(|c| c.flags.contains(Flags::COMPANION))
                .and_then(|c| c.name.rsplit_once('.'))
            {
                jvm.owner = owner.0.into()
            }
            jvm.flags |= Flags::STATIC;
            jvm.origin = Origin::Bridge;
        }
        if !m.field()
            && let Some(i) = header("JvmName")
        {
            jvm.name = self.text.word(i + 2).trim_matches('"').into();
            jvm.origin = Origin::Bridge;
        }
        jvm.bridge_receiver();
        if jvm.origin == Origin::Bridge {
            if jvm.flags.contains(Flags::PROPERTY) {
                self.accessors(&jvm, out)
            }
            if m.receiver.is_some() && m.field() {
                return;
            }
            out.push(jvm.clone());
        }
        if header("JvmOverloads").is_some() {
            for i in (0..jvm.params.len()).rev() {
                if jvm.params[i].optional {
                    jvm.params.remove(i);
                    jvm.args.remove(i);
                    jvm.origin = Origin::Overload;
                    out.push(jvm.clone());
                }
            }
        } else if m.flags.contains(Flags::CTOR)
            && !m.params.is_empty()
            && m.params.iter().all(|p| p.optional)
        {
            jvm.args.clear();
            jvm.params.clear();
            jvm.origin = Origin::Overload;
            out.push(jvm)
        }
    }

    fn generate_class(&self, c: &Class, out: &mut Vec<Method>) {
        let base = Method {
            owner: c.name.clone(),
            token: c.token,
            span: c.span.clone(),
            flags: Flags::PUBLIC,
            ..Method::default()
        };
        if c.flags.contains(Flags::ENUM) {
            if self.text.lang == Lang::Scala {
                let mut from = base.generated(
                    "fromOrdinal",
                    Origin::Generated,
                    vec!["int".into()],
                    &c.name,
                );
                from.flags |= Flags::STATIC;
                out.push(from);
                out.push(base.generated("ordinal", Origin::Generated, vec![], "int"));
            }
            if self.text.lang == Lang::Kotlin {
                let mut entries = base.generated(
                    "entries",
                    Origin::Generated,
                    vec![],
                    &format!("kotlin.enums.EnumEntries<{}>", c.name),
                );
                entries.flags |= Flags::STATIC | Flags::FIELD | Flags::PROPERTY | Flags::FINAL;
                self.accessors(&entries, out);
                out.push(entries);
            }
            for (method, params, result) in [
                ("values", vec![], format!("{}[]", c.name)),
                ("valueOf", vec!["String".into()], c.name.clone()),
            ] {
                let mut m = base.generated(method, Origin::Generated, params, &result);
                m.flags |= Flags::STATIC;
                out.push(m)
            }
        }
        if c.flags.contains(Flags::OBJECT) && self.text.lang == Lang::Kotlin {
            let mut field = base.generated("INSTANCE", Origin::Generated, vec![], &c.name);
            if c.flags.contains(Flags::COMPANION)
                && let Some((parent, local)) = c.name.rsplit_once('.')
            {
                field.owner = parent.into();
                field.name = local.into()
            }
            field.flags |= Flags::STATIC | Flags::FIELD | Flags::FINAL;
            out.push(field)
        }
        if self.text.lang == Lang::Scala
            && c.flags.contains(Flags::IMPLICIT)
            && let Some(parent) = self
                .classes
                .iter()
                .rev()
                .find(|p| p.token != c.token && p.span.contains(&c.token))
            && let Some(ctor) = self
                .methods
                .iter()
                .find(|m| m.token == c.token && m.flags.contains(Flags::CTOR))
        {
            // An implicit class introduces a conversion in its enclosing scope.
            let mut view = base.generated(
                simple(&c.name),
                Origin::Generated,
                ctor.args.clone(),
                &c.name,
            );
            view.owner = parent.name.clone();
            view.params = ctor.params.clone();
            view.flags = (c.flags & Flags::ACCESS) | Flags::IMPLICIT;
            if parent.flags.contains(Flags::OBJECT) {
                view.flags |= Flags::STATIC;
            }
            if !c.types.is_empty() {
                view.types = c.types.clone();
                view.result += &format!(
                    "[{}]",
                    c.types
                        .iter()
                        .map(|t| t.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            out.push(view);
        }
        if !c.flags.intersects(Flags::RECORD | Flags::DATA) {
            return;
        }
        for (name, args, ret) in [
            ("toString", vec![], "String"),
            ("equals", vec!["Object".into()], "boolean"),
            ("hashCode", vec![], "int"),
        ] {
            out.push(base.generated(name, Origin::Generated, args, ret))
        }
        if c.flags.contains(Flags::DATA)
            && let Some(ctor) = self
                .methods
                .iter()
                .find(|m| m.token == c.token && m.flags.contains(Flags::CTOR))
        {
            let mut copy = base.generated("copy", Origin::Generated, ctor.args.clone(), &c.name);
            copy.params = ctor.params.clone();
            for p in &mut copy.params {
                p.optional = true
            }
            out.push(copy);
            if self.text.lang == Lang::Scala {
                let mut apply =
                    base.generated("apply", Origin::Generated, ctor.args.clone(), &c.name);
                apply.params = ctor.params.clone();
                apply.flags |= Flags::STATIC;
                out.push(apply);
                let mut unapply = base.generated(
                    "unapply",
                    Origin::Generated,
                    vec![c.name.clone()],
                    "scala.Option",
                );
                unapply.flags |= Flags::STATIC;
                out.push(unapply)
            } else {
                for (i, (arg, p)) in ctor.args.iter().zip(&ctor.params).enumerate() {
                    let mut component = base.generated(
                        &format!("component{}", i + 1),
                        Origin::Generated,
                        vec![],
                        arg,
                    );
                    component.token = p.token;
                    out.push(component)
                }
            }
        }
    }

    pub(super) fn generate(&mut self) {
        let mut generated = vec![];
        for m in &self.methods {
            if m.flags.contains(Flags::PROPERTY) && m.receiver.is_none() {
                self.accessors(m, &mut generated)
            }
            if self.text.lang == Lang::Kotlin {
                self.kotlin(m, &mut generated)
            } else if self.text.lang == Lang::Scala && m.receiver.is_some() {
                let mut jvm = m.clone();
                jvm.bridge_receiver();
                generated.push(jvm)
            }
        }
        for class in &self.classes {
            self.generate_class(class, &mut generated)
        }
        if self.text.lang == Lang::Java && self.text.source.contains("lombok") {
            self.expand_lombok(&mut generated)
        }
        if !generated.is_empty() {
            let mut seen: std::collections::HashSet<_> =
                self.methods.iter().map(signature).collect();
            for m in generated {
                if seen.insert(signature(&m)) {
                    self.methods.push(m)
                }
            }
        }
    }
}

fn signature(m: &Method) -> u64 {
    crate::cache::hash((&m.owner, &m.name, &m.args, m.field(), &m.receiver))
}
