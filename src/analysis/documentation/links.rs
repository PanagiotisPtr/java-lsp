//! Javadoc references use Java signatures. In particular, a class member
//! link is not a call and never permits widening or boxing to pick an overload.
use super::*;
use resolve::Entity;

struct Link {
    at: usize,
    class: Range<usize>,
    member: Option<Range<usize>>,
    params: Option<Range<usize>>,
}

impl Link {
    fn parse(at: usize, base: usize, input: &str) -> Option<Self> {
        let text = input.trim_start();
        let start = base + input.len() - text.len();
        let i = text.find(|c| !ident(c) && c != '.').unwrap_or(text.len());
        let class = start..start + i;
        let mut link = Self {
            at,
            class,
            member: None,
            params: None,
        };
        let Some(tail) = text[i..].strip_prefix('#') else {
            return (i > 0 && (text.len() == i || text[i..].starts_with(char::is_whitespace)))
                .then_some(link);
        };
        let end = tail.find(|c| !ident(c)).unwrap_or(tail.len());
        if end == 0 {
            return None;
        }
        let pos = start + i + 1;
        link.member = Some(pos..pos + end);
        if let Some(args) = tail[end..].strip_prefix('(') {
            let first = pos + end + 1;
            link.params = Some(first..first + args.find(')')?);
        } else if tail.len() != end && !tail[end..].starts_with(char::is_whitespace) {
            return None;
        }
        Some(link)
    }

    fn collect(f: &File, at: usize, doc: Range<usize>) -> Vec<Self> {
        let raw = &f.text.source[doc.clone()];
        let markdown = raw.starts_with("///");
        let mut links = vec![];
        let mut pending = false;
        for (off, line, prose) in markup(raw) {
            let base = doc.start + off;
            if pending {
                pending = false;
                if let Some(link) = Self::parse(at, base, line.split('}').next().unwrap()) {
                    links.push(link)
                }
            }
            let Some(start) = prose else { continue };
            let mut add = |pos: usize, text: &str| {
                if let Some(link) = Self::parse(at, base + pos, text) {
                    links.push(link)
                }
            };
            if let Some(("@see" | "@throws" | "@exception", body)) =
                line.split_once(char::is_whitespace)
            {
                add(line.len() - body.len(), body)
            }
            let mut rest = &line[start..];
            while let Some(i) = rest.find(['{', '[', '\x60']) {
                rest = &rest[i..];
                let end = match rest.as_bytes()[0] {
                    b'{' if rest.starts_with("{@") => '}',
                    b'[' if markdown => ']',
                    b'\x60' if markdown => '\x60',
                    _ => {
                        rest = &rest[1..];
                        continue;
                    }
                };
                let pos = line.len() - rest.len() + 1;
                let body = &rest[1..];
                let (inner, after) = body.split_once(end).unwrap_or((body, ""));
                if !body.contains(end) && matches!(inner, "@link" | "@linkplain" | "@value") {
                    pending = true;
                    break;
                }
                if end == '}'
                    && let Some(("@link" | "@linkplain" | "@value", text)) =
                        inner.split_once(char::is_whitespace)
                {
                    add(pos + inner.len() - text.len(), text)
                } else if end == ']'
                    && !after.starts_with(['(', '['])
                    && !inner.contains(char::is_whitespace)
                {
                    add(pos, inner);
                }
                rest = after;
            }
        }
        links
    }
    // The owner, member and parameter types are independently selectable.
    // Keep only identifier spans. A refactor must preserve package names,
    // type punctuation, optional parameter names and the author's link label.
    fn parts(&self, source: &str) -> Vec<Part> {
        let mut out = vec![];
        let mut class = |span: Range<usize>| {
            let mut start = span.start;
            for part in source[span.clone()].split('.') {
                let end = start + part.len();
                if start < end {
                    out.push(Part {
                        range: start..end,
                        prefix: Some(span.start),
                    });
                }
                start = end + 1;
            }
        };
        class(self.class.clone());
        if let Some(args) = &self.params {
            let mut at = args.start;
            for item in source[args.clone()].split(',') {
                let arg = item.trim_start();
                let start = at + item.len() - arg.len();
                let ty = arg
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches("...")
                    .trim_end_matches("[]");
                if !ty.is_empty() && ty.chars().all(|c| ident(c) || c == '.') {
                    class(start..start + ty.len());
                }
                at += item.len() + 1;
            }
        }
        if let Some(member) = &self.member {
            out.push(Part {
                range: member.clone(),
                prefix: None,
            });
        }
        out
    }

