//! A method reference presents the old parameter order to its caller.
//! Adapt its implementation while preserving that functional interface.
use super::*;

const UNSAFE: &str = "Cannot preserve the target or evaluation of a callable reference";

pub(in crate::analysis::refactor) fn capture_receiver(
    r: &Resolver,
    node: Node,
    obj: Node,
    patch: &mut Patch,
) -> Result<String, &'static str> {
    let f = r.f;
    let t = &f.text;
    let view = r.java.as_ref().ok_or(UNSAFE)?;
    let qualifier = &t.source[obj.byte_range()];
    // A bound reference captures (and null-checks) the receiver at
    // creation, even when the function is never subsequently called.
    let stmt = extract::statement(f, node).ok_or(UNSAFE)?;
    let ty = view.selection(obj.byte_range()).ok_or(UNSAFE)?;
    let ty = source_type(&r.w.java_spelling(f, &ty), Lang::Java)?;
    let name = patch.local(f, "receiver");
    let mut prefix = format!("{ty} {name} = java.util.Objects.requireNonNull(");
    let range = t.index(obj.start_byte())..t.index(obj.end_byte());
    track(r, &range, patch, stmt.start_byte(), prefix.len());
    prefix.push_str(qualifier);
    prefix.push_str(");");
    prefix.push_str(&separator(t, stmt));
    patch.prepend(f, stmt.start_byte(), prefix)?;
    Ok(name)
}

impl Plan {
    pub(super) fn reference(
        &self,
        r: &Resolver,
        at: usize,
        node: tree_sitter::Node,
        patch: &mut Patch,
    ) -> Result<(), &'static str> {
        let f = r.f;
        let t = &f.text;
        // Automatic compiler repairs never expand references into lambdas.
        if !self.adapt_references
            || self
                .parameters
                .iter()
                .any(|p| p.index.is_some() && p.ty.is_some())
            || t.comments
                .iter()
                .any(|c| node.byte_range().contains(&c.start()))
        {
            return Err(UNSAFE);
        }
        let parent = java::expected::parents(node)
            .skip(1)
            .find(|p| p.kind() != "parenthesized_expression")
            .ok_or(UNSAFE)?;
        // An implicit lambda could change overload selection or the result
        // of type inference in an enclosing invocation.
        if !matches!(
            parent.kind(),
            "return_statement"
                | "assignment_expression"
                | "variable_declarator"
                | "cast_expression"
        ) {
            return Err(UNSAFE);
        }
        let view = r.java.as_ref().filter(|v| !v.partial).ok_or(UNSAFE)?;
        let goal = view.functional_goal(f, node.byte_range()).ok_or(UNSAFE)?;
        let member = r
            .at(at)
            .filter(|e| e.precise)
            .and_then(|e| e.member)
            .ok_or(UNSAFE)?;
        let (src, decl) = member.decl().ok_or(UNSAFE)?;
        let m = callable(src, decl).ok_or(UNSAFE)?;
        let ctor = m.flags.contains(Flags::CTOR);
        let obj = node.named_child(0).ok_or(UNSAFE)?;
        let varargs = m.flags.contains(Flags::VARARGS);
        // Arity alone cannot distinguish Type::method from obj::method
        // for a variable-arity method.
        let unbound = !ctor
            && !member.m.static_()
            && if varargs {
                obj.kind() == "generic_type"
                    || r.end(t.index(obj.end_byte()).checked_sub(1).ok_or(UNSAFE)?)
                        .ok_or(UNSAFE)?
                        .static_
            } else {
                goal.params.len() == m.params.len() + 1
            };
        let skip = usize::from(unbound);
        let fixed = fixed_len(m);
        if goal.params.len() < fixed + skip
            || !varargs && goal.params.len() != fixed + skip
            || ctor != (t.word(at) == "new")
            || member.m.signature().0.len() != m.params.len()
        {
            return Err(UNSAFE);
        }

        let qualifier = &t.source[obj.byte_range()];
        let mut inputs = vec![];
        let receiver = if unbound {
            let name = patch.local(f, "receiver");
            inputs.push(name.clone());
            name
        } else if ctor
            || member.m.static_()
            || matches!(obj.kind(), "this" | "super")
            || qualifier.ends_with(".this")
            || qualifier.ends_with(".super")
        {
            qualifier.to_owned()
        } else {
            capture_receiver(r, node, obj, patch)?
        };

        // Preserve the original invocation conversions, including unboxing
        // an argument no longer used by the adapted call.
        let mut conversions = String::new();
        let mut values = vec![];
        for (i, formal) in member.m.signature().0.iter().take(fixed).enumerate() {
            let name = patch.local(f, parameter(src, m, i));
            inputs.push(name.clone());
            let actual = &goal.params[i + skip];
            if (types::boxed(actual) != actual) != (types::boxed(formal) != formal)
                || self.uses(i) && actual != formal
            {
                let ty = r.w.scoped_ty(src, decl, &m.owner, formal);
                let ty = source_type(&r.w.java_spelling(f, &ty.replace('$', ".")), Lang::Java)?;
                let saved = patch.local(f, &format!("{name}Value"));
                conversions.push_str(&format!("{ty} {saved} = {name}; "));
                values.push(saved);
            } else {
                values.push(name);
            }
        }
        // Forward the remaining SAM inputs in order. With a single
        // array input this preserves fixed-arity array passing too.
        while inputs.len() < goal.params.len() {
            inputs.push(patch.local(f, parameter(src, m, fixed)));
        }
        let mut lambda = format!("({}) -> ", inputs.join(", "));
        if !conversions.is_empty() {
            lambda.push_str("{ ");
            lambda.push_str(&conversions);
            if goal.ty != "void" {
                lambda.push_str("return ");
            }
        }
        let types = node
            .named_child(1)
            .filter(|n| n.kind() == "type_arguments")
            .map_or("", |n| &t.source[n.byte_range()]);
        if ctor {
            lambda.push_str("new ");
            if !types.is_empty() {
                lambda.push_str(types);
                lambda.push(' ');
            }
            let leaf = receiver
                .split('<')
                .next()
                .unwrap()
                .rfind('.')
                .map_or(0, |i| i + 1);
            // The former qualifier is also a watched use of the class.
            patch.anchor(
                f,
                t.index(obj.start_byte()),
                node.start_byte(),
                lambda.len(),
            );
            patch.anchor(f, at, node.start_byte(), lambda.len() + leaf);
            lambda.push_str(&receiver);
            if !receiver.contains('<')
                && src
                    .classes
                    .iter()
                    .any(|c| c.name == m.owner && !c.declared_types().is_empty())
            {
                lambda.push_str("<>");
            }
        } else {
            lambda.push_str(&receiver);
            lambda.push('.');
            lambda.push_str(types);
            patch.anchor(f, at, node.start_byte(), lambda.len());
            lambda.push_str(self.rename.as_deref().unwrap_or(t.word(at)));
        }
        lambda.push('(');
        let mut args = vec![];
        for p in self.fixed(m) {
            args.push(if let Some(old) = p.index {
                values.get(old).ok_or(UNSAFE)?.clone()
            } else {
                p.initial(Lang::Java, |i| values.get(i).cloned().ok_or(UNSAFE))?
            });
        }
        args.extend_from_slice(&inputs[fixed + skip..]);
        lambda.push_str(&args.join(", "));
        lambda.push(')');
        if !conversions.is_empty() {
            lambda.push_str("; }");
        }
        patch.edit(f, node.byte_range(), lambda)
    }
}
