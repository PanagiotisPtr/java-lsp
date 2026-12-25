use super::*;

pub(super) fn default_value(ty: &str) -> &'static str {
    match ty {
        "boolean" => "false",
        "char" => r"'\0'",
        "byte" | "short" | "int" | "long" | "float" | "double" => "0",
        _ => "null",
    }
}

impl Repairs<'_> {
    pub(super) fn variable(&mut self, id: Node<'_>, ty: &str, search: &Search) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let i = t.index(id.start_byte());
        let name = t.name(i);
        let value = if ty == "String" {
            r#""""#
        } else {
            default_value(ty)
        };
        let parent = id.parent()?;
        let assignment = parent.kind() == "assignment_expression"
            && parent.child_by_field_name("left") == Some(id);
        if !assignment
            && name.chars().any(char::is_uppercase)
            && !name.chars().any(char::is_lowercase)
            && let Some(class) = f.owner(i)
        {
            let mut field = Patch::default();
            field.lexical = true;
            field.watch.insert(name.into());
            if f.insert_members(
                class,
                vec![format!("private static final {ty} {name} = {value};")],
                &mut field,
            )
            .is_ok()
            {
                self.fixes.push((
                    format!(
                        "Create constant field '{name}' in '{}'",
                        simple(&class.name)
                    ),
                    field,
                ));
            }
        }
        let method = f
            .enclosing_methods(i)
            .next()
            .filter(|m| !m.field() && m.body.contains(&i))?;
        if let Some(patch) = search.add_parameter(f, method, name, ty, value) {
            self.fixes
                .push((format!("Create parameter '{name}'"), patch));
        }
        // A declaration can directly replace the first assignment only
        // in a block. Keep the original expression and its comments intact.
        let stmt = parents(id)
            .take_while(|n| !matches!(n.kind(), "lambda_expression" | "class_body"))
            .find(|n| {
                n.parent()
                    .is_some_and(|p| matches!(p.kind(), "block" | "constructor_body"))
            })?;
        if stmt.kind() == "explicit_constructor_invocation" {
            return None;
        }
        let pos = stmt.start_byte();
        let text = if assignment
            && t.word(i + 1) == "="
            && pos == id.start_byte()
            && parent.parent() == Some(stmt)
        {
            format!("{ty} ")
        } else {
            let nl = t.line_ending();
            let base = indent(t, pos);
            let sep = if t.source[t.line_start(t.row(pos))..pos].trim().is_empty() {
                format!("{nl}{base}")
            } else {
                " ".into()
            };
            format!("{ty} {name} = {value};{sep}")
        };
        let mut patch = Patch::default();
        patch.lexical = true;
        patch.watch.insert(name.into());
        patch.edit(f, pos..pos, text).ok()?;
        self.fixes
            .push((format!("Create local variable '{name}'"), patch));
        Some(())
    }

    pub(super) fn initialize(&mut self, at: Node<'_>) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let b = f
            .binding(t.index(at.start_byte()))
            .filter(|b| !b.parameter && b.value.is_empty())?;
        let name = t.tokens.get(b.token)?;
        let decl = node(f, &name.bytes()).ok()?.parent()?;
        if decl.kind() != "variable_declarator"
            || decl.parent()?.kind() != "local_variable_declaration"
            || decl.child_by_field_name("value").is_some()
        {
            return None;
        }
        let at = decl.end_byte();
        self.replace(
            &format!("Initialize variable '{}'", t.name(b.token)),
            at..at,
            format!(" = {}", default_value(&b.ty)),
        );
        Some(())
    }

    pub(super) fn return_value(&mut self, stmt: Node<'_>) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let decl = parents(stmt)
            .find(|n| matches!(n.kind(), "method_declaration" | "lambda_expression"))?;
        let ty = decl.child_by_field_name("type")?;
        let i = t.index(decl.child_by_field_name("name")?.start_byte());
        let args = arguments(stmt);
        let (old, new) = match args.as_slice() {
            [] => {
                let old = &t.source[ty.byte_range()];
                if old == "void" {
                    return None;
                }
                let pos = stmt.start_byte() + "return".len();
                self.replace(
                    "Add return value",
                    pos..pos,
                    format!(" {}", default_value(old)),
                );
                (old, "void".to_owned())
            }
            [expr] if &t.source[ty.byte_range()] == "void" => {
                let range = t.index(expr.start_byte())..t.index(expr.end_byte() - 1) + 1;
                if signature::pure(f, &range)
                    && !t
                        .comments
                        .iter()
                        .any(|c| stmt.byte_range().contains(&c.start()))
                {
                    let end = stmt.next_named_sibling().is_none()
                        && stmt.parent() == decl.child_by_field_name("body");
                    if end {
                        self.replace("Delete return statement", stmt.byte_range(), String::new());
                    } else {
                        self.replace("Remove return value", expr.byte_range(), String::new());
                    }
                }
                let actual = self.w.java(f)?.selection(expr.byte_range())?;
                ("void", self.source_type(f, &actual))
            }
            _ => return None,
        };
        if old != new {
            self.signature(
                f,
                i,
                &format!("Make '{}()' return '{new}'", t.name(i)),
                ty.byte_range(),
                new,
            );
        }
        Some(())
    }

    pub(super) fn missing_return(&mut self, at: Node<'_>) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let method =
            parents(at).find(|p| matches!(p.kind(), "lambda_expression" | "method_declaration"))?;
        let ty = method.child_by_field_name("type")?;
        let body = method.child_by_field_name("body")?;
        let stop = body.end_byte().checked_sub(1)?;
        if t.source.as_bytes().get(stop) != Some(&b'}') {
            return None;
        }
        let old = &t.source[ty.byte_range()];
        let outer = indent(t, method.start_byte());
        let unit = if outer.contains('\t') { "\t" } else { "    " };
        let nl = t.line_ending();
        let value = default_value(old);
        let line = t.line_start(t.row(stop));
        let (start, text) = if t.source[line..stop].trim().is_empty() {
            (line, format!("{outer}{unit}return {value};{nl}"))
        } else {
            (stop, format!(" return {value}; "))
        };
        self.replace("Add 'return' statement", start..start, text);

        // A return type change may discard constants or local reads.
        // Never remove evaluation of a call or other observable operation.
        let name = t.index(method.child_by_field_name("name")?.start_byte());
        let mut patch = Patch::default();
        for i in t.index(body.start_byte())..t.index(stop) {
            if t.word(i) != "return" || t.word(i + 1) == ";" {
                continue;
            }
            let stmt = node(f, &t.tokens[i].bytes()).ok()?;
            if parents(stmt)
                .find(|p| matches!(p.kind(), "lambda_expression" | "method_declaration"))
                != Some(method)
            {
                continue;
            }
            let end = t.index(stmt.end_byte() - 1);
            if stmt.kind() != "return_statement"
                || t.word(end) != ";"
                || !signature::pure(f, &(i + 1..end))
            {
                return None;
            }
            let span = t.tokens[i].end()..t.tokens[end].start();
            if t.comments.iter().any(|c| span.contains(&c.start())) {
                return None;
            }
            patch.edit(f, span, "").ok()?;
        }
        patch.edit(f, ty.byte_range(), "void").ok()?;
        patch.signature(f, name);
        self.fixes
            .push((format!("Make '{}()' return 'void'", t.name(name)), patch));
        Some(())
    }

    pub(super) fn constructor(&mut self, at: Node<'_>) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let creation = parents(at).find(|p| p.kind() == "object_creation_expression")?;
        let target = creation.child_by_field_name("type")?;
        let i = t.index(target.start_byte());
        let name = self.w.ty_at(f, i, &t.source[target.byte_range()]);
        let (_, src, idx) = self.w.source(f, types::base(&name))?;
        let class = src.classes.iter().find(|c| c.token == idx)?;
        if !self.editable(src)
            || class.flags.intersects(
                Flags::INTERFACE | Flags::RECORD | Flags::ENUM | Flags::LOCAL | Flags::ANNOTATION,
            )
            || class.body.is_empty()
            || src.text.word(class.body.end - 1) != "}"
        {
            return None;
        }
        let list = creation.child_by_field_name("arguments")?;
        let open = t.index(list.start_byte());
        let args = f.arguments(open, false)?;
        if !args.is_empty()
            && args.iter().all(|r| signature::pure(f, r))
            && !t
                .comments
                .iter()
                .any(|c| list.byte_range().contains(&c.start()))
        {
            self.replace("Remove redundant arguments", list.byte_range(), "()".into());
        }
        let view = self.w.java(f).filter(|v| !v.partial)?;
        let params = self.parameters(src, &view, list)?;
        let name = simple(&class.name);
        let mut patch = Patch::default();
        patch.watch.insert(name.into());
        let mut additions = vec![];
        // Declaring a constructor removes the default constructor. Preserve
        // existing construction, including from code outside the workspace.
        if !params.is_empty()
            && !src.methods.iter().any(|m| {
                m.owner == class.name && m.flags.contains(Flags::CTOR) && m.token != class.token
            })
        {
            let access = if class.flags.contains(Flags::PUBLIC) {
                "public "
            } else if class.flags.contains(Flags::PRIVATE) {
                "private "
            } else if class.flags.contains(Flags::PROTECTED) {
                "protected "
            } else {
                ""
            };
            additions.push(format!("{access}{name}() {{}}"));
        }
        let access = if f.pkg != src.pkg { "public " } else { "" };
        additions.push(format!(
            "{access}{name}({}) {{\n    throw new UnsupportedOperationException(\"{name}\");\n}}",
            params.join(", ")
        ));
        src.insert_members(class, additions, &mut patch).ok()?;
        self.fixes.push(("Create constructor".into(), patch));
        Some(())
    }
}

