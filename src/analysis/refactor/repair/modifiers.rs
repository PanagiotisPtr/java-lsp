//! Member access and modifier changes. Keep the edit on the declaration,
//! and retain the body, annotations and surrounding comments.
use super::*;

fn declaration(f: &File, i: usize) -> Option<Node<'_>> {
    f.text.warm_tree();
    let at = node(f, &f.text.tokens.get(i)?.bytes()).ok()?;
    let decl = parents(at).find(|n| {
        matches!(
            n.kind(),
            "class_declaration"
                | "method_declaration"
                | "field_declaration"
                | "constructor_declaration"
                | "local_variable_declaration"
                | "formal_parameter"
        )
    })?;
    if decl
        .named_children(&mut decl.walk())
        .filter(|n| n.kind() == "variable_declarator")
        .count()
        > 1
    {
        return None;
    }
    Some(decl)
}
fn without(f: &File, span: Range<usize>) -> Range<usize> {
    let tail = &f.text.source[span.end..];
    span.start..span.end + tail.len() - tail.trim_start_matches([' ', '\t']).len()
}

impl<'a> Repairs<'a> {
    fn modifier(
        &mut self,
        src: &File,
        i: usize,
        old: &str,
        new: &str,
        title: String,
        check: bool,
    ) -> Option<()> {
        if !self.editable(src) {
            return None;
        }
        let n = declaration(src, i)?;
        let t = &src.text;
        let mut patch = Patch::default();
        if old.is_empty() {
            let at = n.start_byte();
            patch.edit(src, at..at, format!("{new} ")).ok()?;
        } else {
            let mods = child(n, "modifiers")?;
            let found = mods.children(&mut mods.walk()).find(|v| v.kind() == old)?;
            let span = if new.is_empty() {
                without(src, found.byte_range())
            } else {
                found.byte_range()
            };
            patch.edit(src, span, new).ok()?;
        }
        if check {
            patch.signature(src, i);
        } else {
            patch.watch.insert(t.name(i).into());
        }
        self.fixes.push((title, patch));
        Some(())
    }

    pub(super) fn access(&mut self, at: Node<'_>, msg: &str) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let i = t.index(at.start_byte());
        if msg.starts_with("non-static ") {
            let (src, idx) = Resolver::new(self.w, f).at(i)?.decl?;
            let m = src
                .declared_method(idx)
                .filter(|m| !m.static_() && m.origin == Origin::Declared)?;
            let title = format!(
                "Make '{}.{}{}' static",
                simple(&m.owner),
                m.name,
                if m.field() { "" } else { "()" }
            );
            self.modifier(src, idx, "", "static", title, !m.field());
            if let Some(method) = f
                .enclosing_methods(i)
                .next()
                .filter(|m| m.static_() && !m.field())
            {
                self.modifier(
                    f,
                    method.token,
                    "static",
                    "",
                    format!("Make '{}()' not static", method.name),
                    true,
                );
            }
            return Some(());
        }
        let (target, owner) = msg.split_once(" access in ")?;
        let (symbol, visibility) = target.rsplit_once(" has ")?;
        if !matches!(visibility, "private" | "protected") {
            return None;
        }
        let (_, src, _) = self.w.source(f, &owner.replace('$', "."))?;
        let (name, args) = if let Some((name, sig)) = symbol.split_once('(') {
            (name, Some(sig.strip_suffix(')')?))
        } else {
            (symbol, None)
        };
        // Compiler messages identify the failed overload by its declared
        // parameter types. If it cannot be identified uniquely, do nothing.
        let m = unique(src.methods.iter().filter(|m| {
            if m.origin != Origin::Declared
                || m.owner != owner.replace('$', ".")
                || m.name != name
                || m.field() != args.is_none()
            {
                return false;
            }
            if let Some(sig) = args {
                let types = m
                    .args
                    .iter()
                    .map(|ty| self.w.scoped_ty(src, m.token, &m.owner, ty))
                    .collect::<Vec<_>>();
                let sig = sig.replace(' ', "");
                if types.join(",").replace(' ', "") != sig
                    && m.args.join(",").replace(' ', "") != sig
                {
                    return false;
                }
            }
            true
        }))?;
        let member = format!(
            "{}.{}{}",
            simple(&m.owner),
            name,
            if m.field() { "" } else { "()" }
        );
        for (access, label) in [
            ("", "package-private"),
            ("protected", "protected"),
            ("public", "public"),
        ] {
            if access == visibility || access.is_empty() && f.pkg != src.pkg {
                continue;
            }
            self.modifier(
                src,
                m.token,
                visibility,
                access,
                format!("Make '{member}' {label}"),
                false,
            );
        }
        Some(())
    }

    pub(super) fn not_final(&mut self, at: Node<'_>) -> Option<()> {
        let f = self.f;
        let i = f.text.index(at.start_byte());
        let (src, j) = Resolver::new(self.w, f).at(i)?.decl?;
        let name = if let Some(m) = src.declared_method(j).filter(|m| m.field()) {
            format!("{}.{}", simple(&m.owner), m.name)
        } else {
            src.text.name(j).to_string()
        };
        self.modifier(
            src,
            j,
            "final",
            "",
            format!("Make '{name}' not final"),
            false,
        )
    }

