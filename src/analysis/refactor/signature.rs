//! Parameter mappings are by original index. Never evaluate an argument
//! twice, silently discard a side effect, or guess a method reference target.
mod delegate;
mod parameter;
mod reference;
use super::*;
pub(super) use reference::capture_receiver;
use std::{
    cell::{LazyCell, OnceCell},
    ops::Range,
};
use tree_sitter::{Node, Tree};

// A closed file may have many references but no syntax tree. Parse it
// only for a structural edit, and release it before the next caller.
#[derive(Default)]
struct Syntax(OnceCell<Option<Tree>>);
impl Syntax {
    fn node<'a>(&'a self, f: &'a File, at: usize) -> Result<Node<'a>, &'static str> {
        let t = &f.text;
        let pos = t.tokens[at];
        t.tree
            .get()
            .or_else(|| {
                self.0
                    .get_or_init(|| t.lang.parse(&t.source, None))
                    .as_ref()
            })
            .and_then(|tree| {
                tree.root_node()
                    .named_descendant_for_byte_range(pos.start(), pos.end())
            })
            .ok_or("Cannot parse a caller for this signature change")
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parameter {
    index: Option<usize>,
    name: Option<String>,
    #[serde(rename = "type")]
    ty: Option<String>,
    default_value: Option<String>,
    #[serde(skip)]
    extracted: Option<parameter::Expression>,
}
pub(super) fn source_type(ty: &str, lang: Lang) -> Result<String, &'static str> {
    if ty.len() > 512
        || !id(ty)
        || !ty.chars().all(|c| ident(c) || ".<>[], ?".contains(c))
        || ty == "void"
    {
        return Err("Invalid parameter type");
    }
    let base = ty.trim_end_matches("[]");
    let mut name = match (lang, base) {
        (Lang::Java, _) => base,
        (_, "int") => "Int",
        (_, "long") => "Long",
        (_, "short") => "Short",
        (_, "byte") => "Byte",
        (_, "boolean") => "Boolean",
        (_, "char") => "Char",
        (_, "double") => "Double",
        (_, "float") => "Float",
        (_, "java.lang.String") => "String",
        _ => base,
    }
    .to_owned();
    if lang == Lang::Scala {
        name = name.replace('<', "[").replace('>', "]")
    }
    for _ in 0..(ty.len() - base.len()) / 2 {
        name = match lang {
            Lang::Java => name + "[]",
            Lang::Kotlin => format!("Array<{name}>"),
            Lang::Scala => format!("Array[{name}]"),
        };
    }
    Ok(name)
}
// Source constructors have individual signatures even though the
// public rename operation groups all overloads with the class.
fn callable(f: &File, i: usize) -> Option<&Method> {
    f.declared_method(i).filter(|m| {
        m.origin == Origin::Declared
            && !m.field()
            && (!m.flags.contains(Flags::CTOR)
                || f.text.lang == Lang::Java
                    && f.text.word(i + 1) == "("
                    && !f.classes.iter().any(|c| {
                        c.token == i
                            || c.name == m.owner && c.flags.intersects(Flags::ENUM | Flags::RECORD)
                    }))
    })
}
fn unchanged(m: &Method) -> Vec<Parameter> {
    (0..m.params.len())
        .map(|i| Parameter {
            index: Some(i),
            ..Default::default()
        })
        .collect()
}
fn fixed_len(m: &Method) -> usize {
    m.params
        .len()
        .saturating_sub(usize::from(m.flags.contains(Flags::VARARGS)))
}
fn parameter<'a>(f: &'a File, m: &Method, index: usize) -> &'a str {
    f.text.word(m.params[index].token)
}
fn list(
    f: &File,
    open: usize,
    decl: bool,
) -> Result<(Range<usize>, Vec<Range<usize>>), &'static str> {
    let close = f.pair(open).ok_or("Unclosed argument list")?;
    let t = &f.text;
    let bytes = t.tokens[open].end()..t.tokens[close].start();
    Ok((
        bytes,
        f.arguments(open, decl).ok_or("Incomplete argument list")?,
    ))
}

