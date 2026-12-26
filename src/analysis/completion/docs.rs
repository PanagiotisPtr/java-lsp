//! Resolve only the selected entry. Completion data identifies the open
//! snapshot and cursor. It never names a file to read from disk.
use super::*;

impl World {
    pub(in crate::analysis) fn resolve_completion(&self, item: &Value) -> Value {
        let mut result = item.clone();
        if let Some(doc) = self.completion_doc(item) {
            let kind = if self.completion_markdown {
                "markdown"
            } else {
                "plaintext"
            };
            result["documentation"] =
                json!({"kind":kind,"value":documentation::render(&doc,self.completion_markdown)});
        }
        result
    }

    pub(crate) fn completion_source(&self, item: &Value) -> Option<(&File, usize)> {
        if !item["documentation"].is_null() {
            return None;
        }
        let data = &item["data"]["javaLsp"];
        let f = self.files.get(data[0].as_str()?)?;
        if data[1] != f.ver? {
            return None;
        }
        let offset = usize::try_from(data[2].as_u64()?).ok()?;
        f.text
            .source
            .is_char_boundary(offset)
            .then_some((f, offset))
    }

    fn completion_doc(&self, item: &Value) -> Option<String> {
        let (f, offset) = self.completion_source(item)?;
        self.with_completion_view(f, offset, |w, f| w.item_doc(item, f, offset))?
    }

    fn item_doc(&self, item: &Value, f: &File, offset: usize) -> Option<String> {
        let t = &f.text;
        let before = t.source.get(..offset)?.trim_end_matches(ident);
        let at = t.index(before.len());
        let kind = item["kind"].as_u64()?;
        let detail = item["detail"].as_str()?;
        let label = item["label"].as_str()?;
        if label.len() > 512 || detail.len() > 16384 || !label.starts_with(ident) {
            return None;
        }
        if matches!(kind, 7 | 8 | 13) {
            let owner = self.absolute(f, detail)?;
            if simple(detail) != label {
                return None;
            }
            self.class_flags_at(f, at, &owner)?;
            return self.class_doc(f, &owner);
        }
        if kind == 20 {
            let owner = self.absolute(f, detail)?;
            self.class_flags_at(f, at, &owner)?;
            let m = self
                .select_members(f, at, &Site::class(owner), false, false, Some(label))
                .into_iter()
                .find(|m| m.m.flags.contains(Flags::ENUM))?;
            return self.member_doc(f, at, &m);
        }
        let resolver = Resolver::new(self, f);
        let mut members = vec![];
        let selection = f.java_witness(at);
        let previous = t.word(selection.wrapping_sub(1));
        if matches!(previous, "." | "::" | "?.") {
            let end = selection.checked_sub(2)?;
            let mut site = resolver.reference_site(end)?;
            if previous == "::" {
                if kind == 4 && site.static_ && label == "new" {
                    return self.class_doc(f, types::base(&site.ty));
                }
                site.static_ = false;
            }
            if detail.starts_with("stream().") {
                if let Some(elem) = site.ty.strip_suffix("[]") {
                    site = Site::instance(match elem {
                        "int" => "java.util.stream.IntStream".into(),
                        "long" => "java.util.stream.LongStream".into(),
                        "double" => "java.util.stream.DoubleStream".into(),
                        _ => format!("java.util.stream.Stream<{elem}>"),
                    });
                } else {
                    let stream = self
                        .select_members(f, at, &site, false, false, Some("stream"))
                        .into_iter()
                        .find(|m| m.m.signature().0.is_empty())?;
                    site = Site::instance(stream.m.signature().1);
                }
            }
            members = resolver.on_site(at, &site);
            resolver.witness_methods(at, &mut members);
        } else {
            for (name, static_) in f.enclosing_sites(at) {
                let mut site = Site::instance(name);
                site.static_ = static_;
                members.extend(self.select_members(f, at, &site, !static_, false, Some(label)));
            }
            for import in &f.imports {
                if import.static_
                    && let Some((owner, name)) = import.path.rsplit_once('.')
                    && (name == label || name == "*")
                {
                    members.extend(self.select_members(
                        f,
                        at,
                        &Site::class(owner),
                        false,
                        false,
                        Some(label),
                    ));
                }
            }
        }
        let mut candidates = members.iter().filter(|m| {
            if kind == 10 {
                return m.property(t.lang, false).as_deref() == Some(label);
            }
            m.m.field() == (kind == 5) && m.exposed(t.lang) == label
        });
        let detail = detail.strip_prefix("stream().").unwrap_or(detail);
        let chosen = if let Some((_, params)) = detail.split_once('(')
            && let Some((params, _)) = params.rsplit_once(") -> ")
        {
            let args = types::components(params);
            unique(candidates.filter(|m| {
                let declared = m.m.signature().0;
                declared.len() == args.len()
                    && declared.iter().zip(&args).all(|(param, expected)| {
                        if param == expected {
                            return true;
                        }
                        let ty = m.source.map_or_else(
                            || param.clone(),
                            |src| self.scoped_ty(src, m.m.token, &m.m.owner, param),
                        );
                        ty.replace('$', ".") == expected.replace('$', ".")
                    })
            }))?
        } else if matches!(kind, 5 | 10) {
            candidates.next()?
        } else {
            unique(candidates.filter(|m| m.display(t.lang) == detail))?
        };
        self.member_doc(f, at, chosen)
    }
}
