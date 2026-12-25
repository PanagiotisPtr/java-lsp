use super::*;

impl Repairs<'_> {
    pub(super) fn statics(&mut self, at: Node<'_>, message: &str, search: &Search) -> Option<()> {
        let w = self.w;
        let f = self.f;
        let t = &f.text;
        let field = message.contains("variable ");
        let (id, args) = if field && at.kind() == "identifier" {
            if at.parent()?.kind() == "field_access" {
                return None;
            }
            (at, vec![])
        } else if message.contains("method ") {
            let call = parents(at).find(|p| p.kind() == "method_invocation")?;
            if call.child_by_field_name("object").is_some()
                || call.child_by_field_name("type_arguments").is_some()
            {
                return None;
            }
            let site = call.child_by_field_name("arguments")?;
            (
                call.child_by_field_name("name")?,
                f.arguments(t.index(site.start_byte()), false)?,
            )
        } else {
            return None;
        };
        let name = &t.source[id.byte_range()];
        let i = t.index(id.start_byte());
        if !identifier(name, Lang::Java) {
            return None;
        }
        let mut owners = BTreeSet::new();
        for src in w.files.values() {
            search.checkpoint().ok()?;
            if !src.text.source.contains(name) || !w.visible(f, &src.uri) {
                continue;
            }
            for m in &src.methods {
                if m.static_()
                    && m.field() == field
                    && m.name == name
                    && w.accessible(f, i, Some(src), m)
                {
                    owners.insert((0, m.owner.as_str()));
                }
            }
        }
        let r = Resolver::new(w, f);
        let args = r.args(args);
        for owner in w.libraries(f).static_owners(field, name, search.cancel) {
            let rank = if f.imported_type(owner) {
                1
            } else if owner.starts_with("java.") {
                2
            } else {
                3
            };
            owners.insert((rank, owner));
        }
        let mut count = 0;
        for (_, owner) in owners {
            search.checkpoint().ok()?;
            if owner.starts_with("sun.")
                || owner.starts_with("jdk.internal.")
                || w.class_flags(f, owner).is_none()
            {
                continue;
            }
            let site = Site::class(owner);
            let mut candidates = w.select_members(f, i, &site, false, false, Some(name));
            candidates.retain(|m| m.m.static_() && m.m.field() == field && m.m.name == name);
            if candidates.is_empty()
                || !field
                    && !r
                        .select(candidates, &args, Some(&site), &[], i)
                        .is_some_and(|c| c.issue.is_none())
            {
                continue;
            }
            let path = owner.replace('$', ".");
            let target = format!("{path}.{name}");
            let label = if field {
                target.clone()
            } else {
                format!("{target}()")
            };
            if path.contains('.')
                && !f
                    .imports
                    .iter()
                    .any(|imp| imp.static_ && imp.path == target)
                && let Some(edit) = f.import_edits(&[&format!("static {target}")])
            {
                let mut patch = Patch::default();
                patch.lexical = true;
                patch.watch.insert(name.into());
                patch
                    .edit(f, t.bytes(&edit["range"])?, edit["newText"].as_str()?)
                    .ok()?;
                let kind = if field { "field" } else { "method" };
                self.fixes
                    .push((format!("Import static {kind} '{label}'"), patch));
            }
            let qualifier = self.source_type(f, &path);
            let kind = if field { "field" } else { "call" };
            let pos = id.start_byte();
            self.replace(
                &format!("Qualify static {kind} '{label}'"),
                pos..pos,
                format!("{qualifier}."),
            );
            count += 1;
            if count == 6 {
                break;
            }
        }
        Some(())
    }
}
