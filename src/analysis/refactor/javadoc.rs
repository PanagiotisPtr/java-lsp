//! Edit attached parameter tags only. Never search/replace prose by name.
use super::*;

impl Patch {
    pub(super) fn rename_tag(
        &mut self,
        f: &File,
        token: usize,
        new: &str,
    ) -> Result<(), &'static str> {
        let Some((owner, key)) = f.parameter_tag(token) else {
            return Ok(());
        };
        let ty = key.starts_with('<');
        let value = if ty {
            format!("<{new}>")
        } else {
            new.to_owned()
        };
        self.doc_parameters(f, owner, |name| (name == key).then_some(Some((0, &value))))
    }

    // Only the slots occupied by retained value parameters participate
    // in the reorder. Type parameters and other tags stay in place.
    pub(super) fn doc_parameters<'a>(
        &mut self,
        f: &File,
        token: usize,
        mapping: impl Fn(&str) -> Option<Option<(usize, &'a str)>>,
    ) -> Result<(), &'static str> {
        if f.text.lang != Lang::Java {
            return Ok(());
        }
        let Some(comment) = f.doc_comment(token) else {
            return Ok(());
        };
        let t = &f.text;
        let raw = &t.source[comment.clone()];
        let mut slots = vec![];
        let mut entries = vec![];
        for tag in documentation::parameters(raw) {
            let Some(dest) = mapping(&raw[tag.name.clone()]) else {
                continue;
            };
            let mut range = comment.start + tag.span.start..comment.start + tag.span.end;
            if let Some((rank, name)) = dest {
                let mut text = raw[tag.span.clone()].to_owned();
                text.replace_range(
                    tag.name.start - tag.span.start..tag.name.end - tag.span.start,
                    name,
                );
                slots.push(range);
                entries.push((rank, text));
            } else {
                // Remove the comment prefix and newline with a dropped tag
                // unless the opener or closing delimiter shares its line.
                let start = t.line_start(t.row(range.start));
                let stop = t.line_start(t.row(range.end) + 1);
                if matches!(t.source[start..range.start].trim(), "" | "*" | "///")
                    && t.source[range.end..stop].trim().is_empty()
                {
                    range = start..stop;
                }
                self.edit(f, range, "")?;
            }
        }
        entries.sort_by_key(|(rank, _)| *rank);
        for (slot, (_, text)) in slots.into_iter().zip(entries) {
            self.edit(f, slot, text)?;
        }
        Ok(())
    }
}
