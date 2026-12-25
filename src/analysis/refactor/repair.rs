//! Java fixes derived from current compiler errors. Validate the entire edit
//! against an isolated revision, including when other errors remain.
mod branches;
mod conversion;
mod declarations;
mod invocation;
mod modifiers;
mod new_type;
mod statics;
use super::{extract::node, *};
use crate::syntax::Class;
use std::ops::Range;
use tree_sitter::Node;

type Fix = (String, Patch);

fn parents(n: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(Some(n), Node::parent)
}
fn child<'t>(n: Node<'t>, kind: &str) -> Option<Node<'t>> {
    n.named_children(&mut n.walk()).find(|c| c.kind() == kind)
}
fn arguments(list: Node<'_>) -> Vec<Node<'_>> {
    list.named_children(&mut list.walk())
        .filter(|n| !n.kind().ends_with("comment"))
        .collect()
}
fn exception(d: &Value) -> Option<&str> {
    let (name, _) = d["message"]
        .as_str()?
        .strip_prefix("unreported exception ")?
        .split_once(';')?;
    name.split('.')
        .all(|part| identifier(part, Lang::Java))
        .then_some(name)
}
struct Repairs<'a> {
    w: &'a World,
    f: &'a File,
    fixes: Vec<Fix>,
    diagnostics: &'a [Value],
}
impl Search<'_> {
    pub(in crate::analysis) fn compiler_fixes(
        &self,
        f: &File,
        diagnostic: &Value,
        diagnostics: &[Value],
        actions: &mut Vec<Value>,
    ) -> Result<usize, &'static str> {
        let t = &f.text;
        if f.ver.is_none()
            || !t.errors.is_empty()
            || self.ready(f).is_err()
            || diagnostic["severity"] != 1
        {
            return Ok(0);
        }
        let Some(range) = t.bytes(&diagnostic["range"]) else {
            return Ok(0);
        };
        let Ok(at) = node(f, &range) else {
            return Ok(0);
        };
        let mut r = Repairs {
            w: self.w,
            f,
            fixes: vec![],
            diagnostics,
        };
        match diagnostic["code"].as_str() {
            Some("J0300")
                if diagnostic["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("might not have been initialized")) =>
            {
                if r.initialize(at).is_none() {
                    r.field_init(at);
                }
            }
            Some("J0102") => {
                r.access(at, diagnostic["message"].as_str().unwrap_or_default());
            }
            Some("J0300")
                if diagnostic["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("cannot assign a value to final")) =>
            {
                r.not_final(at);
            }
            Some("J0202") => {
                r.override_issue(at, diagnostic["message"].as_str().unwrap_or_default());
            }
            Some("J0301") if diagnostic["message"] == "missing return statement" => {
                r.missing_return(at);
            }
            Some("J0201")
                if diagnostic["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("no suitable constructor")) =>
            {
                if r.constructor(at).is_none() {
                    r.super_constructor(at);
                }
            }
            Some("J0204")
                if diagnostic["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("does not cover all possible")) =>
            {
                r.missing_branches(at);
            }
            Some("J0200") if at.kind() == "return_statement" => {
                r.return_value(at);
            }
            Some("J0200") => r.mismatch(at, diagnostic["message"].as_str().unwrap_or_default()),
            Some("J0100" | "J0201") => {
                if diagnostic["code"] == "J0201" {
                    r.invocation(at, self);
                    r.arguments(at);
                } else {
                    match actions::missing_kind(diagnostic) {
                        Some("class") => {
                            r.new_type(at);
                        }
                        Some(kind) => {
                            r.missing_access(at);
                            r.statics(at, kind, self);
                        }
                        None => (),
                    }
                }
                if let Some(fix) = r.create_member(at, diagnostic, self) {
                    r.fixes.push(fix);
                }
            }
            Some("J0302") if exception(diagnostic).is_some() => r.exceptions(at, diagnostics),
            Some("J0302")
                if diagnostic["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("is never thrown")) =>
            {
                r.remove_catch(at)
            }
            _ => (),
        }
        let count = r.fixes.len();
        for (title, mut patch) in r.fixes {
            self.checkpoint()?;
            patch.repair(f, diagnostic);
            if let Ok(edit) = patch.finish(self) {
                if let Some(matches) = actions
                    .iter_mut()
                    .find(|a| a["title"] == title && a["edit"] == edit)
                    .and_then(|a| a["diagnostics"].as_array_mut())
                {
                    if !matches.contains(diagnostic) {
                        matches.push(diagnostic.clone());
                    }
                } else {
                    actions.push(json!({"title":title,"kind":"quickfix","diagnostics":[diagnostic],"edit":edit}));
                }
            }
        }
        Ok(count)
    }
}

impl Repairs<'_> {
    fn replace(&mut self, title: &str, span: Range<usize>, text: String) {
        let mut edit = Patch::default();
        if edit.edit(self.f, span, text).is_ok() {
            self.fixes.push((title.to_owned(), edit));
        }
    }

    fn editable(&self, src: &File) -> bool {
        let w = self.w;
        src.text.lang == Lang::Java
            && !crate::sources::is_library(&src.uri)
            && w.folder(&self.f.uri).map(|p| &p.root.uri) == w.folder(&src.uri).map(|p| &p.root.uri)
            && w.target(&self.f.uri).map(|p| &p.set.id) == w.target(&src.uri).map(|p| &p.set.id)
            && !w.target(&src.uri).is_some_and(|p| {
                crate::file_path(&src.uri)
                    .is_some_and(|path| p.set.generated.iter().any(|r| path.starts_with(r)))
            })
    }
    fn signature(&mut self, f: &File, i: usize, title: &str, span: Range<usize>, text: String) {
        if !self.editable(f) || f.text.source[span.clone()] == text {
            return;
        }
        let mut edit = Patch::default();
        if edit.edit(f, span, text).is_ok() {
            edit.signature(f, i);
            self.fixes.push((title.to_owned(), edit));
        }
    }

    fn exceptions(&mut self, at: Node<'_>, diagnostics: &[Value]) {
        let f = self.f;
        let t = &f.text;
        let mut stmt = None;
        let mut method = None;
        let mut lambda = false;
        for n in parents(at) {
            match n.kind() {
                "lambda_expression" => {
                    if stmt.is_none() {
                        stmt = n.child_by_field_name("body");
                        lambda = true;
                    }
                    break;
                }
                "method_declaration" | "constructor_declaration" => {
                    method = Some(n);
                    break;
                }
                "class_body" | "interface_body" | "enum_body" => break,
                "expression_statement"
                | "return_statement"
                | "throw_statement"
                | "local_variable_declaration"
                | "explicit_constructor_invocation"
                    if stmt.is_none() =>
                {
                    stmt = Some(n)
                }
                _ => (),
            }
        }
        let target = stmt.unwrap_or(at);
        let mut types = BTreeSet::new();
        for d in diagnostics {
            if let Some(name) = exception(d)
                && let Some(r) = t.bytes(&d["range"])
                && target.byte_range().contains(&r.start)
            {
                types.insert(name);
            }
        }
        // A union catch cannot contain both a class and its subclass.
        let names = types
            .iter()
            .filter(|&&name| {
                !types
                    .iter()
                    .any(|&parent| name != parent && self.w.supertype(f, name, parent).is_some())
            })
            .map(|&name| {
                let short = simple(name);
                if self.w.class_name(f, short).as_deref() == Some(name) {
                    short.to_owned()
                } else {
                    name.replace('$', ".")
                }
            })
            .collect::<Vec<_>>();
        if names.is_empty() {
            return;
        }
        if let Some(decl) = method
            && let Some(params) = decl.child_by_field_name("parameters")
        {
            let (pos, sep) = if let Some(throws) = child(decl, "throws") {
                (throws.end_byte(), ", ")
            } else {
                (params.end_byte(), " throws ")
            };
            if let Some(name) = decl.child_by_field_name("name") {
                self.signature(
                    f,
                    t.index(name.start_byte()),
                    "Add exception to method signature",
                    pos..pos,
                    format!("{sep}{}", names.join(", ")),
                );
            }
        }
        let Some(stmt) = stmt else { return };
        if stmt.kind() == "explicit_constructor_invocation" {
            return;
        }
        let span = stmt.byte_range();
        let base = indent(t, span.start);
        let unit = if base.contains('\t') { "\t" } else { "    " };
        let nl = t.line_ending();
        let mut prefix = String::new();
        let mut body = &t.source[span.clone()];
        let assignment;
        if stmt.kind() == "local_variable_declaration" {
            // Keep the variable visible below the catch. Its initializer
            // must still run once, at the same point in the program.
            if stmt
                .named_children(&mut stmt.walk())
                .filter(|n| n.kind() == "variable_declarator")
                .count()
                != 1
            {
                return;
            }
            let Some(decl) = child(stmt, "variable_declarator") else {
                return;
            };
            let Some(id) = decl.child_by_field_name("name") else {
                return;
            };
            let Some(ty) = stmt.child_by_field_name("type") else {
                return;
            };
            prefix = t.source[span.start..id.end_byte()].into();
            if &t.source[ty.byte_range()] == "var" {
                let Some(value) = decl
                    .child_by_field_name("value")
                    .and_then(|v| self.w.java(f)?.selection(v.byte_range()))
                else {
                    return;
                };
                prefix.replace_range(
                    ty.start_byte() - span.start..ty.end_byte() - span.start,
                    &value,
                );
            }
            prefix.push_str(&format!(";{nl}{base}"));
            assignment = format!(
                "{}{}",
                &t.source[id.byte_range()],
                &t.source[id.end_byte()..span.end]
            );
            body = &assignment;
        }
        let var = (0..256)
            .map(|i| {
                if i == 0 {
                    "e".to_string()
                } else {
                    format!("e{i}")
                }
            })
            .find(|s| !f.vars.iter().any(|b| t.word(b.token) == s))
            .unwrap_or_else(|| "cause".into());
        let catch = names.join(" | ");
        if let Some(enclosing) = parents(stmt)
            .take_while(|n| {
                !matches!(
                    n.kind(),
                    "lambda_expression" | "class_body" | "method_declaration"
                )
            })
            .find(|n| {
                matches!(n.kind(), "try_statement" | "try_with_resources_statement")
                    && n.child_by_field_name("body")
                        .is_some_and(|b| b.byte_range().contains(&stmt.start_byte()))
            })
        {
            let outer = indent(t, enclosing.start_byte());
            let mut last = enclosing.child_by_field_name("body");
            for clause in enclosing
                .named_children(&mut enclosing.walk())
                .filter(|n| n.kind() == "catch_clause")
            {
                last = Some(clause);
                if let Some(param) =
                    child(clause, "catch_formal_parameter").and_then(|p| child(p, "catch_type"))
                {
                    let ty = &t.source[param.byte_range()];
                    self.replace(
                        &format!("Add '{catch}' to catch with '{ty}'"),
                        param.end_byte()..param.end_byte(),
                        format!(" | {catch}"),
                    );
                }
            }
            if let Some(last) = last {
                self.replace("Add 'catch' clause(s)",last.end_byte()..last.end_byte(),format!(" catch ({catch} {var}) {{{nl}{outer}{unit}throw new RuntimeException({var});{nl}{outer}}}"));
            }
        }
        let wrap = |action: &str, outer: &str| {
            let inner = format!("{outer}{unit}");
            format!(
                "try {{{nl}{inner}{action}{nl}{outer}}} catch ({catch} {var}) {{{nl}{inner}throw new RuntimeException({var});{nl}{outer}}}"
            )
        };
        let title = "Surround with try/catch";
        if lambda {
            let inner = format!("{base}{unit}");
            for ret in ["", "return "] {
                let block = wrap(&format!("{ret}{body};"), &inner);
                self.replace(
                    title,
                    span.clone(),
                    format!("{{{nl}{inner}{block}{nl}{base}}}"),
                );
            }
        } else {
            self.replace(title, span, prefix + &wrap(body, base));
        }
    }

    fn remove_catch(&mut self, at: Node<'_>) {
        let Some(catch) = parents(at).find(|n| n.kind() == "catch_clause") else {
            return;
        };
        let Some(stmt) = catch.parent() else { return };
        let Some(body) = stmt.child_by_field_name("body") else {
            return;
        };
        let t = &self.f.text;
        let Some(param) =
            child(catch, "catch_formal_parameter").and_then(|p| child(p, "catch_type"))
        else {
            return;
        };
        let ty = &t.source[param.byte_range()];
        if ty.contains('|') {
            return;
        }
        let title = format!("Delete catch for '{ty}'");
        if stmt.kind() == "try_statement"
            && catch.prev_named_sibling() == Some(body)
            && catch.next_named_sibling().is_none()
        {
            self.replace(
                &title,
                stmt.byte_range(),
                t.source[body.byte_range()].into(),
            );
        } else {
            self.replace(&title, catch.byte_range(), String::new());
        }
    }
}

impl<'a> Repairs<'a> {
    // Keep unambiguous types short in the destination file. The
    // declaration and the caller can have different imports.
    fn source_type(&self, dest: &File, ty: &str) -> String {
        types::map_names(ty, |word, result| {
            let short = simple(word);
            result.push_str(if self.w.class_name(dest, short).as_deref() == Some(word) {
                short
            } else {
                word
            });
        })
    }
    fn expected(&self, n: Node<'_>, view: &java::View) -> Option<String> {
        let t = &self.f.text;
        let mut current = n;
        while let Some(p) = current.parent() {
            if p.child_by_field_name("condition") == Some(current) {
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
                    return self.target(p.parent()?, args.len())?.1.get(index).cloned();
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
                "expression_statement" => return Some("void".into()),
                "cast_expression" => p.child_by_field_name("type")?,
                _ => return None,
            };
            let ty = &t.source[value.byte_range()];
            return (!matches!(ty, "void" | "var")).then(|| ty.into());
        }
        None
    }

    fn target(&self, call: Node<'_>, count: usize) -> Option<(Member<'a>, Vec<String>)> {
        let name = call.child_by_field_name("name")?;
        let i = self.f.text.index(name.start_byte());
        let r = Resolver::new(self.w, self.f);
        let m = unique(
            r.signatures(i)
                .into_iter()
                .filter(|m| m.m.args.len() == count),
        )?;
        let params =
            m.m.signature()
                .0
                .iter()
                .map(|ty| {
                    m.source.map_or_else(
                        || ty.clone(),
                        |f| self.w.scoped_ty(f, m.m.token, &m.m.owner, ty),
                    )
                })
                .collect();
        Some((m, params))
    }
    fn destination(
        &self,
        n: Node<'_>,
        at: usize,
        view: &java::View,
    ) -> Option<(&'a File, &'a Class, bool)> {
        let f = self.f;
        let c = f.owner(at)?;
        let Some(obj) = n.child_by_field_name("object").or_else(|| {
            (n.kind() == "method_reference")
                .then(|| n.named_child(0))
                .flatten()
        }) else {
            let static_ = f.enclosing_methods(at).next().is_some_and(Method::static_)
                || parents(n).any(|p| p.kind() == "static_initializer");
            return Some((f, c, static_));
        };
        if obj.kind() == "this" {
            return Some((f, c, false));
        }
        let i = f.text.index(obj.end_byte() - 1);
        let (ty, static_) = view
            .ty(f, i)
            .or_else(|| Resolver::new(self.w, f).end(i).map(|s| (s.ty, s.static_)))?;
        let name = types::base(&ty).replace('$', ".");
        let (_, src, idx) = self.w.source(f, &name)?;
        let class = src.classes.iter().find(|c| c.token == idx)?;
        Some((src, class, static_))
    }

    fn parameters(&self, src: &File, view: &java::View, list: Node<'_>) -> Option<Vec<String>> {
        Some(
            self.parameter_types(view, list)?
                .into_iter()
                .map(|(ty, name)| format!("{} {name}", self.source_type(src, &ty)))
                .collect(),
        )
    }

    fn parameter_types(&self, view: &java::View, list: Node<'_>) -> Option<Vec<(String, String)>> {
        let mut used = BTreeSet::new();
        arguments(list)
            .into_iter()
            .map(|arg| {
                let ty = view.selection(arg.byte_range())?;
                let hint = if arg.kind() == "identifier" {
                    &self.f.text.source[arg.byte_range()]
                } else {
                    "value"
                };
                let mut key = hint.to_owned();
                for j in 2.. {
                    if used.insert(key.clone()) {
                        break;
                    }
                    key = format!("{hint}{j}");
                }
                Some((ty, key))
            })
            .collect()
    }
    fn create_member(&mut self, at: Node<'_>, d: &Value, search: &Search) -> Option<Fix> {
        let f = self.f;
        let t = &f.text;
        let view = self.w.java(f).filter(|v| !v.partial)?;
        let kind = actions::missing_kind(d);
        let method = kind == Some("method") || d["code"] == "J0201";
        let reference = at
            .parent()
            .filter(|p| p.kind() == "method_reference" && at.kind() == "identifier");
        let (node, id) = if let Some(n) = reference {
            (n, at)
        } else if method {
            let call = parents(at).find(|p| p.kind() == "method_invocation")?;
            if call.child_by_field_name("type_arguments").is_some() {
                return None;
            }
            (call, call.child_by_field_name("name")?)
        } else if kind == Some("variable") && at.kind() == "identifier" {
            (
                at.parent()
                    .filter(|p| {
                        p.kind() == "field_access" && p.child_by_field_name("field") == Some(at)
                    })
                    .unwrap_or(at),
                at,
            )
        } else {
            return None;
        };
        let name = &t.source[id.byte_range()];
        let i = t.index(id.start_byte());
        if !identifier(name, Lang::Java) {
            return None;
        }
        let (src, class, static_) = self.destination(node, i, &view)?;
        if !self.editable(src)
            || class.body.is_empty()
            || class
                .flags
                .intersects(Flags::INTERFACE | Flags::ANNOTATION | Flags::ENUM | Flags::LOCAL)
            || src.text.word(class.body.end - 1) != "}"
        {
            return None;
        }
        let sam = reference.and_then(|n| view.functional_signature(f, n.byte_range()));
        let ty = if let Some((_, ty)) = &sam {
            ty.clone()
        } else {
            self.expected(node, &view)?
        };
        // An unresolved mapper often leaves Object as the sole inferred
        // argument of the returned collection. Its assignment still carries
        // the intended element type. Rechecking the entire edit is required.
        let ty = if matches!(ty.as_str(), "Object" | "java.lang.Object")
            && parents(node).any(|p| p.kind() == "lambda_expression")
        {
            self.diagnostics
                .iter()
                .find_map(|problem| {
                    let range = t.bytes(&problem["range"])?;
                    if problem["code"] != "J0200" || !range.contains(&id.start_byte()) {
                        return None;
                    }
                    let (from, to) = conversion::mismatch_types(problem["message"].as_str()?)?;
                    let args = types::arguments(to);
                    let [target] = args.as_slice() else {
                        return None;
                    };
                    (from.replace("java.lang.Object", target) == to && from != to)
                        .then(|| target.to_string())
                })
                .unwrap_or(ty)
        } else {
            ty
        };
        let ty = self.source_type(src, &self.w.ty_at(f, i, &ty));
        let same_nest = f.uri == src.uri
            && src
                .classes
                .iter()
                .any(|c| c.body.contains(&i) && c.span.contains(&class.token));
        let access = if same_nest {
            "private "
        } else if f.pkg == src.pkg {
            ""
        } else {
            "public "
        };
        let prefix = format!(
            "{}{}{} {}",
            access,
            if static_ { "static " } else { "" },
            ty,
            name
        );
        let mut patch = Patch::default();
        let kind;
        let member = if method {
            kind = "method";
            let params = if let Some((types, _)) = sam {
                types
                    .iter()
                    .enumerate()
                    .map(|(i, ty)| format!("{} value{}", self.source_type(src, ty), i + 1))
                    .collect()
            } else {
                self.parameters(src, &view, node.child_by_field_name("arguments")?)?
            };
            format!(
                "{prefix}({}) {{\n    throw new UnsupportedOperationException(\"{name}\");\n}}",
                params.join(", ")
            )
        } else {
            if ty == "void" {
                return None;
            }
            if node == at
                && f.vars
                    .iter()
                    .any(|b| t.word(b.token) == name && b.scope.contains(&i))
            {
                return None;
            }
            if node == at && f.uri == src.uri {
                self.variable(at, &ty, search);
            }
            if !static_ && class.flags.contains(Flags::RECORD) {
                return None;
            }
            kind = "field";
            format!("{prefix};")
        };
        patch.watch.insert(name.into());
        patch.lexical = same_nest;
        src.insert_members(class, vec![member], &mut patch).ok()?;
        Some((
            format!("Create {kind} '{name}' in '{}'", simple(&class.name)),
            patch,
        ))
    }
}