fn replace_list(
    patch: &mut Patch,
    f: &File,
    bytes: Range<usize>,
    text: String,
) -> Result<(), &'static str> {
    if f.text.comments.iter().any(|c| bytes.contains(&c.start())) {
        return Err("Moving these arguments could detach a comment");
    }
    patch.edit(f, bytes, text)
}
pub(super) fn pure(f: &File, r: &Range<usize>) -> bool {
    let t = &f.text;
    let i = r.start;
    let word = t.word(i);
    if t.lang == Lang::Kotlin && word.starts_with('"') && word.contains('$') {
        return false;
    }
    r.len() == 1 && (literal_type(word).is_some() || word == "this" || f.binding(i).is_some())
        || r.len() == 2 && matches!(word, "+" | "-") && literal_type(t.word(i + 1)).is_some()
}
// Even a bare local read can throw on conversion from Integer to int.
// Test the type before invocation conversion as well as the source text.
fn movable(r: &Resolver, range: &Range<usize>, formal: &str) -> bool {
    if !pure(r.f, range) {
        return false;
    }
    if r.f.text.lang != Lang::Java || types::boxed(formal) == formal {
        return true;
    }
    let t = &r.f.text;
    let actual = literal_type(t.word(range.end - 1))
        .map(str::to_string)
        .or_else(|| r.java.as_ref()?.selection(t.token_bytes(range)?))
        .or_else(|| Some(r.f.binding(range.start)?.ty.clone()));
    actual.is_some_and(|ty| types::boxed(&ty) != ty)
}
type Arguments = BTreeMap<usize, (usize, Range<usize>)>;

fn separator(t: &crate::text::Text, stmt: tree_sitter::Node) -> String {
    let start = stmt.start_byte();
    if t.source[t.line_start(t.row(start))..start]
        .trim_end()
        .ends_with('{')
        && t.row(start) == t.row(stmt.end_byte())
    {
        " ".into()
    } else {
        format!("{}{}", t.line_ending(), indent(t, start))
    }
}

// Keep references inside a moved receiver or argument bound to the same declarations.
fn track(r: &Resolver, range: &Range<usize>, patch: &mut Patch, start: usize, offset: usize) {
    let f = r.f;
    let t = &f.text;
    let first = t.tokens[range.start].start();
    for j in range.clone() {
        patch.anchor(f, j, start, offset + t.tokens[j].start() - first);
        if identifier(t.word(j), Lang::Java)
            && r.at(j)
                .is_some_and(|e| e.member.is_some() || e.decl.is_some())
        {
            patch.check(f, j);
        }
    }
}

