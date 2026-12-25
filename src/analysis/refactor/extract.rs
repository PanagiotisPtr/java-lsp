//! Java expression and statement transformations. Use the compiler's type for
//! the exact selection, never the last token's type or spelling alone.
use super::*;
use crate::{syntax::Binding, text::Text};
use ristretto_compiler::{ast::ExprId, sema::Resolution, types::Type};
use std::ops::Range;
use tree_sitter::Node;

pub(super) type EditResult<T> = Result<T, &'static str>;

type Links = BTreeMap<(String, String, String), usize>;

// Only the selected references disappear. Calls inside an inlined body
// must reappear with their original descriptors at *each* use.
pub(super) enum LinkEdit<'a> {
    Add(&'a str, &'a str),
    Function {
        capture: bool,
    },
    Inline {
        member: &'a Method,
        body: Range<usize>,
        sites: BTreeSet<(usize, usize)>,
    },
}

impl java::View {
    pub(in crate::analysis) fn selection(&self, bytes: Range<usize>) -> Option<String> {
        let sema = self.db.unit_sema(self.id)?;
        let id = self.expression_id(bytes)?;
        let ty = sema.get_type(id);
        if ty.is_error()
            || matches!(ty, Type::Void | Type::Null)
            || matches!(
                sema.get_resolution(id),
                Some(Resolution::Type(_) | Resolution::Package(_))
            )
        {
            return None;
        }
        let s = ty.to_string().replace('$', ".");
        (!s.starts_with('?') && !s.contains(['#', '&']) && s.len() <= 1024).then_some(s)
    }

    // An expression which still compiles can bind to a different overload
    // after its target type changes. Compare all referenced JVM descriptors.
    fn links(&self, edit: Option<&LinkEdit<'_>>) -> Option<Links> {
        let arena = &self.db.unit(self.id)?.arena;
        let unit = self.db.unit_sema(self.id)?;
        let mut links = BTreeMap::new();
        let mut capture = matches!(edit, Some(LinkEdit::Function { capture: true }));
        for id in (0..arena.expr_count()).map(ExprId) {
            let reference = unit.method_ref_targets.get(&id);
            if matches!(edit, Some(LinkEdit::Function { .. }))
                && let Some(sam) = reference
                    .map(|r| &r.functional)
                    .or_else(|| unit.lambda_targets.get(&id))
            {
                *links
                    .entry((
                        sam.interface_name.clone(),
                        format!("@{}", sam.sam_name),
                        sam.instantiated_descriptor.clone(),
                    ))
                    .or_default() += 1;
                // Array construction is a JVM instruction, not a call.
                if reference.is_some_and(|r| {
                    matches!(
                        r.kind,
                        ristretto_compiler::sema::MethodRefKind::ArrayConstructor(_)
                    )
                }) {
                    continue;
                }
            }
            let (owner, name, sig) = if let Some(r) = reference {
                (
                    r.owner.as_str(),
                    r.method_name.as_str(),
                    r.method_descriptor.as_str(),
                )
            } else {
                match unit.get_resolution(id) {
                    Some(Resolution::Method(r)) => {
                        (r.owner.as_str(), r.name.as_str(), r.descriptor.as_str())
                    }
                    Some(Resolution::Field {
                        owner,
                        name,
                        descriptor,
                        ..
                    }) => (owner.as_str(), name.as_str(), descriptor.as_str()),
                    _ => continue,
                }
            };
            if capture
                && owner == "java/util/Objects"
                && name == "requireNonNull"
                && sig == "(Ljava/lang/Object;)Ljava/lang/Object;"
            {
                capture = false;
                continue;
            }
            let owner = owner.replace('/', ".");
            let mut count = 1;
            match edit {
                Some(LinkEdit::Add(ty, method))
                    if *method == name && *ty == owner.replace('$', ".") =>
                {
                    continue;
                }
                Some(LinkEdit::Inline {
                    member,
                    body,
                    sites,
                }) => {
                    let r = arena.expr_span(id).range;
                    if let Some(span) = self.original(r.start, r.end) {
                        if name == member.name
                            && sites.contains(&(span.start, span.end))
                            && member.owner == owner.replace('$', ".")
                        {
                            continue;
                        }
                        if body.start <= span.start && span.end <= body.end {
                            count = sites.len();
                        }
                    }
                }
                _ => {}
            }
            *links.entry((owner, name.into(), sig.into())).or_default() += count;
        }
        (!capture).then_some(links)
    }
}

