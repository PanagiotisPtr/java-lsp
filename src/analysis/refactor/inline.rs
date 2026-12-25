//! Inline Java locals, constants and private methods. Moving a computation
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
// Constant string expressions are interned. Substitution can turn a runtime
// concatenation into a constant, observably changing reference equality.
fn concatenation(view: &java::View, mut n: Node<'_>) -> bool {
    loop {
        match n.kind() {
            "binary_expression"
                if matches!(
                    view.selection(n.byte_range()).as_deref(),
                    Some("String" | "java.lang.String")
                ) =>
            {
                return true;
            }
            "binary_expression"
            | "parenthesized_expression"
            | "unary_expression"
            | "cast_expression"
            | "ternary_expression" => {}
            _ => return false,
        }
        let Some(p) = n.parent() else { return false };
        n = p;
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
            .ok_or("Select a local variable, private constant or private method")?;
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
            .filter(|m| m.flags.contains(Flags::PRIVATE))
            .ok_or("Choose a local variable, private constant or private method")?;
        if m.field() {
            return self.inline_constant(f, &view, m, &uses);
        }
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
        let mut body = InlineBody::new(f, m, self.w, &view, block)?;
        let mut patch = Patch::default();
        let mut sites = BTreeSet::new();
        for at in uses {
            self.checkpoint()?;
            sites.insert(body.expand(at, &mut patch)?);
        }
        patch.edit(
            f,
            remove(t, t.token_bytes(&m.span).ok_or("Incomplete method")?)?,
            "",
        )?;
        self.transform(
            f,
            &view,
            patch,
            Some(LinkEdit::Inline {
                member: m,
                body: block.byte_range(),
                sites,
            }),
        )
    }

    fn inline_constant(
        &self,
        f: &File,
        view: &java::View,
        m: &Method,
        uses: &[usize],
    ) -> EditResult<Value> {
        let t = &f.text;
        let err = "Choose a private static final primitive or String with one constant initializer";
        if !m.flags.contains(Flags::STATIC | Flags::FINAL) || !constant_type(&m.result) {
            return Err(err);
        }
        let var = node(f, &t.tokens[m.token].bytes())?
            .parent()
            .filter(|v| v.kind() == "variable_declarator")
            .ok_or(err)?;
        let decl = var
            .parent()
            .filter(|n| n.kind() == "field_declaration")
            .ok_or(err)?;
        let init = var.child_by_field_name("value").ok_or(err)?;
        let body = init.byte_range();
        if decl
            .named_children(&mut decl.walk())
            .filter(|v| v.kind() == "variable_declarator")
            .count()
            != 1
            || !literal_expression(init, 0)
            || (t.index(decl.start_byte())..t.index(body.end))
                .any(|i| matches!(t.word(i), "@" | "null" | "/" | "%"))
        {
            return Err(err);
        }
        let text = as_type(
            &t.source[body.clone()],
            &self.w.ty(f, &m.result),
            view.selection(body.clone()).as_deref(),
        );
        let mut patch = Patch::default();
        let mut sites = BTreeSet::new();
        for &at in uses {
            self.checkpoint()?;
            let n = node(f, &t.tokens[at].bytes())?;
            let reference = if let Some(p) = n
                .parent()
                .filter(|p| p.kind() == "field_access" && p.child_by_field_name("field") == Some(n))
            {
                let obj = p.child_by_field_name("object").ok_or(err)?;
                if obj.kind() != "this"
                    && (obj.kind() != "identifier"
                        || t.word(t.index(obj.start_byte())) != simple(&m.owner)
                        || f.binding(t.index(obj.start_byte())).is_some())
                {
                    return Err("Inlining would discard evaluation of the receiver");
                }
                p
            } else {
                n
            };
            let span = reference.byte_range();
            if t.comments.iter().any(|c| span.contains(&c.start())) || writes(t, at) {
                return Err(err);
            }
            sites.insert((span.start, span.end));
            patch.edit(f, span, &text)?;
        }
        patch.edit(f, remove(t, decl.byte_range())?, "")?;
        self.transform(
            f,
            view,
            patch,
            Some(LinkEdit::Inline {
                member: m,
                body,
                sites,
            }),
        )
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
        let was_constant =
            (t.index(decl.start_byte())..b.token).any(|i| t.word(i) == "final") && reusable;
        for &i in uses {
            let at = node(f, &t.tokens[i].bytes())?;
            if !was_constant
                && constant_type(&target)
                && at.parent().is_some_and(|n| concatenation(view, n))
            {
                return Err("Inlining could change string interning");
            }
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
}

struct InlineBody<'a> {
    f: &'a File,
    m: &'a Method,
    w: &'a World,
    view: &'a java::View,
    statements: Vec<Node<'a>>,
    result: Option<Node<'a>>,
    used: BTreeSet<String>,
    bind_inputs: bool,
}

impl<'a> InlineBody<'a> {
    fn new(
        f: &'a File,
        m: &'a Method,
        w: &'a World,
        view: &'a java::View,
        block: Node<'a>,
    ) -> EditResult<Self> {
        let mut statements = block.named_children(&mut block.walk()).collect::<Vec<_>>();
        let result = if m.result == "void" {
            None
        } else {
            Some(
                statements
                    .pop()
                    .filter(|s| s.kind() == "return_statement")
                    .and_then(|s| s.named_child(0))
                    .ok_or("Expected a final return expression")?,
            )
        };
        if statements.iter().any(|s| {
            !matches!(
                s.kind(),
                "local_variable_declaration" | "expression_statement"
            )
        }) {
            return Err("Inlining this method could change control flow");
        }
        let used = (0..f.text.tokens.len())
            .filter(|i| !m.span.contains(i))
            .map(|i| f.text.name(i))
            .filter(|s| id(s))
            .map(str::to_string)
            .collect();
        let bind_inputs = m.body.clone().any(|i| {
            writes(&f.text, i) && f.binding(i).is_some_and(|b| b.parameter)
                || f.text.word(i) == "+"
                    && node(f, &f.text.tokens[i].bytes()).is_ok_and(|n| concatenation(view, n))
        });
        Ok(Self {
            bind_inputs,
            f,
            m,
            w,
            view,
            statements,
            result,
            used,
        })
    }
    fn fresh(&mut self, token: usize) -> String {
        let name = self.f.text.name(token);
        let mut value = name.to_owned();
        let mut n = 1;
        while !self.used.insert(value.clone()) {
            n += 1;
            value = format!("{name}{n}");
        }
        value
    }

    fn rewrite(&self, n: Node<'_>, values: &BTreeMap<usize, String>) -> EditResult<String> {
        let f = self.f;
        let t = &f.text;
        let mut start = n.start_byte();
        let mut out = String::new();
        for j in t.index(start)..t.index(n.end_byte()) {
            if matches!(t.word(j), "->" | "::" | "super" | "class" | "@") {
                return Err("The method depends on its original scope");
            }
            if t.word(j.wrapping_sub(1)) == "." || !id(t.word(j)) {
                continue;
            }
            let value = if let Some(spelling) = values.get(&j) {
                spelling
            } else if let Some(b) = f.binding(j) {
                values
                    .get(&b.token)
                    .ok_or("The method uses captured variables")?
            } else {
                continue;
            };
            out.push_str(&t.source[start..t.tokens[j].start()]);
            out.push_str(value);
            start = t.tokens[j].end();
        }
        out.push_str(&t.source[start..n.end_byte()]);
        Ok(out)
    }

    // Only introduce statements where the entire call runs unconditionally
    // and no earlier expression has already read or changed the program state.
    fn insertion(&self, call: Node<'a>) -> EditResult<Node<'a>> {
        let err = "Inlining could change evaluation order or control flow";
        let mut root = call;
        while let Some(p) = root
            .parent()
            .filter(|p| p.kind() == "parenthesized_expression")
        {
            root = p
        }
        let p = root.parent().ok_or(err)?;
        let stmt = match p.kind() {
            "return_statement" | "throw_statement" if self.result.is_some() => p,
            "expression_statement" if self.result.is_none() => p,
            "variable_declarator" if p.child_by_field_name("value") == Some(root) => p
                .parent()
                .filter(|s| {
                    s.kind() == "local_variable_declaration"
                        && s.named_children(&mut s.walk())
                            .filter(|c| c.kind() == "variable_declarator")
                            .count()
                            == 1
                })
                .ok_or(err)?,
            "assignment_expression"
                if p.child_by_field_name("right") == Some(root)
                    && p.child_by_field_name("left").is_some_and(|lhs| {
                        lhs.kind() == "identifier"
                            && self
                                .f
                                .binding(self.f.text.index(lhs.start_byte()))
                                .is_some()
                            && self.f.text.word(self.f.text.index(lhs.end_byte())) == "="
                    }) =>
            {
                p.parent()
                    .filter(|s| s.kind() == "expression_statement")
                    .ok_or(err)?
            }
            _ => return Err(err),
        };
        if stmt
            .parent()
            .is_some_and(|n| matches!(n.kind(), "block" | "constructor_body"))
        {
            Ok(stmt)
        } else {
            Err(err)
        }
    }

    fn expand(&mut self, at: usize, patch: &mut Patch) -> EditResult<(usize, usize)> {
        let f = self.f;
        let m = self.m;
        let t = &f.text;
        if m.span.contains(&at) || f.owner(at).is_none_or(|c| c.name != m.owner) {
            return Err("A recursive call or a different enclosing class cannot be inlined");
        }
        let call = node(f, &t.tokens[at].bytes())?
            .parent()
            .filter(|n| n.kind() == "method_invocation")
            .ok_or("Cannot inline a method reference")?;
        if self.result.is_some()
            && call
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
        // Conversions (including unboxing) and unused arguments must run once,
        // in source order. Substitute directly only for stable, exact inputs.
        if constant_type(&m.result) && call.parent().is_some_and(|n| concatenation(self.view, n)) {
            return Err("Inlining could change string interning");
        }
        let direct = !self.bind_inputs
            && self.result.is_some()
            && self.statements.is_empty()
            && m.args.iter().zip(&args).all(|(ty, arg)| {
                (stable(f, *arg) || arg.kind() == "unary_expression" && literal_expression(*arg, 0))
                    && self
                        .view
                        .selection(arg.byte_range())
                        .is_some_and(|got| got == self.w.ty(f, ty))
            });
        let mut values = BTreeMap::new();
        let mut prefix = vec![];
        for ((param, ty), arg) in m.params.iter().zip(&m.args).zip(args) {
            let text = &t.source[arg.byte_range()];
            let value = if direct {
                format!("({text})")
            } else {
                let name = self.fresh(param.token);
                prefix.push(format!("{ty} {name} = {text};"));
                name
            };
            values.insert(param.token, value);
        }
        if !direct {
            let s = self.insertion(call)?;
            for v in f.vars.iter().filter(|v| m.body.contains(&v.token)) {
                values.insert(v.token, self.fresh(v.token));
            }
            for n in &self.statements {
                prefix.push(self.rewrite(*n, &values)?)
            }
            let separator = format!("{}{}", t.line_ending(), indent(t, s.start_byte()));
            let text = prefix.join(&separator);
            if self.result.is_none() {
                if t.comments
                    .iter()
                    .any(|c| s.byte_range().contains(&c.start()))
                {
                    return Err("Inlining would detach a comment");
                }
                patch.edit(f, s.byte_range(), text)?;
            } else if !text.is_empty() {
                let at = s.start_byte();
                patch.edit(f, at..at, format!("{text}{separator}"))?;
            }
        }
        if let Some(expr) = self.result {
            let code = self.rewrite(expr, &values)?;
            let ty = self.w.ty(f, &m.result);
            patch.edit(
                f,
                call.byte_range(),
                as_type(
                    &code,
                    &ty,
                    self.view.selection(expr.byte_range()).as_deref(),
                ),
            )?;
        }
        Ok((call.start_byte(), call.end_byte()))
    }
}
