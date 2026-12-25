//! Native outlines for Lombok members. No annotation processor is loaded.
//! Members carry the source token of the annotation, class or original field.
mod builder;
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
// Initialized final fields are excluded from all-args constructors, except
// when the initializer is moved to the builder's default-value provider.
fn initialized_parameter(f: &File, field: &Method) -> bool {
    field.body.is_empty()
        || !field.flags.contains(Flags::FINAL)
        || f.annotated(field.span.start..field.token, "lombok.Builder.Default")
            .is_some()
        || f.annotation(field.span.start, field.token, "Default")
            .is_some_and(|at| {
                at >= 3 && f.text.word(at - 2) == "Builder" && f.text.word(at - 1) == "."
            })
}

fn accessor_name(f: &File, c: &Class, field: &Method) -> Option<String> {
    let name = &field.name;
    let prefix = |span| {
        f.annotated(span, "lombok.experimental.Accessors")
            .and_then(|at| f.annotation_arg(at, "prefix"))
    };
    let Some(range) =
        prefix(field.span.start..field.token).or_else(|| prefix(c.span.start..c.token))
    else {
        return Some(name.clone());
    };
    let mut found = false;
    for p in range.filter_map(|i| f.text.word(i).strip_prefix('"')?.strip_suffix('"')) {
        found = true;
        if p.is_empty() {
            return Some(name.clone());
        }
        // A letter prefix must end at a word boundary (mName, but not middle).
        if let Some(tail) = name.strip_prefix(p) {
            let mut chars = tail.chars();
            if let Some(first) = chars.next()
                && !(p.ends_with(char::is_alphabetic) && first.is_lowercase())
            {
                return Some(format!("{}{}", first.to_lowercase(), chars.as_str()));
            }
        }
    }
    (!found).then(|| name.clone())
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
                && let Some(nested) = l.builder(at, None)
            {
                classes.push(nested)
            }
            for m in self
                .methods
                .iter()
                .filter(|m| m.owner == c.name && !m.field() && m.origin == Origin::Declared)
            {
                if let Some(at) = self.annotated(m.span.start..m.token, "lombok.Builder")
                    && let Some(nested) = l.builder(at, Some(m))
                {
                    classes.push(nested);
                }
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
            let local = at("lombok.experimental.Accessors");
            let Some(property) = accessor_name(f, c, field) else {
                continue;
            };
            let attribute = |key| {
                local
                    .and_then(|i| f.attribute(i, key))
                    .or_else(|| class_access.and_then(|i| f.attribute(i, key)))
            };
            let fluent = attribute("fluent") == Some("true");
            let chain = attribute("chain").map_or(fluent, |v| v == "true") && !field.static_();
            let (mut getter, mut setter) = java_accessors(&property, &field.result);
            let with = format!("with{}", setter.strip_prefix("set").unwrap_or(&field.name));
            if fluent {
                getter = property.clone();
                setter = property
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
                        _ => initialized_parameter(self.f, m),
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
    fn builder_members_keep_field_links_access_and_bounds() {
        let f = parse(
            r#"package demo; import lombok.*; import java.util.*;
            import lombok.experimental.Accessors;
            @Getter @Setter @Accessors(prefix={"m", "_"},chain=true)
            @Builder(access=AccessLevel.PRIVATE, setterPrefix="with", builderMethodName="")
            class Model<T> {
                @Singular List<? extends T> mItems;
                @Singular("pair") Map<String,? super T> _pairs;
                @Builder.Default final int mCount=3;
                final int mFixed=7;
                int middle;
                @Accessors(fluent=true) int mAge;
            }"#,
        );
        let method = |name: &str| {
            f.methods
                .iter()
                .find(|m| m.name == name && m.flags.contains(Flags::LOMBOK))
        };
        let item = method("withItem").unwrap();
        assert_eq!(item.result, "ModelBuilder<T>");
        assert_eq!(item.args, ["T"]);
        assert_eq!(f.text.word(item.token), "mItems");
        assert!(item.flags.contains(Flags::PRIVATE));
        assert_eq!(
            method("withItems").unwrap().args,
            ["java.util.Collection<? extends T>"]
        );
        assert_eq!(
            method("withPair").unwrap().args,
            ["String", "java.lang.Object"]
        );
        assert!(method("clearPairs").unwrap().args.is_empty());
        assert!(method("withCount").is_some() && method("withFixed").is_none());
        assert!(method("builder").is_none() && method("withMiddle").is_some());
        assert!(method("getMiddle").is_none() && method("getMAge").is_none());
        assert!(
            f.methods
                .iter()
                .any(|m| m.name == "age" && m.result == "Model<T>" && m.args == ["int"])
        );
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