// Keep the call's original assignment conversions. In particular unboxing
// and any exceptions happen before the next argument is evaluated.
fn evaluate(
    r: &Resolver,
    syntax: &Syntax,
    at: usize,
    member: &Member,
    args: &Arguments,
    patch: &mut Patch,
) -> Result<Vec<String>, &'static str> {
    let f = r.f;
    let t = &f.text;
    let fail = "Reordering or dropping an argument could change evaluation side effects";
    if t.lang != Lang::Java
        || member.m.flags.contains(Flags::CTOR)
        || r.java.as_ref().is_none_or(|v| v.partial)
    {
        return Err(fail);
    }
    let call = syntax
        .node(f, at)?
        .parent()
        .filter(|n| n.kind() == "method_invocation")
        .ok_or(fail)?;
    let stmt = extract::statement(f, call).ok_or(fail)?;
    let (src, token) = member.decl().ok_or(fail)?;
    let original = callable(src, token).ok_or(fail)?;
    let parameters = member.m.signature().0;
    if fixed_len(original) != args.len() || original.params.len() != parameters.len() {
        return Err(fail);
    }
    let start = stmt.start_byte();
    let sep = separator(t, stmt);
    let mut prefix = String::new();
    let mut bind = |hint: &str, ty: &str, range: &Range<usize>| {
        let ty = source_type(&r.w.java_spelling(f, &ty.replace('$', ".")), Lang::Java)?;
        let name = patch.local(f, hint);
        prefix.push_str(&format!("{ty} {name} = "));
        track(r, range, patch, start, prefix.len());
        prefix.push_str(t.code(range));
        prefix.push(';');
        prefix.push_str(&sep);
        Ok::<_, &'static str>(name)
    };
    // A computed receiver runs first, even for static calls through an
    // expression. A null receiver throws only after evaluating the arguments.
    let mut receiver = None;
    if let Some(obj) = call.child_by_field_name("object") {
        let range = t.index(obj.start_byte())..t.index(obj.end_byte());
        let local = obj.kind() == "identifier"
            && f.binding(range.start).is_some()
            && !args
                .values()
                .any(|(_, span)| span.clone().any(|j| t.word(j) == t.word(range.start)));
        let owner = member.m.static_()
            && r.at(range.end.saturating_sub(1))
                .is_some_and(|e| e.precise && e.site.static_);
        if !matches!(obj.kind(), "this" | "super") && !local && !owner {
            let ty = r
                .java
                .as_ref()
                .and_then(|v| v.selection(obj.byte_range()))
                .ok_or(fail)?;
            receiver = Some((obj.byte_range(), bind("receiver", &ty, &range)?));
        }
    }
    let mut names = vec![];
    for (&i, (pos, range)) in args {
        if i != *pos {
            return Err(fail);
        }
        let ty = r.w.scoped_ty(src, token, &original.owner, &parameters[i]);
        if range.len() == 1
            && (literal_type(t.word(range.start)).is_some() || t.word(range.start) == "this")
        {
            names.push(t.code(range).to_owned());
        } else {
            names.push(bind(parameter(src, original, i), &ty, range)?);
        }
    }
    if let Some((bytes, name)) = receiver {
        patch.edit(f, bytes, name)?;
    }
    patch.prepend(f, start, prefix)?;
    Ok(names)
}

fn default_argument(value: &str, lang: Lang) -> Result<&str, &'static str> {
    if value.len() <= 2048 && !value.is_empty() {
        let t = crate::text::Text::new(value.to_owned(), lang);
        if t.tokens.len() == 1
            && t.word(0) == value
            && literal_type(value).is_some()
            && !(lang == Lang::Kotlin && value.contains('$'))
        {
            return Ok(value);
        }
    }
    Err("A new parameter needs a literal defaultValue for existing calls")
}