impl Repairs<'_> {
    pub(super) fn super_constructor(&mut self, at: Node<'_>) -> Option<()> {
        use ristretto_compiler::types::Type;
        let f = self.f;
        let t = &f.text;
        let i = t.index(at.start_byte());
        let target = f.classes.iter().find(|c| c.token == i)?;
        if !self.editable(f)
            || target
                .flags
                .intersects(Flags::INTERFACE | Flags::ENUM | Flags::RECORD | Flags::LOCAL)
            || f.methods.iter().any(|m| {
                m.owner == target.name && m.flags.contains(Flags::CTOR) && m.token != target.token
            })
        {
            return None;
        }
        let view = self.w.java(f)?;
        let symbols = view.db.symbols().for_file(view.id);
        let class = symbols.source_classes_iter().find(|c| {
            c.file_id == view.id && c.name_span.range.start == view.byte(at.start_byte())
        })?;
        let Type::Class(site) = class.super_class.as_ref()? else {
            return None;
        };
        let parent = symbols.get_class_sym(site.internal_name)?;
        let subst = parent
            .type_params
            .iter()
            .zip(site.args.iter())
            .map(|(p, a)| (p.name, a.upper_bound()))
            .collect();
        let ctors = parent
            .methods
            .iter()
            .filter(|m| {
                m.is_constructor()
                    && !m.params.is_empty()
                    && m.type_params.is_empty()
                    && m.access_flags & 2 == 0
                    && (m.access_flags & 5 != 0 || parent.package == class.package)
            })
            .take(8)
            .collect::<Vec<_>>();
        let name = simple(&target.name);
        for m in &ctors {
            let display = |ty: &Type| {
                self.source_type(f, &ty.substitute(&subst).to_string().replace('$', "."))
            };
            let mut used = BTreeSet::new();
            let mut params = vec![];
            let mut args = vec![];
            for (j, ty) in m.params.iter().enumerate() {
                let ty = display(ty);
                let mut hint = m.param_names.get(j).cloned().unwrap_or_default();
                if !identifier(&hint, Lang::Java) || hint == format!("arg{j}") {
                    let short = simple(types::base(&ty));
                    hint = short
                        .chars()
                        .next()?
                        .to_lowercase()
                        .chain(short.chars().skip(1))
                        .collect();
                    if !identifier(&hint, Lang::Java) {
                        hint = "value".into()
                    }
                }
                let param = (1..)
                    .map(|k| {
                        if k == 1 {
                            hint.clone()
                        } else {
                            format!("{hint}{k}")
                        }
                    })
                    .find(|s| used.insert(s.clone()))?;
                params.push(format!("{ty} {param}"));
                args.push(param);
            }
            let throws = if m.throws.is_empty() {
                String::new()
            } else {
                format!(
                    " throws {}",
                    m.throws.iter().map(display).collect::<Vec<_>>().join(", ")
                )
            };
            let signature = params.join(", ");
            let ctor = format!(
                "public {name}({signature}){throws} {{\n    super({});\n}}",
                args.join(", ")
            );
            let mut patch = Patch::default();
            patch.signature(f, i);
            f.insert_members(target, vec![ctor], &mut patch).ok()?;
            let mut title = "Create constructor matching super".to_string();
            if ctors.len() > 1 {
                title.push_str(&format!("({signature})"))
            }
            self.fixes.push((title, patch));
        }
        Some(())
    }
}