impl Search<'_> {
    pub(super) fn java_edit(&self, f: &File, p: &Value) -> EditResult<Arc<java::View>> {
        self.ready(f)?;
        if let Some(v) = p
            .get("version")
            .or_else(|| p["textDocument"].get("version"))
            && !v.is_null()
            && v != &json!(f.ver)
        {
            return Err("Document version changed");
        }
        if f.text.lang != Lang::Java || f.text.tree.get().is_none() || !f.text.errors.is_empty() {
            return Err("Open a Java document without syntax errors");
        }
        let view = self
            .w
            .java(f)
            .filter(|v| !v.partial)
            .ok_or("Cannot verify all Java references")?;
        if self
            .w
            .basic_diagnostics(f)
            .iter()
            .any(|d| d["severity"] == 1)
        {
            return Err("Fix compilation errors before moving code");
        }
        Ok(view)
    }
    pub(super) fn transform(
        &self,
        f: &File,
        view: &java::View,
        patch: Patch,
        edit: Option<LinkEdit<'_>>,
    ) -> EditResult<Value> {
        patch.validate(self, |after| {
            let new = after
                .java(&after.files[&f.uri])
                .filter(|v| !v.partial)
                .ok_or("Incomplete transformed program")?;
            let original = LinkEdit::Function { capture: false };
            let (old_edit, new_edit) = match edit.as_ref() {
                Some(change @ LinkEdit::Function { .. }) => (Some(&original), Some(change)),
                Some(change @ LinkEdit::Inline { .. }) => (Some(change), None),
                other => (None, other),
            };
            if view
                .links(old_edit)
                .is_none_or(|before| new.links(new_edit).as_ref() != Some(&before))
            {
                return Err("This edit could change a member binding or overload");
            }
            Ok(())
        })
    }

    pub(in crate::analysis) fn extract_actions(&self, f: &File, p: &Value, out: &mut Vec<Value>) {
        for (kind, title) in [
            ("variable", "Extract local variable"),
            ("constant", "Extract constant"),
            ("method", "Extract method"),
            ("parameter", "Extract parameter"),
        ] {
            if let Ok(edit) = self.extract(f, &json!({"range":p["range"],"kind":kind})) {
                out.push(json!({"kind":"refactor.extract","title":title,"edit":edit}));
            }
        }
    }

    pub(in crate::analysis) fn extract(&self, f: &File, p: &Value) -> EditResult<Value> {
        let t = &f.text;
        if p["kind"] == "interface" {
            let span = if let Some(range) = p.get("range") {
                t.region(range)?
            } else {
                let pos = t.offset(&p["position"]).ok_or("Select a class or method")?;
                pos..pos
            };
            return self.extract_interface(f, p, span);
        }
        let range = t
            .bytes(&p["range"])
            .ok_or("Select an expression or complete statements")?;
        let bytes = trim(t, range)?;
        let kind = p["kind"].as_str().unwrap_or("method");
        let i = t.index(bytes.start);
        let m = f
            .enclosing(i)
            .filter(|m| t.token_bytes(&m.body).is_some_and(|b| bytes.end < b.end))
            .ok_or("The selection must be inside one method body")?;
        let default = match kind {
            "variable" | "parameter" => "value",
            "method" => "extracted",
            "constant" => "VALUE",
            _ => return Err("Expected method, variable, parameter or constant"),
        };
        let free = |name: &str| {
            !m.span.clone().any(|j| t.word(j) == name)
                && !f
                    .methods
                    .iter()
                    .any(|x| x.owner == m.owner && x.name == name)
        };
        let mut proposed = default.to_owned();
        if p.get("name").is_none() {
            for n in 2..=1000 {
                if free(&proposed) {
                    break;
                }
                proposed = format!("{default}{n}");
            }
        }
        let name = match p.get("name") {
            None => &proposed,
            Some(v) => v.as_str().ok_or("Expected a name")?,
        };
        if name.len() > 512
            || !identifier(name, Lang::Java)
            || !free(name)
            || matches!(name, "var" | "yield" | "record" | "sealed" | "permits")
        {
            return Err("Invalid or conflicting Java name");
        }
        let view = self.java_edit(f, p)?;
        let n = node(f, &bytes)?;
        if kind == "parameter" {
            if n.byte_range() != bytes {
                return Err("Select one complete expression");
            }
            let delegate = match p.get("delegate") {
                Some(Value::Bool(v)) => *v,
                None => false,
                _ => return Err("The delegate option must be a boolean"),
            };
            return self.extract_parameter(f, m, &view, n, name, delegate);
        }
        let ty = view.selection(bytes.clone());
        let src = &t.source[bytes.clone()];
        let nl = t.line_ending();
        let mut patch = Patch::default();
        if kind == "variable" {
            let ty = ty.ok_or("Select an expression with a denotable type")?;
            if (i..t.index(bytes.end)).any(|j| writes(t, j)) {
                return Err("The selected expression changes a variable");
            }
            let stmt = before(f, n)?;
            let pos = stmt.start_byte();
            let indent = indent(t, pos);
            if pos == bytes.start
                || stmt.kind() == "expression_statement" && stmt.named_child(0) == Some(n)
            {
                return Err("A standalone expression is not a value position");
            }
            patch.edit(
                f,
                pos..pos,
                format!("final {ty} {name} = {src};{nl}{indent}"),
            )?;
            patch.edit(f, bytes, name)?;
            return self.transform(f, &view, patch, None);
        }
        let class = f.owner(i).ok_or("The method has no enclosing class")?;
        if class.flags.contains(Flags::INTERFACE) || class.name != m.owner {
            return Err("Choose a method in a concrete class");
        }
        if class.body.clone().any(|j| t.word(j) == name) {
            return Err("This name already occurs in the declaring class");
        }
        let pos = t.tokens[m.span.end - 1].end();
        let outer = indent(t, t.tokens[m.span.start].start());
        if kind == "constant" {
            let ty = ty
                .filter(|ty| constant_type(ty))
                .ok_or("Select a primitive or string constant")?;
            if !literal_expression(n, 0) {
                return Err("The expression is not a compile-time literal");
            }
            patch.edit(
                f,
                pos..pos,
                format!("{nl}{nl}{outer}private static final {ty} {name} = {src};"),
            )?;
            patch.edit(f, bytes, name)?;
            return self.transform(f, &view, patch, Some(LinkEdit::Add(&m.owner, name)));
        }
        let method = MethodSelection::build(f, &view, m, n, bytes, ty)?;
        let (body, call) = method.render(f, m, name, outer);
        patch.edit(f, pos..pos, body)?;
        patch.edit(f, method.bytes, call)?;
        self.transform(f, &view, patch, Some(LinkEdit::Add(&m.owner, name)))
    }
}

