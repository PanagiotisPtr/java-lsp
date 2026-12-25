//! UTF-16 document coordinates, incremental parsing and compact token spans.
//! Only open documents retain a concrete syntax tree between revisions.
mod kotlin;
pub use kotlin::Feature;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ops::Range;
use tree_sitter::{InputEdit, Node, Parser, Point, Tree};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Java,
    Kotlin,
    Scala,
}
impl Lang {
    pub fn from_uri(uri: &str) -> Option<Self> {
        match uri.rsplit('.').next()? {
            "java" => Some(Self::Java),
            "kt" | "kts" => Some(Self::Kotlin),
            "scala" => Some(Self::Scala),
            _ => None,
        }
    }

    pub(crate) fn parse(self, source: &str, old: Option<&Tree>) -> Option<Tree> {
        let lang = match self {
            Self::Java => tree_sitter_java::LANGUAGE,
            Self::Kotlin => tree_sitter_kotlin_ng::LANGUAGE,
            Self::Scala => tree_sitter_scala::LANGUAGE,
        };
        let mut parser = Parser::new();
        parser.set_language(&lang.into()).ok()?;
        // Large generated libraries can take longer than one second
        // while background indexing is competing for CPU time.
        parser.set_timeout_micros(1_000_000 + 5 * source.len().min(1_000_000) as u64);
        let tree = parser.parse(source, old)?;
        if self == Self::Kotlin {
            let repair = if tree.root_node().has_error() {
                kotlin_semis(&mut parser, source)
            } else if source.contains('@')
                && (source.contains("class ") || source.contains("interface "))
            {
                // A bodyless class followed by an annotated declaration
                // can parse as an infix call with no syntax error.
                let root = tree.root_node();
                let mut prev = None;
                let mut terms = Vec::new();
                for n in root
                    .named_children(&mut root.walk())
                    .filter(|n| !n.kind().contains("comment"))
                {
                    if n.kind() == "annotated_expression" {
                        if let Some(stop) = prev.take() {
                            terms.push(stop)
                        }
                        // Multiple annotations can also cause a whole
                        // interface to parse as an infix call with a lambda.
                        let mut node = n;
                        while let Some(last) =
                            node.named_child(node.named_child_count().saturating_sub(1))
                        {
                            if last.kind() == "lambda_literal" {
                                let start = last.start_byte();
                                if source[n.start_byte()..start]
                                    .split_whitespace()
                                    .any(|w| matches!(w, "interface" | "class"))
                                {
                                    let mut p = last.start_position();
                                    p.column += 1;
                                    terms.push((start + 1, p));
                                }
                                break;
                            }
                            node = last;
                        }
                    }
                    prev = (n.kind() == "class_declaration"
                        && n.child_by_field_name("body").is_none())
                    .then(|| (n.end_byte(), n.end_position()));
                }
                kotlin_separate(&mut parser, source, terms)
            } else {
                None
            };
            if let Some(tree) = repair {
                return Some(tree);
            }
        }
        if self == Self::Scala
            && tree.root_node().has_error()
            && let Some(candidate) = scala_layout(&mut parser, source)
        {
            return Some(candidate);
        }
        Some(tree)
    }
}

// Some Scala 2 lambdas with a typed placeholder parse as ascriptions,
// and a leading '=' after a method result can be treated as a new statement.
// Retry only these two productions and retain the original token bytes.
fn scala_layout(parser: &mut Parser, source: &str) -> Option<Tree> {
    let mut code = source.as_bytes().to_vec();
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let trim = line.trim_start();
        if trim.starts_with("_:") && trim.contains("=>") {
            code[offset + line.len() - trim.len()] = b'x';
        }
        if trim.starts_with("= ")
            && offset > 0
            && source[..offset]
                .trim_end()
                .rsplit('\n')
                .next()?
                .contains("def ")
        {
            code[offset - 1] = b' ';
        }
        offset += line.len();
    }
    if code == source.as_bytes() {
        return None;
    }
    let tree = parser.parse(code, None)?;
    (!tree.root_node().has_error()).then_some(tree)
}

