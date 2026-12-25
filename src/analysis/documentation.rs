//! Render documentation from live declarations and local source attachments.
//! Only markup generated here is active. Never follow links or include files.
mod links;
use super::*;
use std::ops::Range;

fn inline(text: &str) -> Option<(&str, &str)> {
    if let Some((link, rest)) = text.strip_prefix("[[").and_then(|s| s.split_once("]]")) {
        return Some((link.split_once(' ').map_or(link, |(_, label)| label), rest));
    }
    let body = text.strip_prefix("{@")?;
    let mut depth = 0;
    let end = body.find(|c| {
        match c {
            '}' if depth == 0 => return true,
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => (),
        }
        false
    })?;
    let (tag, content) = body[..end].split_once(char::is_whitespace)?;
    let value = content.trim();
    let value = match tag {
        "code" | "literal" | "value" | "summary" | "return" => value,
        "link" | "linkplain" => {
            // A method reference can contain spaces inside its parameter list.
            let (target, label) = match value.split_once(')') {
                Some((head, tail)) => (&value[..head.len() + 1], tail),
                None => value.split_once(char::is_whitespace).unwrap_or((value, "")),
            };
            if label.trim().is_empty() {
                target.trim_start_matches('#')
            } else {
                label.trim()
            }
        }
        _ => return None,
    };
    Some((value, &body[end + 1..]))
}

fn html(text: &str) -> Option<(&'static str, &str)> {
    let (tag, rest) = text.strip_prefix('<')?.split_once('>')?;
    let name = tag.split_whitespace().next()?.trim_end_matches('/');
    let separator = match name {
        "p" | "/p" | "pre" | "/pre" | "ul" | "/ul" | "ol" | "/ol" | "dl" | "/dl" => "\n\n",
        "br" | "tr" | "dt" | "dd" => "\n",
        "li" => "\n• ",
        "td" | "th" => " ",
        _ if matches!(
            name.trim_start_matches('/'),
            "a" | "b"
                | "i"
                | "em"
                | "code"
                | "kbd"
                | "samp"
                | "strong"
                | "span"
                | "img"
                | "blockquote"
                | "tt"
                | "table"
                | "div"
                | "sup"
                | "sub"
                | "li"
                | "tr"
                | "td"
                | "th"
                | "dt"
                | "dd"
        ) =>
        {
            ""
        }
        _ => return None,
    };
    Some((separator, rest))
}

