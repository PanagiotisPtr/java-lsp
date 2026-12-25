//! Alternatives for a compiler-reported type mismatch. Every alternative
//! passes through the same diagnostic and binding checks as other repairs.
use super::*;

fn ordinal(n: usize) -> String {
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}
fn valid(ty: &str) -> bool {
    ty.len() <= 1024
        && id(ty)
        && ty.chars().all(|c| ident(c) || " .<>,?[]".contains(c))
        && !matches!(ty, "void" | "null" | "var")
}

fn single_type(n: Node<'_>) -> Option<Node<'_>> {
    if n.kind() == "local_variable_declaration"
        && n.named_children(&mut n.walk())
            .filter(|v| v.kind() == "variable_declarator")
            .count()
            != 1
    {
        return None;
    }
    let ty = n.child_by_field_name("type")?;
    (!matches!(ty.kind(), "annotated_type" | "dimensions")).then_some(ty)
}

pub(super) fn mismatch_types(message: &str) -> Option<(&str, &str)> {
    let (from, to) = message
        .strip_prefix("incompatible types: ")?
        .split_once(" cannot be converted to ")?;
    (valid(from) && valid(to)).then_some((from, to))
}

impl Repairs<'_> {
    pub(super) fn mismatch(&mut self, at: Node<'_>, message: &str) {
        let Some((from, to)) = mismatch_types(message) else {
            return;
        };
        if self.diagnostics.iter().any(|d| {
            d["code"] == "J0100"
                && self
                    .f
                    .text
                    .bytes(&d["range"])
                    .is_some_and(|r| at.byte_range().contains(&r.start))
        }) {
            return;
        }
        self.adapt(at, from, to, false);
        self.change_binding(at, to);
        let f = self.f;
        let t = &f.text;
        let Some(context) = parents(at)
            .skip(1)
            .find(|p| p.kind() != "parenthesized_expression")
        else {
            return;
        };
        let ty = self.source_type(f, from);
        match context.kind() {
            "variable_declarator" if context.child_by_field_name("dimensions").is_none() => {
                if let Some(decl) = context
                    .parent()
                    .filter(|n| n.kind() == "local_variable_declaration")
                    && let Some(old) = single_type(decl)
                    && let Some(name) = context.child_by_field_name("name")
                {
                    let name = &t.source[name.byte_range()];
                    self.replace(
                        &format!("Change variable '{name}' type to '{ty}'"),
                        old.byte_range(),
                        ty,
                    )
                }
            }
            "return_statement" => {
                let Some(method) = parents(context)
                    .find(|p| matches!(p.kind(), "method_declaration" | "lambda_expression"))
                    .filter(|m| {
                        m.kind() == "method_declaration"
                            && m.child_by_field_name("dimensions").is_none()
                    })
                else {
                    return;
                };
                if let Some(old) = single_type(method)
                    && let Some(name) = method.child_by_field_name("name")
                {
                    let i = t.index(name.start_byte());
                    self.signature(
                        f,
                        i,
                        &format!("Make '{}()' return '{ty}'", t.word(i)),
                        old.byte_range(),
                        ty,
                    );
                }
            }
            _ => (),
        }
    }

    pub(super) fn arguments(&mut self, at: Node<'_>) -> Option<()> {
        let call = parents(at).find(|p| p.kind() == "method_invocation")?;
        let args = arguments(call.child_by_field_name("arguments")?);
        let (target, params) = self.target(call, args.len())?;
        let view = self.w.java(self.f).filter(|v| !v.partial)?;
        // Do not suggest a single-argument conversion if the invocation
        // has several independent errors or more than one candidate.
        let (index, expr, from, to) = unique(args.iter().zip(&params).enumerate().filter_map(
            |(i, (arg, ty))| {
                let actual = view.selection(arg.byte_range())?;
                (valid(ty) && valid(&actual) && self.w.conversion(self.f, &actual, ty).is_none())
                    .then_some((i, *arg, actual, ty))
            },
        ))?;
        self.adapt(expr, &from, to, true);
        self.change_binding(expr, to);

        let f = target.source.filter(|f| self.editable(f))?;
        let m = f.declared_method(target.m.token)?;
        if m.origin != Origin::Declared || m.flags.contains(Flags::VARARGS) || !m.types.is_empty() {
            return None;
        }
        f.text.warm_tree();
        let name = m.params.get(index)?.token;
        let n = node(f, &f.text.tokens.get(name)?.bytes()).ok()?;
        let param = parents(n).find(|p| p.kind() == "formal_parameter")?;
        let old = single_type(param)?;
        let ty = self.source_type(f, &from);
        let title = format!(
            "Change {} parameter of method '{}' from '{}' to '{ty}'",
            ordinal(index + 1),
            m.name,
            &f.text.source[old.byte_range()]
        );
        self.signature(f, m.token, &title, old.byte_range(), ty);
        Some(())
    }

    fn change_binding(&mut self, expr: Node<'_>, to: &str) -> Option<()> {
        if expr.kind() != "identifier" {
            return None;
        }
        let f = self.f;
        let t = &f.text;
        let b = f.binding(t.index(expr.start_byte()))?;
        let n = node(f, &t.tokens.get(b.token)?.bytes()).ok()?;
        let ty = self.source_type(f, to);
        let name = t.name(b.token);
        if b.parameter {
            let param = n.parent().filter(|p| {
                p.kind() == "formal_parameter" && p.child_by_field_name("dimensions").is_none()
            })?;
            let method = param.parent()?.parent()?.child_by_field_name("name")?;
            self.signature(
                f,
                t.index(method.start_byte()),
                &format!("Change parameter '{name}' type to '{ty}'"),
                single_type(param)?.byte_range(),
                ty,
            )
        } else if let Some(parent) = n
            .parent()?
            .parent()
            .filter(|n| n.kind() == "local_variable_declaration")
        {
            self.replace(
                &format!("Change variable '{name}' type to '{ty}'"),
                single_type(parent)?.byte_range(),
                ty,
            )
        }
        Some(())
    }

    fn adapt(&mut self, expr: Node<'_>, from: &str, to: &str, argument: bool) {
        let f = self.f;
        let src = &f.text.source[expr.byte_range()];
        let number = |ty: &str| {
            matches!(
                ty,
                "byte" | "short" | "char" | "int" | "long" | "float" | "double"
            )
        };
        let target = self.source_type(f, to);
        let mut wrap = |title: &str, owner: &str, method: &str| {
            let ty = self.source_type(f, owner);
            self.replace(
                &format!("{title} using '{ty}.{method}()'"),
                expr.byte_range(),
                format!("{ty}.{method}({src})"),
            );
        };
        if to == "java.lang.String" {
            wrap("Wrap", "java.lang.String", "valueOf");
            if types::boxed(from) == from && !from.ends_with("[]") {
                let object = if matches!(
                    expr.kind(),
                    "identifier"
                        | "field_access"
                        | "method_invocation"
                        | "parenthesized_expression"
                        | "object_creation_expression"
                ) {
                    src.to_owned()
                } else {
                    format!("({src})")
                };
                self.replace(
                    "Adapt using 'toString()'",
                    expr.byte_range(),
                    format!("{object}.toString()"),
                );
            }
        } else if from == "java.lang.String"
            && matches!(
                to,
                "byte" | "short" | "int" | "long" | "float" | "double" | "boolean"
            )
        {
            wrap(
                "Wrap",
                types::boxed(to),
                &format!("parse{}", crate::syntax::capitalize(to)),
            )
        } else if matches!(from, "long" | "java.lang.Long") && to == "int" {
            wrap(
                if argument { "Adapt argument" } else { "Adapt" },
                "java.lang.Math",
                "toIntExact",
            );
        }
        if number(from) && number(to) || !to.contains('<') && from == "java.lang.Object" {
            let label = if argument { "argument" } else { "expression" };
            let operand = if matches!(
                expr.kind(),
                "binary_expression"
                    | "assignment_expression"
                    | "ternary_expression"
                    | "instanceof_expression"
            ) {
                format!("({src})")
            } else {
                src.into()
            };
            self.replace(
                &format!("Cast {label} to '{target}'"),
                expr.byte_range(),
                format!("({target}) {operand}"),
            );
        }
        if to == "boolean"
            && expr.kind() == "assignment_expression"
            && let Some(op) = expr.child_by_field_name("operator")
            && &f.text.source[op.byte_range()] == "="
        {
            self.replace("Replace '=' with '=='", op.byte_range(), "==".into());
        }
    }
}
