//! Inline Java locals and private expression methods. Moving a computation
//! past another statement, across a branch or into a loop is unsafe by default.
use super::{extract::*, *};
use crate::{syntax::Binding, text::Text};
use std::ops::Range;
use tree_sitter::Node;

fn remove(t: &Text, mut span: Range<usize>) -> EditResult<Range<usize>> {
    if t.comments.iter().any(|c| span.contains(&c.start())) {
        return Err("Removing the declaration would detach a comment");
    }
    let a = t.line_start(t.row(span.start));
    let b = t.line_start(t.row(span.end) + 1);
    if t.source[a..span.start].trim().is_empty() && t.source[span.end..b].trim().is_empty() {
        Ok(a..b)
    } else {
        let rest = &t.source[span.end..];
        span.end += rest.len() - rest.trim_start_matches([' ', '\t']).len();
        Ok(span)
    }
}
fn as_type(code: &str, declared: &str, actual: Option<&str>) -> String {
    if Some(declared) == actual {
        format!("({code})")
    } else {
        format!("(({declared}) ({code}))")
    }
}

impl Search<'_> {
    pub(in crate::analysis) fn inline(&self, f: &File, p: &Value) -> EditResult<Value> {
        let t = &f.text;
        let i = t
            .offset(&p["position"])
            .and_then(|b| t.at(b))
            .ok_or("Select a local variable or a private method")?;
        let view = self.java_edit(f, p)?;
        let r = Resolver::new(self.w, f);
        let (src, decl) = r
            .at(i)
            .filter(|e| e.precise && e.issue.is_none())
            .and_then(|e| e.decl)
            .ok_or("Unresolved inline target")?;
        if src.uri != f.uri {
            return Err("Inline from the declaration's file");
        }
        let key = Symbol::Source(f.uri.clone(), decl);
        let mut uses = vec![];
        for hit in self.hits(&BTreeSet::from([key]), Some(f), true)? {
            if !hit.declaration {
                uses.push(hit.token)
            }
        }
        if uses.is_empty() || uses.len() > 1024 {
            return Err("Expected between one and 1024 verified uses");
        }
        if let Some(b) = f.vars.iter().find(|b| b.token == decl && !b.parameter) {
            let patch = self.inline_local(f, &view, b, &uses)?;
            return self.transform(f, &view, patch, None);
        }
        let m = declared(f, decl)
            .filter(|m| !m.field() && m.flags.contains(Flags::PRIVATE) && m.result != "void")
            .ok_or("Choose a local variable or a private method returning a value")?;
        if !m.types.is_empty()
            || m.flags.contains(Flags::VARARGS)
            || (m.span.start..m.body.start).any(|j| {
                matches!(
                    t.word(j),
                    "synchronized" | "native" | "@" | "throws" | "strictfp"
                )
            })
        {
            return Err("The method has a contract that cannot be inlined safely");
        }
        let block = node(f, &t.token_bytes(&m.body).ok_or("Method has no body")?)?;
        let expr = unique(block.named_children(&mut block.walk()))
            .filter(|n| n.kind() == "return_statement")
            .and_then(|n| n.named_child(0))
            .ok_or("The method must contain a single return expression")?;
        let mut patch = Patch::default();
        for at in uses {
            self.checkpoint()?;
            let (span, replacement) = self.expand_call(f, &view, m, expr, at)?;
            patch.edit(f, span, replacement)?;
        }
        patch.edit(
            f,
            remove(t, t.token_bytes(&m.span).ok_or("Incomplete method")?)?,
            "",
        )?;
        self.transform(f, &view, patch, Some((&m.owner, &m.name)))
    }

    fn inline_local(
        &self,
        f: &File,
        view: &java::View,
        b: &Binding,
        uses: &[usize],
    ) -> EditResult<Patch> {
        let t = &f.text;
        let err = "Choose a local variable with one initializer";
        let var = node(f, &t.tokens[b.token].bytes())?
            .parent()
            .filter(|n| n.kind() == "variable_declarator")
            .ok_or(err)?;
        let decl = var
            .parent()
            .filter(|n| n.kind() == "local_variable_declaration")
            .ok_or(err)?;
        let init = var.child_by_field_name("value").ok_or(err)?;
        if decl
            .parent()
            .is_none_or(|n| !matches!(n.kind(), "block" | "constructor_body"))
            || decl
                .named_children(&mut decl.walk())
                .filter(|n| n.kind() == "variable_declarator")
                .count()
                != 1
            || (t.index(decl.start_byte())..b.token).any(|i| t.word(i) == "@")
        {
            return Err(err);
        }
        let ty = local_ty(f, view, b)?;
        let actual = view.selection(init.byte_range());
        let target = self.w.ty(f, &ty);
        let code = &t.source[init.byte_range()];
        let reusable =
            literal_expression(init, 0) && constant_type(&target) && !code.contains(['/', '%']);
        let mut patch = Patch::default();
        let substitute = as_type(code, &target, actual.as_deref());
        if !reusable && uses.len() != 1 {
            return Err("Inlining would duplicate a computation");
        }
        for &i in uses {
            let at = node(f, &t.tokens[i].bytes())?;
            if writes(t, i) || at.parent().is_some_and(|p| p.kind() == "resource") {
                return Err("A variable that is assigned or managed by try cannot be inlined");
            }
            if !reusable && Some(before(f, at)?) != decl.next_named_sibling() {
                return Err("Inlining could change evaluation order or timing");
            }
            patch.edit(f, at.byte_range(), &substitute)?;
        }
        patch.edit(f, remove(t, decl.byte_range())?, "")?;
        Ok(patch)
    }

    fn expand_call(
        &self,
        f: &File,
        view: &java::View,
        m: &Method,
        expr: Node<'_>,
        at: usize,
    ) -> EditResult<(Range<usize>, String)> {
        let t = &f.text;
        if m.span.contains(&at) || f.owner(at).is_none_or(|c| c.name != m.owner) {
            return Err("A recursive call or a different enclosing class cannot be inlined");
        }
        let call = node(f, &t.tokens[at].bytes())?
            .parent()
            .filter(|n| n.kind() == "method_invocation")
            .ok_or("Cannot inline a method reference")?;
        if call
            .parent()
            .is_some_and(|p| p.kind() == "expression_statement")
        {
            return Err("The value must be used at every call site");
        }
        if let Some(receiver) = call.child_by_field_name("object")
            && receiver.kind() != "this"
            && !(m.static_()
                && &t.source[receiver.byte_range()] == simple(&m.owner)
                && f.binding(t.index(receiver.start_byte())).is_none())
        {
            return Err("Inlining would change the receiver");
        }
        let arg_list = call
            .child_by_field_name("arguments")
            .ok_or("Missing arguments")?;
        let args = arg_list
            .named_children(&mut arg_list.walk())
            .collect::<Vec<_>>();
        if args.len() != m.params.len()
            || m.params.len() != m.args.len()
            || t.comments
                .iter()
                .any(|c| call.byte_range().contains(&c.start()))
        {
            return Err("Cannot safely rewrite this argument list");
        }
        let mut values = BTreeMap::new();
        for ((param, ty), arg) in m.params.iter().zip(&m.args).zip(args) {
            if !stable(f, arg) {
                return Err("Inlining could reorder or repeat an argument with side effects");
            }
            let actual = view.selection(arg.byte_range());
            let declared = self.w.ty(f, ty);
            if actual.as_deref() != Some(&declared)
                && (constant_type(&declared) || actual.as_deref().is_some_and(constant_type))
            {
                return Err("An argument may require unboxing or a narrowing conversion");
            }
            let value = as_type(&t.source[arg.byte_range()], &declared, actual.as_deref());
            values.insert(param.token, value);
        }
        let mut start = expr.start_byte();
        let mut src = String::new();
        for j in t.index(start)..t.index(expr.end_byte()) {
            if matches!(t.word(j), "->" | "::" | "super" | "class") {
                return Err("The expression depends on its original scope");
            }
            if let Some(b) = f.binding(j) {
                if writes(t, j) {
                    return Err("The method changes one of its arguments");
                }
                let value = values
                    .get(&b.token)
                    .ok_or("The method uses captured variables")?;
                src.push_str(&t.source[start..t.tokens[j].start()]);
                src.push_str(value);
                start = t.tokens[j].end();
            }
        }
        src.push_str(&t.source[start..expr.end_byte()]);
        let ty = self.w.ty(f, &m.result);
        Ok((
            call.byte_range(),
            as_type(&src, &ty, view.selection(expr.byte_range()).as_deref()),
        ))
    }
}