fn clean(mut input: &str) -> String {
    let mut out = String::new();
    while let Some(c) = input.chars().next() {
        if let Some((value, rest)) = inline(input).or_else(|| html(input)) {
            out.push_str(value);
            input = rest;
        } else {
            out.push(c);
            input = &input[c.len_utf8()..];
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

pub(super) fn render(doc: &str, markdown: bool) -> String {
    let mut result = String::new();
    let mut blank = false;
    let mut tags = false;
    for raw in clean(doc).lines() {
        let mut line = raw.trim();
        if line.is_empty() {
            blank = true;
            continue;
        }
        let (tag, tail) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let header = match tag {
            "@param" => "Parameter",
            "@tparam" => "Type parameter",
            "@return" | "@returns" => "Returns",
            "@throws" | "@exception" => "Throws",
            "@see" => "See also",
            "@deprecated" => "Deprecated",
            "@since" => "Since",
            "@implSpec" => "Implementation requirements",
            "@implNote" => "Implementation note",
            "@apiNote" => "API note",
            "@note" => "Note",
            _ => "",
        };
        if !result.is_empty() {
            result.push('\n');
            if blank || !header.is_empty() && !tags {
                result.push('\n')
            }
        }
        blank = false;
        if !header.is_empty() {
            tags = true;
            if markdown {
                result.push_str("- **")
            }
            result.push_str(header);
            if markdown {
                result.push_str("**")
            }
            line = tail.trim_start();
            if !line.is_empty() {
                result.push(' ')
            }
        }
        for c in line.chars() {
            if markdown && "\\\x60*_<>&[]!#|~".contains(c) {
                result.push('\\')
            }
            result.push(c)
        }
    }
    result
}

impl World {
    pub(super) fn class_doc(&self, f: &File, owner: &str) -> Option<String> {
        if let Some((_, src, token)) = self.source(f, owner) {
            return src.documentation(token);
        }
        let (file, token) = self.dependency_original(f, owner, None)?;
        file.documentation(token)
    }

    pub(super) fn member_doc(&self, f: &File, at: usize, member: &Member) -> Option<String> {
        let direct = |m: &Member| {
            if let Some((src, token)) = m.decl() {
                return src.documentation(token);
            }
            let (src, token) = self.dependency_original(f, &m.m.owner, Some(&m.m))?;
            src.documentation(token)
        };
        let own = direct(member);
        let marker = |s: &str| {
            ["{@inheritDoc}", "@inheritdoc"]
                .into_iter()
                .find(|text| s.contains(text))
        };
        let inherit = own.as_deref().and_then(marker);
        let m = &member.m;
        if m.flags
            .intersects(Flags::FIELD | Flags::CTOR | Flags::PRIVATE)
            || inherit.is_none() && (own.is_some() || f.text.lang != Lang::Java || m.static_())
        {
            return own;
        }
        // Static Scala forwarders implement their inherited methods on
        // the singleton. Only follow the companion from the same JAR.
        let module;
        let method = if m.static_() {
            let libs = self.libraries(f);
            if member.source.is_some() {
                return None;
            }
            module = libs.declared(&libs.scala_module(&m.owner)?)?;
            module
                .members
                .iter()
                .find(|v| !v.static_() && v.name == m.name && v.args == m.args)?
        } else {
            m
        };
        // Check real override relationships, including substitution of
        // class type parameters. Never borrow docs from a sibling overload.
        let origin = member.source.unwrap_or(f);
        for parent in self.ancestors(origin, &method.owner, "").iter().take(32) {
            let site = Site::instance(parent);
            for base in self.select_members(f, at, &site, false, false, Some(&method.name)) {
                if base.m.owner != types::base(parent) || !self.overrides(origin, method, f, &base)
                {
                    continue;
                }
                if let Some(doc) = direct(&base).filter(|s| marker(s).is_none()) {
                    return Some(match (own, inherit) {
                        (Some(value), Some(tag)) => value.replacen(tag, &doc, 1),
                        _ => doc,
                    });
                }
            }
        }
        own.filter(|doc| Some(doc.as_str()) != inherit)
    }
}

// Byte offsets stay relative to the original source for edits. The same
// tag scanner accepts the normalized documentation used in signature help.
fn lines(raw: &str) -> impl Iterator<Item = (usize, &str)> {
    let (mut offset, body, prefix) =
        if let Some(inner) = raw.strip_prefix("/**").and_then(|s| s.strip_suffix("*/")) {
            (3, inner, "*")
        } else {
            (0, raw, if raw.starts_with("///") { "///" } else { "" })
        };
    body.split_inclusive('\n').map(move |row| {
        offset += row.len();
        let row = row.trim_start();
        let line = row.strip_prefix(prefix).unwrap_or(row).trim_start();
        (offset - line.len(), line.trim_end())
    })
}

fn markup(raw: &str) -> impl Iterator<Item = (usize, &str, Option<usize>)> {
    let mut braces = 0usize;
    let mut fence = None;
    let mut pre = false;
    lines(raw)
        .filter(|(_, l)| !l.is_empty())
        .map(move |(pos, line)| {
            let mut prose = (braces == 0 && !pre && fence.is_none()).then_some(0);
            // Code examples can contain text that looks like a real block tag.
            if let Some(mark) = fence {
                if line.starts_with(mark) {
                    fence = None;
                }
            } else if braces == 0 && !pre && (line.starts_with("```") || line.starts_with("~~~")) {
                fence = Some(&line[..3])
            } else {
                if line.contains("<pre") {
                    pre = true;
                }
                if line.contains("</pre>") {
                    pre = false;
                }
                let mut chars = line.char_indices().peekable();
                while let Some((i, c)) = chars.next() {
                    match c {
                        '{' if braces > 0 || chars.peek().is_some_and(|(_, ch)| *ch == '@') => {
                            braces += 1
                        }
                        '}' if braces > 0 => {
                            braces -= 1;
                            if braces == 0 && !pre && prose.is_none() {
                                prose = Some(i + 1)
                            }
                        }
                        _ => (),
                    }
                }
            }
            (pos, line, prose)
        })
}

pub(super) struct ParamTag {
    pub name: Range<usize>,
    pub span: Range<usize>,
}
pub(super) fn parameters(raw: &str) -> Vec<ParamTag> {
    let mut tags = Vec::<ParamTag>::new();
    let mut active = false;
    for (pos, line, prose) in markup(raw) {
        let end = pos + line.len();
        if prose == Some(0) && line.starts_with('@') {
            active = false;
            if let Some(("@param", tail)) = line.split_once(char::is_whitespace)
                && let Some(name) = tail.split_whitespace().next()
            {
                let start = end - tail.trim_start().len();
                tags.push(ParamTag {
                    name: start..start + name.len(),
                    span: pos..end,
                });
                active = true;
            }
        } else if active {
            tags.last_mut().unwrap().span.end = end;
        }
    }
    tags
}

pub(super) fn descriptions(doc: &str) -> BTreeMap<&str, &str> {
    parameters(doc)
        .into_iter()
        .filter_map(|tag| {
            let description = doc[tag.name.end..tag.span.end].trim();
            (!description.is_empty()).then_some((&doc[tag.name], description))
        })
        .collect()
}

impl File {
    pub(super) fn parameter_tag(&self, token: usize) -> Option<(usize, String)> {
        if self.text.lang != Lang::Java || !self.text.source.contains("@param") {
            return None;
        }
        let declared = |types: &[crate::syntax::TypeParam]| types.iter().any(|t| t.token == token);
        let owner = self
            .classes
            .iter()
            .find(|c| declared(c.declared_types()))
            .map(|c| (c.token, true))
            .or_else(|| {
                self.methods.iter().find_map(|m| {
                    if declared(&m.types) {
                        Some((m.token, true))
                    } else if m.params.iter().any(|p| p.token == token) {
                        Some((m.token, false))
                    } else {
                        None
                    }
                })
            });
        let (owner, ty) = owner?;
        let old = self.text.word(token);
        let key = if ty {
            format!("<{old}>")
        } else {
            old.to_owned()
        };
        Some((owner, key))
    }

    // Resolve only exact parameter names on the declaration that owns
    // this comment, even when adjacent overloads use the same names.
    pub(super) fn parameter_links(&self, owner: usize) -> Vec<(usize, Range<usize>)> {
        let Some(doc) = self.doc_comment(owner) else {
            return vec![];
        };
        let raw = &self.text.source[doc.clone()];
        let method = self.methods.iter().find(|m| m.token == owner && !m.field());
        let types = self
            .classes
            .iter()
            .find(|c| c.token == owner)
            .map(|c| c.declared_types())
            .or_else(|| method.map(|m| m.types.as_slice()))
            .unwrap_or_default();
        parameters(raw)
            .into_iter()
            .filter_map(|tag| {
                let name = &raw[tag.name.clone()];
                let mut range = doc.start + tag.name.start..doc.start + tag.name.end;
                let token =
                    if let Some(var) = name.strip_prefix('<').and_then(|n| n.strip_suffix('>')) {
                        range.start += 1;
                        range.end -= 1;
                        types.iter().find(|p| p.name == var)?.token
                    } else {
                        method?
                            .params
                            .iter()
                            .find(|p| self.text.word(p.token) == name)?
                            .token
                    };
                Some((token, range))
            })
            .collect()
    }

    pub(super) fn documented_at(&self, offset: usize) -> Option<usize> {
        let t = &self.text;
        if t.lang != Lang::Java
            || !t
                .comments
                .get(t.comments.partition_point(|c| c.end() <= offset))?
                .bytes()
                .contains(&offset)
        {
            return None;
        }
        let start = t.index(offset);
        self.classes
            .iter()
            .find(|c| c.span.start == start)
            .map(|c| c.token)
            .or_else(|| {
                self.methods
                    .iter()
                    .find(|m| m.span.start == start)
                    .map(|m| m.token)
            })
            .or_else(|| matches!(t.word(start), "package" | "module").then_some(start))
    }

    pub(super) fn doc_comment(&self, token: usize) -> Option<Range<usize>> {
        let t = &self.text;
        let start = self
            .classes
            .iter()
            .filter(|c| c.token == token)
            .map(|c| c.span.start)
            .chain(
                self.methods
                    .iter()
                    .filter(|m| m.token == token)
                    .map(|m| m.span.start),
            )
            .min()
            .or_else(|| matches!(t.word(token), "package" | "module").then_some(token))?;
        let at = t.tokens.get(start)?.start();
        let prev = t.tokens.get(start.wrapping_sub(1)).map_or(0, |t| t.end());
        let comments = &t.comments[t.comments.partition_point(|c| c.end() <= prev)
            ..t.comments.partition_point(|c| c.end() <= at)];
        // Ordinary comments between a Java declaration and its Javadoc
        // do not detach the preceding documentation.
        let mut comments = comments;
        if t.lang == Lang::Java {
            while let Some(c) = comments.last()
                && !(t.source[c.bytes()].starts_with("/**")
                    || t.source[c.bytes()].starts_with("///"))
            {
                comments = &comments[..comments.len() - 1];
            }
        }
        let last = comments.last()?;
        let text = &t.source[last.bytes()];
        if text.starts_with("/**") && text.len() >= 5 && text.ends_with("*/") {
            return Some(last.bytes());
        }
        let mut start = at;
        for comment in comments.iter().rev() {
            let gap = &t.source[comment.end()..start];
            if !gap.trim().is_empty()
                || gap.matches('\n').count() > 1
                || !t.source[comment.bytes()].starts_with("///")
            {
                break;
            }
            start = comment.start()
        }
        (start < at).then_some(start..last.end())
    }

    pub(super) fn documentation(&self, token: usize) -> Option<String> {
        self.direct_doc(token).or_else(|| {
            let (owner, key) = self.parameter_tag(token)?;
            let doc = self.direct_doc(owner)?;
            Some(descriptions(&doc).get(key.as_str())?.to_string())
        })
    }

    fn direct_doc(&self, token: usize) -> Option<String> {
        let raw = &self.text.source[self.doc_comment(token)?];
        let doc = lines(raw)
            .map(|(_, text)| text)
            .collect::<Vec<_>>()
            .join("\n");
        let text = doc.trim();
        (!text.is_empty()).then(|| text.chars().take(8192).collect())
    }
}