// Only introduce statements where the entire call runs unconditionally
// and no earlier expression has already read or changed the program state.
pub(super) fn statement<'a>(f: &File, call: Node<'a>) -> Option<Node<'a>> {
    let mut root = call;
    while let Some(p) = root
        .parent()
        .filter(|p| p.kind() == "parenthesized_expression")
    {
        root = p
    }
    let p = root.parent()?;
    let stmt = match p.kind() {
        "return_statement" | "throw_statement" | "expression_statement" => p,
        "variable_declarator" if p.child_by_field_name("value") == Some(root) => {
            p.parent().filter(|s| {
                s.kind() == "local_variable_declaration"
                    && s.named_children(&mut s.walk())
                        .filter(|c| c.kind() == "variable_declarator")
                        .count()
                        == 1
            })?
        }
        "assignment_expression"
            if p.child_by_field_name("right") == Some(root)
                && p.child_by_field_name("left").is_some_and(|lhs| {
                    lhs.kind() == "identifier"
                        && f.binding(f.text.index(lhs.start_byte())).is_some()
                        && f.text.word(f.text.index(lhs.end_byte())) == "="
                }) =>
        {
            p.parent().filter(|s| s.kind() == "expression_statement")?
        }
        _ => return None,
    };
    if stmt
        .parent()
        .is_some_and(|n| matches!(n.kind(), "block" | "constructor_body"))
    {
        Some(stmt)
    } else {
        None
    }
}

