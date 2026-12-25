//! Use the compiler's selector type, enum declaration order and sealed
//! hierarchy. Never evaluate the selector a second time to build a message.
use super::*;

impl Repairs<'_> {
    pub(super) fn missing_branches(&mut self, at: Node<'_>) -> Option<()> {
        let switch = parents(at).find(|n| n.kind() == "switch_expression")?;
        let body = switch.child_by_field_name("body")?;
        let rules = arguments(body);
        let arrow = rules.first().is_none_or(|n| n.kind() == "switch_rule");
        let f = self.f;
        let t = &f.text;
        let end = body.end_byte() - 1;
        let base = indent(t, switch.start_byte());
        let nl = t.line_ending();
        let unit = if base.contains('\t') { "\t" } else { "    " };
        let line = t.line_start(t.row(end));
        let standalone = t.source[line..end].trim().is_empty();
        let pos = if standalone { line } else { end };
        let margin = rules
            .first()
            .map(|n| indent(t, n.start_byte()))
            .filter(|s| s.len() > base.len())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{base}{unit}"));
        let add = |labels: &[String]| {
            let mut out = if standalone {
                String::new()
            } else {
                nl.to_owned()
            };
            for label in labels {
                let delimiter = if arrow { " -> " } else { ": " };
                out.push_str(&format!("{margin}{label}{delimiter}throw new IllegalStateException(\"Unhandled case\");{nl}"));
            }
            if !standalone {
                out.push_str(base)
            }
            out
        };
        self.replace(
            "Create 'default' branch",
            pos..pos,
            add(&["default".to_owned()]),
        );
        let view = self.w.java(f)?;
        let selector = switch.child_by_field_name("condition")?.named_child(0)?;
        let expr = view
            .db
            .innermost_expr_at_offset(view.id, view.byte(selector.end_byte() - 1))?;
        let ty = view.db.unit_sema(view.id)?.get_type(expr.id);
        let table = view.db.symbols().for_file(view.id);
        let class = table.get_class_sym(ty.internal_symbol())?;
        let mut covered = BTreeSet::new();
        for rule in rules {
            let label = child(rule, "switch_label")?;
            for n in arguments(label) {
                let text = &t.source[n.byte_range()];
                if n.kind() == "pattern" {
                    covered.insert(simple(text.split_whitespace().next()?));
                } else {
                    covered.insert(simple(text));
                }
            }
        }
        let mut missing = vec![];
        let mut labels = vec![];
        for name in &class.enum_constants {
            if !covered.contains(name.as_str()) {
                labels.push(format!("case {name}"));
                missing.push(format!("'{name}'"));
            }
        }
        if class.enum_constants.is_empty() && self.w.libraries(f).release >= 21 {
            for sub in &class.permitted_subclasses {
                let ty = sub.replace(['/', '$'], ".");
                let short = simple(&ty);
                if covered.contains(short) {
                    continue;
                }
                let var = (0..100)
                    .map(|i| {
                        if i == 0 {
                            "value".to_owned()
                        } else {
                            format!("value{i}")
                        }
                    })
                    .find(|v| !f.vars.iter().any(|b| t.word(b.token) == v))?;
                labels.push(format!("case {} {var}", self.source_type(f, &ty)));
                missing.push(format!("'{short}'"));
            }
        }
        let title = match missing.as_slice() {
            [] => return None,
            [name] => format!("Create missing branch {name}"),
            [a, b] => format!("Create missing branches {a} and {b}"),
            other if other.len() <= 256 => format!("Create {} missing branches", other.len()),
            _ => return None,
        };
        self.replace(&title, pos..pos, add(&labels));
        Some(())
    }
}
