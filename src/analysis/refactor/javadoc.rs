//! Edit attached parameter tags only. Never search/replace prose by name.
use super::*;

impl Patch {
    pub(super) fn rename_tag(
        &mut self,
        f: &File,
        token: usize,
        new: &str,
    ) -> Result<(), &'static str> {
        if let Some((owner, _)) = f.parameter_tag(token) {
            for (target, range) in f.parameter_links(owner) {
                if target == token {
                    self.edit(f, range, new)?;
                }
            }
        }
        Ok(())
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
                self.edit(
                    f,
                    comment.start + tag.name.start..comment.start + tag.name.end,
                    name,
                )?;
                let item = self.take_tag(f, range.clone())?;
                slots.push(range);
                entries.push((rank, item));
            } else {
                self.take_tag(f, range.clone())?;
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
            self.put_tag(f, slot, text)?;
        }
        Ok(())
    }
}
