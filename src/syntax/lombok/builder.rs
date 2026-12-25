//! Builder entry points and members, all anchored at the original
//! declaration or argument. Nested builders are never separate files.
use super::*;

fn singular(name: &str) -> Option<String> {
    // Prefer the annotation's explicit spelling for irregular plurals.
    let lower = name.to_ascii_lowercase();
    if lower.ends_with("children") {
        return Some(name[..name.len() - 3].into());
    }
    if let Some(base) = name.strip_suffix("ies") {
        return Some(format!("{base}y"));
    }
    if [
        "sses", "xes", "ches", "shes", "buses", "statuses", "aliases",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
    {
        return Some(name[..name.len() - 2].into());
    }
    name.strip_suffix('s')
        .filter(|v| !v.ends_with('s'))
        .map(str::to_owned)
}

struct Builder<'a> {
    owner: &'a str,
    ty: &'a str,
    access: Flags,
    prefix: &'a str,
    methods: &'a mut Vec<Method>,
}

impl Builder<'_> {
    fn setter(&mut self, field: &Method, name: &str, params: &[(&str, &str)]) {
        let name = if self.prefix.is_empty() || params.is_empty() {
            name.into()
        } else {
            format!("{}{}", self.prefix, capitalize(name))
        };
        if !valid(&name) {
            return;
        }
        let mut m = field.generated(
            &name,
            Origin::Bridge,
            params.iter().map(|p| p.1.into()).collect(),
            self.ty,
        );
        m.flags = self.access;
        m.owner = self.owner.into();
        m.params = params
            .iter()
            .map(|&(label, _)| Param {
                name: Some(label.into()),
                token: field.token,
                nullable: field.flags.contains(Flags::NOT_NULL).then_some(false),
                ..Param::default()
            })
            .collect();
        self.methods.push(m);
    }

    fn collection(&mut self, field: &Method, plural: &str, explicit: Option<&str>) -> Option<()> {
        let (bulk, size) = match simple(crate::types::base(&field.result)) {
            "List" | "Collection" | "Set" | "SortedSet" | "NavigableSet" | "Iterable" => {
                ("java.util.Collection", 1)
            }
            "Map" | "SortedMap" | "NavigableMap" => ("java.util.Map", 2),
            _ => return None,
        };
        let single = explicit
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| singular(plural))?;
        let mut args = crate::types::arguments(&field.result);
        if args.is_empty() {
            args.resize(size, "?")
        }
        if args.len() != size {
            return None;
        }
        let mut bounds = vec![];
        for arg in &mut args {
            if *arg == "?" || arg.starts_with("? super ") {
                *arg = "java.lang.Object";
                bounds.push("?".to_owned())
            } else {
                *arg = arg.strip_prefix("? extends ").unwrap_or(arg);
                bounds.push(format!("? extends {arg}"));
            }
        }
        if size == 1 {
            self.setter(field, &single, &[(&single, args[0])]);
        } else {
            self.setter(
                field,
                &single,
                &[
                    (&format!("{single}Key"), args[0]),
                    (&format!("{single}Value"), args[1]),
                ],
            );
        }
        self.setter(
            field,
            plural,
            &[(plural, &format!("{bulk}<{}>", bounds.join(", ")))],
        );
        self.setter(field, &format!("clear{}", capitalize(plural)), &[]);
        Some(())
    }

    fn field(&mut self, f: &File, field: &Method, name: &str) {
        if let Some(at) = f.annotated(field.span.start..field.token, "lombok.Singular") {
            self.collection(field, name, f.attribute(at, "value"));
        } else {
            self.setter(field, name, &[(name, &field.result)]);
        }
    }
}

impl Lombok<'_> {
    pub(super) fn builder(&mut self, at: usize, target: Option<&Method>) -> Option<Class> {
        let c = self.c;
        let f = self.f;
        let arg = |k| f.attribute(at, k);
        let factory = target.filter(|m| !m.flags.contains(Flags::CTOR));
        if factory.is_some_and(|m| !m.static_()) {
            return None;
        }
        let product = factory.map_or_else(|| self.ty.clone(), |m| m.result.clone());
        let types = factory.map_or(&c.types, |m| &m.types);
        let class_name = arg("builderClassName")
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "{}Builder",
                    capitalize(simple(crate::types::base(&product)))
                )
            });
        let name = qualified(&c.name, &class_name);
        let access = access(f, Some(at), "access")? | Flags::LOMBOK;
        if !valid(&class_name)
            || f.classes.iter().any(|x| x.name == name)
            || self.out.iter().any(|m| m.owner == name)
        {
            return None;
        }
        let nested = Class {
            name,
            token: c.token,
            span: 0..0,
            body: 0..0,
            flags: access | Flags::STATIC | Flags::BUILDER,
            parents: vec![],
            types: types.clone(),
            inner: None,
        };
        let ty = owner_type(&nested);
        self.out.push(Method {
            name: class_name,
            owner: nested.name.clone(),
            result: ty.clone(),
            flags: Flags::LOMBOK | Flags::CTOR,
            ..self.base.clone()
        });
        let method = arg("builderMethodName").unwrap_or("builder");
        let mut base = self.base.clone();
        if let Some(m) = target {
            base.token = m.token;
            base.span = m.span.clone();
        }
        if valid(method) && !self.exists(method, 0) {
            self.out.push(Method {
                name: method.into(),
                flags: access | Flags::STATIC,
                types: types.clone(),
                result: ty.clone(),
                ..base.clone()
            });
        }
        if arg("toBuilder") == Some("true") {
            self.standard("toBuilder", vec![], &ty, access)
        }
        let access = if access.contains(Flags::PROTECTED) {
            Flags::LOMBOK | Flags::PUBLIC
        } else {
            access
        };
        let build = arg("buildMethodName").unwrap_or("build");
        if valid(build) {
            self.out.push(Method {
                name: build.into(),
                owner: nested.name.clone(),
                result: product,
                flags: access,
                ..base
            });
        }
        let mut b = Builder {
            owner: &nested.name,
            ty: &ty,
            access,
            prefix: arg("setterPrefix").unwrap_or(""),
            methods: self.out,
        };
        if let Some(m) = target {
            let mut start = m.token + 1;
            for (p, ty) in m.params.iter().zip(&m.args) {
                let key = f.text.name(p.token);
                let field = Method {
                    token: p.token,
                    span: start..p.token + 1,
                    name: key.into(),
                    result: ty.clone(),
                    ..Method::default()
                };
                b.field(f, &field, key);
                start = p.token + 1;
            }
        } else {
            for field in &self.fields {
                if field.static_() || !initialized_parameter(f, field) {
                    continue;
                }
                let name = accessor_name(f, c, field).unwrap_or_else(|| field.name.clone());
                b.field(f, field, &name);
            }
        }
        Some(nested)
    }
}