    fn resolve<'a>(&self, r: &Resolver<'a>, part: &Part) -> Option<Vec<Entity<'a>>> {
        let Some(start) = part.prefix else {
            return self.members(r);
        };
        let name = &r.f.text.source[start..part.range.end];
        let entity = if let Some(var) = r.f.type_variable(self.at, name) {
            r.at(var.token)?
        } else {
            r.class(self.at, name)?
        };
        Some(vec![entity])
    }

    fn members<'a>(&self, r: &Resolver<'a>) -> Option<Vec<Entity<'a>>> {
        let f = r.f;
        let s = &f.text.source;
        let name = &s[self.member.clone()?];
        let mut owners = f
            .classes
            .iter()
            .rev()
            .filter(|c| c.span.contains(&self.at))
            .map(|c| c.name.clone());
        let mut class = if self.class.is_empty() {
            owners.next()?
        } else {
            r.w.class_at(f, self.at, &s[self.class.clone()])?
        };
        let (site, ctor, mut members) = loop {
            let ctor = name == class.rsplit(['.', '$']).next()?;
            let site = Site::instance(class);
            let members =
                r.w.select_members(f, self.at, &site, false, ctor, (!ctor).then_some(name));
            if !self.class.is_empty() || !members.is_empty() {
                break (site, ctor, members);
            }
            class = owners.next()?
        };
        if let Some(range) = &self.params {
            let body = s[range.clone()].trim();
            let args = body
                .split(',')
                .filter(|_| !body.is_empty())
                .map(|value| {
                    let ty = value.split_whitespace().next()?.replace("...", "[]");
                    Some(types::erase(&r.w.ty_at(f, self.at, &ty)).replace('$', "."))
                })
                .collect::<Option<Vec<_>>>()?;
            members.retain(|member| {
                let m = &member.m;
                let params = m.signature().0;
                !m.field()
                    && params.len() == args.len()
                    && params
                        .iter()
                        .zip(&args)
                        .enumerate()
                        .all(|(i, (arg, expected))| {
                            let ty = member.source.map_or_else(
                                || arg.clone(),
                                |src| r.w.scoped_ty(src, m.token, &m.owner, arg),
                            );
                            types::erase(&ty).replace('$', ".") == *expected
                                || m.args.get(i).is_some_and(|erased| erased == expected)
                                || member.source.is_some_and(|src| {
                                    r.w.erased_parameter(src, m, arg).replace('$', ".") == *expected
                                })
                        })
            });
        }
        if self.params.is_none() && members.iter().any(|m| m.m.field()) {
            members.retain(|m| m.m.field());
        }
        Some(
            members
                .into_iter()
                .map(|m| {
                    let result = if ctor {
                        site.ty.clone()
                    } else {
                        m.m.signature().1.to_owned()
                    };
                    Entity::member(m, result)
                })
                .collect(),
        )
    }
}

impl File {
    fn java_docs(&self) -> impl Iterator<Item = (usize, Range<usize>)> {
        let mut skip = 0;
        self.text.comments.iter().filter_map(move |comment| {
            let start = comment.start();
            let raw = &self.text.source[comment.bytes()];
            if start < skip || !(raw.starts_with("///") || raw.starts_with("/**")) {
                return None;
            }
            let at = self.documented_at(start)?;
            let doc = self.doc_comment(at).filter(|d| d.start == start)?;
            skip = doc.end;
            Some((at, doc))
        })
    }
}

