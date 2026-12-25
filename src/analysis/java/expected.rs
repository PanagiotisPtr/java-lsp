//! Target types shared by smart completion and Java compiler fixes.
use super::*;
use tree_sitter::Node;

pub(in crate::analysis) fn parents(n: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(Some(n), Node::parent)
}
pub(in crate::analysis) fn arguments(list: Node<'_>) -> Vec<Node<'_>> {
    list.named_children(&mut list.walk())
        .filter(|n| !n.kind().ends_with("comment"))
        .collect()
}

impl<'a> Resolver<'a> {
    pub(in crate::analysis) fn expected_java(&self, n: Node<'_>) -> Option<String> {
        let view = self.java.as_deref()?;
        let t = &self.f.text;
        let mut current = n;
        while let Some(p) = current.parent() {
            if p.kind() != "switch_expression"
                && p.child_by_field_name("condition") == Some(current)
            {
                return Some("boolean".into());
            }
            let value = match p.kind() {
                "parenthesized_expression" | "ternary_expression" => {
                    current = p;
                    continue;
                }
                "binary_expression"
                    if matches!(
                        p.child_by_field_name("operator")
                            .map(|op| &t.source[op.byte_range()]),
                        Some("&&" | "||")
                    ) =>
                {
                    return Some("boolean".into());
                }
                "unary_expression" if t.source[p.byte_range()].starts_with('!') => {
                    return Some("boolean".into());
                }
                "binary_expression" => {
                    let other = if p.child_by_field_name("left") == Some(current) {
                        "right"
                    } else {
                        "left"
                    };
                    let ty = view.selection(p.child_by_field_name(other)?.byte_range())?;
                    if matches!(
                        ty.as_str(),
                        "int"
                            | "byte"
                            | "short"
                            | "char"
                            | "long"
                            | "boolean"
                            | "float"
                            | "double"
                            | "java.lang.String"
                    ) || p
                        .child_by_field_name("operator")
                        .is_some_and(|op| matches!(&t.source[op.byte_range()], "==" | "!="))
                    {
                        return Some(ty);
                    }
                    return None;
                }
                "array_access" if p.child_by_field_name("index") == Some(current) => {
                    return Some("int".into());
                }
                "array_initializer" => {
                    let decl = p.parent()?;
                    if decl.kind() == "array_creation_expression" {
                        return Some(
                            t.source[decl.child_by_field_name("type")?.byte_range()].into(),
                        );
                    }
                    let ty = decl.parent()?.child_by_field_name("type")?;
                    return Some(t.source[ty.byte_range()].strip_suffix("[]")?.trim().into());
                }
                "lambda_expression" => {
                    return view
                        .functional_signature(self.f, p.byte_range())
                        .map(|s| s.1);
                }
                "argument_list" => {
                    let args = arguments(p);
                    let index = args.iter().position(|a| *a == current)?;
                    return self.parameter_goal(p, index);
                }
                "return_statement" => {
                    let owner = parents(p)
                        .find(|a| matches!(a.kind(), "method_declaration" | "lambda_expression"))?;
                    if owner.kind() == "lambda_expression" {
                        return view
                            .functional_signature(self.f, owner.byte_range())
                            .map(|s| s.1);
                    }
                    owner.child_by_field_name("type")?
                }
                "variable_declarator" => p.parent()?.child_by_field_name("type")?,
                "assignment_expression" => {
                    let other = if p.child_by_field_name("left") == Some(current) {
                        "right"
                    } else {
                        "left"
                    };
                    return view.selection(p.child_by_field_name(other)?.byte_range());
                }
                "expression_statement" if p.parent().is_some_and(|s| s.kind() == "switch_rule") => {
                    current = parents(p).find(|s| s.kind() == "switch_expression")?;
                    continue;
                }
                "yield_statement" => {
                    current = parents(p).find(|s| s.kind() == "switch_expression")?;
                    continue;
                }
                "expression_statement" => return Some("void".into()),
                "cast_expression" => p.child_by_field_name("type")?,
                _ => return None,
            };
            let ty = &t.source[value.byte_range()];
            return (!matches!(ty, "void" | "var")).then(|| ty.into());
        }
        None
    }

    fn parameter_goal(&self, list: Node<'_>, index: usize) -> Option<String> {
        // Infer the applicable overload from the *other* arguments. The
        // partial identifier under the cursor is deliberately unconstrained.
        let open = self.f.text.index(list.start_byte());
        let (call, explicit) = self.call_token(open)?;
        let mut spans = self.f.arguments(open, false)?;
        *spans.get_mut(index)? = 0..0;
        let mut args = self.args(spans);
        args[index] = Default::default();
        let best = self.select(
            self.signatures(call),
            &args,
            self.receiver(call).as_ref(),
            &explicit,
            call,
        )?;
        if best.issue.is_some() {
            return None;
        }
        if best.member.m.flags.contains(Flags::VARARGS) && index + 1 >= best.params.len() {
            let tail = best.params.last()?;
            return Some(tail.strip_suffix("[]").unwrap_or(tail).to_owned());
        }
        best.params.get(index).cloned()
    }
}

impl World {
    /// Find the expression being completed, including an incomplete member
    /// access where the parser only retained the receiver before the dot.
    pub(in crate::analysis) fn completion_goal(&self, f: &File, start: usize) -> Option<String> {
        let t = &f.text;
        if t.lang != Lang::Java {
            return None;
        }
        let at = t.index(start);
        let token = if t.tokens.get(at).is_some_and(|tok| tok.start() == start)
            && t.word(at).starts_with(ident)
        {
            at
        } else if t.word(at.checked_sub(1)?) == "." {
            at.checked_sub(2)?
        } else {
            return None;
        };
        let span = t.tokens.get(token)?.bytes();
        let mut node = t
            .tree
            .get()?
            .root_node()
            .named_descendant_for_byte_range(span.start, span.end)?;
        if let Some(p) = node.parent()
            && matches!(
                p.kind(),
                "field_access"
                    | "method_invocation"
                    | "object_creation_expression"
                    | "method_reference"
            )
            && (p.child_by_field_name("field") == Some(node)
                || p.child_by_field_name("name") == Some(node)
                || p.child_by_field_name("type") == Some(node)
                || p.child_by_field_name("arguments") == Some(node)
                || p.kind() == "method_reference")
        {
            node = p;
        }
        // An unfinished constructor lacks its argument list. The Java
        // grammar recovers the type name inside an error node after new.
        if t.word(at.wrapping_sub(1)) == "new"
            && let Some(parent) = node.parent().filter(Node::is_error)
        {
            node = parent;
        }
        let r = Resolver::new(self, f);
        let expected = if node.kind() == "method_reference" {
            r.java
                .as_ref()?
                .functional_signature(f, node.byte_range())?
                .1
        } else {
            r.expected_java(node)?
        };
        let ty = self.ty_at(f, at, &expected);
        (!matches!(ty.as_str(), "void" | "var" | "" | "?" | "java.lang.Object")).then_some(ty)
    }
}
