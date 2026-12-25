//! Parse recent Kotlin features using the existing grammar for their common
//! subexpressions. Only retry after an error. Replacements keep every byte
//! offset and newline, and the original source supplies all token spellings.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Feature {
    Context,
    Guard,
    Dollars,
    Field,
    Layout,
}
impl Feature {
    pub fn level(self) -> (u8, &'static str, &'static str) {
        match self {
            Self::Layout => (0, "", ""),
            Self::Context => (4, "context parameters", "-Xcontext-parameters"),
            Self::Guard => (2, "when guards", "-Xwhen-guards"),
            Self::Dollars => (
                2,
                "multi-dollar interpolation",
                "-Xmulti-dollar-interpolation",
            ),
            Self::Field => (4, "explicit backing fields", "-Xexplicit-backing-fields"),
        }
    }
}

fn blank(slice: &mut [u8]) {
    for b in slice {
        if !matches!(*b, b'\r' | b'\n') {
            *b = b' '
        }
    }
}

fn literal(bytes: &mut [u8], start: usize, prefix: usize) -> usize {
    let quote = bytes[start];
    let triple = bytes[start..].starts_with(b"\"\"\"");
    let width = if triple { 3 } else { 1 };
    let mut i = start + width;
    while i < bytes.len() {
        if !triple && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote && (!triple || bytes[i..].starts_with(b"\"\"\"")) {
            return i + width;
        }
        if prefix >= 2 && bytes[i] == b'$' {
            let from = i;
            while bytes.get(i) == Some(&b'$') {
                i += 1
            }
            let end = i - usize::from(i - from >= prefix);
            blank(&mut bytes[from..end]);
        } else {
            i += 1
        }
    }
    i
}

