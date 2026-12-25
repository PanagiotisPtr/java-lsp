//! Scala uses the same spelling for construction, application and
//! extraction. Preserve the grammatical role even after evicting the tree.
use super::*;
use std::collections::BTreeMap;
use tree_sitter::Node;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Syntax {
    types: Vec<(usize, bool)>,
    non_calls: Vec<usize>,
    pub anon_calls: Vec<(usize, usize)>,
    holes: Vec<(usize, usize, Range<usize>)>,
    pub patterns: BTreeMap<usize, Pattern>,
    pub packages: Vec<(Range<usize>, String)>,
    pub local_aliases: Vec<(usize, Range<usize>)>,
    pub local_classes: Vec<(usize, Range<usize>)>,
    self_types: Vec<(usize, Vec<String>)>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Pattern {
    pub input: Input,
    pub kind: Kind,
}
#[derive(Clone, Serialize, Deserialize)]
pub enum Kind {
    Binder,
    Extract(usize),
    Tuple(usize),
    Cons,
    Capture(usize),
}
#[derive(Clone, Serialize, Deserialize)]
pub enum Input {
    Value(Range<usize>),
    Argument(usize),
    Field(usize, usize),
    Expected(usize),
    Catch,
}
fn precedence(op: &str) -> u8 {
    match op.chars().next() {
        Some('|') => 1,
        Some('^') => 2,
        Some('&') => 3,
        Some('=' | '!') => 4,
        Some('<' | '>') => 5,
        Some(':') => 6,
        Some('+' | '-') => 7,
        Some('*' | '/' | '%') => 8,
        Some(c) if !crate::text::ident(c) => 9,
        _ => 0,
    }
}
pub fn qualifier(text: &Text, mut header: Range<usize>) -> Option<&str> {
    let i = header
        .find(|&i| matches!(text.word(i), "private" | "protected") && text.word(i + 1) == "[")?;
    Some(text.word(i + 2))
}
pub fn within(owner: &str, qualifier: &str) -> u16 {
    let mut name = owner.trim_end_matches('$');
    while !name.is_empty() {
        if simple(name) == qualifier {
            return u16::try_from(name.len()).unwrap_or_default();
        }
        name = name.rsplit_once('.').map_or("", |x| x.0);
    }
    0
}
pub fn encloses(path: &str, prefix: &str) -> bool {
    !prefix.is_empty()
        && path
            .strip_prefix(prefix)
            .is_some_and(|s| s.is_empty() || s.starts_with('.'))
}

// Scala's symbolic identifiers have ordinary JVM names. Keep the
// source spelling in Method.alias for navigation and mixed-language uses.
const SYMBOLS: &[(char, &str)] = &[
    ('~', "$tilde"),
    ('=', "$eq"),
    ('<', "$less"),
    ('>', "$greater"),
    ('!', "$bang"),
    ('#', "$hash"),
    ('%', "$percent"),
    ('^', "$up"),
    ('&', "$amp"),
    ('|', "$bar"),
    ('*', "$times"),
    ('/', "$div"),
    ('+', "$plus"),
    ('-', "$minus"),
    (':', "$colon"),
    ('\\', "$bslash"),
    ('?', "$qmark"),
    ('@', "$at"),
];
impl Method {
    pub fn encode_scala_name(&mut self) {
        if let Some(encoded) = encode(&self.name) {
            self.alias = Some(std::mem::replace(&mut self.name, encoded));
        }
    }
}

pub fn encode(s: &str) -> Option<String> {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
    {
        return None;
    }
    let mut name = String::new();
    for c in s.chars() {
        if let Some((_, key)) = SYMBOLS.iter().find(|(k, _)| *k == c) {
            name.push_str(key);
        } else {
            name.push(c)
        }
    }
    (name != s).then_some(name)
}
pub fn decode(s: &str) -> Option<String> {
    let (first, rest) = s.split_once('$')?;
    let mut name = String::from(first);
    for part in rest.split('$') {
        if let Some((c, suffix)) = SYMBOLS
            .iter()
            .find_map(|&(c, key)| part.strip_prefix(&key[1..]).map(|v| (c, v)))
        {
            name.push(c);
            name.push_str(suffix);
        } else {
            name.push('$');
            name.push_str(part)
        }
    }
    (name != s).then_some(name)
}

impl Syntax {
    pub fn type_use(&self, token: usize) -> Option<bool> {
        self.types
            .binary_search_by_key(&token, |&(i, _)| i)
            .ok()
            .map(|j| self.types[j].1)
    }
    pub fn inputs(&self, arg: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        let start = self.holes.partition_point(|(at, ..)| *at < arg.start);
        self.holes[start..]
            .iter()
            .take_while(move |(at, ..)| *at < arg.end)
            .filter_map(move |(at, _, body)| (*body == arg).then_some(*at))
    }
    pub fn placeholder(&self, i: usize) -> Option<(usize, usize)> {
        let j = self.holes.binary_search_by_key(&i, |&(at, ..)| at).ok()?;
        let (_, open, body) = &self.holes[j];
        Some((
            *open,
            self.inputs(body.clone()).take_while(|&at| at < i).count(),
        ))
    }
    pub fn non_call(&self, token: usize) -> bool {
        self.non_calls.binary_search(&token).is_ok()
    }
}
impl File {
    /// Only members of an enclosing template are available unqualified.
    /// Scala classes and companion objects live in separate namespaces.
    pub fn scala_declaration(&self, at: usize, name: &str, term: bool) -> Option<&Class> {
        self.classes.iter().find(|c| {
            simple(&c.name) == name
                && !c.flags.contains(Flags::LOCAL)
                && c.flags.contains(Flags::OBJECT) == term
                && c.name.rsplit_once('.').is_none_or(|(prefix, _)| {
                    self.package_at(at) == prefix
                        || self
                            .classes
                            .iter()
                            .any(|outer| outer.name == prefix && outer.span.contains(&at))
                })
        })
    }

    // A chain of package clauses introduces each enclosing scope.
    // In contrast, a single dotted clause imports only its last package.
    pub fn packages_at(&self, at: usize) -> impl Iterator<Item = &str> {
        self.scala
            .packages
            .iter()
            .rev()
            .filter(move |(span, _)| span.end == usize::MAX || span.contains(&at))
            .map(|(_, name)| name.as_str())
    }
    pub fn package_at(&self, at: usize) -> &str {
        self.packages_at(at).next().unwrap_or(&self.pkg)
    }
    pub fn forward_reference(&self, at: usize, def: usize) -> Option<&str> {
        if at >= def {
            return None;
        }
        let (_, scope) = self
            .functions
            .iter()
            .find(|(j, _)| self.methods[*j].token == def)?;
        self.vars
            .iter()
            .find(|b| {
                b.scope.end == scope.end
                    && b.token < def
                    && !b.value.is_empty()
                    && b.value.end > at
                    && self.text.word(b.token.wrapping_sub(2)) != "lazy"
                    && matches!(self.text.word(b.token.wrapping_sub(1)), "val" | "var")
            })
            .map(|b| self.text.word(b.token))
    }
    /// Only the lexical receiver conforms to a self type. Ordinary
    /// instances of this trait do not inherit the constraint's members.
    pub fn self_requirements(
        &self,
        at: usize,
        owner: &str,
        implicit: bool,
    ) -> Option<(usize, &[String])> {
        for (alias, required) in &self.scala.self_types {
            let Some(class) = self.owner(*alias) else {
                continue;
            };
            if class.name != owner || !class.body.contains(&at) {
                continue;
            }
            if !implicit {
                // A completion can point to the dot instead of the member.
                let dot = if self.text.word(at) == "." {
                    at
                } else {
                    at.checked_sub(1)?
                };
                if self.text.word(dot) != "." {
                    return None;
                }
                let recv = dot.checked_sub(1)?;
                if self.text.word(recv) != "this"
                    && self.binding(recv).is_none_or(|b| b.token != *alias)
                {
                    return None;
                }
            }
            return Some((*alias, required));
        }
        None
    }
    pub(super) fn scala_node(&mut self, n: Node<'_>, ancestors: &[Node<'_>]) -> Option<()> {
        match n.kind() {
            "self_type" => {
                let token = self.span(n.named_child(0)?).start;
                if !matches!(self.text.word(token), "this" | "_") {
                    let owner = self.owner(token)?;
                    self.vars.push(Binding {
                        token,
                        ty: owner.name.clone(),
                        scope: owner.body.clone(),
                        value: 0..0,
                        parameter: false,
                        component: 0,
                    });
                }
                let mut pending = vec![n.named_child(1)?];
                let mut required = vec![];
                while let Some(node) = pending.pop() {
                    if node.kind() == "compound_type"
                        || node.kind() == "infix_type"
                            && node
                                .child_by_field_name("operator")
                                .is_some_and(|op| &self.text.source[op.byte_range()] == "&")
                    {
                        pending.extend(node.named_children(&mut node.walk()).filter(|c| {
                            c.kind() != "operator_identifier" && !c.kind().contains("comment")
                        }));
                    } else {
                        required.push(self.text.source[node.byte_range()].to_owned())
                    }
                }
                self.scala.self_types.push((token, required));
            }
            "interpolated_string" => {
                // Use the grammar boundaries for nested, triple-quoted
                // and ordinary interpolations even on an incomplete line.
                let span = self.span(n);
                if span.len() >= 2
                    && self.text.word(span.start).starts_with('"')
                    && self.text.word(span.end - 1).ends_with('"')
                {
                    self.pairs[span.start] = span.end as u32;
                    self.pairs[span.end - 1] = span.start as u32 + 1;
                }
            }
            "infix_expression" => {
                let op = self.span(n.child_by_field_name("operator")?).start;
                let mut span = self.span(n);
                // The grammar can attach [T] to all of a && b.cast[T].
                // Include the selection on the right, and tighten a
                // subsequent comparison such as b.cast[T].x == value.
                if ancestors
                    .last()
                    .is_some_and(|p| p.kind() == "generic_function")
                {
                    for &p in ancestors.iter().rev().take(64) {
                        if p.start_byte() != n.start_byte() {
                            break;
                        }
                        if p.kind() == "infix_expression" {
                            let outer = self.span(p.child_by_field_name("operator")?).start;
                            if precedence(self.text.word(outer)) <= precedence(self.text.word(op)) {
                                break;
                            }
                            if let Some((_, r)) =
                                self.operators.iter_mut().rev().find(|(i, _)| *i == outer)
                            {
                                r.start = op + 1;
                            }
                        } else if !matches!(
                            p.kind(),
                            "generic_function" | "field_expression" | "call_expression"
                        ) {
                            break;
                        }
                        span.end = self.span(p).end;
                    }
                }
                if span.start < op && op + 1 < span.end {
                    self.operators.push((op, span));
                }
            }
            "type_identifier" => {
                let i = self.span(n).start;
                let construct = ancestors
                    .iter()
                    .rev()
                    .find(|a| !matches!(a.kind(), "generic_type" | "stable_type_identifier"))
                    .is_some_and(|a| {
                        matches!(
                            a.kind(),
                            "instance_expression"
                                | "applied_constructor_type"
                                | "extends_clause"
                                | "annotation"
                        )
                    });
                self.scala.types.push((i, construct));
            }
            "wildcard" => {
                // In map(f(_, 1)), _ is bound by the expression f(_, 1).
                // In map(_.map(_.trim)), each _ belongs to a different map.
                let mut expression = n;
                let mut bound = false;
                for (j, &parent) in ancestors.iter().enumerate().rev() {
                    match parent.kind() {
                        "parenthesized_expression" | "tuple_expression"
                            if bound
                                && j > 0
                                && ancestors[j - 1].kind() == "infix_expression"
                                && ancestors[j - 1].child_by_field_name("right")
                                    == Some(parent) =>
                        {
                            self.scala.holes.push((
                                self.span(n).start,
                                self.span(parent).start,
                                self.span(expression),
                            ));
                            break;
                        }
                        "block" | "arguments" if bound => {
                            let open = self.span(parent).start;
                            let arg = self.span(if parent.kind() == "block" {
                                parent
                            } else {
                                expression
                            });
                            let token = self.span(n).start;
                            self.scala.holes.push((token, open, arg));
                            break;
                        }
                        "ascription_expression" | "parenthesized_expression" | "arguments" => (),
                        "method_value"
                        | "lambda_expression"
                        | "case_clause"
                        | "case_block"
                        | "function_definition"
                        | "type_arguments"
                        | "type_parameters"
                        | "case_class_pattern"
                        | "val_definition"
                        | "template_body"
                        | "import_declaration" => break,
                        _ => bound = true,
                    }
                    expression = parent;
                }
            }
            "template_body" | "tuple_expression" | "parenthesized_expression" | "bindings" => {
                let i = self.span(n).start;
                self.scala.non_calls.push(i);
            }
            "case_clause" | "val_definition" | "var_definition" => {
                let case = n.kind() == "case_clause";
                let p = n.child_by_field_name("pattern")?;
                if !case && matches!(p.kind(), "identifier" | "identifiers") {
                    return None;
                }
                let scope = if case {
                    self.span(p).end..self.span(n).end
                } else {
                    self.span(n).end..self.scope_end(ancestors)
                };
                let input = if case {
                    let block = ancestors.last()?;
                    match ancestors.iter().rev().nth(1) {
                        Some(parent) if parent.kind() == "match_expression" => {
                            // In a = b match { ... } only b is matched. The
                            // grammar groups the assignment as the selector.
                            let value = parent.child_by_field_name("value")?;
                            Input::Value(self.span(if value.kind() == "assignment_expression" {
                                value.child_by_field_name("right")?
                            } else {
                                value
                            }))
                        }
                        Some(parent)
                            if matches!(parent.kind(), "call_expression" | "infix_expression") =>
                        {
                            Input::Argument(self.span(*block).start)
                        }
                        Some(parent) if parent.kind() == "catch_clause" => Input::Catch,
                        _ => Input::Expected(self.span(*block).end),
                    }
                } else {
                    Input::Value(self.span(n.child_by_field_name("value")?))
                };
                let start = self.vars.len();
                self.pattern(p, input, scope, 0);
                if !case
                    && ancestors
                        .last()
                        .is_some_and(|p| matches!(p.kind(), "template_body" | "compilation_unit"))
                {
                    // A pattern in a class body defines members, including the
                    // usual JVM accessors. Local binders have lexical scope.
                    let span = self.span(n);
                    let access =
                        self.flags(span.start..self.span(p).start) | Flags::FIELD | Flags::PROPERTY;
                    for b in self.vars.split_off(start) {
                        let mut flags = access;
                        let owner = self.member_owner(b.token, &mut flags);
                        self.methods.push(Method {
                            owner,
                            flags,
                            span: span.clone(),
                            token: b.token,
                            name: self.text.word(b.token).into(),
                            result: b.ty,
                            ..Method::default()
                        });
                    }
                }
            }
            _ => (),
        }
        Some(())
    }
    fn pattern(
        &mut self,
        node: Node<'_>,
        input: Input,
        scope: Range<usize>,
        depth: u8,
    ) -> Option<usize> {
        if depth >= 32 {
            return None;
        }
        let mut token = self.span(node).start;
        if token >= self.text.tokens.len() {
            return None;
        }
        let kind = match node.kind() {
            "capture_pattern" | "typed_pattern" | "identifier" => {
                let id = match node.kind() {
                    "capture_pattern" => node.child_by_field_name("name")?,
                    "typed_pattern" => node.child_by_field_name("pattern")?,
                    _ => node,
                };
                token = self.span(id).start;
                let value = self.text.word(token);
                if id.kind() != "identifier"
                    || !value.starts_with(char::is_lowercase) && !value.starts_with('_')
                    || value == "_"
                {
                    return None;
                }
                let ty = node
                    .child_by_field_name("type")
                    .map_or_else(|| "?".into(), |n| self.text.source[n.byte_range()].into());
                self.vars.push(Binding {
                    token,
                    ty,
                    scope: scope.clone(),
                    value: 0..0,
                    parameter: false,
                    component: 0,
                });
                if node.kind() == "capture_pattern"
                    && let Some(nested) = node.child_by_field_name("pattern")
                    && let Some(inner) = self.pattern(nested, input.clone(), scope, depth + 1)
                {
                    Kind::Capture(inner)
                } else {
                    Kind::Binder
                }
            }
            "tuple_pattern" if node.named_child_count() == 1 => {
                return self.pattern(node.named_child(0)?, input, scope, depth + 1);
            }
            "case_class_pattern" | "tuple_pattern" | "infix_pattern" => {
                let head = node
                    .child_by_field_name("type")
                    .or_else(|| node.child_by_field_name("operator"));
                if let Some(head) = head {
                    token = self.span(head).end.checked_sub(1)?
                }
                let mut arity = 0;
                for child in node.named_children(&mut node.walk()) {
                    if Some(child) == head || child.kind().contains("comment") {
                        continue;
                    }
                    self.pattern(child, Input::Field(token, arity), scope.clone(), depth + 1);
                    arity += 1;
                }
                match node.kind() {
                    "case_class_pattern" => Kind::Extract(arity),
                    "tuple_pattern" => Kind::Tuple(arity),
                    _ if self.text.word(token) == "::" => Kind::Cons,
                    _ => Kind::Extract(arity),
                }
            }
            "parenthesized_pattern" => {
                return self.pattern(node.named_child(0)?, input, scope, depth + 1);
            }
            _ => return None,
        };
        self.scala.patterns.insert(token, Pattern { input, kind });
        Some(token)
    }
}