    pub(super) fn field_init(&mut self, at: Node<'_>) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let i = t.index(at.start_byte());
        let m = f
            .declared_method(i)
            .filter(|m| m.field() && m.origin == Origin::Declared && m.body.is_empty())?;
        let v = parents(at).find(|n| n.kind() == "variable_declarator")?;
        if v.child_by_field_name("value").is_some() {
            return None;
        }
        let name = &m.name;
        let value = super::declarations::default_value(&m.result);
        self.replace(
            &format!("Initialize variable '{name}'"),
            v.end_byte()..v.end_byte(),
            format!(" = {value}"),
        );
        self.modifier(f, i, "final", "", format!("Make '{name}' not final"), false);
        if m.static_() {
            return None;
        }
        let class = f.owner(i)?;
        if class
            .flags
            .intersects(Flags::INTERFACE | Flags::RECORD | Flags::ENUM)
        {
            return None;
        }
        let mut ctor = Patch::default();
        let ctors = f
            .methods
            .iter()
            .filter(|c| {
                c.owner == m.owner && c.flags.contains(Flags::CTOR) && c.token != class.token
            })
            .collect::<Vec<_>>();
        let init = format!("this.{name} = {value};");
        if ctors.is_empty() {
            let access = if class.flags.contains(Flags::PUBLIC) {
                "public "
            } else if class.flags.contains(Flags::PROTECTED) {
                "protected "
            } else if class.flags.contains(Flags::PRIVATE) {
                "private "
            } else {
                ""
            };
            let body = format!("{access}{}() {{\n    {init}\n}}", simple(&m.owner));
            f.insert_members(class, vec![body], &mut ctor).ok()?;
        } else {
            for c in ctors {
                let decl = declaration(f, c.token)?;
                let body = decl.child_by_field_name("body")?;
                let mut pos = body.start_byte() + 1;
                if let Some(call) = child(body, "explicit_constructor_invocation") {
                    if child(call, "this").is_some()
                        || t.source[call.byte_range()].starts_with("this")
                    {
                        continue;
                    }
                    pos = call.end_byte()
                }
                let nl = t.line_ending();
                let base = indent(t, body.start_byte());
                let unit = if base.contains('\t') { "\t" } else { "    " };
                ctor.edit(f, pos..pos, format!("{nl}{base}{unit}{init}{nl}{base}"))
                    .ok()?;
            }
        }
        self.fixes.push(("Initialize in constructor".into(), ctor));
        Some(())
    }

    pub(super) fn override_issue(&mut self, at: Node<'_>, msg: &str) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let i = t.index(at.start_byte());
        if msg.contains("does not override abstract method") {
            let c = f.owner(i)?;
            if c.flags.intersects(
                Flags::ABSTRACT | Flags::ENUM | Flags::INTERFACE | Flags::FINAL | Flags::RECORD,
            ) {
                return None;
            }
            self.modifier(
                f,
                c.token,
                "",
                "abstract",
                format!("Make '{}' abstract", simple(&c.name)),
                true,
            );
        } else if msg.contains("does not override or implement") {
            let ann = parents(at).find(|n| n.kind() == "marker_annotation")?;
            if !matches!(
                &t.source[ann.byte_range()],
                "@Override" | "@java.lang.Override"
            ) {
                return None;
            }
            let row = t.line_start(t.row(ann.start_byte()));
            let mut range = without(f, ann.byte_range());
            if t.source[row..range.start].trim().is_empty()
                && t.source[range.end..].starts_with(t.line_ending())
            {
                range = row..range.end + t.line_ending().len();
            }
            self.replace("Remove annotation", range, String::new());
            if let Some(method) = parents(ann).find(|n| n.kind() == "method_declaration")
                && let Some(name) = method.child_by_field_name("name")
                && let Ok(patch) = interface::build(self.w, f, name.byte_range(), &Value::Null)
            {
                self.fixes.push((
                    format!(
                        "Extract method '{}' to new interface",
                        &t.source[name.byte_range()]
                    ),
                    patch,
                ));
            }
        } else if let Some((_, ty)) = msg.split_once("does not throw ") {
            let method = declaration(f, i)?;
            let throws = child(method, "throws")?;
            let types = arguments(throws);
            let k = types
                .iter()
                .position(|v| self.w.ty_at(f, i, &t.source[v.byte_range()]) == ty)?;
            let span = if types.len() == 1 {
                method.child_by_field_name("parameters")?.end_byte()..throws.end_byte()
            } else if k > 0 {
                types[k - 1].end_byte()..types[k].end_byte()
            } else {
                types[0].start_byte()..types[1].start_byte()
            };
            if t.comments.iter().any(|c| span.contains(&c.start())) {
                return None;
            }
            let mut patch = Patch::default();
            patch.edit(f, span, "").ok()?;
            patch.signature(f, i);
            patch.narrow_throws = true;
            self.fixes.push((
                format!("Remove '{}' from '{}()' throws list", simple(ty), t.name(i)),
                patch,
            ));
        }
        Some(())
    }
}
