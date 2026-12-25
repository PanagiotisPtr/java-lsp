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
                    && !after.starts_with('(')
                    && !inner.contains(char::is_whitespace)
                {
                    add(pos, inner);
                }
                rest = after;
            }
        }
        links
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

impl<'a> Resolver<'a> {
    pub(in crate::analysis) fn doc_link(
        &self,
        at: usize,
        offset: usize,
    ) -> Option<(Range<usize>, Vec<Entity<'a>>)> {
        let f = self.f;
        for link in Link::collect(f, at, f.doc_comment(at)?) {
            if !link.class.is_empty() && link.class.contains(&offset) {
                let name = &f.text.source[link.class.clone()];
                let entity = if let Some(var) = f.type_variable(at, name) {
                    self.at(var.token)?
                } else {
                    self.class(at, name)?
                };
                return Some((link.class, vec![entity]));
            }
            if let Some(name) = &link.member
                && name.contains(&offset)
            {
                return Some((name.clone(), link.members(self)?));
            }
        }
        None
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
