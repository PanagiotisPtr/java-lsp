//! Documentation, signature selection and type navigation.
use super::*;
use resolve::Entity;

impl File {
    fn documentation(&self, token: usize) -> Option<String> {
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

    pub(super) fn call_site(&self, offset: usize) -> Option<(usize, usize)> {
        let t = &self.text;
        let mut i = t.index(offset);
        let mut active = 0;
        let mut angles = 0_usize;
        while i > 0 {
            i -= 1;
            match t.word(i) {
                ")" | "]" | "}" => i = self.pair(i)?,
                ";" | "{" => return None,
                "," if angles == 0 => active += 1,
                ">" => angles += 1,
                "<" => angles = angles.saturating_sub(1),
                "(" => return Some((i, active)),
                _ => (),
            }
        }
        None
    }
}
impl Resolver<'_> {
    pub(super) fn hover(&self, i: usize, e: &Entity) -> Value {
        let f = self.f;
        let label = if let Some(param) = f.type_parameter(i) {
            param.label(f.text.lang)
        } else if e.member.is_none() && !e.site.static_ {
            self.java
                .as_ref()
                .and_then(|v| v.hover(f, i))
                .filter(|s| !s.contains("<error>"))
                .unwrap_or_else(|| e.display())
        } else {
            e.display()
        };
        let label = scala::label(f.text.lang, &label);
        let doc = if let Some((src, token)) = e.decl {
            src.documentation(token)
        } else {
            let method = e.member.as_ref().map(|m| &m.m);
            let owner = method.map_or_else(|| types::base(&e.site.ty), |m| m.owner.as_str());
            (method.is_some() || e.site.static_)
                .then(|| self.w.dependency_declaration(f, owner, method))
                .flatten()
                .and_then(|(src, token)| src.documentation(token))
        };
        let (kind, mut value) = if self.w.markdown {
            let fence = "\x60\x60\x60";
            let lang = match f.text.lang {
                Lang::Java => "java",
                Lang::Kotlin => "kotlin",
                Lang::Scala => "scala",
            };
            (
                "markdown",
                format!("{fence}{lang}\n{}\n{fence}", label.replace(fence, "")),
            )
        } else {
            ("plaintext", label.into_owned())
        };
        if let Some(doc) = doc {
            value.push_str("\n\n");
            // Comments may come from an untrusted dependency. Keep them literal.
            for c in doc.chars() {
                if self.w.markdown && "\\\x60*_<>&[]!#|".contains(c) {
                    value.push('\\')
                }
                value.push(c)
            }
        }
        json!({"contents":{"kind":kind,"value":value},"range":f.text.range(i)})
    }
}
impl World {
    pub(super) fn type_location(&self, f: &File, ty: &str) -> Option<Value> {
        let name = self.class_name(f, types::base(ty))?;
        if let Some((uri, src, token)) = self.source(f, &name) {
            Some(json!({"uri":uri,"range":src.text.range(token)}))
        } else {
            self.dependency_source(f, &name, None)
        }
    }

    pub(super) fn signature_help(&self, f: &File, offset: usize) -> Option<Value> {
        let (open, active) = f.call_site(offset)?;
        let r = Resolver::new(self, f);
        let (token, explicit) = r.call_token(open)?;
        if f.methods.iter().any(|m| m.token == token) {
            return None;
        }
        let mut methods = r.signatures(token);
        if methods.is_empty() {
            return None;
        }
        let current = r
            .at(token)
            .filter(|e| e.precise)
            .and_then(|e| e.member)
            .or_else(|| {
                let mut args = r.args(f.arguments(open, false).unwrap_or_default());
                if active > args.len() + 256 {
                    return None;
                }
                if args.len() <= active {
                    args.resize_with(active + 1, Default::default)
                }
                r.select(
                    methods.clone(),
                    &args,
                    r.receiver(token).as_ref(),
                    &explicit,
                    token,
                )
                .map(|c| c.member)
            });
        let index = current.as_ref().and_then(|m| {
            methods.iter().position(|x| {
                x.m.owner == m.m.owner
                    && x.m.name == m.m.name
                    && x.m.args == m.m.args
                    && x.m.token == m.m.token
            })
        });
        let choice = index
            .or_else(|| methods.iter().position(|m| m.m.args.len() > active))
            .unwrap_or(0);
        if let Some(m) = current
            && index.is_some()
            && m.m.generic.is_some()
            // The Java projection rewrites source spellings (Int to int,
            // for example). Only show those changes when they instantiate
            // a generic signature, so indexing cannot change plain labels.
            && (m.source.is_none() || f.text.lang == Lang::Java
                && (m.lang()==Lang::Java || !m.m.types.is_empty() || !self.parameters(f,&m.m.owner).is_empty()))
        {
            methods[choice] = m
        }
        let signatures: Vec<_> = methods
            .iter()
            .map(|item| {
                let m = &item.m;
                let (args, _) = m.signature();
                let params: Vec<_> = args
                    .iter()
                    .enumerate()
                    .skip(item.hidden(f.text.lang))
                    .map(|(i, ty)| {
                        let mut param = json!({"label":ty});
                        if let Some(name) = item.param_name(i) {
                            param["documentation"] = json!(name)
                        }
                        param
                    })
                    .collect();
                let mut info = json!({"label":item.display(f.text.lang),"parameters":params});
                if let Some(src) = item.source
                    && let Some(doc) = src.documentation(m.token)
                {
                    info["documentation"] = json!(doc)
                }
                info
            })
            .collect();
        let m = &methods[choice];
        let named = f.arguments(open, false).and_then(|ranges| {
            let arg = ranges.get(active)?;
            if f.text.lang == Lang::Java || f.text.word(arg.start + 1) != "=" {
                return None;
            }
            (0..m.m.args.len()).find(|&j| m.param_name(j) == Some(f.text.word(arg.start)))
        });
        let skip = m.hidden(f.text.lang);
        let selected = named
            .map(|i| i.saturating_sub(skip))
            .unwrap_or(active)
            .min(m.m.args.len().saturating_sub(skip + 1));
        Some(json!({"signatures":signatures,"activeSignature":choice,"activeParameter":selected}))
    }
}
