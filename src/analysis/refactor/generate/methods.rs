//! Use the same receiver substitutions, inherited defaults and checked
//! exceptions as Java call resolution when generating methods.
use super::*;
use ristretto_compiler::{
    sema::{
        ClassSymbol, SymbolTable,
        env::{CandidateMethod, default_class_type_with_owner},
    },
    types::{
        ClassType, Type,
        hierarchy::{is_erased_subtype, project_supertype},
    },
};

fn key(method: &CandidateMethod) -> String {
    let args = method
        .subst_params
        .iter()
        .map(|t| t.erasure().to_string().replace('$', "."))
        .collect::<Vec<_>>();
    format!("{}({})", method.symbol.name.as_str(), args.join(","))
}

impl Generator<'_> {
    pub(super) fn methods(
        &mut self,
        kind: &str,
        selected: &Value,
        prefix: Option<&str>,
    ) -> EditResult<()> {
        let view = self
            .w
            .java(self.f)
            .filter(|v| !v.partial)
            .ok_or("Cannot resolve the Java hierarchy")?;
        let table = view.db.symbols().for_file(view.id);
        let at = view.byte(self.f.text.tokens[self.class.token].start());
        // An anonymous class uses the span of 'new T(...) { ... }'
        // in the Java symbols and the opening brace in the outline.
        let at = if self.f.text.word(self.class.token) == "{" {
            view.db
                .innermost_expr_at_offset(view.id, at)
                .ok_or("Missing class expression")?
                .span
                .range
                .start
        } else {
            at
        };
        let class = table
            .source_classes_iter()
            .find(|c| c.file_id == view.id && c.name_span.range.start == at)
            .ok_or("Unknown class declaration")?;
        let caller = default_class_type_with_owner(table, class);
        let field = if kind == "delegate" {
            let [field] = self.fields.as_slice() else {
                return Err("Select one delegate field");
            };
            Some(field.name.as_str())
        } else {
            None
        };
        let receiver = if let Some(field) = field {
            let Some(Type::Class(ty)) = class
                .fields
                .iter()
                .find(|v| v.name.as_str() == field)
                .map(|v| &v.ty)
            else {
                return Err("Select a field with a declared class or interface type");
            };
            ty
        } else {
            &caller
        };

        let mut pending = BTreeSet::new();
        let mut names = BTreeSet::new();
        if let Some(list) = selected.as_array() {
            for selection in list {
                let spelling = selection
                    .as_str()
                    .ok_or("Expected method names or signatures")?
                    .replace(char::is_whitespace, "")
                    .replace("...", "[]");
                let name = spelling.split('(').next().unwrap_or_default();
                if !identifier(name, Lang::Java) || !pending.insert(spelling.clone()) {
                    return Err("Invalid or duplicate method selection");
                }
                names.insert(name.to_string());
            }
        } else if prefix.is_none() && (kind == "override" || !selected.is_null()) {
            return Err("Choose methods to override");
        } else {
            // Complete inherited names by prefix. By default generation
            // implements only missing abstract contracts.
            for member in self.w.members(
                self.f,
                self.class.token,
                &Site::owner(self.class),
                false,
                false,
            ) {
                let m = member.m;
                if !m.flags.intersects(
                    Flags::STATIC | Flags::FIELD | Flags::FINAL | Flags::PRIVATE | Flags::CTOR,
                ) && prefix.map_or_else(
                    || m.flags.contains(Flags::ABSTRACT),
                    |s| completion::quality(&m.name, s).is_some(),
                ) {
                    names.insert(m.name);
                }
            }
        }
        let explicit = selected.is_array();
        let writer = Writer {
            view: &view,
            w: self.w,
            f: self.f,
            table,
            class,
            receiver,
            field,
        };
        for name in names {
            let host = table.collect_methods(&caller, &name);
            let contracts = host
                .iter()
                .map(|m| (key(m), &m.symbol))
                .collect::<BTreeMap<_, _>>();
            let delegated;
            let choices = if field.is_some() {
                delegated = table.collect_methods(receiver, &name);
                &delegated
            } else {
                &host
            };
            let mut generated = false;
            for method in choices {
                let m = &method.symbol;
                if m.is_static()
                    || m.is_constructor()
                    || m.is_private()
                    || m.is_bridge_or_synthetic()
                    || !identifier(&name, Lang::Java)
                    || !m.is_public()
                        && (!m.is_protected() || field.is_some())
                        && table
                            .get_class_sym(m.owner)
                            .is_none_or(|c| c.package != class.package)
                {
                    continue;
                }
                let full = key(method);
                let contract = contracts.get(&full);
                if contract.is_some_and(|c| {
                    c.owner == class.internal_name || c.is_final() || c.is_static()
                }) || prefix.is_none() && !explicit && contract.is_none_or(|c| !c.is_abstract())
                    || kind == "implement" && !m.is_abstract()
                {
                    continue;
                }
                let short = self.w.java_spelling(self.f, &full);
                let requested = pending.remove(&full) | pending.remove(&short);
                if explicit && !requested && !pending.contains(&name) {
                    continue;
                }
                if contract.is_none() && !host.is_empty() {
                    self.watch.insert(name.clone());
                }
                let body = writer.render(method, contract.is_some());
                if prefix.is_some() && body.is_err() {
                    continue;
                }
                self.bodies.push(body?);
                generated = true;
            }
            if generated {
                pending.remove(&name);
            }
        }
        if !pending.is_empty() {
            return Err("A selected method is unavailable, final or already declared");
        }
        Ok(())
    }
}

