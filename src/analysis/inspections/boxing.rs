//! Explicit wrapper conversions. Unboxing is only redundant where the
//! language would unbox at the same point, including when the value is null.
use super::*;
use java::expected::{arguments, parents};

impl<'a> Inspect<'a> {
    pub(super) fn conversions(&mut self, root: Node<'a>) {
        let t = &self.r.f.text;
        for (i, token) in t.tokens.iter().enumerate() {
            let word = t.word(i);
            if t.word(i + 1) != "("
                || word != "valueOf" && !word.strip_suffix("Value").is_some_and(primitive)
            {
                continue;
            }
            let span = token.bytes();
            if let Some(name) = root.named_descendant_for_byte_range(span.start, span.end)
                && let Some(n) = name.parent().filter(|n| {
                    n.kind() == "method_invocation" && n.child_by_field_name("name") == Some(name)
                })
                && let Some(m) = self.r.at(i).filter(|e| e.precise).and_then(|e| e.member)
                && boxed_class(&m.m.owner)
            {
                self.conversion(n, name, &m.m);
            }
        }
    }

    fn unboxed(&self, call: Node<'a>, context: Node<'a>, m: &Method) -> Option<String> {
        let kind = calls::value(Lang::Java, &m.owner);
        let object = call.child_by_field_name("object");
        // A static method accessed through an expression still evaluates
        // that expression. Do not lose side effects from the qualifier.
        if let Some(obj) = object {
            let last = self.r.f.text.index(obj.end_byte()).checked_sub(1)?;
            if !self.r.at(last)?.site.static_ {
                return None;
            }
        }
        let args = call.child_by_field_name("arguments")?;
        let arg = first(args)?;
        if m.args.first().is_some_and(|s| s == "java.lang.String") {
            self.conversion_context(context, kind, false)?;
            let suffix = if kind == "int" {
                "Int"
            } else {
                simple(&m.owner)
            };
            let owner = object.map(|o| self.src(o)).unwrap_or(&m.owner);
            return Some(format!("{owner}.parse{suffix}{}", self.src(args)));
        }
        let ty = self.ty(arg);
        if !primitive(&ty) || m.args.len() != 1 {
            return None;
        }
        self.conversion_context(context, kind, true)?;
        let mut value = self.src(arg).to_string();
        let complex = matches!(
            arg.kind(),
            "binary_expression"
                | "ternary_expression"
                | "assignment_expression"
                | "instanceof_expression"
                | "switch_expression"
        );
        let grouped = matches!(
            context.parent()?.kind(),
            "binary_expression" | "unary_expression" | "cast_expression"
        );
        if complex && (kind != ty || grouped || context.parent()?.kind() == "ternary_expression")
            || grouped && matches!(arg.kind(), "unary_expression" | "update_expression")
        {
            value = format!("({value})")
        }
        if ty != kind {
            value = format!("({kind}) {value}")
        }
        if self.constant_change(context, arg, kind) {
            return None;
        }
        Some(value)
    }

    // A formerly non-constant expression may acquire a ConstantValue
    // attribute, be interned, or narrow the type of a conditional.
    fn constant_change(&self, context: Node<'a>, arg: Node<'a>, kind: &str) -> bool {
        let f = self.r.f;
        let t = &f.text;
        if (self.at(arg)..t.index(arg.end_byte()))
            .any(|i| f.binding(i).is_some_and(|b| b.parameter))
        {
            return false;
        }
        for p in parents(context).skip(1) {
            match p.kind() {
                "parenthesized_expression" | "unary_expression" | "cast_expression" => (),
                "binary_expression" => {
                    if p.child_by_field_name("operator")
                        .is_some_and(|op| self.src(op) == "+")
                        && self.ty(p) == "java.lang.String"
                    {
                        return true;
                    }
                }
                "ternary_expression" => {
                    if kind == "int"
                        && ["consequence", "alternative"]
                            .iter()
                            .filter_map(|s| p.child_by_field_name(s))
                            .any(|a| matches!(self.ty(a).as_str(), "byte" | "short" | "char"))
                    {
                        return true;
                    }
                }
                "variable_declarator" => {
                    let Some(decl) = p.parent() else { return false };
                    return decl
                        .child_by_field_name("type")
                        .is_some_and(|ty| primitive(self.src(ty)))
                        && (decl.kind() == "constant_declaration"
                            || (self.at(decl)..self.at(p)).any(|i| t.word(i) == "final"));
                }
                _ => break,
            }
        }
        false
    }

    fn conversion(&mut self, call: Node<'a>, name: Node<'a>, m: &Method) -> Option<()> {
        let kind = calls::value(Lang::Java, &m.owner);
        let (code, title, message, text) = if m.static_() && m.name == "valueOf" {
            (
                "UnnecessaryBoxing",
                "Remove explicit boxing",
                "Explicit boxing is unnecessary",
                self.unboxed(call, call, m)?,
            )
        } else {
            if m.name.strip_suffix("Value") != Some(kind) || !m.args.is_empty() {
                return None;
            }
            self.conversion_context(call, &m.owner, false)?;
            let receiver = call.child_by_field_name("object")?;
            let inner = receiver
                .child_by_field_name("name")
                .filter(|n| receiver.kind() == "method_invocation" && self.src(*n) == "valueOf")
                .and_then(|n| self.r.at(self.at(n)))
                .filter(|e| e.precise)
                .and_then(|e| e.member)
                .filter(|i| i.m.owner == m.owner && i.m.static_())
                .and_then(|i| self.unboxed(receiver, call, &i.m));
            (
                "UnnecessaryUnboxing",
                "Remove explicit unboxing",
                "Explicit unboxing is unnecessary",
                inner.unwrap_or_else(|| self.src(receiver).to_owned()),
            )
        };
        let fix = self.fix(call.byte_range(), title, &text);
        self.warn(name.byte_range(), code, message, fix);
        Some(())
    }

