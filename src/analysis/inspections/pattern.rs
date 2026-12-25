//! Replace a cast only on a path still governed by the same instanceof
//! test. Keep the existing binding for callers of the local, including lambdas.
use super::*;
use java::expected::parents;
use refactor::Patch;

pub(in crate::analysis) struct Pattern {
    local: usize,
    existing: Option<usize>,
    ty: Range<usize>,
    decl: Range<usize>,
    cast: Range<usize>,
    final_: bool,
    repeated: bool,
}

fn unparen(mut n: Node<'_>) -> Option<Node<'_>> {
    while n.kind() == "parenthesized_expression" {
        n = first(n)?;
    }
    Some(n)
}

impl<'a> Inspect<'a> {
    pub(super) fn pattern(&mut self, var: Node<'a>, cast: Node<'a>, tested: usize) -> Option<()> {
        let f = self.r.f;
        let t = &f.text;
        if self.probing || self.r.w.libraries(f).release < 16 || var.kind() != "variable_declarator"
        {
            return None;
        }
        let decl = var.parent()?;
        let name = var.child_by_field_name("name")?;
        let declared = decl.child_by_field_name("type")?;
        let cast_type = cast.child_by_field_name("type")?;
        let value = unparen(cast.child_by_field_name("value")?)?;
        let at = t.tokens.get(tested)?.bytes();
        let node = t
            .tree
            .get()?
            .root_node()
            .named_descendant_for_byte_range(at.start, at.end)?;
        let test = parents(node).find(|n| n.kind() == "instanceof_expression")?;
        let left = unparen(test.child_by_field_name("left")?)?;
        let ty = test.child_by_field_name("right")?;
        let resolved = |n| self.r.w.ty_at(f, self.at(n), self.src(n));
        let target = resolved(cast_type);
        let checked = resolved(ty);
        let existing = test.child_by_field_name("name").map(|n| self.at(n));
        // A raw type test also proves List<?>. It cannot prove List<String>.
        let reifiable = existing.is_none()
            && checked == types::base(&target)
            && target.ends_with('>')
            && types::arguments(&target).iter().all(|arg| *arg == "?");

        if decl.kind() != "local_variable_declaration"
            || test.end_byte() > decl.start_byte()
            || left.kind() != "identifier"
            || value.kind() != "identifier"
            || f.binding(self.at(left))?.token != f.binding(self.at(value))?.token
            // A local class can change what an identical type name denotes
            // between the instanceof expression and the cast.
            || f.classes.iter().any(|c| c.flags.contains(Flags::LOCAL)
                && (tested..self.at(var)).contains(&c.token)
                && (self.at(declared)..self.at(value)).any(|i|t.name(i)==t.name(c.token)))
            || target != checked && !reifiable
            || self.src(declared) != "var" && resolved(declared) != target
            || var.child_by_field_name("dimensions").is_some()
            || decl
                .named_children(&mut decl.walk())
                .filter(|n| n.kind() == "variable_declarator")
                .count()
                != 1
        {
            return None;
        }
        let modifiers = t.source[decl.start_byte()..declared.start_byte()].trim();
        if !matches!(modifiers, "" | "final")
            || self.src(ty).contains('@')
            || self.src(cast_type).contains(['&', '@'])
            || self.src(declared).contains('@')
        {
            return None;
        }
        let pattern = Pattern {
            local: self.at(name),
            existing,
            ty: ty.byte_range(),
            cast: if reifiable {
                cast_type.byte_range()
            } else {
                ty.byte_range()
            },
            decl: decl.byte_range(),
            final_: modifiers == "final",
            // Hoisting a reassigned local out of a loop would keep its old
            // value on the next iteration instead of repeating the cast.
            repeated: parents(decl)
                .take_while(|n| n.start_byte() > test.start_byte())
                .any(|n| {
                    matches!(
                        n.kind(),
                        "for_statement"
                            | "enhanced_for_statement"
                            | "while_statement"
                            | "do_statement"
                            | "lambda_expression"
                    )
                }),
        };
        self.warn(
            name.byte_range(),
            "PatternVariableCanBeUsed",
            &format!(
                "Variable '{}' can be replaced with a pattern variable",
                self.src(name)
            ),
            Some(Fix::Pattern(pattern)),
        );
        Some(())
    }
}

impl Pattern {
    pub(in crate::analysis) fn patch(self, f: &File) -> Option<Patch> {
        let t = &f.text;
        if t.comments.iter().any(|c| self.decl.contains(&c.start())) {
            return None;
        }
        let mut patch = Patch::default();
        patch.lexical = true;
        let old = t.name(self.local);
        let first = t.index(self.ty.end);
        let mut name = old.to_owned();
        if let Some(i) = self.existing {
            name = t.name(i).to_owned();
            patch.anchor(f, self.local, t.tokens[i].start(), 0);
        } else {
            // Moving the declaration into the test can shadow an earlier
            // field read or an existing local inside the branch.
            if (first..self.local).any(|i| t.name(i) == old) {
                name = patch.local(f, old);
            }
            let prefix = if self.final_ { "final " } else { "" };
            let header = format!("{prefix}{} ", &t.source[self.cast]);
            patch.anchor(f, self.local, self.ty.start, header.len());
            patch.edit(f, self.ty, format!("{header}{name}")).ok()?;
        }
        patch.watch.extend([old.to_owned(), name.clone()]);
        let binding = f.binding(self.local)?;
        for i in first..binding.scope.end {
            if i == self.local || ![old, name.as_str()].contains(&t.name(i)) {
                continue;
            }
            let Some(b) = f.binding(i) else { continue };
            if (self.existing.is_some() || self.repeated)
                && (Some(b.token) == self.existing || b.token == self.local)
                && refactor::writes(t, i)
            {
                return None;
            }
            if b.token == self.local {
                patch.check(f, i);
                if old != name {
                    patch.edit(f, t.tokens[i].bytes(), &name).ok()?;
                }
            }
        }
        // Remove a whole line if possible. Keep any trailing comment at
        // its original indentation and preserve CRLF in the surrounding code.
        let mut span = self.decl;
        let line = t.line_start(t.row(span.start))..t.line_start(t.row(span.end) + 1);
        let tail = &t.source[span.end..line.end];
        if t.source[line.start..span.start].trim().is_empty() && tail.trim().is_empty() {
            span = line;
        } else {
            span.end += tail.len() - tail.trim_start_matches([' ', '\t']).len();
        }
        patch.edit(f, span, "").ok()?;
        Some(patch)
    }
}