fn trim(t: &Text, range: Range<usize>) -> EditResult<Range<usize>> {
    let src = &t.source[range.clone()];
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return Err("Select nonempty code");
    }
    let start = range.start + src.len() - src.trim_start().len();
    Ok(start..start + trimmed.len())
}
pub(super) fn node<'a>(f: &'a File, r: &Range<usize>) -> EditResult<Node<'a>> {
    f.text
        .tree
        .get()
        .and_then(|tree| {
            tree.root_node()
                .named_descendant_for_byte_range(r.start, r.end)
        })
        .ok_or("No syntax node for the selected range")
}
pub(in crate::analysis) fn indent(t: &Text, at: usize) -> &str {
    let s = &t.source[t.line_start(t.row(at))..at];
    &s[..s.len() - s.trim_start_matches([' ', '\t']).len()]
}
pub(super) fn constant_type(ty: &str) -> bool {
    matches!(
        ty,
        "boolean"
            | "int"
            | "long"
            | "byte"
            | "short"
            | "char"
            | "float"
            | "double"
            | "java.lang.String"
            | "String"
    )
}
pub(super) fn literal_expression(n: Node<'_>, depth: u8) -> bool {
    depth < 40
        && (n.kind().ends_with("_literal")
            || matches!(n.kind(), "true" | "false")
            || matches!(
                n.kind(),
                "unary_expression"
                    | "parenthesized_expression"
                    | "binary_expression"
                    | "ternary_expression"
            ) && n
                .named_children(&mut n.walk())
                .all(|v| literal_expression(v, depth + 1)))
}

pub(super) fn stable(f: &File, n: Node<'_>) -> bool {
    n.kind() == "this"
        || n.kind().ends_with("_literal")
        || matches!(n.kind(), "true" | "false")
        || n.kind() == "identifier" && f.binding(f.text.index(n.start_byte())).is_some()
}
fn preceding(f: &File, n: Node<'_>) -> bool {
    // A reference value can require unboxing, which may throw before the
    // expression that would be moved. Primitive reads have no such conversion.
    stable(f, n)
        && (n.kind() != "identifier"
            || f.binding(f.text.index(n.start_byte()))
                .is_some_and(|b| constant_type(&b.ty) && !b.ty.ends_with("String")))
}
pub(in crate::analysis) fn before<'a>(f: &File, n: Node<'a>) -> EditResult<Node<'a>> {
    let mut child = n;
    while let Some(p) = child.parent() {
        let field = |name| p.child_by_field_name(name) == Some(child);
        let safe = match p.kind() {
            "block" | "constructor_body" => return Ok(child),
            "return_statement"
            | "throw_statement"
            | "expression_statement"
            | "parenthesized_expression"
            | "cast_expression"
            | "unary_expression"
            | "instanceof_expression" => true,
            "variable_declarator" => field("value"),
            "local_variable_declaration" => {
                p.named_children(&mut p.walk())
                    .filter(|v| v.kind() == "variable_declarator")
                    .count()
                    == 1
            }
            "binary_expression" => {
                field("left")
                    || p.child_by_field_name("left").is_some_and(|a| {
                        !matches!(f.text.word(f.text.index(a.end_byte())), "&&" | "||")
                            && preceding(f, a)
                    })
            }
            "array_access" => field("array"),
            "field_access" => field("object"),
            "if_statement" | "ternary_expression" => field("condition"),
            "assignment_expression" => {
                field("right")
                    && p.child_by_field_name("left").is_some_and(|a| {
                        f.text.word(f.text.index(a.end_byte())) == "="
                            && a.kind() == "identifier"
                            && stable(f, a)
                    })
            }
            "argument_list" => p
                .named_children(&mut p.walk())
                .take_while(|v| *v != child)
                .all(|a| preceding(f, a)),
            "method_invocation" => {
                field("object")
                    || field("arguments")
                        && p.child_by_field_name("object").is_none_or(|a| stable(f, a))
            }
            _ => false,
        };
        if !safe {
            return Err("Moving this expression could change evaluation order or control flow");
        }
        child = p;
    }
    Err("No enclosing statement")
}

