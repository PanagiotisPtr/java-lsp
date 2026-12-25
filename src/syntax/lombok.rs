//! Native outlines for Lombok members. No annotation processor is loaded.
//! Members carry the source token of the annotation, class or original field.
use super::{synthetic::capitalize, *};

fn access(f: &File, at: Option<usize>, key: &str) -> Option<Flags> {
    match at.and_then(|i| f.attribute(i, key)) {
        Some("NONE") => None,
        Some("PRIVATE") => Some(Flags::PRIVATE),
        Some("PROTECTED") => Some(Flags::PROTECTED),
        Some("PACKAGE" | "MODULE") => Some(Flags::empty()),
        _ => Some(Flags::PUBLIC),
    }
}
fn valid(s: &str) -> bool {
    id(s) && s.chars().all(crate::text::ident)
}

fn owner_type(c: &Class) -> String {
    let name = simple(&c.name);
    if c.types.is_empty() {
        return name.to_owned();
    }
    let args = c
        .types
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    format!("{name}<{args}>")
}
fn parameters(m: &mut Method, fields: &[&Method]) {
    m.args = fields.iter().map(|v| v.result.clone()).collect();
    m.params = fields
        .iter()
        .map(|v| Param {
            token: v.token,
            nullable: if v.flags.contains(Flags::NOT_NULL) {
                Some(false)
            } else {
                None
            },
            ..Param::default()
        })
        .collect();
}
fn derived(field: &Method, name: &str, origin: Origin, flags: Flags, result: &str) -> Method {
    let mut m = field.generated(name, origin, vec![], result);
    m.flags = flags | Flags::LOMBOK;
    if matches!(origin, Origin::Getter) {
        m.flags |= field.flags & (Flags::NOT_NULL | Flags::NULLABLE);
    } else if matches!(origin, Origin::Setter | Origin::Bridge) {
        parameters(&mut m, &[field]);
    }
    m
}

impl File {
    pub(super) fn expand_lombok(&mut self, out: &mut Vec<Method>) {
        let mut classes = vec![];
        for idx in 0..self.classes.len() {
            let c = &self.classes[idx];
            if c.flags
                .intersects(Flags::INTERFACE | Flags::ANNOTATION | Flags::LOCAL)
                || c.body.is_empty()
            {
                continue;
            }
            let header = c.span.start..c.token;
            let data = self.annotated(header.clone(), "lombok.Data");
            let value = self.annotated(header.clone(), "lombok.Value");
            if value.is_some() {
                if !c.flags.contains(Flags::FINAL)
                    && self
                        .annotated(header, "lombok.experimental.NonFinal")
                        .is_none()
                {
                    self.classes[idx].flags |= Flags::ADD_FINAL | Flags::FINAL;
                }
                let c = &self.classes[idx];
                for j in 0..self.methods.len() {
                    let field = &self.methods[j];
                    if !field.field() || field.owner != c.name || field.static_() {
                        continue;
                    }
                    let span = field.span.start..field.token;
                    let mut flags = field.flags;
                    if !flags.contains(Flags::FINAL)
                        && self
                            .annotated(span.clone(), "lombok.experimental.NonFinal")
                            .is_none()
                    {
                        flags |= Flags::FINAL | Flags::ADD_FINAL;
                    }
                    if !flags.intersects(Flags::ACCESS)
                        && self
                            .annotated(span, "lombok.experimental.PackagePrivate")
                            .is_none()
                    {
                        flags |= Flags::PRIVATE | Flags::ADD_PRIVATE;
                    }
                    self.methods[j].flags = flags;
                }
            }
            let c = &self.classes[idx];
            let has = |name| self.annotated(c.span.start..c.token, name);
            let mut l = Lombok {
                f: self,
                c,
                out,
                base: Method {
                    owner: c.name.clone(),
                    token: c.token,
                    span: c.span.clone(),
                    flags: Flags::PUBLIC | Flags::LOMBOK,
                    origin: Origin::Generated,
                    ..Method::default()
                },
                fields: self
                    .methods
                    .iter()
                    .filter(|m| m.owner == c.name && m.field() && !m.name.starts_with('$'))
                    .collect(),
                ty: owner_type(c),
            };
            let all = data.is_some() || value.is_some();
            l.accessors(all, data.is_some());
            if all || has("lombok.ToString").is_some() {
                l.standard("toString", vec![], "String", Flags::PUBLIC)
            }
            if all || has("lombok.EqualsAndHashCode").is_some() {
                l.standard("equals", vec!["Object".into()], "boolean", Flags::PUBLIC);
                l.standard("hashCode", vec![], "int", Flags::PUBLIC);
                if !c.flags.contains(Flags::FINAL) {
                    l.standard(
                        "canEqual",
                        vec!["Object".into()],
                        "boolean",
                        Flags::PROTECTED,
                    );
                }
            }
            let builder = has("lombok.Builder");
            let mut explicit = false;
            for (name, mode) in [
                ("lombok.NoArgsConstructor", 0),
                ("lombok.RequiredArgsConstructor", 1),
                ("lombok.AllArgsConstructor", 2),
            ] {
                if let Some(at) = has(name) {
                    explicit = true;
                    if let Some(flags) = access(self, Some(at), "access") {
                        l.constructor(mode, flags, self.attribute(at, "staticName"));
                    }
                }
            }
            if !explicit
                && !c.flags.intersects(Flags::RECORD | Flags::ENUM)
                && !self
                    .methods
                    .iter()
                    .any(|m| m.owner == c.name && m.flags.contains(Flags::CTOR))
                && let Some(at) = data.or(value).or(builder)
            {
                let flags = if builder.is_some() {
                    Flags::empty()
                } else {
                    Flags::PUBLIC
                };
                let mode = if builder.is_some() || value.is_some() {
                    2
                } else {
                    1
                };
                l.constructor(mode, flags, self.attribute(at, "staticConstructor"));
            }
            if let Some(at) = builder
                && let Some(nested) = l.builder(at)
            {
                classes.push(nested)
            }
        }
        self.classes.extend(classes)
    }
}