struct Writer<'a> {
    view: &'a java::View,
    w: &'a World,
    f: &'a File,
    table: &'a SymbolTable,
    class: &'a ClassSymbol,
    receiver: &'a ClassType,
    field: Option<&'a str>,
}

impl Writer<'_> {
    fn display(&self, ty: &Type) -> String {
        self.w
            .java_spelling(self.f, &ty.to_string().replace('$', "."))
    }
    fn type_params(&self, method: &CandidateMethod) -> EditResult<String> {
        let m = &method.symbol;
        if m.type_params.is_empty() {
            return Ok(String::new());
        }
        let owner = self
            .table
            .get_class_sym(m.owner)
            .ok_or("Missing declaring class")?;
        let site = project_supertype(self.table, self.receiver, m.owner)
            .ok_or("Cannot substitute method bounds")?;
        let env = owner
            .type_params
            .iter()
            .zip(&site.args)
            .filter(|(p, _)| !m.type_params.iter().any(|t| t.name == p.name))
            .map(|(p, a)| (p.name, a.upper_bound()))
            .collect();
        let mut params = vec![];
        for p in &m.type_params {
            let mut s = p.name.as_str().to_string();
            let bounds = p
                .bounds
                .iter()
                .filter(|b| !b.is_object())
                .map(|b| self.display(&b.substitute(&env)))
                .collect::<Vec<_>>();
            if !bounds.is_empty() {
                s.push_str(" extends ");
                s.push_str(&bounds.join(" & "))
            }
            params.push(s)
        }
        Ok(format!("<{}> ", params.join(", ")))
    }
    fn target(&self, method: &CandidateMethod) -> EditResult<String> {
        if let Some(field) = self.field {
            return Ok(format!("this.{field}"));
        }
        let implements =
            |t: &Type| is_erased_subtype(self.table, t.internal_symbol(), method.symbol.owner);
        if !method.owner_is_interface || self.class.super_class.as_ref().is_some_and(implements) {
            return Ok("super".into());
        }
        // Java permits only a direct, non-redundant superinterface qualifier.
        let iface = self
            .class
            .interfaces
            .iter()
            .filter(|t| implements(t))
            .find(|t| {
                !self.class.interfaces.iter().any(|other| {
                    other != *t
                        && is_erased_subtype(
                            self.table,
                            other.internal_symbol(),
                            t.internal_symbol(),
                        )
                })
            })
            .ok_or("Cannot select a default implementation")?;
        Ok(format!("{}.super", self.display(&iface.erasure())))
    }
    fn implementation(&self, method: &CandidateMethod, names: &[String]) -> String {
        let name = method.symbol.name.as_str();
        // Satisfy a JavaBeans contract from an existing, exactly typed
        // instance field. A setter must be allowed to write the field.
        if method.symbol.type_params.is_empty() && names.len() <= 1 {
            for field in self.class.fields.iter().filter(|v| !v.is_static()) {
                let key = field.name.as_str();
                let (get, set) = java_accessors(key, &field.ty.to_string());
                if name == get && names.is_empty() && method.subst_return == field.ty {
                    return format!("return this.{key};");
                }
                if name == set
                    && !field.is_final()
                    && method.subst_return == Type::Void
                    && let [arg] = names
                    && method.subst_params[0] == field.ty
                {
                    return format!("this.{key} = {arg};");
                }
            }
        }
        let exception = self
            .w
            .java_spelling(self.f, "java.lang.UnsupportedOperationException");
        format!("throw new {exception}(\"{name}\");")
    }

    fn render(&self, method: &CandidateMethod, overrides: bool) -> EditResult<String> {
        let m = &method.symbol;
        let name = m.name.as_str();
        let result = self.display(&method.subst_return);
        let mut used = BTreeSet::new();
        let mut names = vec![];
        let mut args = vec![];
        let hints = self.view.parameter_hints(self.w, self.f, m);
        for (i, p) in method.subst_params.iter().enumerate() {
            let mut ty = self.display(p);
            let name = parameter_name(hints.get(i), i, &ty, &mut used);
            if m.is_varargs()
                && i + 1 == method.subst_params.len()
                && let Some(base) = ty.strip_suffix("[]")
            {
                ty = format!("{base}...");
            }
            args.push(format!("{ty} {name}"));
            names.push(name);
        }
        let params = args.join(", ");
        let mut throws = String::new();
        if !method.subst_throws.is_empty() {
            throws = format!(
                " throws {}",
                method
                    .subst_throws
                    .iter()
                    .map(|t| self.display(t))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let generic = self.type_params(method)?;
        let body = if self.field.is_none() && m.is_abstract() {
            self.implementation(method, &names)
        } else {
            let ret = if result == "void" { "" } else { "return " };
            format!(
                "{ret}{}.{name}({});",
                self.target(method)?,
                names.join(", ")
            )
        };
        let annotation = if overrides {
            format!("@{}\n", self.w.java_spelling(self.f, "java.lang.Override"))
        } else {
            String::new()
        };
        let access = if self.field.is_some() || m.is_public() {
            "public "
        } else if m.is_protected() {
            "protected "
        } else {
            ""
        };
        Ok(format!(
            "{annotation}{access}{generic}{result} {name}({params}){throws} {{\n    {body}\n}}"
        ))
    }
}
