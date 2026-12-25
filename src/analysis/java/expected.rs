//! Target types shared by smart completion and Java compiler fixes.
use super::*;
use tree_sitter::Node;

#[derive(Default)]
pub(in crate::analysis) struct Goal {
    pub ty: String,
    pub params: Vec<String>,
    pub throws: Vec<String>,
    // Unresolved method variables can constrain a functional result,
    // including self-referential bounds such as U extends Comparable<U>.
    pub bounds: Vec<(String, Vec<String>)>,
}

impl Goal {
    fn typed(ty: impl Into<String>) -> Self {
        Self {
            ty: ty.into(),
            ..Default::default()
        }
    }
}

pub(in crate::analysis) fn parents(n: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(Some(n), Node::parent)
}
pub(in crate::analysis) fn arguments(list: Node<'_>) -> Vec<Node<'_>> {
    list.named_children(&mut list.walk())
        .filter(|n| !n.kind().ends_with("comment"))
        .collect()
}

impl Resolver<'_> {
    fn parameter_goal(
        &self,
        open: usize,
        index: usize,
        start: usize,
        context: impl FnOnce(&str) -> Option<String>,
    ) -> Option<Goal> {
        // Infer the applicable overload from the *other* arguments. The
        // partial identifier under the cursor is deliberately unconstrained.
        let (call, explicit) = self.call_token(open)?;
        let mut spans = if let Some(all) = self.f.arguments(open, false) {
            all
        } else {
            self.f.arguments_to(open, start, false)?
        };
        if spans.len() == index {
            spans.push(0..0);
        }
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
        let param =
            if best.member.m.flags.contains(Flags::VARARGS) && index + 1 >= best.params.len() {
                let tail = best.params.last()?;
                tail.strip_suffix("[]").unwrap_or(tail)
            } else {
                best.params.get(index)?
            };
        // At map(String::) there is no reference name to analyze yet.
        // Match the enclosing call's result against its own context, leaving
        // substitutions from the receiver and other arguments intact.
        let vars: Vec<_> = best
            .member
            .m
            .types
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        if vars.is_empty() || !param.split(|c| !ident(c)).any(|s| vars.contains(&s)) {
            return Some(Goal::typed(param));
        }
        let mut env = types::Substitutions::new();
        if let Some(expected) =
            context(&best.result).filter(|e| !matches!(e.as_str(), "void" | "var" | "?"))
        {
            let expected = self.w.ty_at(self.f, call, &expected);
            let result = &best.result;
            if types::base(result) == types::base(&expected)
                || vars.contains(&result.as_str())
                || result.ends_with("[]") && expected.ends_with("[]")
            {
                self.infer(result, &expected, &vars, &mut env, 0);
            } else if let Some(projected) = self.w.supertype(self.f, result, types::base(&expected))
            {
                self.infer(&projected, &expected, &vars, &mut env, 0);
            }
        }
        let mut goal = Goal::typed(types::replace(param, &env));
        for var in &best.member.m.types {
            if !env.contains_key(&var.name) {
                let bounds = var
                    .bounds
                    .iter()
                    .map(|b| {
                        let ty = best
                            .member
                            .source
                            .map_or_else(|| b.clone(), |src| self.w.ty_at(src, var.token, b));
                        types::replace(&ty, &env)
                    })
                    .collect();
                goal.bounds.push((var.name.clone(), bounds));
            }
        }
        Some(goal)
    }
}

impl World {
    pub(in crate::analysis) fn expected_java(&self, f: &File, n: Node<'_>) -> Option<String> {
        self.expected_at(f, n, 0).map(|g| g.ty)
    }

