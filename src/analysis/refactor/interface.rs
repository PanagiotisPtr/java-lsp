//! Extract an interface from declared instance methods. The implementation
//! stays put. Copy source signatures so type-use annotations, type parameter
//! bounds, parameter names, varargs and throws clauses keep their spelling.
use super::{
    extract::{EditResult, node},
    *,
};
use crate::syntax::Class;
use std::ops::Range;
use tree_sitter::Node;

fn declaration<'a>(f: &'a File, i: usize) -> EditResult<Node<'a>> {
    let n = node(f, &f.text.tokens[i].bytes())?;
    std::iter::successors(Some(n), Node::parent)
        .find(|n| n.kind().ends_with("_declaration"))
        .ok_or("Select a class or method declaration")
}

fn contract(w: &World, f: &File, m: &Method, patch: &mut Patch) -> EditResult<String> {
    let t = &f.text;
    let n = declaration(f, m.token)?;
    if n.kind() != "method_declaration" {
        return Err("Expected a declared method");
    }
    let start = n
        .child_by_field_name("type_parameters")
        .or_else(|| n.child_by_field_name("type"))
        .ok_or("Missing method result")?
        .start_byte();
    let end = n
        .child_by_field_name("body")
        .map_or(n.end_byte() - 1, |b| b.start_byte());
    let mut result = String::new();
    let shadowed = f.classes.iter().any(|c| simple(&c.name) == "Override")
        || w.class_at(f, m.token, "Override")
            .is_some_and(|ty| ty != "java.lang.Override");
    let mut marked = false;
    if let Some(mods) = n.named_child(0).filter(|n| n.kind() == "modifiers") {
        for a in mods.named_children(&mut mods.walk()) {
            let Some(name) = a.child_by_field_name("name") else {
                continue;
            };
            match simple(&t.source[name.byte_range()]) {
                "Override" => {
                    marked = !shadowed || &t.source[name.byte_range()] == "java.lang.Override"
                }
                "Nullable" | "NotNull" | "Nonnull" | "NonNull" | "Deprecated"
                | "CheckReturnValue" | "Contract" | "CheckForNull" => {
                    result.push_str(&t.source[a.byte_range()]);
                    result.push(' ');
                }
                _ => {}
            }
        }
    }
    let base = indent(t, n.start_byte());
    if !marked {
        let at = n.start_byte();
        let line = t.line_start(t.row(at));
        let annotation = if shadowed {
            "@java.lang.Override"
        } else {
            "@Override"
        };
        let marker = if t.source[line..at].trim().is_empty() {
            format!("{annotation}{}{base}", t.line_ending())
        } else {
            format!("{annotation} ")
        };
        patch.edit(f, at..at, marker)?;
    }
    let sig = t
        .source
        .get(start..end)
        .ok_or("Incomplete method signature")?
        .trim_end();
    for (i, line) in sig.lines().enumerate() {
        if i > 0 {
            result.push_str(t.line_ending());
            result.push_str("    ");
        }
        result.push_str(line.strip_prefix(base).unwrap_or(line));
    }
    result.push(';');
    Ok(result)
}

fn select<'a>(
    f: &'a File,
    c: &Class,
    span: &Range<usize>,
    p: &Value,
) -> EditResult<Vec<&'a Method>> {
    let t = &f.text;
    let i = t.index(span.start);
    let list = p
        .get("methods")
        .map(|v| v.as_array().ok_or("Expected method names"))
        .transpose()?;
    let mut methods = vec![];
    for m in &f.methods {
        if m.owner != c.name
            || m.origin != Origin::Declared
            || m.field()
            || m.static_()
            || m.flags.contains(Flags::CTOR)
            || !(m.flags.contains(Flags::PUBLIC)
                || c.flags.contains(Flags::INTERFACE) && !m.flags.contains(Flags::PRIVATE))
        {
            continue;
        }
        let included = if let Some(names) = list {
            names.iter().any(|v| v == &m.name)
        } else if i <= c.body.start {
            true
        } else if span.is_empty() {
            m.span.contains(&i) && i < m.body.start.max(m.token + 1)
        } else {
            span.contains(&t.tokens[m.token].start())
        };
        if included {
            methods.push(m)
        }
    }
    if methods.is_empty() || methods.len() > 256 {
        return Err("Select public instance methods of one type");
    }
    if let Some(names) = list {
        let unique = methods.iter().map(|m| &m.name).collect::<BTreeSet<_>>();
        if names.len() != unique.len() {
            return Err("Unknown, ineligible or duplicate method name");
        }
    }
    methods.sort_by_key(|m| m.token);
    Ok(methods)
}

