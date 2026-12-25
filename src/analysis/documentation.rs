//! Render documentation from live declarations and local source attachments.
//! Only markup generated here is active. Never follow links or include files.
use super::*;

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

impl File {
    pub(super) fn documentation(&self, token: usize) -> Option<String> {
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
            .min()?;
        let at = t.tokens.get(start)?.start();
        let comments = &t.comments[..t.comments.partition_point(|c| c.end() <= at)];
        let last = comments.last()?;
        if !t.source[last.end()..at].trim().is_empty() {
            return None;
        }
        let mut lines = vec![];
        let text = &t.source[last.bytes()];
        if let Some(doc) = text.strip_prefix("/**").and_then(|s| s.strip_suffix("*/")) {
            for line in doc.lines() {
                let line = line.trim();
                lines.push(line.strip_prefix('*').unwrap_or(line).trim());
            }
        } else {
            let mut end = at;
            for comment in comments.iter().rev() {
                let gap = &t.source[comment.end()..end];
                if !gap.trim().is_empty() || gap.lines().count() > 2 {
                    break;
                }
                let Some(line) = t.source[comment.bytes()].strip_prefix("///") else {
                    break;
                };
                lines.push(line.trim());
                end = comment.start()
            }
            lines.reverse();
        }
        let doc = lines.join("\n");
        let text = doc.trim();
        (!text.is_empty()).then(|| text.chars().take(8192).collect())
    }
}