impl<'a> Resolver<'a> {
    // Only the leading component of a type can depend on an import.
    // Labels and prose never participate in Java name resolution.
    pub(in crate::analysis) fn doc_types(
        &self,
        mut visit: impl FnMut(usize, Range<usize>, Option<Entity<'a>>),
    ) {
        let f = self.f;
        for (at, doc) in f.java_docs() {
            for link in Link::collect(f, at, doc) {
                for part in link.parts(&f.text.source) {
                    if part.prefix == Some(part.range.start) {
                        let target = link.resolve(self, &part).and_then(|mut items| items.pop());
                        visit(at, part.range, target);
                    }
                }
            }
        }
    }

    pub(in crate::analysis) fn doc_link(
        &self,
        at: usize,
        offset: usize,
    ) -> Option<(Range<usize>, Vec<Entity<'a>>)> {
        let f = self.f;
        for link in Link::collect(f, at, f.doc_comment(at)?) {
            for part in link.parts(&f.text.source) {
                if part.range.contains(&offset)
                    && let Some(entities) = link.resolve(self, &part)
                {
                    return Some((part.range, entities));
                }
            }
            if link.class.contains(&offset) {
                // Starting on a package qualifier still opens the named type.
                let entity = self.class(at, &f.text.source[link.class.clone()])?;
                let leaf = f.text.source[link.class.clone()].rsplit('.').next()?;
                return Some((link.class.end - leaf.len()..link.class.end, vec![entity]));
            }
        }
        None
    }
}

struct Part {
    range: Range<usize>,
    prefix: Option<usize>,
}

pub(in crate::analysis) struct DocHit<'a> {
    pub file: &'a File,
    pub range: Range<usize>,
    pub key: Symbol,
    pub selected: bool,
    pub params: Option<Range<usize>>,
}

impl<'a> Search<'a> {
    pub(in crate::analysis) fn doc_hits(
        &self,
        keys: &BTreeSet<Symbol>,
        only: Option<&File>,
        exact: bool,
        watch: Option<&str>,
    ) -> Result<Vec<DocHit<'a>>, &'static str> {
        let symbol = if exact { Symbol::binding } else { Symbol::of };
        let mut names = std::collections::HashSet::new();
        for key in keys {
            if let Some((src, token)) = key.source(self.w)
                && src.vars.iter().any(|b| b.token == token)
                && src.declared_method(token).is_none()
            {
                continue;
            }
            key.names(self.w, Lang::Java, &mut names)
        }
        let mut hits = vec![];
        if names.is_empty() {
            return Ok(hits);
        }
        if let Some(new) = watch {
            names.insert(new.into());
        }
        for (uri, f) in &self.w.files {
            self.checkpoint()?;
            let t = &f.text;
            if t.lang != Lang::Java
                || t.comments.is_empty()
                || only.is_some_and(|doc| doc.uri != *uri)
                || crate::sources::is_library(uri)
                || !names.iter().any(|name| t.source.contains(name))
                || !keys.iter().any(|k| k.visible(self.w, f))
            {
                continue;
            }
            let r = Resolver::outline(self.w, f);
            for (at, doc) in f.java_docs() {
                if !names.iter().any(|n| t.source[doc.clone()].contains(n)) {
                    continue;
                }
                self.checkpoint()?;
                for link in Link::collect(f, at, doc) {
                    for part in link.parts(&t.source) {
                        if exact && part.prefix.is_some()
                            || !names.contains(&t.source[part.range.clone()])
                        {
                            continue;
                        }
                        if let Some(choices) = link.resolve(&r, &part)
                            && let [target] = choices.as_slice()
                            && let Some(key) = symbol(self.w, f, at, target)
                            && (keys.contains(&key) || watch == Some(&t.source[part.range.clone()]))
                        {
                            hits.push(DocHit {
                                selected: keys.contains(&key),
                                file: f,
                                range: part.range,
                                params: link.params.clone(),
                                key: Symbol::binding(self.w, f, at, target).unwrap_or(key),
                            });
                        }
                    }
                }
            }
        }
        Ok(hits)
    }
}

impl World {
    // When the author omitted a parameter list, present the possible
    // destinations without letting a rename choose one implicitly.
    pub(in crate::analysis) fn link_alternatives(
        &self,
        f: &File,
        method: &str,
        range: Range<usize>,
        choices: Vec<Entity>,
    ) -> Value {
        if choices.is_empty() {
            return Value::Null;
        }
        match method {
            "textDocument/definition" => {
                let mut out = vec![];
                for item in choices {
                    match item.location(self, f) {
                        Some(Value::Array(entries)) => out.extend(entries),
                        Some(location) => out.push(location),
                        None => (),
                    }
                }
                Value::Array(out)
            }
            "textDocument/hover" => {
                json!({"contents":{"kind":"plaintext","value":choices.iter().map(Entity::display).collect::<Vec<_>>().join("\n")},"range":f.text.span(range)})
            }
            _ => Value::Null,
        }
    }
}