pub(super) fn build(w: &World, f: &File, span: Range<usize>, p: &Value) -> EditResult<Patch> {
    if !w.resource_create || !w.document_changes {
        return Err("Interface extraction needs file creation with rollback");
    }
    let t = &f.text;
    if t.lang != Lang::Java || !t.errors.is_empty() || f.ver.is_none() {
        return Err("Open a Java declaration without syntax errors");
    }
    let at = t.index(span.start);
    let c = f
        .owner(at)
        .filter(|c| {
            t.token_bytes(&c.span).is_some_and(|r| {
                span.end <= r.end
                    || t.source
                        .get(r.end..span.end)
                        .is_some_and(|s| s.trim().is_empty())
            }) && !c.flags.intersects(Flags::ANNOTATION | Flags::LOCAL)
                && !c.body.is_empty()
                && t.word(c.token) == simple(&c.name)
        })
        .ok_or("Select a named Java type")?;
    let default = format!("{}Interface", simple(&c.name));
    let name = p.get("name").map_or(Ok(default.as_str()), |v| {
        v.as_str().ok_or("Expected a type name")
    })?;
    if name.len() > 200
        || !identifier(name, Lang::Java)
        || matches!(name, "record" | "var" | "sealed" | "permits" | "yield")
        || w.class_name(f, name).is_some()
        || f.imports.iter().any(|imp| f.import_name(imp) == name)
        || t.tokens.iter().enumerate().any(|(i, _)| t.word(i) == name)
    {
        return Err("Invalid or conflicting Java interface name");
    }
    let decl = declaration(f, c.token)?;
    let params = decl
        .child_by_field_name("type_parameters")
        .map_or("", |p| &t.source[p.byte_range()]);
    let mut reference = name.to_string();
    if !params.is_empty() {
        let names = c
            .declared_types()
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Err("Missing class type parameters");
        }
        reference.push_str(&format!("<{}>", names.join(", ")));
    }
    let mut patch = Patch::default();
    let nl = t.line_ending();
    let mut signatures = vec![];
    for m in select(f, c, &span, p)? {
        signatures.push(contract(w, f, m, &mut patch)?);
    }
    let mut source = String::new();
    if !f.pkg.is_empty() {
        source.push_str(&format!("package {};{nl}{nl}", f.pkg))
    }
    let body = format!(
        "public interface {name}{params} {{{nl}    {}{nl}}}{nl}",
        signatures.join(&format!("{nl}{nl}    "))
    );
    let used = body
        .split(|ch: char| !crate::text::ident(ch))
        .collect::<BTreeSet<_>>();
    let imports = f
        .imports
        .iter()
        .filter(|im| {
            let key = f.import_name(im);
            key == "*" || used.contains(key)
        })
        .map(|im| t.code(&im.span))
        .collect::<Vec<_>>();
    if !imports.is_empty() {
        source.push_str(&imports.join(nl));
        source.push_str(nl);
        source.push_str(nl)
    }
    source.push_str(&body);
    let existing = decl
        .named_children(&mut decl.walk())
        .find(|n| matches!(n.kind(), "super_interfaces" | "extends_interfaces"));
    let (pos, sep) = if let Some(list) = existing {
        (list.end_byte(), ", ")
    } else {
        let last = decl
            .named_children(&mut decl.walk())
            .filter(|n| {
                matches!(
                    n.kind(),
                    "identifier" | "formal_parameters" | "type_parameters" | "superclass"
                )
            })
            .last()
            .ok_or("Missing class header")?;
        (
            last.end_byte(),
            if c.flags.contains(Flags::INTERFACE) {
                " extends "
            } else {
                " implements "
            },
        )
    };
    if t.source[pos..].starts_with('{') {
        reference.push(' ');
    }
    patch.edit(f, pos..pos, format!("{sep}{reference}"))?;
    patch
        .create_type(w, f, name, source)
        .ok_or("Cannot create the interface in this source directory")?;
    Ok(patch)
}

impl Search<'_> {
    pub(in crate::analysis) fn extract_interface(
        &self,
        f: &File,
        p: &Value,
        span: Range<usize>,
    ) -> EditResult<Value> {
        let patch = build(self.w, f, span, p)?;
        let view = self.java_edit(f, p)?;
        self.transform(f, &view, patch, None)
    }
}
