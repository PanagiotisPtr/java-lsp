//! Semantic classifications and inline hints. Internal offsets stay in bytes,
//! while protocol deltas and lengths use UTF-16 code units.
use super::*;
use ristretto_compiler::SemanticTokenKind as Kind;
use std::collections::HashMap;

pub(crate) const TOKENS: &[&str] = &[
    "namespace",
    "class",
    "interface",
    "enum",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "method",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "operator",
    "decorator",
    "type",
];
pub(crate) const MODS: &[&str] = &[
    "declaration",
    "readonly",
    "static",
    "deprecated",
    "abstract",
    "defaultLibrary",
    "documentation",
];

fn modifiers(flags: Flags) -> u32 {
    1 + u32::from(flags.contains(Flags::FINAL)) * 2
        + u32::from(flags.contains(Flags::STATIC)) * 4
        + u32::from(flags.contains(Flags::DEPRECATED)) * 8
        + u32::from(flags.contains(Flags::ABSTRACT)) * 16
}
impl World {
    pub(super) fn highlights(&self, f: &File, range: &Value) -> Result<Value, &'static str> {
        let t = &f.text;
        let region = t.region(range)?;
        let mut spans = BTreeMap::new();
        let mut types = HashMap::new();
        let mut declared = HashMap::new();
        if let Some(view) = self.java(f) {
            for token in view.db.semantic_tokens(view.id) {
                let kind = match token.kind {
                    Kind::Type => 17,
                    Kind::Method => 9,
                    Kind::Property => 7,
                    Kind::Variable => 6,
                    Kind::Keyword => 10,
                    Kind::String => 13,
                    Kind::Number => 14,
                    Kind::Operator => 15,
                    Kind::Comment => 12,
                };
                if let Some(span) = view.original(token.range.start, token.range.end)
                    && region.contains(&span.start)
                {
                    spans.insert(span.start, (span.end, kind, 0));
                }
            }
        }
        for c in &f.classes {
            if c.flags.intersects(Flags::FACADE | Flags::BUILDER) {
                continue;
            }
            let kind = match c.kind() {
                11 => 2,
                10 => 3,
                _ => 1,
            };
            types.insert(t.word(c.token), kind);
            declared.insert(c.token, (kind, modifiers(c.flags)));
            for p in c.declared_types() {
                declared.insert(p.token, (4, 1));
            }
        }
        for m in &f.methods {
            if m.origin != Origin::Declared {
                continue;
            }
            let kind = if m.flags.contains(Flags::ENUM) {
                8
            } else if m.field() {
                7
            } else {
                9
            };
            declared
                .entry(m.token)
                .or_insert((kind, modifiers(m.flags)));
            for p in &m.types {
                declared.insert(p.token, (4, 1));
            }
        }
        for v in &f.vars {
            declared
                .entry(v.token)
                .or_insert((if v.parameter { 5 } else { 6 }, 1));
        }
        let mut package = false;
        for i in t.index(region.start)..t.index(region.end) {
            let span = t.tokens[i];
            let word = t.word(i);
            let prev = t.word(i.wrapping_sub(1));
            if matches!(prev, "package" | "import") {
                package = true
            }
            if word == ";" || i > 0 && t.row(span.start()) > t.row(t.tokens[i - 1].end()) {
                package = false
            }
            let info = if let Some(&v) = declared.get(&i) {
                v
            } else if prev == "@" {
                (16, 0)
            } else if matches!(
                word,
                "abstract"
                    | "static"
                    | "public"
                    | "private"
                    | "internal"
                    | "protected"
                    | "final"
                    | "synchronized"
                    | "native"
                    | "override"
                    | "sealed"
                    | "implicit"
                    | "inline"
                    | "volatile"
                    | "transient"
            ) {
                (11, 0)
            } else if id(word)
                && !matches!(prev, "." | "?." | "::")
                && KEYWORDS.split_ascii_whitespace().any(|kw| kw == word)
            {
                (10, 0)
            } else if f.type_parameter(i).is_some() {
                (4, 0)
            } else if let Some(binding) = f.binding(i) {
                (if binding.parameter { 5 } else { 6 }, 0)
            } else if let Some(&kind) = types.get(word) {
                (kind, 0)
            } else if package && word.starts_with(char::is_lowercase) {
                (0, 0)
            } else if spans.contains_key(&span.start()) {
                continue;
            } else if word.starts_with(['"', '\'']) {
                (13, 0)
            } else if word.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                (14, 0)
            } else if word.starts_with(char::is_uppercase) {
                (17, 0)
            } else if id(word) && (t.word(i + 1) == "(" || prev == "::") {
                (9, 0)
            } else if id(word) && matches!(prev, "." | "?.") {
                (7, 0)
            } else if id(word) {
                (6, 0)
            } else if matches!(
                word,
                "=" | "+"
                    | "-"
                    | "/"
                    | "*"
                    | "!"
                    | "<"
                    | ">"
                    | "!="
                    | "=="
                    | "&&"
                    | "||"
                    | "->"
                    | "=>"
                    | "?:"
            ) {
                (15, 0)
            } else {
                continue;
            };
            spans.insert(span.start(), (span.end(), info.0, info.1));
        }
        for s in &t.comments {
            if s.start() < region.end && s.end() > region.start {
                spans.insert(
                    s.start(),
                    (
                        s.end(),
                        12,
                        if t.source[s.bytes()].starts_with("/**") {
                            64
                        } else {
                            0
                        },
                    ),
                );
            }
        }
        let mut data = Vec::with_capacity(spans.len() * 5);
        let (mut row, mut byte, mut last_end) = (0, 0, 0);
        for (start, (end, kind, mods)) in spans {
            if start < last_end {
                continue;
            }
            let Some(text) = t.source.get(start..end) else {
                continue;
            };
            let mut off = start;
            for line in text.split_inclusive('\n') {
                let clean = line.trim_end_matches(['\r', '\n']);
                if !clean.is_empty() && off < region.end && off + clean.len() > region.start {
                    let current = t.row(off);
                    let begin = if current == row {
                        byte
                    } else {
                        t.line_start(current)
                    };
                    let delta = t.source[begin..off].encode_utf16().count();
                    let len = clean.encode_utf16().count();
                    data.extend([(current - row) as u32, delta as u32, len as u32, kind, mods]);
                    row = current;
                    byte = off;
                }
                off += line.len();
            }
            last_end = end;
        }
        Ok(json!({"data":data}))
    }
    pub(super) fn hints(&self, f: &File, range: &Value) -> Result<Value, &'static str> {
        let t = &f.text;
        let region = t.region(range)?;
        let r = Resolver::new(self, f);
        let mut items = BTreeMap::new();
        for b in &f.vars {
            if !matches!(b.ty.as_str(), "var" | "?")
                && (t.lang == Lang::Java || t.word(b.token + 1) == ":")
            {
                continue;
            }
            let position = t.tokens[b.token].end();
            if !region.contains(&position) {
                continue;
            }
            let ty = r
                .java
                .as_ref()
                .and_then(|v| {
                    let sema = v.db.unit_sema(v.id)?;
                    let span = sema
                        .local_decl_types
                        .keys()
                        .find(|s| s.range.start == v.byte(t.tokens[b.token].start()))?;
                    Some(sema.get_local_decl_type(*span)?.to_string())
                })
                .or_else(|| r.at(b.token).map(|e| e.site.ty));
            if let Some(ty) =
                ty.filter(|s| !matches!(s.as_str(), "?" | "var" | "void" | "<error>" | "null"))
            {
                let label = format!(": {}", ty.replace("java.lang.", ""));
                items.insert(
                    position,
                    json!({"position":t.pos(position),"kind":1,"label":label}),
                );
            }
        }
        for i in t.index(region.start)..t.index(region.end) {
            if t.word(i) != "(" {
                continue;
            }
            let Some((token, _)) = r.call_token(i) else {
                continue;
            };
            if f.methods.iter().any(|m| m.token == token) {
                continue;
            }
            let Some(args) = f.arguments(i, false) else {
                continue;
            };
            if !args.iter().any(|r| literal_type(t.word(r.start)).is_some()) {
                continue;
            }
            let Some(member) = r.at(token).and_then(|e| e.member) else {
                continue;
            };
            for (j, arg) in args.iter().enumerate() {
                if arg.is_empty() || literal_type(t.word(arg.start)).is_none() {
                    continue;
                }
                let at = t.tokens[arg.start].start();
                if let Some(name) = member
                    .param_name(j + member.hidden(t.lang))
                    .filter(|s| !s.is_empty() && *s != member.m.name)
                    // Positional labels from binary factories (List.of(e1, e2),
                    // Map.of(k1, v1, ...)) add noise without explaining a value.
                    .filter(|s| {
                        member.source.is_some()
                            || !matches!(
                                s.trim_end_matches(|c: char| c.is_ascii_digit()),
                                "arg" | "e" | "k" | "v" | "p"
                            )
                            || !s.ends_with(|c: char| c.is_ascii_digit())
                    })
                {
                    items.insert(at,json!({"position":t.pos(at),"kind":2,"label":format!("{name}:"),"paddingRight":true}));
                }
            }
        }
        Ok(Value::Array(items.into_values().collect()))
    }
}
