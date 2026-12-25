//! Document-local features shared by all clients.
use super::*;
use crate::{
    syntax::Class,
    text::{Text, Token},
};
use std::ops::Range;

impl Text {
    pub fn bytes(&self, range: &Value) -> Option<Range<usize>> {
        let start = self.offset(&range["start"])?;
        let end = self.offset(&range["end"])?;
        (start <= end).then_some(start..end)
    }
    pub fn region(&self, range: &Value) -> Result<Range<usize>, &'static str> {
        if range.is_null() {
            Ok(0..self.source.len())
        } else {
            self.bytes(range).ok_or("Invalid UTF-16 range")
        }
    }
    pub fn token_bytes(&self, span: &Range<usize>) -> Option<Range<usize>> {
        if span.is_empty() {
            return None;
        }
        Some(self.tokens.get(span.start)?.start()..self.tokens.get(span.end - 1)?.end())
    }
    pub fn code(&self, span: &Range<usize>) -> &str {
        self.token_bytes(span)
            .and_then(|r| self.source.get(r))
            .unwrap_or_default()
    }
    pub fn line_ending(&self) -> &'static str {
        if self.source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        }
    }
    pub fn edit(&self, range: Range<usize>, new: &str) -> Value {
        json!({"range":self.span(range),"newText":new})
    }
    pub fn diff(&self, new: &str) -> Vec<Value> {
        if new == self.source {
            return vec![];
        }
        let source = &self.source;
        let mut start = source
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let boundary = |s: &str, i: usize| {
            s.is_char_boundary(i)
                && !(s.as_bytes().get(i) == Some(&b'\n') && i > 0 && s.as_bytes()[i - 1] == b'\r')
        };
        while !boundary(source, start) || !boundary(new, start) {
            start -= 1
        }
        let mut same = source[start..]
            .bytes()
            .rev()
            .zip(new[start..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        while !boundary(source, source.len() - same) || !boundary(new, new.len() - same) {
            same -= 1
        }
        vec![self.edit(start..source.len() - same, &new[start..new.len() - same])]
    }
}
impl Class {
    pub fn kind(&self) -> u8 {
        if self.flags.contains(Flags::INTERFACE) {
            11
        } else if self.flags.contains(Flags::ENUM) {
            10
        } else if self.flags.contains(Flags::OBJECT) {
            19
        } else if self.flags.contains(Flags::RECORD) {
            23
        } else {
            5
        }
    }
}
impl Method {
    pub fn kind(&self) -> u8 {
        if self.flags.contains(Flags::CTOR) {
            9
        } else if self.flags.contains(Flags::ENUM) {
            22
        } else if self.flags.contains(Flags::PROPERTY) {
            7
        } else if self.field() {
            8
        } else {
            6
        }
    }
}
impl File {
    pub fn symbol(
        &self,
        token: usize,
        span: &Range<usize>,
        name: &str,
        kind: u8,
        detail: &str,
    ) -> Value {
        let t = &self.text;
        let range = t
            .token_bytes(span)
            .unwrap_or_else(|| t.tokens[token].bytes());
        json!({"name":name,"kind":kind,"range":t.span(range),"selectionRange":t.range(token),"detail":detail})
    }
    pub(super) fn symbols(&self, tree: bool) -> Value {
        let mut rows: Vec<(usize, Range<usize>, String, Value)> = vec![];
        for c in &self.classes {
            if c.flags.intersects(Flags::FACADE | Flags::BUILDER) {
                continue;
            }
            let info = self.symbol(
                c.token,
                &c.span,
                simple(&c.name),
                c.kind(),
                &scala::unscoped(&c.name),
            );
            rows.push((c.token, c.span.clone(), self.pkg.clone(), info))
        }
        for m in &self.methods {
            if m.origin != Origin::Declared
                || self
                    .classes
                    .iter()
                    .any(|c| c.token == m.token && m.flags.contains(Flags::CTOR))
            {
                continue;
            }
            let info = self.symbol(m.token, &m.span, &m.name, m.kind(), &display(m));
            rows.push((m.token, m.span.clone(), m.owner.clone(), info))
        }
        rows.sort_by_key(|r| r.0);
        let mut result = vec![];
        if !tree {
            for (_, _, owner, info) in rows {
                result.push(
                    json!({"name":info["name"],"kind":info["kind"],"containerName":scala::unscoped(&owner),
                    "location":{"uri":self.uri,"range":info["selectionRange"]}}),
                )
            }
        } else {
            // A stack of child lists avoids recursion on malformed classes.
            let mut active: Vec<(usize, Value, Vec<Value>)> = vec![];
            let finish = |stack: &mut Vec<(usize, Value, Vec<Value>)>, root: &mut Vec<Value>| {
                if let Some((_, mut node, children)) = stack.pop() {
                    if !children.is_empty() {
                        node["children"] = Value::Array(children)
                    }
                    stack.last_mut().map_or(root, |x| &mut x.2).push(node);
                }
            };
            for (token, span, _, node) in rows {
                while active.last().is_some_and(|x| token >= x.0) || active.len() > 60 {
                    finish(&mut active, &mut result)
                }
                active.push((span.end, node, vec![]));
            }
            while !active.is_empty() {
                finish(&mut active, &mut result)
            }
        }
        Value::Array(result)
    }
    pub(super) fn format(&self, p: &Value) -> Result<Value, &'static str> {
        let t = &self.text;
        let region = t.region(&p["range"])?;
        if crate::sources::is_library(&self.uri)
            || !t.errors.is_empty()
            || t.source.len() > 2 * 1024 * 1024
            || region.is_empty()
        {
            return Ok(json!([]));
        }
        let size = p["options"]["tabSize"].as_u64().unwrap_or(4).clamp(1, 8) as usize;
        let spaces = p["options"]["insertSpaces"] != false;
        let mut next = if t.lang == Lang::Java {
            let opts = javafmt::Options {
                style: if size <= 2 {
                    javafmt::Style::Google
                } else {
                    javafmt::Style::Aosp
                },
                max_line_length: p["options"]["maxLineLength"]
                    .as_u64()
                    .unwrap_or(100)
                    .clamp(40, 400) as usize,
                remove_unused_imports: false,
                sort_imports: false,
                cleanup: false,
                reorder_modifiers: false,
                reflow_long_strings: false,
                format_javadoc: false,
            };
            let Ok(result) =
                javafmt::format_ranges(&t.source, &[(region.start, region.end)], &opts)
            else {
                return Ok(json!([]));
            };
            if spaces && matches!(size, 2 | 4) {
                result
            } else {
                let unit = if spaces {
                    " ".repeat(size)
                } else {
                    "\t".into()
                };
                let width = if size <= 2 { 2 } else { 4 };
                let mut out = String::with_capacity(result.len());
                for line in result.split_inclusive('\n') {
                    let indent = line.len() - line.trim_start_matches(' ').len();
                    out.push_str(&unit.repeat(indent / width));
                    out.push_str(&line[indent / width * width..])
                }
                out
            }
        } else {
            // Only change indentation in braced bodies. Significant Scala
            // indentation, strings, block comments and continuations stay intact.
            let unit = if spaces {
                " ".repeat(size)
            } else {
                "\t".into()
            };
            let mut depth = 0usize;
            let mut start = 0;
            let mut out = String::with_capacity(t.source.len());
            for line in t.source.split_inclusive('\n') {
                let first = t.index(start);
                let end = t.index(start + line.len());
                let body = line.trim_start_matches([' ', '\t']);
                let at = start + line.len() - body.len();
                let closing = t.word(first) == "}";
                if region.contains(&at)
                    && first < end
                    && t.tokens[first].start() == at
                    && depth > 0
                    && (closing
                        || !matches!(t.word(first), "." | "?." | "+" | "|" | "else" | "case"))
                    && (t.lang != Lang::Scala || t.word(first.saturating_sub(1)) == "{" || closing)
                {
                    out.push_str(&unit.repeat(depth - usize::from(closing)));
                    out.push_str(body)
                } else {
                    out.push_str(line)
                }
                for i in first..end {
                    match t.word(i) {
                        "{" => depth = (depth + 1).min(128),
                        "}" => depth = depth.saturating_sub(1),
                        _ => (),
                    }
                }
                start += line.len();
            }
            out
        };
        if region.end == t.source.len()
            && p["options"]["insertFinalNewline"] == true
            && !next.ends_with('\n')
        {
            next.push_str(t.line_ending())
        }
        if t.source == next {
            return Ok(json!([]));
        }
        // A formatter may decline a newer feature or recover incorrectly.
        // Never apply output that loses comments or changes source tokens.
        let check = Text::new(next, t.lang);
        let content = |s: &Token| &t.source[s.bytes()];
        if !check.errors.is_empty()
            || t.tokens.iter().chain(&t.comments).map(content).ne(check
                .tokens
                .iter()
                .chain(&check.comments)
                .map(|s| &check.source[s.bytes()]))
        {
            return Ok(json!([]));
        }
        Ok(Value::Array(t.diff(&check.source)))
    }
}