struct Lombok<'a> {
    f: &'a File,
    c: &'a Class,
    base: Method,
    fields: Vec<&'a Method>,
    ty: String,
    out: &'a mut Vec<Method>,
}

impl Lombok<'_> {
    fn exists(&self, name: &str, arity: usize) -> bool {
        self.f.methods.iter().any(|m| {
            !m.field()
                && m.owner == self.c.name
                && m.args.len() == arity
                && m.name.eq_ignore_ascii_case(name)
        })
    }
    fn standard(&mut self, name: &str, args: Vec<String>, result: &str, flags: Flags) {
        if !self.exists(name, args.len()) {
            self.out.push(Method {
                flags: flags | Flags::LOMBOK,
                name: name.into(),
                args,
                result: result.into(),
                ..self.base.clone()
            });
        }
    }
    fn accessors(&mut self, getters: bool, setters: bool) {
        let c = self.c;
        let f = self.f;
        let has = |name| f.annotated(c.span.start..c.token, name);
        let related = [
            has("lombok.Getter"),
            has("lombok.Setter"),
            has("lombok.With"),
        ];
        let class_access = has("lombok.experimental.Accessors");
        for field in &self.fields {
            let at = |name| f.annotated(field.span.start..field.token, name);
            let local = at("lombok.experimental.Accessors").or(class_access);
            let attribute = |key| local.and_then(|i| f.attribute(i, key));
            let fluent = attribute("fluent") == Some("true");
            let chain = attribute("chain").map_or(fluent, |v| v == "true") && !field.static_();
            let (mut getter, mut setter) = java_accessors(&field.name, &field.result);
            let with = format!("with{}", setter.strip_prefix("set").unwrap_or(&field.name));
            if fluent {
                getter = field.name.clone();
                setter = field.name.clone()
            }
            let targets = [
                (
                    "lombok.Getter",
                    getter,
                    Origin::Getter,
                    getters,
                    field.result.as_str(),
                ),
                (
                    "lombok.Setter",
                    setter,
                    Origin::Setter,
                    setters,
                    if chain { &self.ty } else { "void" },
                ),
                ("lombok.With", with, Origin::Bridge, false, &self.ty),
            ];
            for ((annotation, name, origin, enabled, result), inherited) in
                targets.into_iter().zip(related)
            {
                let explicit = at(annotation);
                let opt = explicit.or(inherited);
                if (field.static_() && explicit.is_none())
                    || opt.is_none() && !enabled
                    || field.flags.contains(Flags::FINAL)
                        && (origin == Origin::Setter
                            || origin == Origin::Bridge && !field.body.is_empty())
                    || self.exists(&name, usize::from(origin != Origin::Getter))
                {
                    continue;
                }
                let Some(mut flags) = access(f, opt, "value") else {
                    continue;
                };
                flags |= field.flags & Flags::STATIC;
                if attribute("makeFinal") == Some("true") {
                    flags |= Flags::FINAL
                }
                self.out.push(derived(field, &name, origin, flags, result))
            }
        }
    }
    fn constructor(&mut self, mode: u8, access: Flags, static_name: Option<&str>) {
        let fields = self
            .fields
            .iter()
            .copied()
            .filter(|m| {
                !m.static_()
                    && match mode {
                        0 => false,
                        1 => {
                            m.body.is_empty() && m.flags.intersects(Flags::FINAL | Flags::NOT_NULL)
                        }
                        _ => m.body.is_empty() || !m.flags.contains(Flags::FINAL),
                    }
            })
            .collect::<Vec<_>>();
        let mut m = self.base.clone();
        parameters(&mut m, &fields);
        m.result = self.ty.clone();
        let mut flags = access;
        if let Some(name) = static_name.filter(|s| valid(s)) {
            self.out.push(Method {
                name: name.into(),
                flags: Flags::LOMBOK | Flags::STATIC | access,
                types: self.c.types.clone(),
                ..m.clone()
            });
            flags = Flags::PRIVATE;
        }
        m.flags = Flags::LOMBOK | Flags::CTOR | flags;
        m.name = simple(&self.c.name).into();
        self.out.push(m);
    }

    fn builder(&mut self, at: usize) -> Option<Class> {
        let c = self.c;
        let arg = |k| self.f.attribute(at, k);
        let class_name = arg("builderClassName")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{}Builder", simple(&c.name)));
        let name = qualified(&c.name, &class_name);
        let access = access(self.f, Some(at), "access")? | Flags::LOMBOK;
        if !valid(&class_name) || self.f.classes.iter().any(|x| x.name == name) {
            return None;
        }
        let nested = Class {
            name,
            token: c.token,
            span: 0..0,
            body: 0..0,
            flags: access | Flags::STATIC | Flags::BUILDER,
            parents: vec![],
            types: c.types.clone(),
            inner: None,
        };
        let ty = owner_type(&nested);
        let method = arg("builderMethodName").unwrap_or("builder");
        if valid(method) && !self.exists(method, 0) {
            self.out.push(Method {
                name: method.into(),
                flags: access | Flags::STATIC,
                types: c.types.clone(),
                result: ty.clone(),
                ..self.base.clone()
            });
        }
        if arg("toBuilder") == Some("true") {
            self.standard("toBuilder", vec![], &ty, access)
        }
        let build = arg("buildMethodName").unwrap_or("build");
        if valid(build) {
            self.out.push(Method {
                name: build.into(),
                owner: nested.name.clone(),
                result: self.ty.clone(),
                flags: access,
                ..self.base.clone()
            });
        }
        let prefix = arg("setterPrefix").unwrap_or("");
        for field in &self.fields {
            if field.static_()
                || field.flags.contains(Flags::FINAL)
                    && !field.body.is_empty()
                    && self
                        .f
                        .annotation(field.span.start, field.token, "Default")
                        .is_none()
            {
                continue;
            }
            let name = if prefix.is_empty() {
                field.name.clone()
            } else {
                format!("{prefix}{}", capitalize(&field.name))
            };
            if !valid(&name) {
                continue;
            }
            let mut m = derived(field, &name, Origin::Bridge, access, &ty);
            m.owner = nested.name.clone();
            self.out.push(m);
        }
        Some(nested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(s: &str) -> File {
        File::parse(
            "file:///p/Model.java",
            Text::new(s.to_owned(), Lang::Java),
            Some(1),
        )
    }
    #[test]
    fn annotations_respect_imports_and_visibility() {
        for src in [
            "package demo; @interface Data{} @Data class Model {int n;}",
            "package demo; import lombok.*; import app.Data; @Data class Model {int n;}",
            "package demo; import lombok.*; @other.Data class Model {int n;}",
        ] {
            let f = parse(src);
            assert!(!f.methods.iter().any(|m| m.flags.contains(Flags::LOMBOK)));
        }
        let f = parse(
            r#"package demo; import lombok.*;
            @Data(staticConstructor="create") class Model<T>{
                @Getter(AccessLevel.NONE) int n;
                @Setter(AccessLevel.PRIVATE) String name;
                private final T value;
                boolean isReady;
                static String secret;
            }"#,
        );
        let method = |name: &str| f.methods.iter().find(|m| m.name == name);
        assert!(method("getN").is_none() && method("getSecret").is_none());
        assert!(method("setName").unwrap().flags.contains(Flags::PRIVATE));
        assert!(method("setValue").is_none());
        assert!(method("isReady").is_some() && method("setReady").is_some());
        assert_eq!(method("create").unwrap().result, "Model<T>");
        assert_eq!(method("create").unwrap().args, ["T"]);
        assert!(
            method("Model")
                .unwrap()
                .flags
                .contains(Flags::PRIVATE | Flags::CTOR)
        );
    }
}