    fn result_context(&self, f: &File, call: Node<'_>, pattern: &str, depth: u8) -> Option<String> {
        // For map(...).orElse(...) or stream.map(...).toList(), a
        // non-generic selection carries its receiver's variables forward.
        if depth >= 8 {
            return None;
        }
        if let Some(next) = call.parent().filter(|n| {
            n.kind() == "method_invocation" && n.child_by_field_name("object") == Some(call)
        }) {
            let at = f.text.index(next.child_by_field_name("name")?.start_byte());
            let argc = arguments(next.child_by_field_name("arguments")?).len();
            let site = Site::instance(pattern);
            let method = unique(
                self.select_members(f, at, &site, false, false, Some(f.text.name(at)))
                    .into_iter()
                    .filter(|m| {
                        !m.m.static_()
                            && !m.m.field()
                            && m.m.types.is_empty()
                            && m.m.args.len() == argc
                    }),
            )?;
            let result = method.m.signature().1;
            let expected = self.result_context(f, next, result, depth + 1)?;
            let vars = types::arguments(pattern);
            let mut env = types::Substitutions::new();
            Resolver::outline(self, f).infer(
                result,
                &self.ty_at(f, at, &expected),
                &vars,
                &mut env,
                0,
            );
            return Some(types::replace(pattern, &env));
        }
        self.expected_at(f, call, depth).map(|g| g.ty)
    }
    fn expected_at(&self, f: &File, n: Node<'_>, depth: u8) -> Option<Goal> {
        if depth >= 8 {
            return None;
        }
        let t = &f.text;
        let mut current = n;
        while let Some(p) = current.parent() {
            if p.kind() != "switch_expression"
                && p.child_by_field_name("condition") == Some(current)
            {
                return Some(Goal::typed("boolean"));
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
                    return Some(Goal::typed("boolean"));
                }
                "unary_expression" if t.source[p.byte_range()].starts_with('!') => {
                    return Some(Goal::typed("boolean"));
                }
                "binary_expression" => {
                    let other = if p.child_by_field_name("left") == Some(current) {
                        "right"
                    } else {
                        "left"
                    };
                    let ty = self
                        .java(f)?
                        .selection(p.child_by_field_name(other)?.byte_range())?;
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
                        return Some(Goal::typed(ty));
                    }
                    return None;
                }
                "array_access" if p.child_by_field_name("index") == Some(current) => {
                    return Some(Goal::typed("int"));
                }
                "array_initializer" => {
                    let decl = p.parent()?;
                    if decl.kind() == "array_creation_expression" {
                        return Some(Goal::typed(
                            &t.source[decl.child_by_field_name("type")?.byte_range()],
                        ));
                    }
                    let ty = decl.parent()?.child_by_field_name("type")?;
                    return Some(Goal::typed(
                        t.source[ty.byte_range()].strip_suffix("[]")?.trim(),
                    ));
                }
                "lambda_expression" | "return_statement" => {
                    return self.return_goal(f, p).map(Goal::typed);
                }
                "argument_list" => {
                    let args = arguments(p);
                    let index = args.iter().position(|a| *a == current)?;
                    return Resolver::new(self, f).parameter_goal(
                        t.index(p.start_byte()),
                        index,
                        t.index(current.start_byte()),
                        |pattern| self.result_context(f, p.parent()?, pattern, depth + 1),
                    );
                }
                "variable_declarator" => p.parent()?.child_by_field_name("type")?,
                "local_variable_declaration" | "field_declaration" if current.is_error() => {
                    p.child_by_field_name("type")?
                }
                "assignment_expression" => {
                    let other = if p.child_by_field_name("left") == Some(current) {
                        "right"
                    } else {
                        "left"
                    };
                    return self
                        .java(f)?
                        .selection(p.child_by_field_name(other)?.byte_range())
                        .map(Goal::typed);
                }
                "expression_statement" if p.parent().is_some_and(|s| s.kind() == "switch_rule") => {
                    current = parents(p).find(|s| s.kind() == "switch_expression")?;
                    continue;
                }
                "yield_statement" => {
                    current = parents(p).find(|s| s.kind() == "switch_expression")?;
                    continue;
                }
                "expression_statement" => return Some(Goal::typed("void")),
                "cast_expression" => p.child_by_field_name("type")?,
                _ => return None,
            };
            let ty = &t.source[value.byte_range()];
            return (!matches!(ty, "void" | "var")).then(|| Goal::typed(ty));
        }
        None
    }

    // Until the ';' or ')' is typed, the parser can reduce an entire
    // declaration to ERROR. Only use the immediate expression boundary,
    // leaving a nested call or a later statement free of an unrelated goal.
    fn incomplete_goal(&self, f: &File, at: usize, depth: u8) -> Option<Goal> {
        if depth >= 8 {
            return None;
        }
        let t = &f.text;
        let mut begin = match t.word(at.checked_sub(1)?) {
            "new" => at - 1,
            "." | "::" => at.checked_sub(2)?,
            _ => at,
        };
        while begin >= 2 && t.word(begin - 1) == "." && id(t.word(begin - 2)) {
            begin -= 2;
        }
        let op = begin.checked_sub(1)?;
        let root = t.tree.get()?.root_node();
        let node = |i: usize| {
            let span = t.tokens.get(i)?.bytes();
            root.named_descendant_for_byte_range(span.start, span.end)
        };
        match t.word(op) {
            "return" => self.return_goal(f, node(op)?).map(Goal::typed),
            "=" => {
                let name = op.checked_sub(1)?;
                if let Some(i) = name.checked_sub(1)
                    && let Some(ty) = parents(node(i)?)
                        .take_while(|p| p.end_byte() <= t.tokens[name].start())
                        .filter(|p| {
                            p.kind().ends_with("_type") || p.kind().ends_with("type_identifier")
                        })
                        .last()
                {
                    return Some(Goal::typed(&t.source[ty.byte_range()]));
                }
                Some(Goal::typed(Resolver::new(self, f).end(name)?.ty))
            }
            "(" | "," => {
                let (open, active) = f.call_site(t.tokens[op].end())?;
                if matches!(t.word(open.wrapping_sub(1)), "if" | "while") {
                    return Some(Goal::typed("boolean"));
                }
                Resolver::new(self, f).parameter_goal(open, active, begin, |_| {
                    self.incomplete_goal(f, open.checked_sub(1)?, depth + 1)
                        .map(|g| g.ty)
                })
            }
            _ => None,
        }
    }

    fn return_goal(&self, f: &File, node: Node<'_>) -> Option<String> {
        let owner = parents(node).find(|p| {
            matches!(p.kind(), "method_declaration" | "lambda_expression")
                || p.is_error()
                    && p.named_children(&mut p.walk())
                        .any(|n| n.kind() == "formal_parameters")
        })?;
        if owner.kind() == "lambda_expression" {
            return self
                .java(f)?
                .functional_signature(f, owner.byte_range())
                .map(|s| s.1);
        }
        let declared = if owner.is_error() {
            let args = owner
                .named_children(&mut owner.walk())
                .find(|n| n.kind() == "formal_parameters")?;
            let ty = args.prev_named_sibling()?.prev_named_sibling()?;
            (ty.kind().ends_with("_type") || ty.kind().ends_with("type_identifier"))
                .then_some(ty)?
        } else {
            owner.child_by_field_name("type")?
        };
        let ty = &f.text.source[declared.byte_range()];
        (ty != "void").then(|| ty.into())
    }

    // The compiler spells a static nested source type as Outer$Inner.
    // Re-resolve the source spelling, preserving real binary owners.
    pub(in crate::analysis) fn reference_type(&self, f: &File, at: usize, ty: String) -> String {
        if ty.contains('$') {
            self.ty_at(f, at, &ty.replace('$', "."))
        } else {
            ty
        }
    }

    /// Find the expression being completed, including an incomplete member
    /// access where the parser only retained the receiver before the dot.
    pub(in crate::analysis) fn completion_goal(
        &self,
        f: &File,
        start: usize,
        selection: usize,
    ) -> Option<Goal> {
        let t = &f.text;
        if t.lang != Lang::Java {
            return None;
        }
        let at = t.index(start);
        let prev = t.word(selection.checked_sub(1)?);
        let new = prev == "new";
        let reference = prev == "::";
        let token = if reference {
            selection - 1
        } else if t.tokens.get(at).is_some_and(|tok| tok.start() == start)
            && t.word(at).starts_with(ident)
        {
            at
        } else if new {
            at - 1
        } else if prev == "." {
            selection.checked_sub(2)?
        } else {
            let expected = self.incomplete_goal(f, selection, 0)?;
            return self.value_goal(f, at, expected);
        };
        let span = t.tokens.get(token)?.bytes();
        let mut node = t
            .tree
            .get()?
            .root_node()
            .named_descendant_for_byte_range(span.start, span.end)?;
        if reference
            && node.is_error()
            && node.start_byte() == span.start
            && let Some(previous) = node.prev_named_sibling()
        {
            node = match previous.kind() {
                "assignment_expression" => previous.child_by_field_name("right")?,
                "variable_declarator" => previous.child_by_field_name("value")?,
                _ => previous,
            };
        }
        if new && let Some(generic) = node.parent().filter(|n| n.kind() == "generic_type") {
            node = generic;
        }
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
        if new && let Some(parent) = node.parent().filter(Node::is_error) {
            node = parent;
        }
        if reference
            && node.kind() == "method_reference"
            && let Some(mut target) = self
                .java(f)
                .and_then(|view| view.functional_goal(f, node.byte_range()))
        {
            for ty in std::iter::once(&mut target.ty)
                .chain(&mut target.params)
                .chain(&mut target.throws)
            {
                *ty = self.reference_type(f, at, std::mem::take(ty));
            }
            // The compiler may erase an unresolved result variable to
            // its upper bound when the first identifier character appears.
            // Keep the receiver's constraints and any recursive bound.
            if !target.ty.contains('<')
                && node.parent().is_some_and(|p| p.kind() == "argument_list")
                && let Some(expected) = self.expected_at(f, node, 0)
                && let Some(context) = self.reference_goal(f, at, expected)
                && context.params == target.params
                && (target.ty == "java.lang.Object"
                    || context.bounds.iter().any(|(key, bounds)| {
                        *key == context.ty && bounds.iter().any(|ty| types::base(ty) == target.ty)
                    }))
            {
                return Some(context);
            }
            return Some(target);
        }
        let expected = self
            .expected_at(f, node, 0)
            .filter(|g| g.ty != "void")
            .or_else(|| {
                (node.has_error() || parents(node).any(|p| p.is_error()))
                    .then(|| self.incomplete_goal(f, selection, 0))?
            })?;
        if reference {
            return self.reference_goal(f, at, expected);
        }
        self.value_goal(f, at, expected)
    }
    fn value_goal(&self, f: &File, at: usize, expected: Goal) -> Option<Goal> {
        let ty = self.ty_at(f, at, &expected.ty);
        (!matches!(ty.as_str(), "void" | "var" | "" | "?" | "java.lang.Object"))
            .then_some(Goal { ty, ..expected })
    }
    fn reference_goal(&self, f: &File, at: usize, expected: Goal) -> Option<Goal> {
        let ty = self.ty_at(f, at, &expected.ty);
        // At a bare double colon there may be no reference expression
        // in the compiler AST yet. Resolve the declared interface.
        let methods = self.members(f, at, &Site::instance(ty), false, false);
        let sam = unique(methods.into_iter().filter(|m| {
            m.m.flags.contains(Flags::ABSTRACT)
                && !m.m.static_()
                && !matches!(
                    (m.m.name.as_str(), m.m.args.len()),
                    ("equals", 1) | ("toString" | "hashCode", 0)
                )
        }))?;
        let ty = |ty: &str| {
            let ty = ty
                .strip_prefix("? super ")
                .or_else(|| ty.strip_prefix("? extends "))
                .unwrap_or(ty);
            sam.source.map_or_else(
                || ty.to_owned(),
                |s| self.scoped_ty(s, sam.m.token, &sam.m.owner, ty),
            )
        };
        let (params, result) = sam.m.signature();
        Some(Goal {
            ty: ty(result),
            params: params.iter().map(|p| ty(p)).collect(),
            throws: sam.m.throws.iter().map(|e| ty(e)).collect(),
            bounds: expected.bounds,
        })
    }
}