impl File {
    pub(super) fn folding(&self) -> Value {
        let t = &self.text;
        let mut rows = BTreeMap::new();
        let mut add = |r: Range<usize>, kind: Option<&str>, exclude_last: bool| {
            let start = t.row(r.start);
            let end = t.row(r.end).saturating_sub(usize::from(exclude_last));
            if start >= end {
                return;
            }
            let mut item = json!({"startLine":start,"endLine":end});
            if let Some(kind) = kind {
                item["kind"] = json!(kind)
            }
            rows.insert((start, end), item);
        };
        if let (Some(a), Some(b)) = (self.imports.first(), self.imports.last())
            && let Some(r) = t.token_bytes(&(a.span.start..b.span.end))
        {
            add(r, Some("imports"), false)
        }
        for token in &t.comments {
            add(token.bytes(), Some("comment"), false)
        }
        for (i, token) in t.tokens.iter().enumerate() {
            if matches!(t.word(i), "{" | "(")
                && let Some(close) = self.pair(i)
            {
                add(token.start()..t.tokens[close].end(), None, true)
            } else if t.word(i).starts_with("\"\"\"") {
                add(token.bytes(), None, false)
            }
        }
        Value::Array(rows.into_values().collect())
    }

    pub(super) fn selections(&self, positions: &Value) -> Result<Value, &'static str> {
        let t = &self.text;
        let mut out = vec![];
        for p in positions.as_array().ok_or("Missing positions")? {
            let at = t.offset(p).ok_or("Invalid UTF-16 position")?;
            let mut ranges = vec![];
            if let Some(i) = t.at(at) {
                ranges.push(t.tokens[i].bytes())
            }
            if let Some(tree) = t.tree.get() {
                let mut node = tree.root_node().descendant_for_byte_range(at, at);
                while let Some(n) = node {
                    let r = n.byte_range();
                    if ranges
                        .last()
                        .is_none_or(|last| last != &r && r.start <= last.start && r.end >= last.end)
                    {
                        ranges.push(r)
                    }
                    if ranges.len() >= 32 {
                        break;
                    }
                    node = n.parent()
                }
            } else {
                for i in (0..t.index(at)).rev() {
                    if let Some(j) = self.pair(i)
                        && j > i
                        && t.tokens[j].end() >= at
                        && ranges.len() < 32
                    {
                        ranges.push(t.tokens[i].start()..t.tokens[j].end())
                    }
                }
            }
            if ranges.last() != Some(&(0..t.source.len())) {
                ranges.push(0..t.source.len())
            }
            let mut nested = Value::Null;
            for r in ranges.into_iter().rev() {
                let mut item = json!({"range":t.span(r)});
                if !nested.is_null() {
                    item["parent"] = nested
                }
                nested = item
            }
            out.push(nested)
        }
        Ok(Value::Array(out))
    }
}
