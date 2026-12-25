//! Java declarations at a class-body cursor use the same generator as
//! explicit override, implementation and accessor actions.
use super::*;

struct Slot<'a> {
    class: &'a crate::syntax::Class,
    access: &'a str,
    annotated: bool,
    result: Option<&'a str>,
}

impl File {
    pub(super) fn template_declaration(&self, at: usize) -> bool {
        self.declaration_slot(at)
            .is_some_and(|s| !s.annotated && s.result.is_none() && s.access.is_empty())
    }
    fn declaration_slot(&self, at: usize) -> Option<Slot<'_>> {
        let t = &self.text;
        let class = self.owner(at)?;
        if !class.body.contains(&at) || class.flags.intersects(Flags::INTERFACE | Flags::ANNOTATION)
        {
            return None;
        }
        let token = t.tokens.get(at)?.bytes();
        let node = t
            .tree
            .get()?
            .root_node()
            .named_descendant_for_byte_range(token.start, token.end)?;
        let mut start = at;
        let mut result = None;
        let mut parent = node.parent()?;
        // A partial declaration on its own line can be mistaken for
        // the return type of the following method, e.g. psv before void.
        if parent.kind() == "method_declaration"
            && parent.has_error()
            && parent.start_byte() == token.start
            && let Some(next) = t.tokens.get(at + 1)
            && t.row(next.start()) > t.row(token.end)
            && parent
                .child_by_field_name("parameters")
                .is_some_and(|p| p.start_byte() > next.start())
        {
            parent = parent.parent()?;
        }
        // Before '(' arrives the parser sees 'public void ru' as a field.
        if parent.kind() == "variable_declarator"
            && parent.child_by_field_name("name") == Some(node)
        {
            let field = parent.parent()?;
            if field.kind() != "field_declaration" || !matches!(t.word(at + 1), "" | "}" | ";") {
                return None;
            }
            let ty = field.child_by_field_name("type")?;
            result = Some(&t.source[ty.byte_range()]);
            start = t.index(ty.start_byte());
            parent = field;
        }
        while matches!(
            parent.kind(),
            "ERROR" | "field_declaration" | "modifiers" | "enum_body_declarations"
        ) {
            parent = parent.parent()?;
        }
        // Never suggest a declaration in an expression or initializer.
        if !matches!(parent.kind(), "class_body" | "enum_body")
            || t.index(parent.start_byte()) != class.body.start
            || class.flags.contains(Flags::ENUM)
                && !(class.body.start..at).any(|i| t.word(i) == ";")
        {
            return None;
        }
        let mut i = start.checked_sub(1)?;
        let access = match t.word(i) {
            name @ ("public" | "protected") => {
                i = i.checked_sub(1)?;
                name
            }
            _ => "",
        };
        let annotated = t.word(i) == "Override";
        if annotated {
            let width = if t.word(i.wrapping_sub(1)) == "@" {
                2
            } else if i >= 5
                && &t.source[t.tokens[i - 5].start()..t.tokens[i].end()] == "@java.lang.Override"
            {
                6
            } else {
                return None;
            };
            i = i.checked_sub(width)?;
        }
        matches!(t.word(i), "{" | ";" | "}").then_some(Slot {
            class,
            access,
            annotated,
            result,
        })
    }
}

impl World {
    pub(super) fn declarations(
        &self,
        f: &File,
        at: usize,
        prefix: &str,
        items: &mut Items,
    ) -> bool {
        if f.text.lang != Lang::Java || prefix.is_empty() {
            return false;
        }
        let Some(slot) = f.declaration_slot(at) else {
            return false;
        };
        let indent = refactor::indent(&f.text, f.text.tokens[at].start());
        let unit = if indent.contains('\t') { "\t" } else { "    " };
        let line = if self.snippets && self.completion_edits {
            "\n".to_owned()
        } else {
            format!("{}{indent}", f.text.line_ending())
        };
        for body in self.declaration_bodies(f, slot.class, at, prefix, slot.annotated) {
            let code = body
                .strip_prefix("@Override\n")
                .or_else(|| body.strip_prefix("@java.lang.Override\n"))
                .unwrap_or(&body);
            let Some((signature, _)) = code.split_once(" {\n") else {
                continue;
            };
            let Some((name, _)) = signature.split_once('(') else {
                continue;
            };
            let Some(label) = name.split_whitespace().last() else {
                continue;
            };
            let Some(rank) = quality(label, prefix) else {
                continue;
            };
            let insert = match slot.access {
                "" if slot.result.is_some() => code,
                "public" => code
                    .trim_start_matches("public ")
                    .trim_start_matches("protected "),
                "protected" if code.starts_with("public ") => continue,
                "protected" => code.trim_start_matches("protected "),
                _ if slot.annotated => code,
                _ => &body,
            };
            let code = if let Some(result) = slot.result {
                let Some(rest) = insert
                    .strip_prefix(result)
                    .and_then(|s| s.strip_prefix(' '))
                else {
                    continue;
                };
                if !rest.starts_with(label) {
                    continue;
                }
                rest
            } else {
                insert
            };
            let mut insert = code.replace("    ", unit);
            if self.snippets {
                insert = insert.replace('\\', "\\\\").replace('$', "\\$");
                if let Some(pos) = insert.find(&format!("\n{unit}")) {
                    insert.insert_str(pos + 1 + unit.len(), "$0")
                }
            }
            let mut row = json!({"label":label,"kind":15,"detail":signature,"insertText":insert.replace('\n',&line)});
            if self.snippets {
                row["insertTextFormat"] = json!(2);
            }
            items.rows.push(((false, rank), row));
        }
        true
    }
}
