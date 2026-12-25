//! Java lambda and method reference rewrites. Preserve evaluation time,
//! parameter order, overloads and the enclosing functional target.
use super::*;
use extract::LinkEdit;
use java::expected::{arguments, parents};
use ristretto_compiler::sema::MethodRefKind;
use std::ops::Range;
use tree_sitter::Node;

impl Search<'_> {
    pub(in crate::analysis) fn function_action(
        &self,
        f: &File,
        p: &Value,
        range: Range<usize>,
    ) -> Option<Value> {
        let t = &f.text;
        let root = t.tree.get()?.root_node();
        let cursor = root.named_descendant_for_byte_range(range.start, range.end)?;
        let expr = parents(cursor)
            .find(|n| matches!(n.kind(), "lambda_expression" | "method_reference"))?;
        // Method names retain their original text after the separator.
        // Leave comments alone if the rewrite would have to move them.
        let protected = if expr.kind() == "method_reference"
            && t.word(t.index(expr.end_byte()).checked_sub(1)?) != "new"
        {
            let op = t.index(expr.named_child(0)?.end_byte());
            expr.start_byte()..t.tokens.get(op)?.end()
        } else {
            expr.byte_range()
        };
        if t.comments.iter().any(|c| protected.contains(&c.start())) {
            return None;
        }
        let view = self.java_edit(f, p).ok()?;
        let r = Resolver::new(self.w, f);
        let mut patch = Patch::default();
        let (title, code, capture) = if expr.kind() == "lambda_expression" {
            (
                "Replace lambda with method reference",
                r.to_reference(expr)?,
                false,
            )
        } else {
            let (lambda, capture) = r.to_lambda(expr, &mut patch)?;
            ("Replace method reference with lambda", lambda, capture)
        };
        patch.edit(f, expr.byte_range(), code).ok()?;
        let edit = self
            .transform(f, &view, patch, Some(LinkEdit::Function { capture }))
            .ok()?;
        Some(json!({"title":title,"kind":"refactor.rewrite","edit":edit}))
    }
}