struct Plan {
    parameters: Vec<Parameter>,
    rename: Option<String>,
    adapt_references: bool,
}
impl Plan {
    fn parse(f: &File, method: &Method, p: &Value) -> Result<Self, &'static str> {
        let mut parameters = vec![];
        let mut indices = BTreeSet::new();
        let data = p["parameters"]
            .as_array()
            .filter(|v| v.len() <= 255)
            .ok_or("Expected parameters in the new order")?;
        for entry in data {
            let mut item = if let Some(n) = entry.as_u64() {
                Parameter {
                    index: Some(n as usize),
                    ..Default::default()
                }
            } else {
                serde_json::from_value::<Parameter>(entry.clone())
                    .map_err(|_| "Invalid parameter")?
            };
            if let Some(i) = item.index {
                if i >= method.params.len() || !indices.insert(i) {
                    return Err("Invalid or repeated parameter index");
                }
                if item.name.as_deref() == Some(parameter(f, method, i)) {
                    item.name = None
                }
                if item.ty.as_ref() == method.args.get(i) {
                    item.ty = None
                }
            } else if item.name.is_none() || item.ty.is_none() || item.default_value.is_none() {
                return Err("A new parameter needs name, type and defaultValue");
            }
            parameters.push(item)
        }
        let rename = p["newName"]
            .as_str()
            .filter(|s| *s != method.name)
            .map(str::to_owned);
        Ok(Self {
            parameters,
            rename,
            adapt_references: true,
        })
    }

    fn same_positions(&self, count: usize) -> bool {
        self.parameters.len() == count
            && self
                .parameters
                .iter()
                .enumerate()
                .all(|(i, p)| p.index == Some(i) && p.ty.is_none())
    }
    fn fixed(&self, m: &Method) -> &[Parameter] {
        let n = self.parameters.len() - usize::from(m.flags.contains(Flags::VARARGS));
        &self.parameters[..n]
    }
    fn name<'a>(&'a self, f: &'a File, m: &Method, p: &'a Parameter) -> &'a str {
        p.name
            .as_deref()
            .unwrap_or_else(|| parameter(f, m, p.index.unwrap()))
    }

    fn link_parameters(&self, args: &str) -> Result<String, &'static str> {
        let original: Vec<_> = args.split(',').map(str::trim).collect();
        let mut parts = vec![];
        for spec in &self.parameters {
            let old = match spec.index {
                Some(i) => Some(original.get(i).ok_or("Missing Javadoc parameter")?),
                None => None,
            };
            let mut words = old.into_iter().flat_map(|s| s.split_whitespace());
            let mut ty = match (&spec.ty, words.next()) {
                (Some(ty), _) => types::erase(&source_type(ty, Lang::Java)?),
                (_, Some(s)) => s.into(),
                _ => return Err("Missing Javadoc parameter type"),
            };
            if let Some(name) = words.next() {
                ty.push(' ');
                ty.push_str(spec.name.as_deref().unwrap_or(name));
            }
            parts.push(ty);
        }
        Ok(parts.join(if args.contains(", ") || !args.contains(',') {
            ", "
        } else {
            ","
        }))
    }

    fn declaration(
        &self,
        search: &Search,
        f: &File,
        m: &Method,
        patch: &mut Patch,
    ) -> Result<(), &'static str> {
        let t = &f.text;
        if m.flags.contains(Flags::VARARGS)
            && (t.lang != Lang::Java
                || !self
                    .parameters
                    .last()
                    .is_some_and(|p| p.index == Some(fixed_len(m)) && p.ty.is_none()))
        {
            return Err("Keep the original Java varargs parameter last and preserve its type");
        }
        if m.flags.contains(Flags::FIELD)
            || m.receiver.is_some()
            || m.params
                .iter()
                .any(|v| v.implicit || v.passing != crate::syntax::Passing::Value)
        {
            return Err("This signature uses a special calling convention");
        }
        if let Some(name) = &self.rename {
            search.conflicts(f, m.token, name, patch)?
        }
        let open = (m.token + 1..m.span.end)
            .find(|&j| t.word(j) == "(")
            .ok_or("Missing parameter list")?;
        let (bytes, ranges) = list(f, open, true)?;
        if ranges.len() != m.params.len() || t.word(f.pair(open).unwrap() + 1) == "(" {
            return Err("Expected one parameter list");
        }
        // Preserve bindings inside the body too. A type change can pick a
        // different overload even if the body and every caller still compile.
        if self
            .parameters
            .iter()
            .any(|spec| spec.index.is_some() && spec.ty.is_some())
        {
            let resolver = Resolver::new(search.w, f);
            for j in m.body.clone() {
                if id(t.word(j))
                    && (t.word(j + 1) == "("
                        || matches!(t.word(j.wrapping_sub(1)), "." | "::" | "?."))
                    && resolver.at(j).is_some_and(|e| e.member.is_some())
                {
                    patch.check(f, j);
                }
            }
        }
        let mut names = BTreeSet::new();
        let mut text = String::new();
        let mut types = vec![];
        for spec in &self.parameters {
            let name = self.name(f, m, spec);
            if spec.name.is_some()
                && f.vars
                    .iter()
                    .any(|v| m.body.contains(&v.token) && t.word(v.token) == name)
            {
                return Err("A local already has this name");
            }
            if !identifier(name, t.lang) || !names.insert(name) {
                return Err("Invalid or duplicate parameter name");
            }
            if !text.is_empty() {
                text.push_str(", ")
            }
            let ty = spec
                .ty
                .as_deref()
                .map(|s| source_type(s, t.lang))
                .transpose()?;
            if let Some(i) = spec.index {
                let token = m.params[i].token;
                let range = &ranges[i];
                let pos = t.tokens[token];
                let raw = t
                    .token_bytes(range)
                    .filter(|r| r.contains(&pos.start()))
                    .ok_or("Parameter is missing")?;
                let mut prefix = t.source[raw.start..pos.start()].to_owned();
                let mut suffix = t.source[pos.end()..raw.end].to_owned();
                if let Some(replace) = &ty {
                    let part = if t.lang == Lang::Java {
                        &mut prefix
                    } else {
                        &mut suffix
                    };
                    let start = part
                        .find(&m.args[i])
                        .ok_or("Cannot safely rewrite this type syntax")?;
                    part.replace_range(start..start + m.args[i].len(), replace)
                }
                types.push(ty.unwrap_or_else(|| m.args[i].clone()));
                text.push_str(&prefix);
                patch.anchor(f, token, bytes.start, text.len());
                patch.check(f, token);
                text.push_str(name);
                text.push_str(&suffix)
            } else {
                let ty = ty.ok_or("Missing parameter type")?;
                if spec.extracted.is_none() {
                    default_argument(spec.default_value.as_deref().unwrap(), t.lang)?;
                }
                text.push_str(&if t.lang == Lang::Java {
                    format!("{ty} {name}")
                } else {
                    format!("{name}: {ty}")
                });
                types.push(ty)
            }
        }
        // A new or renamed parameter can capture an unqualified field
        // even in a method that still compiles. Preserve Java field reads
        // explicitly, and rebind every possible capture in the draft.
        let introduced = self
            .parameters
            .iter()
            .filter_map(|p| p.name.as_deref())
            .collect::<BTreeSet<_>>();
        if !introduced.is_empty() {
            let resolver = Resolver::new(search.w, f);
            for j in m.body.clone() {
                if !introduced.contains(t.name(j))
                    || matches!(t.word(j.wrapping_sub(1)), "." | "::" | "?.")
                {
                    continue;
                }
                // Create Parameter intentionally binds a previously
                // unresolved name. It has no old target to preserve.
                let Some(old) = resolver
                    .at(j)
                    .filter(|e| e.member.is_some() || e.decl.is_some())
                else {
                    continue;
                };
                patch.check(f, j);
                if t.lang == Lang::Java
                    && f.owner(j).is_some_and(|c| c.name == m.owner)
                    && let Some(field) = old.member
                    && field.m.field()
                    && field.m.owner == m.owner
                {
                    let owner = if field.m.static_() {
                        simple(&m.owner)
                    } else {
                        "this"
                    };
                    let pos = t.tokens[j].bytes();
                    patch.anchor(f, j, pos.start, owner.len() + 1);
                    patch.edit(f, pos, format!("{owner}.{}", t.word(j)))?;
                }
            }
        }
        search.check_overload(f, m, self.rename.as_ref().unwrap_or(&m.name), &types)?;
        for (i, param) in m.params.iter().enumerate() {
            let dest = self
                .parameters
                .iter()
                .find(|p| p.index == Some(i))
                .map(|p| self.name(f, m, p));
            let old = parameter(f, m, i);
            if dest == Some(old) && self.parameters.get(i).and_then(|p| p.index) == Some(i) {
                continue;
            }
            let key = Symbol::Source(f.uri.clone(), param.token);
            for hit in search.hits(&BTreeSet::from([key]), Some(f), true)? {
                if hit.declaration || !m.span.contains(&hit.token) {
                    continue;
                }
                let name = dest.ok_or("Cannot drop a parameter still used by the body")?;
                if hit.token <= f.pair(open).unwrap() {
                    return Err("A parameter default depends on this parameter");
                }
                patch.check(f, hit.token);
                patch.edit(f, t.tokens[hit.token].bytes(), name)?;
            }
        }
        patch.doc_parameters(f, m.token, |old| {
            let index = m.params.iter().position(|p| f.text.word(p.token) == old)?;
            Some(
                self.parameters
                    .iter()
                    .enumerate()
                    .find(|(_, p)| p.index == Some(index))
                    .map(|(rank, p)| (rank, self.name(f, m, p))),
            )
        })?;
        replace_list(patch, f, bytes, text)
    }

    fn call(
        &self,
        r: &Resolver,
        syntax: &Syntax,
        at: usize,
        patch: &mut Patch,
    ) -> Result<(), &'static str> {
        let f = r.f;
        let t = &f.text;
        if f.imports.iter().any(|imp| imp.span.contains(&at)) {
            return Ok(());
        }
        let ent = r.at(at).ok_or("Unresolved call")?;
        let (src, token) = ent.decl.ok_or("Missing source for a call")?;
        let m = callable(src, token).ok_or("Missing source signature")?;
        // Pure parameter renames need no positional argument edits,
        // including method references and commented argument lists.
        if self.same_positions(m.params.len())
            && (t.lang == Lang::Java || t.word(at.wrapping_sub(1)) == "::")
        {
            return Ok(());
        }
        let open = r
            .open(at)
            .0
            .ok_or("A callable reference cannot be safely rewritten as a call")?;
        let (mut bytes, mut ranges) = list(f, open, false)?;
        // An omitted tail, one array, and several trailing expressions
        // all represent the same varargs parameter. Leave that part intact.
        let specs = self.fixed(m);
        let mut tail = false;
        if m.flags.contains(Flags::VARARGS) {
            let n = fixed_len(m);
            if ranges.len() < n
                || (t.lang != Lang::Java && ranges.iter().any(|arg| t.word(arg.start + 1) == "="))
            {
                return Err("Cannot verify this varargs call");
            }
            if let Some(first) = ranges.get(n) {
                tail = true;
                bytes.end = t.tokens[first.start - 1].end();
                if specs.is_empty() {
                    bytes.end += t.source[bytes.end..]
                        .chars()
                        .take_while(|c| matches!(c, ' ' | '\t'))
                        .count();
                }
                ranges.truncate(n);
            }
        }
        let mut args = BTreeMap::new();
        let mut named = false;
        for (i, mut range) in ranges.into_iter().enumerate() {
            let idx = if t.lang != Lang::Java && t.word(range.start + 1) == "=" {
                named = true;
                let label = t.word(range.start);
                range.start += 2;
                (0..m.params.len())
                    .find(|&j| parameter(src, m, j) == label)
                    .ok_or("Unknown named argument")?
            } else {
                i
            };
            if idx >= m.params.len() || range.is_empty() || args.insert(idx, (i, range)).is_some() {
                return Err("Unverified argument mapping");
            }
        }
        let order = self
            .parameters
            .iter()
            .filter_map(|p| args.get(&p.index?).map(|v| v.0))
            .collect::<Vec<_>>();
        let changed_order = !order.is_sorted();
        let kept = self
            .parameters
            .iter()
            .filter_map(|p| p.index)
            .collect::<BTreeSet<_>>();
        let member = ent.member.as_ref().ok_or("Missing invocation signature")?;
        let formal = member.m.signature().0;
        let computed = specs
            .iter()
            .any(|p| p.extracted.as_ref().is_some_and(|v| !v.inputs.is_empty()));
        let bind = args.iter().any(|(i, (_, range))| {
            (changed_order || computed || !kept.contains(i))
                && formal.get(*i).is_none_or(|ty| !movable(r, range, ty))
        });
        let temps = bind
            .then(|| evaluate(r, syntax, at, member, &args, patch))
            .transpose()?;
        let mut text = String::new();
        let mut gap = false;
        for spec in specs {
            let added;
            let value = if let Some(i) = spec.index {
                let Some((_, range)) = args.get(&i) else {
                    if !m.params[i].optional {
                        return Err("A caller omits a required argument");
                    }
                    gap = true;
                    continue;
                };
                if let Some(names) = &temps {
                    names.get(i).ok_or("Missing argument temporary")?.as_str()
                } else {
                    t.code(range)
                }
            } else {
                added = spec.initial(t.lang, |i| {
                    let range = &args.get(&i).ok_or("Missing parameter input")?.1;
                    let ty = formal.get(i).ok_or("Missing parameter type")?;
                    if let Some(names) = &temps {
                        let name = &names[i];
                        if literal_type(name).is_none() {
                            return Ok(name.clone());
                        }
                    }
                    // Use the formal type for arithmetic (an int actual
                    // can be widened to long at the original call).
                    let actual = r
                        .java
                        .as_ref()
                        .and_then(|v| v.selection(t.token_bytes(range)?))
                        .or_else(|| literal_type(t.word(range.end - 1)).map(str::to_owned))
                        .ok_or("Unknown argument type")?;
                    let raw = t.code(range);
                    Ok(if &actual != ty {
                        format!("(({ty}) {raw})")
                    } else if range.len() > 1 {
                        format!("({raw})")
                    } else {
                        raw.into()
                    })
                })?;
                &added
            };
            if !text.is_empty() {
                text.push_str(", ")
            }
            if named || gap {
                if t.lang == Lang::Java || t.lang != src.text.lang {
                    return Err("The new order cannot preserve an omitted default");
                }
                text.push_str(self.name(src, m, spec));
                text.push_str(" = ");
            }
            text.push_str(value)
        }
        if tail && !text.is_empty() {
            text.push(',');
            if !t.source[bytes.end..].starts_with(char::is_whitespace) {
                text.push(' ');
            }
        }
        replace_list(patch, f, bytes, text)
    }
}