    // Some contexts accept either form. Only numeric or boolean contexts
    // guarantee a previously explicit unboxing still occurs.
    fn conversion_context(&self, call: Node<'a>, replacement: &str, boxing: bool) -> Option<()> {
        let mut current = call;
        let p = loop {
            let parent = current.parent()?;
            if parent.kind() != "parenthesized_expression" {
                break parent;
            }
            current = parent;
        };
        if p.child_by_field_name("condition") == Some(current) && p.kind() != "switch_expression" {
            return Some(());
        }
        let required = match p.kind() {
            "argument_list" => self.argument_conversion(p, current, replacement)?,
            "dimensions_expr" | "array_access" | "unary_expression" => true,
            "binary_expression" | "ternary_expression" => {
                let ternary = p.kind() == "ternary_expression";
                let (left, right) = if ternary {
                    ("consequence", "alternative")
                } else {
                    ("left", "right")
                };
                let a = p.child_by_field_name(left)?;
                let other = if current == a {
                    p.child_by_field_name(right)?
                } else {
                    a
                };
                let op = self.op(a);
                let other = unparen(other);
                if ternary && boxing && other.kind() == "null_literal" {
                    return Some(());
                }
                let ty = self.ty(other);
                if (ternary || matches!(op, "==" | "!="))
                    && (!primitive(&ty)
                        || other.kind() == "method_invocation"
                            && other
                                .child_by_field_name("name")
                                .is_some_and(|n| self.src(n).ends_with("Value")))
                {
                    return None;
                }
                op != "+" || primitive(&ty) || boxed_class(&ty)
            }
            "variable_declarator"
            | "return_statement"
            | "assignment_expression"
            | "lambda_expression"
            | "cast_expression"
            | "array_initializer"
            | "yield_statement" => {
                let goal = self.r.w.expected_java(self.r.f, current)?;
                if goal == "void"
                    || p.kind() == "cast_expression"
                        && (!primitive(&goal)
                            || self.r.w.conversion(self.r.f, replacement, &goal).is_none())
                {
                    // Casts may narrow a primitive after an explicit unbox.
                    // A cast from the wrapper only allows widening.
                    return None;
                }
                primitive(&goal)
            }
            _ => return None,
        };
        (required || boxing).then_some(())
    }

    fn argument_conversion(
        &self,
        p: Node<'a>,
        current: Node<'a>,
        replacement: &str,
    ) -> Option<bool> {
        let open = self.at(p);
        let (token, _) = self.r.call_token(open)?;
        let nodes = arguments(p);
        let pos = nodes.iter().position(|a| *a == current)?;
        let m = self.r.at(token).filter(|e| e.precise)?.member?.m;
        fn parameter(m: &Method, pos: usize, count: usize) -> Option<&str> {
            if m.flags.contains(Flags::VARARGS) && count + 1 >= m.args.len() {
                if pos + 1 >= m.args.len() {
                    return m.args.last()?.strip_suffix("[]");
                }
            } else if count != m.args.len() {
                return None;
            }
            m.args.get(pos).map(String::as_str)
        }
        let param = parameter(&m, pos, nodes.len())?;
        // A conversion can move overload selection between the strict
        // and loose phases, e.g. List.remove(int) vs List.remove(Object).
        for alt in self.r.signatures(token) {
            if let Some(other) = parameter(&alt.m, pos, nodes.len())
                && primitive(other) != primitive(param)
                && !nodes.iter().enumerate().any(|(i, arg)| {
                    parameter(&alt.m, i, nodes.len()).is_some_and(|ty| {
                        if arg.kind() == "null_literal" {
                            return primitive(ty);
                        }
                        // Arrays of different primitive types never convert,
                        // even when an element would widen or box.
                        ty.strip_suffix("[]").is_some_and(primitive) && self.ty(*arg) != ty
                    })
                })
            {
                let target = alt.source.map_or_else(
                    || other.to_owned(),
                    |f| self.r.w.ty_at(f, alt.m.token, other),
                );
                if self
                    .r
                    .w
                    .conversion(self.r.f, replacement, &target)
                    .is_some()
                {
                    return None;
                }
            }
        }
        Some(primitive(param))
    }
}

// Re-check enclosing selections using the compiler on the edited document.
// A changed conversion can silently pick a different overload even when
// both versions compile.
pub(in crate::analysis) fn check(patch: &mut refactor::Patch, f: &File, span: Range<usize>) {
    let Some(node) = f.text.tree.get().and_then(|t| {
        t.root_node()
            .named_descendant_for_byte_range(span.start, span.end)
    }) else {
        return;
    };
    for p in parents(node).skip(1) {
        if p.kind() == "method_invocation"
            && let Some(name) = p.child_by_field_name("name")
        {
            patch.check(f, f.text.index(name.start_byte()));
        }
    }
}