struct MethodSelection<'a> {
    bytes: Range<usize>,
    params: Vec<(String, &'a str)>,
    result: String,
    output: Option<&'a str>,
    expression: bool,
    returns: bool,
    generic: &'a str,
    throws: &'a str,
}

pub(in crate::analysis) fn writes(t: &Text, i: usize) -> bool {
    // Parentheses preserve a variable as an assignment or update target.
    let (mut start, mut end) = (i, i + 1);
    while start > 0 && t.word(start - 1) == "(" && t.word(end) == ")" {
        start -= 1;
        end += 1;
    }
    matches!(
        t.word(end),
        "=" | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "&="
            | "|="
            | "^="
            | "<<="
            | ">>="
            | ">>>="
            | "++"
            | "--"
    ) || matches!(t.word(start.wrapping_sub(1)), "++" | "--")
}
pub(super) fn local_ty(f: &File, view: &java::View, b: &Binding) -> EditResult<String> {
    if !matches!(b.ty.as_str(), "?" | "var" | "") {
        return Ok(b.ty.replace("...", "[]"));
    }
    f.text
        .token_bytes(&b.value)
        .and_then(|r| view.selection(r))
        .ok_or("Cannot express a captured local's type")
}
fn statements(n: Node<'_>, bytes: &Range<usize>) -> EditResult<bool> {
    let fail = "Select complete, consecutive statements in a single block";
    let block = if n.byte_range() == *bytes {
        n.parent().ok_or(fail)?
    } else {
        n
    };
    if !matches!(block.kind(), "block" | "constructor_body") {
        return Err(fail);
    }
    let mut list = block
        .named_children(&mut block.walk())
        .filter(|c| c.start_byte() >= bytes.start && c.end_byte() <= bytes.end)
        .collect::<Vec<_>>();
    if list.first().is_none_or(|n| n.start_byte() != bytes.start)
        || list.last().is_none_or(|n| n.end_byte() != bytes.end)
    {
        return Err(fail);
    }
    let returns = list.last().is_some_and(|n| n.kind() == "return_statement");
    if returns {
        list.pop();
    }
    if list
        .iter()
        .any(|n| n.kind() == "explicit_constructor_invocation")
    {
        return Err("A constructor invocation cannot be moved");
    }
    Ok(returns)
}

