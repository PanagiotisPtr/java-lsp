//! Keep the old descriptor and delegate to an additional overload. Existing
//! references must still bind to their original declarations.
use super::*;
use extract::EditResult;

impl Search<'_> {
    pub(super) fn delegate_parameter(
        &self,
        f: &File,
        m: &Method,
        expr: Node<'_>,
        name: &str,
        ty: &str,
    ) -> EditResult<Value> {
        let t = &f.text;
        let ctor = m.flags.contains(Flags::CTOR);
        let fail = "Cannot verify a forwarding overload for this declaration";
        if m.flags.contains(Flags::VARARGS) {
            return Err("A second varargs overload can make existing calls ambiguous");
        }
        if !ctor
            && !m
                .flags
                .intersects(Flags::PRIVATE | Flags::STATIC | Flags::FINAL)
            && f.owner(m.token)
                .is_none_or(|c| !c.flags.contains(Flags::FINAL))
        {
            return Err("A subclass could intercept the forwarding call");
        }
        let decl = java::expected::parents(expr)
            .find(|n| matches!(n.kind(), "method_declaration" | "constructor_declaration"))
            .ok_or(fail)?;
        let start = decl.start_byte();
        let body = decl.child_by_field_name("body").ok_or(fail)?.start_byte();
        let header = start..body;
        if !header.contains(&t.tokens[m.token].start())
            || t.comments.iter().any(|c| header.contains(&c.start()))
            || (t.index(start)..t.index(body))
                .any(|i| matches!(t.word(i), "@" | "synchronized" | "native"))
        {
            return Err(fail);
        }
        let mut types = m.args.clone();
        types.push(ty.to_owned());
        self.check_overload(f, m, &m.name, &types)?;
        let open = m.token + 1;
        if t.word(open) != "("
            || m.params.iter().any(|p| p.implicit)
            || list(f, open, true)?.1.len() != m.params.len()
        {
            return Err(fail);
        }
        let close = t.tokens[f.pair(open).ok_or(fail)?].start();
        let mut args = (0..m.params.len())
            .map(|i| parameter(f, m, i))
            .collect::<Vec<_>>();
        args.push(&t.source[expr.byte_range()]);
        let method = if ctor { "this" } else { t.word(m.token) };
        let ret = if ctor || m.result == "void" {
            ""
        } else {
            "return "
        };
        let outer = indent(t, start);
        let nl = t.line_ending();
        let call = format!("{method}({});", args.join(", "));
        let single = t.row(body) == t.row(decl.end_byte());
        let prefix = if single {
            format!("{{ {ret}")
        } else {
            format!("{{{nl}{outer}    {ret}")
        };
        let mut insert = if single {
            format!("{prefix}{call} }}")
        } else {
            format!("{prefix}{call}{nl}{outer}}}")
        };
        if t.line_start(t.row(start)) + outer.len() == start {
            insert.push_str(&format!("{nl}{nl}{outer}"));
        } else {
            insert.push(' ');
        }
        let target = body + insert.len() + t.tokens[m.token].start() - start;
        insert.push_str(&t.source[start..close]);
        if !m.params.is_empty() {
            insert.push_str(", ");
        }
        insert.push_str(&format!("{ty} {name}"));
        insert.push_str(&t.source[close..body]);

        let mut patch = Patch::default();
        patch.watch.insert(m.name.clone());
        patch.constructors = ctor;
        let keys = BTreeSet::from([Symbol::Source(f.uri.clone(), m.token)]);
        for hit in self.doc_hits(&keys, None, true, None)? {
            patch.check_link(hit.file, hit.range.start, hit.key);
        }
        patch.edit(f, body..body, insert)?;
        patch.edit(f, expr.byte_range(), name)?;
        patch.validate(self, |after| {
            let next = &after.files[&f.uri];
            let at = next.text.index(body + prefix.len());
            let token = next.text.index(target);
            let resolved = Resolver::new(after, next)
                .at(at)
                .filter(|e| e.precise && e.issue.is_none())
                .and_then(|e| e.member)
                .and_then(|m| m.decl());
            if !resolved.is_some_and(|(file, i)| file.uri == f.uri && i == token) {
                return Err("The call would not select the new overload");
            }
            if !ctor {
                let overload = declared(next, token).ok_or(fail)?;
                let collision = "The overload would hide or override a related method";
                for ty in after.parents(next, &overload.owner) {
                    let parents = after.select_members(
                        next,
                        token,
                        &Site::instance(ty),
                        true,
                        false,
                        Some(&m.name),
                    );
                    if parents
                        .iter()
                        .any(|base| after.inherits_signature(next, overload, next, base))
                    {
                        return Err(collision);
                    }
                }
                let base = Member {
                    source: Some(next),
                    m: overload.clone(),
                };
                for file in after.files.values() {
                    self.checkpoint()?;
                    if file.text.source.contains(&m.name)
                        && file
                            .methods
                            .iter()
                            .any(|v| after.inherits_signature(file, v, next, &base))
                    {
                        return Err(collision);
                    }
                }
            }
            Ok(())
        })
    }
}