impl Search<'_> {
    fn check_overload(
        &self,
        f: &File,
        m: &Method,
        target: &str,
        types: &[String],
    ) -> Result<(), &'static str> {
        let erased = |method: &Method, args: &[String]| {
            args.iter()
                .map(|ty| self.w.erased_parameter(f, method, ty))
                .collect::<Vec<_>>()
        };
        if f.methods.iter().any(|x| {
            x.token != m.token
                && x.owner == m.owner
                && x.name == target
                && !x.field()
                && erased(x, &x.args) == erased(m, types)
        }) {
            return Err("The new parameter list conflicts with another overload");
        }
        Ok(())
    }

    pub(in crate::analysis) fn change_signature(
        &self,
        e: &Entity,
        p: &Value,
        prepare: bool,
    ) -> Result<Value, &'static str> {
        let (src, token) = e
            .decl
            .filter(|_| e.precise)
            .ok_or("Choose a resolved source method")?;
        self.ready(src)?;
        let m = callable(src, token)
            .filter(|m| m.params.len() == m.args.len())
            .ok_or("A source method is required")?;
        if m.flags.intersects(Flags::OPERATOR | Flags::INFIX) {
            return Err("Changing the signature could invalidate Kotlin operator or infix calls");
        }
        if prepare {
            let params:Vec<_>=m.params.iter().enumerate().map(|(i,param)|json!({"index":i,"name":parameter(src,m,i),"type":m.args[i],"optional":param.optional})).collect();
            return Ok(
                json!({"name":m.name,"parameters":params,"returnType":m.result,"owner":m.owner,"version":src.ver}),
            );
        }
        if p.get("version").is_some() && p["version"] != json!(src.ver) {
            return Err("The signature has changed");
        }
        self.signature_patch(src, m, Plan::parse(src, m, p)?, None)?
            .finish(self)
    }

    pub(super) fn add_parameter(
        &self,
        src: &File,
        m: &Method,
        name: &str,
        ty: &str,
        value: &str,
    ) -> Option<Patch> {
        self.repair_parameters(src, m, None, m.params.len(), Some((name, ty, value)))
    }

    pub(super) fn repair_parameters(
        &self,
        src: &File,
        m: &Method,
        broken: Option<(&str, usize)>,
        at: usize,
        add: Option<(&str, &str, &str)>,
    ) -> Option<Patch> {
        if m.params.len() != m.args.len()
            || m.flags
                .intersects(Flags::CTOR | Flags::FIELD | Flags::VARARGS)
            || m.origin != Origin::Declared
            || self
                .family(Symbol::Source(src.uri.clone(), m.token))
                .ok()?
                .len()
                != 1
        {
            return None;
        }
        let mut parameters = unchanged(m);
        let mut watch = None;
        if let Some((name, ty, value)) = add {
            watch = Some(name);
            parameters.insert(
                at,
                Parameter {
                    name: Some(name.into()),
                    ty: Some(ty.into()),
                    default_value: Some(value.into()),
                    ..Default::default()
                },
            );
        } else {
            parameters.remove(at);
        }
        let mut patch = self
            .signature_patch(
                src,
                m,
                Plan {
                    parameters,
                    rename: None,
                    adapt_references: false,
                },
                broken,
            )
            .ok()?;
        if let Some(name) = watch {
            patch.watch.insert(name.into());
        }
        Some(patch)
    }

    fn signature_patch(
        &self,
        src: &File,
        m: &Method,
        plan: Plan,
        broken: Option<(&str, usize)>,
    ) -> Result<Patch, &'static str> {
        let token = m.token;
        if m.flags.contains(Flags::CTOR) {
            if plan.rename.is_some() {
                return Err("Use rename on the class to change its name");
            }
            if m.params.is_empty() && !plan.parameters.is_empty() {
                // Implicit super() has no editable token. If a subclass
                // relies on it, leaving the call implicit would break it.
                for f in self.w.files.values() {
                    self.checkpoint()?;
                    for c in f.classes.iter().filter(|c| {
                        !c.parents.is_empty()
                            && self.w.visible(f, &src.uri)
                            && self
                                .w
                                .parents(f, &c.name)
                                .iter()
                                .any(|t| types::base(t) == m.owner)
                    }) {
                        let mut constructors = f
                            .methods
                            .iter()
                            .filter(|v| v.owner == c.name && v.flags.contains(Flags::CTOR))
                            .peekable();
                        if constructors.peek().is_none()
                            || !constructors.all(|v| {
                                v.body.clone().any(|i| {
                                    matches!(f.text.word(i), "this" | "super")
                                        && f.text.word(i + 1) == "("
                                })
                            })
                        {
                            return Err("A subclass may rely on the implicit no-argument call");
                        }
                    }
                }
            }
        }
        let keys = self.family(Symbol::Source(src.uri.clone(), token))?;
        let mut patch = Patch::default();
        patch.constructors = m.flags.contains(Flags::CTOR);
        patch.watch.insert(m.name.clone());
        if let Some(name) = &plan.rename {
            patch.watch.insert(name.clone());
        }
        for hit in self.doc_hits(&keys, None, true, plan.rename.as_deref())? {
            let file = hit.file;
            patch.check_link(file, hit.range.start, hit.key);
            if !hit.selected {
                continue;
            }
            if let Some(name) = &plan.rename {
                let next =
                    replacement(src, token, file, &file.text.source[hit.range.clone()], name)?;
                patch.edit(file, hit.range, next)?;
            }
            if let Some(args) = hit.params {
                let next = plan.link_parameters(&file.text.source[args.clone()])?;
                patch.edit(file, args, next)?;
            }
        }
        for key in &keys {
            let (f, token) = key.source(self.w).unwrap();
            let method = callable(f, token)
                .filter(|x| x.params.len() == m.params.len())
                .ok_or("Incompatible override")?;
            plan.declaration(self, f, method, &mut patch)?
        }
        let hits = self.hits_except(&keys, None, true, broken)?;
        for group in hits.chunk_by(|a, b| std::ptr::eq(a.file, b.file)) {
            let f = group[0].file;
            let syntax = Syntax::default();
            let resolver = LazyCell::new(|| Resolver::new(self.w, f));
            for hit in group {
                patch.check(f, hit.token);
                if !hit.declaration
                    && !plan.same_positions(m.params.len())
                    && f.possible_java_reference(hit.token)
                    && let Some(node) =
                        java::expected::parents(syntax.node(f, hit.token)?).find(|p| {
                            p.kind() == "method_reference"
                                && p.end_byte() == f.text.tokens[hit.token].end()
                        })
                {
                    plan.reference(&resolver, hit.token, node, &mut patch)?;
                    continue;
                }
                if let Some(name) = &plan.rename
                    && hit.alias.is_none()
                {
                    let next = replacement(src, token, f, f.text.name(hit.token), name)?;
                    patch.edit(f, f.text.tokens[hit.token].bytes(), next)?;
                }
                if !hit.declaration {
                    plan.call(&resolver, &syntax, hit.token, &mut patch)?
                }
            }
        }
        if !m
            .flags
            .intersects(Flags::STATIC | Flags::PRIVATE | Flags::LOCAL | Flags::CTOR)
        {
            patch.family = keys;
        }
        Ok(patch)
    }
}