impl<'a> MethodSelection<'a> {
    fn build(
        f: &'a File,
        view: &java::View,
        m: &Method,
        n: Node<'a>,
        bytes: Range<usize>,
        ty: Option<String>,
    ) -> EditResult<Self> {
        let t = &f.text;
        let tokens = t.index(bytes.start)..t.index(bytes.end);
        let expression = ty.is_some();
        let returns = !expression && statements(n, &bytes)?;
        let mut result = ty.unwrap_or_else(|| {
            if returns {
                m.result.clone()
            } else {
                "void".to_owned()
            }
        });
        let mut output = None;
        let mut params = vec![];
        let mut captured = BTreeSet::new();
        let mut return_seen = false;
        for i in tokens.clone() {
            match t.word(i) {
                "break" | "continue" | "yield" | "super" | "class" | "record" | "interface"
                | "->" | "assert" => {
                    return Err(
                        "Selection contains a jump, capture or declaration tied to this context",
                    );
                }
                "return" if !returns || return_seen => {
                    return Err("A conditional return cannot leave the new method");
                }
                "return" => return_seen = true,
                _ => (),
            }
            if !id(t.word(i)) {
                continue;
            }
            let Some(b) = f.binding(i) else { continue };
            if tokens.contains(&b.token) {
                if b.token != i || returns || expression {
                    continue;
                }
                let escapes = (tokens.end..b.scope.end)
                    .any(|j| t.word(j) == t.word(i) && f.binding(j).is_some_and(|v| v.token == i));
                if escapes {
                    if output.is_some() {
                        return Err("More than one local is used after the selected block");
                    }
                    output = Some(t.word(i));
                    result = local_ty(f, view, b)?;
                }
            } else {
                if writes(t, i) {
                    return Err("The selection assigns to a local outside the new method");
                }
                if captured.insert(b.token) {
                    params.push((local_ty(f, view, b)?, t.word(i)));
                }
            }
        }
        let method = node(f, &t.token_bytes(&m.span).ok_or("Incomplete method")?)?;
        let piece = |kind| {
            method
                .named_children(&mut method.walk())
                .find(|v| v.kind() == kind)
                .map_or("", |v| &t.source[v.byte_range()])
        };
        if t.source[bytes.clone()].contains("\"\"\"") {
            return Err("Reindenting a text block could change its value");
        }
        Ok(Self {
            bytes,
            params,
            result,
            output,
            expression,
            returns,
            generic: piece("type_parameters"),
            throws: piece("throws"),
        })
    }
    fn render(&self, f: &File, m: &Method, name: &str, outer: &str) -> (String, String) {
        let t = &f.text;
        let nl = t.line_ending();
        let unit = if outer.contains('\t') { "\t" } else { "    " };
        let inner = format!("{outer}{unit}");
        let mut func = format!("{nl}{nl}{outer}private ");
        if m.static_() {
            func.push_str("static ")
        }
        if !self.generic.is_empty() {
            func.push_str(self.generic);
            func.push(' ')
        }
        let params = self
            .params
            .iter()
            .map(|(ty, name)| format!("{ty} {name}"))
            .collect::<Vec<_>>()
            .join(", ");
        func.push_str(&format!("{} {name}({params}) ", self.result));
        if !self.throws.is_empty() {
            func.push_str(self.throws);
            func.push(' ')
        }
        func.push('{');
        let existing = indent(t, self.bytes.start);
        for (i, line) in t.source[self.bytes.clone()].lines().enumerate() {
            func.push_str(nl);
            if !line.is_empty() {
                func.push_str(&inner)
            }
            if i == 0 && self.expression {
                func.push_str("return ")
            }
            func.push_str(if i == 0 {
                line
            } else {
                line.strip_prefix(existing).unwrap_or(line)
            });
        }
        if self.expression {
            func.push(';')
        }
        let mut call = String::new();
        if let Some(var) = self.output {
            func.push_str(&format!("{nl}{inner}return {var};"));
            call.push_str(&format!("{} {var} = ", self.result));
        } else if self.returns && self.result != "void" {
            call.push_str("return ")
        }
        func.push_str(&format!("{nl}{outer}}}"));
        let args = self
            .params
            .iter()
            .map(|(_, n)| *n)
            .collect::<Vec<_>>()
            .join(", ");
        call.push_str(&format!("{name}({args})"));
        if !self.expression {
            call.push(';')
        }
        if self.returns && self.result == "void" {
            call.push_str(" return;")
        }
        (func, call)
    }
}
