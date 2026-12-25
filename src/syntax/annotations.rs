//! Match annotation types through explicit imports and wildcard packages.
//! A similarly named application annotation must not enable framework behavior.
use super::*;

impl File {
    pub fn annotated(&self, header: Range<usize>, qualified: &str) -> Option<usize> {
        let t = &self.text;
        let (package, name) = qualified.rsplit_once('.')?;
        for i in header.clone() {
            if t.word(i) != "@" {
                continue;
            }
            let start = i + 1;
            let mut last = start;
            while last < header.end && t.word(last + 1) == "." {
                last += 2
            }
            if last >= header.end {
                continue;
            }
            if last > start {
                if (start..=last)
                    .step_by(2)
                    .map(|p| t.word(p))
                    .eq(qualified.split('.'))
                {
                    return Some(last);
                }
                continue;
            }
            let used = t.word(last);
            if let Some(imp) = self
                .imports
                .iter()
                .find(|imp| self.import_name(imp) == used)
            {
                if imp.path == qualified {
                    return Some(last);
                }
                continue;
            }
            if used == name
                && !self
                    .classes
                    .iter()
                    .any(|c| simple(&c.name) == name && c.name != qualified)
                && (self.pkg == package
                    || self
                        .imports
                        .iter()
                        .any(|imp| imp.path.strip_suffix(".*") == Some(package)))
            {
                return Some(last);
            }
        }
        None
    }
    pub fn annotation_arg(&self, at: usize, key: &str) -> Option<Range<usize>> {
        let t = &self.text;
        if t.word(at + 1) != "(" {
            return None;
        }
        self.arguments(at + 1, false)?.into_iter().find_map(|r| {
            if r.len() >= 3 && t.word(r.start + 1) == "=" {
                (t.word(r.start) == key).then_some(r.start + 2..r.end)
            } else {
                (key == "value" && !r.is_empty()).then_some(r)
            }
        })
    }
    pub fn attribute(&self, at: usize, key: &str) -> Option<&str> {
        let r = self.annotation_arg(at, key)?;
        let word = self.text.word(r.end - 1);
        Some(
            word.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(word),
        )
    }
}

impl Flags {
    /// An inner JSpecify declaration overrides the enclosing default.
    pub fn scoped(self, mut outer: Self) -> Self {
        if self.intersects(Self::JSPECIFY) {
            outer.remove(Self::JSPECIFY)
        }
        self | (outer & Self::NULL_SCOPE)
    }
    pub fn non_null_api(self) -> bool {
        self.intersects(Self::NON_NULL_API | Self::NULL_MARKED)
    }
    pub fn non_null_field(self) -> bool {
        self.intersects(Self::NON_NULL_FIELDS | Self::NULL_MARKED)
    }
}
impl File {
    pub fn null_scope(&self, header: Range<usize>) -> Flags {
        let mut flags = Flags::empty();
        for (name, flag) in [
            ("org.jspecify.annotations.NullMarked", Flags::NULL_MARKED),
            (
                "org.jspecify.annotations.NullUnmarked",
                Flags::NULL_UNMARKED,
            ),
            ("org.springframework.lang.NonNullApi", Flags::NON_NULL_API),
            (
                "org.springframework.lang.NonNullFields",
                Flags::NON_NULL_FIELDS,
            ),
        ] {
            if self.annotated(header.clone(), name).is_some() {
                flags |= flag
            }
        }
        flags
    }

    pub(super) fn mark_scopes(&mut self) {
        if self.text.lang != Lang::Java
            || !self.text.source.contains("NullMarked")
                && !self.text.source.contains("NullUnmarked")
        {
            return;
        }
        let scopes = self
            .classes
            .iter()
            .map(|c| {
                (
                    &c.body,
                    self.null_scope(c.span.start..c.token) & Flags::JSPECIFY,
                )
            })
            .filter(|(_, scope)| !scope.is_empty())
            .collect::<Vec<_>>();
        for i in 0..self.methods.len() {
            let m = &self.methods[i];
            let outer = scopes
                .iter()
                .filter(|(r, _)| r.contains(&m.token))
                .min_by_key(|(r, _)| r.len())
                .map_or(Flags::empty(), |(_, s)| *s);
            let flags = (self.null_scope(m.span.start..m.token) & Flags::JSPECIFY).scoped(outer);
            self.methods[i].flags |= flags;
        }
    }
}