// Retry missing terminators before '}' on an erroneous parse.
fn kotlin_semis(parser: &mut Parser, source: &str) -> Option<Tree> {
    let mut terms = Vec::new();
    let mut base = 0;
    for (row, line) in source.split_inclusive('\n').enumerate() {
        let mut start = 0;
        for (column, _) in line.match_indices('}') {
            let before = &line[start..column];
            if !before.trim_end().ends_with([';', '{']) && (!before.trim().is_empty() || start != 0)
            {
                if terms.len() >= 512 {
                    return None;
                }
                terms.push((base + column, Point { row, column }));
            }
            start = column + 1;
        }
        base += line.len();
    }
    kotlin_separate(parser, source, terms)
}

// Undo virtual separators in reverse order to preserve editor positions.
fn kotlin_separate(parser: &mut Parser, source: &str, terms: Vec<(usize, Point)>) -> Option<Tree> {
    if terms.is_empty() || terms.len() > 512 {
        return None;
    }
    let mut code = String::with_capacity(source.len() + terms.len());
    let mut edits = Vec::with_capacity(terms.len());
    let (mut last, mut row, mut extra) = (0, 0, 0);
    for (byte, mut p) in terms {
        code.push_str(source.get(last..byte)?);
        if p.row != row {
            row = p.row;
            extra = 0
        }
        p.column += extra;
        extra += 1;
        let at = code.len();
        edits.push(InputEdit {
            start_byte: at,
            old_end_byte: at + 1,
            new_end_byte: at,
            start_position: p,
            old_end_position: Point {
                row,
                column: p.column + 1,
            },
            new_end_position: p,
        });
        code.push(';');
        last = byte;
    }
    code.push_str(source.get(last..)?);
    let mut tree = parser.parse(code, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    for edit in edits.iter().rev() {
        tree.edit(edit)
    }
    Some(tree)
}

pub fn identifier(name: &str, lang: Lang) -> bool {
    if !name.chars().next().is_some_and(ident_start) || !name.chars().all(ident) {
        return false;
    }
    let words = match lang {
        Lang::Java => {
            "abstract assert boolean break byte case catch char class const continue default do double else enum extends final finally float for goto if implements import instanceof int interface long native new package private protected public return short static strictfp super switch synchronized this throw throws transient try void volatile while true false null _"
        }
        Lang::Kotlin if name.contains('$') || name.chars().all(|c| c == '_') => return false,
        Lang::Kotlin => {
            "as break class continue do else false for fun if in interface is null object package return super this throw true try typealias typeof val var when while"
        }
        Lang::Scala => {
            "abstract case catch class def do else extends false final finally for forSome if implicit import lazy macro match new null object override package private protected return sealed super this throw trait try true type val var while with yield _"
        }
    };
    !words.split_whitespace().any(|x| x == name)
}

pub fn ident_start(c: char) -> bool {
    c == '_' || c == '$' || unicode_ident::is_xid_start(c)
}
pub fn ident(c: char) -> bool {
    ident_start(c) || unicode_ident::is_xid_continue(c)
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    start: u32,
    end: u32,
}
impl Token {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            start: start as u32,
            end: end as u32,
        }
    }
    pub fn start(self) -> usize {
        self.start as usize
    }
    pub fn end(self) -> usize {
        self.end as usize
    }
    pub fn bytes(self) -> Range<usize> {
        self.start()..self.end()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Text {
    pub lang: Lang,
    #[serde(skip)]
    pub source: String,
    starts: Vec<u32>,
    pub tokens: Vec<Token>,
    #[serde(skip)]
    pub tree: std::sync::OnceLock<Tree>,
    pub kotlin: Vec<(Feature, Token)>,
    pub comments: Vec<Token>,
    pub errors: Vec<(Token, String)>,
}
impl Text {
    pub fn warm_tree(&self) {
        if self.kotlin.is_empty()
            && self.tree.get().is_none()
            && let Some(tree) = self.lang.parse(&self.source, None)
        {
            let _ = self.tree.set(tree);
        }
    }
    pub fn timed_out(&self) -> bool {
        self.tokens.is_empty()
            && self
                .errors
                .first()
                .is_some_and(|(_, s)| s == "Parsing timed out")
    }
    pub fn new(source: String, lang: Lang) -> Self {
        Self::scan(source, lang, None)
    }
    fn scan(source: String, lang: Lang, old: Option<&Tree>) -> Self {
        let starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| (i + 1) as u32))
            .collect();
        Self {
            lang,
            source,
            starts,
            tokens: vec![],
            tree: Default::default(),
            kotlin: vec![],
            comments: vec![],
            errors: vec![],
        }
        .parse(old)
    }
    fn parse(mut self, old: Option<&Tree>) -> Self {
        if let Some(mut tree) = self.lang.parse(&self.source, old) {
            if self.lang == Lang::Kotlin && tree.root_node().has_error() {
                let mut parser = Parser::new();
                parser.set_timeout_micros(1_000_000);
                if parser
                    .set_language(&tree_sitter_kotlin_ng::LANGUAGE.into())
                    .is_ok()
                    && let Some(candidate) = kotlin::adapt(&mut parser, &mut self)
                {
                    tree = candidate;
                }
            }
            self.tokens.reserve(self.source.len() / 5);
            self.leaves(tree.root_node());
            self.restore();
            let _ = self.tree.set(tree);
        } else {
            self.errors
                .push((Token::new(0, 0), "Parsing timed out".into()));
        }
        self
    }
    fn leaves(&mut self, root: Node<'_>) {
        let mut cursor = root.walk();
        loop {
            let n = cursor.node();
            let kind = n.kind();
            let span = Token::new(n.start_byte(), n.end_byte());
            if n.is_missing() || n.is_error() {
                let empty_array = self.lang == Lang::Kotlin
                    && n.is_missing()
                    && n.parent().is_some_and(|p| {
                        p.kind() == "collection_literal"
                            && self.source[p.byte_range()]
                                .trim_matches(['[', ']'])
                                .trim()
                                .is_empty()
                    });
                if !empty_array && self.errors.len() < 64 {
                    let msg = if n.is_missing() {
                        format!("Expected {kind}")
                    } else {
                        "Unexpected syntax".into()
                    };
                    self.errors.push((span, msg));
                }
            }
            let literal = matches!(
                kind,
                "string"
                    | "string_literal"
                    | "multiline_string_literal"
                    | "character_literal"
                    | "char_literal"
            ) && (self.lang != Lang::Kotlin
                || !self.source[span.bytes()].contains('$'));
            if matches!(
                kind,
                "comment" | "line_comment" | "block_comment" | "multiline_comment"
            ) {
                self.comments.push(span);
            } else if !literal && cursor.goto_first_child() {
                continue;
            } else if kind == "string_content" {
                if self
                    .source
                    .get(span.start().saturating_sub(1)..span.start())
                    == Some("$")
                {
                    let word = &self.source[span.bytes()];
                    let size = word.len() - word.trim_start_matches(ident).len();
                    if size > 0 && !word.starts_with('$') {
                        self.tokens
                            .push(Token::new(span.start(), span.start() + size));
                    }
                }
            } else if !span.bytes().is_empty()
                && self
                    .source
                    .get(span.bytes())
                    .is_some_and(|s| !s.trim().is_empty())
            {
                self.tokens.push(span);
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return;
                }
                // Keep interpolation expressions navigable but give the
                // enclosing string its own last token for type inference.
                if self.lang == Lang::Scala && cursor.node().kind() == "interpolated_string" {
                    let end = cursor.node().end_byte();
                    if self.tokens.last().is_some_and(|tok| tok.end() < end)
                        && self.source.as_bytes().get(end - 1) == Some(&b'"')
                    {
                        self.tokens.push(Token::new(end - 1, end));
                    }
                }
                // The Scala grammar includes the spread marker in the
                // vararg range without giving it a leaf (both xs: _* and xs*).
                if self.lang == Lang::Scala
                    && cursor.node().kind() == "vararg"
                    && let Some(last) = self.tokens.last()
                {
                    let end = cursor.node().end_byte();
                    if let Some(suffix) = self.source.get(last.end()..end) {
                        let marker = suffix.trim_start();
                        if matches!(marker, "_*" | "*") {
                            if marker == "_*" {
                                self.tokens.push(Token::new(end - 2, end - 1));
                            }
                            self.tokens.push(Token::new(end - 1, end));
                        }
                    }
                }
            }
        }
    }
    pub fn changes(&self, edits: &[Value]) -> Option<Self> {
        if edits.is_empty() {
            return None;
        }
        let mut tree = if self.kotlin.is_empty()
            && self
                .tree
                .get()
                .is_some_and(|tree| tree.root_node().end_position().row == self.starts.len() - 1)
        {
            self.tree.get().cloned()
        } else {
            None
        };
        let mut doc = Self {
            lang: self.lang,
            source: self.source.clone(),
            starts: self.starts.clone(),
            tokens: vec![],
            tree: Default::default(),
            kotlin: vec![],
            comments: vec![],
            errors: vec![],
        };
        for change in edits {
            let text = change.get("text")?.as_str()?;
            if let Some(r) = change.get("range") {
                let start = doc.offset(&r["start"])?;
                let end = doc.offset(&r["end"])?;
                if start > end {
                    return None;
                }
                let a = doc.point(start);
                let b = doc.point(end);
                let delta = text.len() as i64 - (end - start) as i64;
                doc.source.replace_range(start..end, text);
                for at in &mut doc.starts[b.row + 1..] {
                    *at = (*at as i64 + delta) as u32;
                }
                doc.starts.splice(
                    a.row + 1..b.row + 1,
                    text.match_indices('\n')
                        .map(|(j, _)| (start + j + 1) as u32),
                );
                if let Some(tree) = &mut tree {
                    tree.edit(&InputEdit {
                        start_byte: start,
                        old_end_byte: end,
                        new_end_byte: start + text.len(),
                        start_position: a,
                        old_end_position: b,
                        new_end_position: doc.point(start + text.len()),
                    });
                }
            } else {
                tree = None;
                doc.source = text.to_owned();
                doc.starts = std::iter::once(0)
                    .chain(text.match_indices('\n').map(|(j, _)| j as u32 + 1))
                    .collect();
            }
        }
        Some(doc.parse(tree.as_ref()))
    }
    fn point(&self, offset: usize) -> Point {
        let row = self.row(offset);
        Point {
            row,
            column: offset - self.starts[row] as usize,
        }
    }
    pub fn offset(&self, p: &Value) -> Option<usize> {
        let i = usize::try_from(p["line"].as_u64()?).ok()?;
        let mut units = usize::try_from(p["character"].as_u64()?).ok()?;
        let start = *self.starts.get(i)? as usize;
        let end = self
            .starts
            .get(i + 1)
            .map_or(self.source.len(), |x| *x as usize);
        let line = self.source[start..end].trim_end_matches(['\n', '\r']);
        for (j, c) in line.char_indices() {
            if units == 0 {
                return Some(start + j);
            }
            units = units.checked_sub(c.len_utf16())?;
        }
        (units == 0).then_some(start + line.len())
    }
    pub fn line_start(&self, row: usize) -> usize {
        self.starts
            .get(row)
            .map_or(self.source.len(), |x| *x as usize)
    }
    pub fn row(&self, offset: usize) -> usize {
        self.starts.partition_point(|&x| x as usize <= offset) - 1
    }
    pub fn pos(&self, offset: usize) -> Value {
        let i = self.row(offset);
        json!({"line":i,"character":self.source[self.starts[i] as usize..offset].encode_utf16().count()})
    }
    pub fn span(&self, bytes: Range<usize>) -> Value {
        json!({"start":self.pos(bytes.start),"end":self.pos(bytes.end)})
    }
    pub fn range(&self, i: usize) -> Value {
        self.span(self.tokens[i].bytes())
    }
    pub fn word(&self, i: usize) -> &str {
        self.tokens.get(i).map_or("", |t| &self.source[t.bytes()])
    }
    // Keep the original token (including quotes) for ranges and grammar
    // tests. Escapes in JVM identifiers aren't part of the member name.
    pub fn name(&self, i: usize) -> &str {
        let raw = self.word(i);
        raw.strip_prefix('\x60')
            .and_then(|s| s.strip_suffix('\x60'))
            .unwrap_or(raw)
    }
    pub fn index(&self, byte: usize) -> usize {
        self.tokens.partition_point(|t| t.end() <= byte)
    }
    pub fn at(&self, offset: usize) -> Option<usize> {
        let i = self.tokens.partition_point(|t| t.end() < offset);
        let t = self.tokens.get(i)?;
        if t.end() == offset
            && self.tokens.get(i + 1).is_some_and(|t| t.start() == offset)
            && (self.lang == Lang::Kotlin
                && matches!(
                    self.word(i + 1),
                    ".." | "..<" | "[" | "+" | "-" | "*" | "/" | "%"
                )
                || self.lang == Lang::Scala
                    && self.word(i + 1).starts_with([
                        '!', '#', '%', '&', '*', '+', '-', '/', ':', '<', '=', '>', '?', '@', '^',
                        '|', '~', '\\',
                    ])
                || self
                    .name(i + 1)
                    .chars()
                    .next()
                    .is_some_and(|c| ident_start(c) || c == '"'))
        {
            return Some(i + 1);
        }
        (t.start() <= offset).then_some(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_edits_and_reuse() {
        let t = Text::new("😀α\r\none\nlast".into(), Lang::Java);
        assert!(t.offset(&json!({"line":0,"character":1})).is_none());
        let e = t.changes(&[
            json!({"range":t.range(1),"text":"/*\ntwo"}),
            json!({"range":{"line":1,"character":3},"text":"*/"}),
        ]);
        assert!(e.is_none());
        let e=t.changes(&[json!({"range":t.range(1),"text":"/*\ntwo"}),json!({"range":{"start":{"line":1,"character":3},"end":{"line":1,"character":3}},"text":"*/"})]).unwrap();
        assert_eq!(e.source, "😀/*\ntwo*/\r\none\nlast");
        assert_eq!(e.word(1), "one");
        let cold = Text::new(e.source.clone(), Lang::Java);
        assert_eq!(cold.tokens, e.tokens);
        assert_eq!(cold.starts, e.starts);
        let t = Text::new(
            "class A { String x = \"😀\"; }\nclass B {}".into(),
            Lang::Java,
        );
        let e = t
            .changes(&[json!({"range":t.range(4),"text":"newWord"})])
            .unwrap();
        assert_eq!(e.word(4), "newWord");
        assert_eq!(t.word(4), "x");
        assert_eq!(
            e.tree
                .get()
                .unwrap()
                .root_node()
                .named_child(1)
                .unwrap()
                .id(),
            t.tree
                .get()
                .unwrap()
                .root_node()
                .named_child(1)
                .unwrap()
                .id()
        );
    }
    #[test]
    fn scala_continuation_and_placeholder() {
        for source in [
            "class C {\n def run(x: Int): Unit\n   = while (x > 0) {}\n}",
            "object C { def run = consume({\n _: Any => 0\n}) }",
        ] {
            let t = Text::new(source.into(), Lang::Scala);
            assert!(t.errors.is_empty(), "{:?}", t.errors);
            for (at, ch) in source.char_indices().filter(|(_, c)| !c.is_whitespace()) {
                assert!(
                    t.tokens.iter().any(|token| token.bytes().contains(&at)),
                    "missing {ch}"
                );
            }
            let at = source.find("run").unwrap();
            let edited = t
                .changes(&[json!({"text":"test","range":t.span(at..at+3)})])
                .unwrap();
            assert!(edited.errors.is_empty());
            assert_eq!(
                edited.tokens,
                Text::new(edited.source.clone(), Lang::Scala).tokens
            );
        }
    }
    #[test]
    fn kotlin_recovery_preserves_spans() {
        for code in [
            "annotation class Example(vararg val a: Int = [])",
            "annotation class Attr(val a: IntArray = [], val b: Array<String> = [])",
            "class A @PublishedApi internal constructor(internal val data: Int)",
            "actual class A internal actual constructor(val n: Int)",
            "fun <R> suspend(noinline block: suspend () -> R): suspend () -> R = block",
            "fun <A, R> context(a:A, block: context(A) () -> R): R = block(a)",
            "fun sign(n:Int) = when(n) {\n -x -> 1\n -x + 1 -> 2\n else -> 0\n}",
            "class A { fun value() = 1 }\nclass B{val name=\"x\"}",
            "fun x(){ class A { @Async fun task():Unit? = null }\n print(A()) }",
        ] {
            let t = Text::new(code.into(), Lang::Kotlin);
            assert!(t.errors.is_empty(), "{code} {:?}", t.errors);
            assert_eq!(t.tokens.last().unwrap().end(), code.len());
            assert!(t.tokens.iter().all(|s| !code[s.bytes()].is_empty()));
        }
    }
}

#[test]
fn incremental_declarations_agree_with_full_reparse() {
    // Delete and restore every character, including a supplementary code point
    // and delimiters that alter the meaning of the following lines.
    for (lang, code) in [
        (
            Lang::Java,
            "package p;\nclass App<T> { String f(T v){ /*😀*/ return v.toString(); } }\n",
        ),
        (
            Lang::Kotlin,
            "package p\nclass A { fun value() = 1 }\nfun use(a:A) = a.value()\n",
        ),
        (
            Lang::Kotlin,
            r#"package p
context(λ: String)
fun language(x: Any): String = when (x) {
    is String if x.length > 1 -> $$"😀 $x $$λ"
    else -> "?"
}
"#,
        ),
        (
            Lang::Scala,
            "package p\ncase class A(x:Int) {def print() = s\"$x\"}\n",
        ),
    ] {
        let text = Text::new(code.into(), lang);
        for (start, c) in code.char_indices() {
            let end = start + c.len_utf8();
            let changed = text
                .changes(&[json!({"text":"","range":text.span(start..end)})])
                .unwrap();
            let cold = Text::new(changed.source.clone(), lang);
            assert_eq!(cold.tokens, changed.tokens, "{:?} at {start}", lang);
            let restored = changed
                .changes(&[json!({"text":c.to_string(),"range":changed.span(start..start)})])
                .unwrap();
            assert_eq!(restored.tokens, text.tokens, "{:?} at {start}", lang);
            assert_eq!(restored.starts, text.starts);
            assert!(restored.errors.is_empty(), "{:?} at {start}", lang);
        }
    }
}

#[test]
fn scala_spread_spans_are_not_dropped() {
    let source = "class Probe { def f = select(fields.map(key): _*, rest*) }";
    let t = Text::new(source.into(), Lang::Scala);
    let joined = t
        .tokens
        .iter()
        .map(|s| &t.source[s.bytes()])
        .collect::<String>();
    assert_eq!(joined, source.replace(' ', ""));
    let first = source.find('*').unwrap();
    assert_eq!(t.word(t.index(first)), "*");
}