fn unparen(mut n: Node<'_>) -> Option<Node<'_>> {
    while n.kind() == "parenthesized_expression" {
        n = n.named_child(0)?;
    }
    Some(n)
}

impl Resolver<'_> {
    fn java_type(&self, ty: &str) -> Option<String> {
        signature::source_type(
            &self.w.java_spelling(self.f, &ty.replace('$', ".")),
            Lang::Java,
        )
        .ok()
    }

    fn to_reference(&self, node: Node<'_>) -> Option<String> {
        let t = &self.f.text;
        let source = |n: Node| &t.source[n.byte_range()];
        let list = node.child_by_field_name("parameters")?;
        if source(list).contains('@') {
            return None;
        }
        let args = if list.kind() == "identifier" {
            vec![list]
        } else {
            arguments(list)
        };
        let params = args
            .iter()
            .map(|n| source(n.child_by_field_name("name").unwrap_or(*n)))
            .collect::<Vec<_>>();
        let mut body = node.child_by_field_name("body")?;
        if body.kind() == "block" {
            let stmt = body.named_child(0)?;
            if body.named_child_count() != 1
                || !matches!(stmt.kind(), "return_statement" | "expression_statement")
            {
                return None;
            }
            body = stmt.named_child(0)?;
        }
        let call = unparen(body)?;
        if call.kind() == "array_creation_expression" {
            let dim = call.child_by_field_name("dimensions")?;
            if params.len() != 1
                || dim.kind() != "dimensions_expr"
                || source(unparen(dim.named_child(0)?)?) != params[0]
                || arguments(call)
                    .iter()
                    .filter(|n| n.kind() == "dimensions_expr")
                    .count()
                    != 1
                || call.child_by_field_name("value").is_some()
            {
                return None;
            }
            let ty = source(call.child_by_field_name("type")?);
            let remaining = &t.source[dim.end_byte()..call.end_byte()];
            return Some(format!("{ty}[]{remaining}::new"));
        }
        let supplied = arguments(call.child_by_field_name("arguments")?);
        let types = call
            .child_by_field_name("type_arguments")
            .map_or("", source);
        let mut used = 0;
        let (owner, name) = match call.kind() {
            "object_creation_expression" => {
                let ty = call.child_by_field_name("type")?;
                if !source(call).starts_with("new ")
                    || arguments(call).iter().any(|n| n.kind() == "class_body")
                {
                    return None;
                }
                (source(ty).trim_end_matches("<>").to_owned(), "new")
            }
            "method_invocation" => {
                let ident = call.child_by_field_name("name")?;
                let member = self
                    .at(t.index(ident.start_byte()))
                    .filter(|e| e.precise)?
                    .member?;
                let receiver = call.child_by_field_name("object");
                let owner = if member.m.static_() {
                    if let Some(obj) = receiver {
                        if !self.end(t.index(obj.end_byte()).checked_sub(1)?)?.static_ {
                            return None;
                        }
                        source(obj).to_owned()
                    } else {
                        self.java_type(&member.m.owner)?
                    }
                } else if let Some(obj) = receiver {
                    let obj = unparen(obj)?;
                    if obj.kind() == "identifier" && params.first() == Some(&source(obj)) {
                        used = 1;
                        let ty = self.java.as_ref()?.selection(obj.byte_range())?;
                        self.java_type(&ty)?
                    } else if matches!(obj.kind(), "this" | "super" | "string_literal")
                        || source(obj).ends_with(".this")
                    {
                        source(obj).to_owned()
                    } else {
                        // A captured expression could be null or change before invocation.
                        return None;
                    }
                } else {
                    "this".into()
                };
                (owner, source(ident))
            }
            _ => return None,
        };
        if supplied.len() + used != params.len() {
            return None;
        }
        for (argument, name) in supplied.into_iter().zip(&params[used..]) {
            if source(unparen(argument)?) != *name {
                return None;
            }
        }
        Some(format!("{owner}::{types}{name}"))
    }

    fn to_lambda(&self, node: Node<'_>, patch: &mut Patch) -> Option<(String, bool)> {
        let f = self.f;
        let t = &f.text;
        let obj = node.named_child(0)?;
        let view = self.java.as_ref()?;
        let id = view.expression_id(node.byte_range())?;
        let target = view.db.unit_sema(view.id)?.method_ref_targets.get(&id)?;
        if target.functional.sam_is_generic {
            return None;
        }
        let params = &target.functional.sam_param_types;
        let qualifier = &t.source[obj.byte_range()];
        if matches!(target.kind, MethodRefKind::ArrayConstructor(_)) {
            let (ty, tail) = qualifier.split_once('[')?;
            let (_, rest) = tail.split_once(']')?;
            let n = patch.local(f, "length");
            return Some((format!("{n} -> new {ty}[{n}]{rest}"), false));
        }
        let at = t.index(node.end_byte()).checked_sub(1)?;
        let member = self.at(at).and_then(|e| e.member);
        let types = node
            .named_child(1)
            .filter(|n| n.kind() == "type_arguments")
            .map_or("", |n| &t.source[n.byte_range()]);
        let mut inputs = vec![];
        let mut capture = false;
        let mut used: BTreeSet<_> = f
            .vars
            .iter()
            .filter(|v| v.scope.contains(&at))
            .map(|v| t.name(v.token).to_owned())
            .chain((t.index(node.start_byte())..=at).map(|i| t.name(i).to_owned()))
            .collect();
        let receiver = match target.kind {
            MethodRefKind::UnboundInstance => {
                let var = fresh(&mut used, "receiver");
                inputs.push(var.clone());
                var
            }
            MethodRefKind::BoundInstance
                if !matches!(obj.kind(), "this" | "super" | "string_literal")
                    && !qualifier.ends_with(".this") =>
            {
                capture = true;
                signature::capture_receiver(self, node, obj, patch).ok()?
            }
            _ => qualifier.to_owned(),
        };
        let skip = inputs.len();
        used.insert(receiver.clone());
        for (index, ty) in params.iter().skip(skip).enumerate() {
            let name = member
                .as_ref()
                .and_then(|m| m.param_name(index))
                .map(str::to_owned);
            let hint = parameter_name(name.as_ref(), index, &ty.to_string(), &mut used);
            inputs.push(hint);
        }
        let mut call = if matches!(target.kind, MethodRefKind::Constructor) {
            let mut s = "new ".to_owned();
            if !types.is_empty() {
                s.push_str(types);
                s.push(' ');
            }
            s.push_str(&receiver);
            if !receiver.contains('<')
                && types.is_empty()
                && !self
                    .w
                    .parameters(f, &target.owner.replace('/', "."))
                    .is_empty()
            {
                s.push_str("<>");
            }
            s
        } else {
            let op = t.index(obj.end_byte());
            if t.word(op) != "::" {
                return None;
            }
            let method = t.source[t.tokens[op].end()..node.end_byte()].trim();
            format!("{receiver}.{method}")
        };
        call.push('(');
        call.push_str(&inputs[skip..].join(", "));
        call.push(')');
        let head = if inputs.len() == 1 {
            inputs.pop()?
        } else {
            format!("({})", inputs.join(", "))
        };
        Some((format!("{head} -> {call}"), capture))
    }
}