pub(super) fn adapt(parser: &mut Parser, t: &mut Text) -> Option<Tree> {
    let src = &t.source;
    // Recovery is attempted only for files with a parse error.
    let mut when = false;
    let mut bytes = src.as_bytes().to_vec();
    let mut features = vec![];
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let b = bytes[i];
        i += 1;
        match b {
            b'"' | b'\'' | b'\x60' => i = literal(&mut bytes, start, 0),
            b'/' if bytes.get(i) == Some(&b'/') => {
                i += bytes[i..].iter().take_while(|&&v| v != b'\n').count()
            }
            b'/' if bytes.get(i) == Some(&b'*') => {
                let mut n = 1;
                i += 1;
                while n > 0 && i + 1 < bytes.len() {
                    if bytes[i..].starts_with(b"/*") {
                        n += 1;
                        i += 2
                    } else if bytes[i..].starts_with(b"*/") {
                        n -= 1;
                        i += 2
                    } else {
                        i += 1
                    }
                }
            }
            b'$' if bytes.get(i) == Some(&b'$') => {
                while bytes.get(i) == Some(&b'$') {
                    i += 1
                }
                if bytes.get(i) != Some(&b'"') {
                    continue;
                }
                features.push((Feature::Dollars, Token::new(start, i)));
                blank(&mut bytes[start..i]);
                i = literal(&mut bytes, i, i - start);
            }
            b'[' if bytes.get(i) == Some(&b']') && src[..start].trim_end().ends_with('=') => {
                bytes[start..i + 1].copy_from_slice(b"0 ");
                features.push((Feature::Layout, Token::new(start, i + 1)));
            }
            b'-' if when
                && src[..start].rsplit('\n').next()?.trim().is_empty()
                && src[i..].lines().next().is_some_and(|s| s.contains("->")) =>
            {
                bytes[start] = b' ';
                features.push((Feature::Layout, Token::new(start, i)));
            }
            b'c' | b'i' | b'f' | b's' | b'w' if !src[..start].ends_with(ident) => {
                let word = src[start..].split(|c| !ident(c)).next()?;
                let tail = src[start + word.len()..].trim_start();
                let next = src.len() - tail.len();
                match word {
                    "when" => when = true,
                    "suspend"
                        if tail.starts_with('(')
                            && (src[..start].trim_end().ends_with('>')
                                || src[..start].trim_end().ends_with("fun")) =>
                    {
                        bytes[start] = b'_';
                        features.push((Feature::Layout, Token::new(start, start + word.len())));
                    }
                    "constructor" if tail.starts_with('(') => {
                        let mut before = src[..start].trim_end();
                        for _ in 0..6 {
                            let end = before.len();
                            if let Some(at) = before.rfind('@')
                                && before[at..].lines().count() == 1
                                && (before[at + 1..].chars().all(ident) || before.ends_with(')'))
                            {
                                blank(&mut bytes[at..end]);
                                features.push((Feature::Layout, Token::new(at, end)));
                                before = before[..at].trim_end();
                                continue;
                            }
                            let name = before.rsplit(|c| !ident(c)).next()?;
                            let at = end - name.len();
                            match name {
                                "actual" | "inline" => {
                                    blank(&mut bytes[at..end]);
                                    features.push((Feature::Layout, Token::new(at, end)));
                                }
                                "public" | "internal" | "private" | "protected" => (),
                                _ => break,
                            }
                            before = before[..at].trim_end();
                        }
                    }
                    "context" if tail.starts_with('(') => {
                        let mut depth = 0;
                        let end = tail.char_indices().find_map(|(j, c)| {
                            match c {
                                '(' => depth += 1,
                                ')' => depth -= 1,
                                _ => (),
                            }
                            (depth == 0).then_some(next + j)
                        })?;
                        if src[..start].trim_end().ends_with(':')
                            && src[end + 1..].trim_start().starts_with('(')
                        {
                            bytes[start..start + 7].copy_from_slice(b"suspend");
                            blank(&mut bytes[next..end + 1]);
                        } else if src[next..end].contains(':')
                            && !src[end + 1..].trim_start().starts_with([':', '=', '{'])
                        {
                            bytes[start] = b'@';
                            blank(&mut bytes[next + 1..end]);
                        } else {
                            continue;
                        }
                        i = end + 1;
                        features.push((Feature::Context, Token::new(start, i)));
                    }
                    "if" => {
                        let line = src[..start].rsplit('\n').next()?.trim();
                        if line.is_empty()
                            || line.contains("->")
                            || !tail.lines().next()?.contains("->")
                            || !when
                        {
                            continue;
                        }
                        bytes[start..start + 2].copy_from_slice(b", ");
                        features.push((Feature::Guard, Token::new(start, start + 2)));
                    }
                    "field" if tail.starts_with(':') => {
                        let Some(eq) = tail.lines().next()?.find('=') else {
                            continue;
                        };
                        let prefix = src[..start].trim_end().rsplit('\n').next()?;
                        if !prefix.contains("val ") && !prefix.contains("var ") {
                            continue;
                        }
                        i = next + eq;
                        blank(&mut bytes[start..i]);
                        features.push((Feature::Field, Token::new(start, i)));
                    }
                    _ => (),
                }
            }
            _ => (),
        }
        if features.len() > 512 {
            return None;
        }
    }
    if features.is_empty() {
        return None;
    }
    let code = std::str::from_utf8(&bytes).ok()?;
    let tree = parser.parse(code, None)?;
    let tree = if tree.root_node().has_error() {
        kotlin_semis(parser, code)?
    } else {
        tree
    };
    features.sort_by_key(|(_, s)| s.start());
    t.kotlin = features;
    Some(tree)
}

impl Text {
    pub(super) fn restore(&mut self) {
        for &(feature, span) in self.kotlin.iter().rev() {
            if feature == Feature::Dollars {
                continue;
            }
            let a = self.index(span.start());
            let b = self.index(span.end());
            let mut chars = self.source[span.bytes()].char_indices().peekable();
            let tokens = std::iter::from_fn(|| {
                let (i, c) = chars.find(|(_, c)| !c.is_whitespace())?;
                if ident(c) {
                    while chars.peek().is_some_and(|(_, c)| ident(*c)) {
                        chars.next();
                    }
                }
                let end = chars.peek().map_or(span.end(), |(j, _)| span.start() + j);
                Some(Token::new(span.start() + i, end))
            });
            self.tokens.splice(a..b, tokens);
        }
    }
}
