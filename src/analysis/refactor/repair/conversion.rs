//! Alternatives for a compiler-reported type mismatch. Every alternative
//! passes through the same diagnostic and binding checks as other repairs.
use super::*;

fn receiver(expr: Node<'_>, src: &str) -> String {
    if matches!(
        expr.kind(),
        "identifier"
            | "field_access"
            | "method_invocation"
            | "parenthesized_expression"
            | "object_creation_expression"
            | "array_access"
            | "string_literal"
    ) {
        src.to_owned()
    } else {
        format!("({src})")
    }
}

pub(super) fn ordinal(n: usize) -> String {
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
        // A map indexed with a String also produces a secondary "expected
        // int" error. Repair the enclosing access from either diagnostic.
        if message.starts_with("array required")
            || at
                .parent()
                .filter(|n| n.kind() == "array_access")
                .is_some_and(|access| {
                    self.diagnostics.iter().any(|d| {
                        d["message"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("array required"))
                            && self
                                .f
                                .text
                                .bytes(&d["range"])
                                .is_some_and(|r| access.start_byte() == r.start)
                    })
                })
        {
            self.indexed(at);
            return;
        }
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

    fn wrap(&mut self, expr: Node<'_>, action: &str, owner: &str, method: &str) {
        let ty = self.source_type(self.f, owner);
        let value = &self.f.text.source[expr.byte_range()];
        self.replace(
            &format!("{action} using '{}.{method}()'", simple(owner)),
            expr.byte_range(),
            format!("{ty}.{method}({value})"),
        );
    }
    fn adapters(&mut self, expr: Node<'_>, from: &str, to: &str) {
        let f = self.f;
        let release = self.w.libraries(f).release;
        let span = expr.byte_range();
        let value = &f.text.source[span.clone()];
        let receiver = receiver(expr, value);
        let source = types::base(from);
        let target = types::base(to);
        let collection = || self.w.supertype(f, from, "java.util.Collection").is_some();
        let text = "java.lang.String";
        if target == "java.util.Optional" {
            let option = self.source_type(f, target);
            let method = if types::boxed(from) == from {
                "ofNullable"
            } else {
                "of"
            };
            self.replace(
                "Wrap using 'java.util.Optional'",
                span.clone(),
                format!("{option}.{method}({value})"),
            );
            if from == text && release >= 12 {
                self.replace(
                    "Adapt using 'describeConstable()'",
                    span,
                    format!("{receiver}.describeConstable()"),
                );
            }
        } else if source == "java.util.Optional"
            && types::arguments(from)
                .first()
                .is_some_and(|ty| self.w.conversion(f, ty, to).is_some())
        {
            if types::boxed(to) == to {
                self.replace(
                    "Unwrap using 'orElse(null)'",
                    span,
                    format!("{receiver}.orElse(null)"),
                );
            } else if release >= 10 {
                self.replace(
                    "Unwrap using 'orElseThrow()'",
                    span,
                    format!("{receiver}.orElseThrow()"),
                );
            }
        } else if from.ends_with("[]")
            && matches!(
                target,
                "java.util.List" | "java.util.Collection" | "java.lang.Iterable"
            )
        {
            if release >= 9 {
                self.wrap(expr, "Adapt", "java.util.List", "of");
            }
            self.wrap(expr, "Adapt", "java.util.Arrays", "asList");
        } else if let Some(item) = to.strip_suffix("[]").filter(|item| !item.contains('<'))
            && collection()
        {
            let ty = self.source_type(f, item);
            self.replace(
                &format!("Apply conversion '.toArray(new {item}[0])'"),
                span,
                format!("{receiver}.toArray(new {ty}[0])"),
            );
        } else if target == "java.util.stream.Stream" && collection() {
            self.replace(
                "Adapt using 'stream()'",
                span,
                format!("{receiver}.stream()"),
            );
        } else if source == "java.util.stream.Stream"
            && matches!(
                target,
                "java.util.List" | "java.util.Set" | "java.util.Collection"
            )
        {
            let method = if target == "java.util.Set" {
                "toSet"
            } else {
                "toList"
            };
            if release >= 16 && method == "toList" {
                self.replace(
                    "Adapt using 'toList()'",
                    span,
                    format!("{receiver}.toList()"),
                );
            } else {
                let collector = self.source_type(f, "java.util.stream.Collectors");
                self.replace(
                    &format!("Collect using 'Collectors.{method}()'"),
                    span,
                    format!("{receiver}.collect({collector}.{method}())"),
                );
            }
        } else if matches!(target, "java.util.Set" | "java.util.List") && collection() {
            let owner = if target == "java.util.Set" {
                "java.util.LinkedHashSet"
            } else {
                "java.util.ArrayList"
            };
            let ty = self.source_type(f, owner);
            self.replace(
                &format!("Copy into '{}'", simple(owner)),
                span,
                format!("new {ty}<>({value})"),
            );
        } else if from == text {
            match to {
                "java.lang.Byte" | "java.lang.Short" | "java.lang.Integer" | "java.lang.Long"
                | "java.lang.Float" | "java.lang.Double" | "java.lang.Boolean" => {
                    self.wrap(expr, "Wrap", to, "valueOf")
                }
                "java.nio.file.Path" if release >= 11 => self.wrap(expr, "Adapt", to, "of"),
                "java.nio.file.Path" => self.wrap(expr, "Adapt", "java.nio.file.Paths", "get"),
                "java.util.UUID" => self.wrap(expr, "Wrap", to, "fromString"),
                "java.net.URI" => self.wrap(expr, "Wrap", to, "create"),
                s if s.starts_with("java.time.") => self.wrap(expr, "Wrap", to, "parse"),
                s if self
                    .w
                    .class_flags(f, s)
                    .is_some_and(|flags| flags.contains(Flags::ENUM)) =>
                {
                    self.wrap(expr, "Wrap", s, "valueOf")
                }
                _ => (),
            }
        } else if let Some(method) = match (from, to) {
            ("java.nio.file.Path", "java.io.File") => Some("toFile"),
            ("java.io.File", "java.nio.file.Path") => Some("toPath"),
            _ => None,
        } {
            self.replace(
                &format!("Adapt using '{method}()'"),
                span,
                format!("{receiver}.{method}()"),
            );
        }
    }

    fn adapt(&mut self, expr: Node<'_>, from: &str, to: &str, argument: bool) {
        self.adapters(expr, from, to);
        let f = self.f;
        let src = &f.text.source[expr.byte_range()];
        let number = |ty: &str| {
            matches!(
                ty,
                "byte" | "short" | "char" | "int" | "long" | "float" | "double"
            )
        };
        let target = self.source_type(f, to);
        if to == "java.lang.String" {
            self.wrap(expr, "Wrap", "java.lang.String", "valueOf");
            if types::boxed(from) == from && !from.ends_with("[]") {
                let object = receiver(expr, src);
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
            self.wrap(
                expr,
                "Wrap",
                types::boxed(to),
                &format!("parse{}", crate::syntax::capitalize(to)),
            )
        } else if matches!(from, "long" | "java.lang.Long") && to == "int" {
            self.wrap(
                expr,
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

impl Repairs<'_> {
    // Replace bracket tokens only. Comments and the original evaluation
    // order of the receiver, index and value are preserved.
    fn indexed(&mut self, n: Node<'_>) -> Option<()> {
        let access = parents(n).find(|p| p.kind() == "array_access")?;
        let expr = access.child_by_field_name("array")?;
        let f = self.f;
        let t = &f.text;
        let from = self.w.java(f)?.selection(expr.byte_range())?;
        let list = self.w.supertype(f, &from, "java.util.List").is_some();
        let map = !list && self.w.supertype(f, &from, "java.util.Map").is_some();
        let text = !list
            && !map
            && self
                .w
                .supertype(f, &from, "java.lang.CharSequence")
                .is_some();
        let kind = if list {
            "list"
        } else if map {
            "map"
        } else if text {
            "character"
        } else {
            return None;
        };
        let parent = access.parent()?;
        let mut patch = Patch::default();
        let left = t.index(expr.end_byte());
        let right = t.index(access.end_byte() - 1);
        if t.word(left) != "[" || t.word(right) != "]" {
            return None;
        }
        let (method, close) = if parent.kind() == "assignment_expression"
            && parent.child_by_field_name("left") == Some(access)
        {
            if text || t.word(right + 1) != "=" || parent.parent()?.kind() != "expression_statement"
            {
                return None;
            }
            let end = parent.end_byte();
            let eq = t.tokens[right + 1].bytes();
            let gap = t.tokens[right].end()..eq.start;
            let rhs = parent.child_by_field_name("right")?;
            if t.source[gap].trim().is_empty()
                && t.source[eq.end..rhs.start_byte()].trim().is_empty()
            {
                patch
                    .edit(f, t.tokens[right].end()..rhs.start_byte(), " ")
                    .ok()?;
            } else {
                patch.edit(f, eq, "").ok()?;
            }
            patch.edit(f, end..end, ")").ok()?;
            (if map { "put" } else { "set" }, ",")
        } else {
            (if text { "charAt" } else { "get" }, ")")
        };
        patch
            .edit(f, t.tokens[left].bytes(), format!(".{method}("))
            .ok()?;
        patch.edit(f, t.tokens[right].bytes(), close).ok()?;
        self.fixes
            .push((format!("Replace with {kind} access"), patch));
        Some(())
    }

    pub(super) fn missing_access(&mut self, id: Node<'_>) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let parent = id.parent()?;
        let name = &t.source[id.byte_range()];
        let recv = parent.child_by_field_name("object")?;
        let ty = self.w.java(f)?.selection(recv.byte_range())?;
        let open = parent.child_by_field_name("arguments");
        if let Some(args) = open
            && (t.source[args.byte_range()].trim() != "()"
                || parent.child_by_field_name("name") != Some(id))
        {
            return None;
        }
        let text = self.w.supertype(f, &ty, "java.lang.CharSequence").is_some();
        let size = self.w.supertype(f, &ty, "java.util.Collection").is_some()
            || self.w.supertype(f, &ty, "java.util.Map").is_some();
        let mut span = id.byte_range();
        if let Some(args) = open {
            if !t.source[span.end..args.start_byte()].trim().is_empty() {
                return None;
            }
            span.end = args.end_byte();
        }
        let replacement = match name {
            "length" | "size" if ty.ends_with("[]") => "length".into(),
            "length" | "size" if text => "length()".into(),
            "length" | "size" if size => "size()".into(),
            _ if open.is_none()
                && parent.child_by_field_name("field") == Some(id)
                && identifier(name, Lang::Java)
                && self
                    .w
                    .select_members(
                        f,
                        t.index(id.start_byte()),
                        &Site::instance(ty),
                        false,
                        false,
                        Some(name),
                    )
                    .iter()
                    .any(|m| !m.m.field() && m.m.args.is_empty()) =>
            {
                format!("{name}()")
            }
            _ => return None,
        };
        if replacement != t.source[span.clone()] {
            self.replace(&format!("Replace with '{replacement}'"), span, replacement);
        }
        Some(())
    }
}
