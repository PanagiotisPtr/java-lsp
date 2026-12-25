//! Use the annotations from this target's platform (including ct.sym).
//! The same API may be preview, final or absent in another release.
use super::*;
use crate::binary::{BinaryClass, descriptor};

impl World {
    pub(in crate::analysis) fn preview_enabled(&self, uri: &str) -> bool {
        self.target(uri).map_or(self.preview, |t| {
            t.set.preview || t.build().is_none() && self.preview
        })
    }
}

impl Libraries {
    pub(super) fn preview_members(&self, name: &str) -> Option<Arc<BinaryClass>> {
        if self.release >= 12 && self.flags(name)?.contains(Flags::MAY_HAVE_PREVIEW) {
            self.declared(name)
        } else {
            None
        }
    }
}
impl BinaryClass {
    pub(super) fn preview_only(&self, name: &str) -> bool {
        let mut found = false;
        for m in self.members.iter().filter(|m| m.name == name) {
            if !m.flags.contains(Flags::PREVIEW) {
                return false;
            }
            found = true;
        }
        found
    }
}

impl View {
    pub(in crate::analysis) fn preview_diagnostics(
        &self,
        w: &World,
        f: &File,
        out: &mut Vec<Value>,
    ) {
        let (Some(unit), Some(sema)) = (self.db.unit(self.id), self.db.unit_sema(self.id)) else {
            return;
        };
        let libs = w.libraries(f);
        let t = &f.text;
        let mut emitted = HashSet::new();
        let mut report = |i: usize, name: &str| {
            if out.len() < 100 && i < t.tokens.len() && emitted.insert(i) {
                out.push(json!({"range":t.range(i),"code":"java.preview","severity":1,"source":"java-lsp",
                    "message": format!("{name} is a preview API in Java {}. Enable preview features to use it.",libs.release)}))
            }
        };
        let mut paths = HashMap::new();
        for &idx in &f.type_tokens {
            let i = idx as usize;
            if !t.word(i).starts_with(char::is_uppercase) {
                continue;
            }
            let start = f.name_start(i);
            let name = &t.source[t.tokens[start].start()..t.tokens[i].end()];
            let ty = paths
                .entry((f.owner(i).map(|c| c.token), name))
                .or_insert_with(|| {
                    let ty = self.type_name(f, start, i)?;
                    libs.flags(&ty)?.contains(Flags::PREVIEW).then_some(ty)
                });
            if let Some(ty) = ty
                && f.type_parameter(i).is_none()
                && self.definition(w, f, i).is_none()
            {
                report(i, ty)
            }
        }
        for e in &unit.arena.exprs {
            let range = e.span.range;
            let (owner, member, offset) = match sema.get_resolution(e.id) {
                Some(Resolution::Type(ty)) => (ty.as_str(), None, range.end),
                Some(Resolution::Method(m)) if m.name.as_str() != "<init>" => {
                    let ExprKind::MethodCall(mc) = e.kind else {
                        continue;
                    };
                    (
                        m.owner.as_str(),
                        Some((m.name.as_str(), m.descriptor.as_str())),
                        unit.arena.method_call(mc).name.span.range.end,
                    )
                }
                Some(Resolution::Field {
                    owner,
                    name,
                    descriptor,
                    ..
                }) => (
                    owner.as_str(),
                    Some((name.as_str(), descriptor.as_str())),
                    range.end,
                ),
                _ => {
                    let Some(m) = sema.method_ref_targets.get(&e.id) else {
                        continue;
                    };
                    (
                        m.owner.as_str(),
                        Some((m.method_name.as_str(), m.method_descriptor.as_str())),
                        range.end,
                    )
                }
            };
            if !owner.starts_with("java/")
                && !owner.starts_with("javax/")
                && !owner.starts_with("com/sun/")
                && !owner.starts_with("jdk/")
            {
                continue;
            }
            let owner = owner.replace('/', ".");
            let Some(class) = libs.preview_members(&owner) else {
                continue;
            };
            let Some(span) = self.original(offset.saturating_sub(1), offset) else {
                continue;
            };
            let i = t.index(span.start);
            if let Some((name, desc)) = member {
                if class.members.iter().any(|m| {
                    m.name == name
                        && m.flags.contains(Flags::PREVIEW)
                        && (m.field()
                            || descriptor(desc).is_some_and(|(params, _)| params == m.args))
                }) {
                    report(i, &format!("{owner}.{name}"))
                }
            } else if class.flags.contains(Flags::PREVIEW) {
                report(i, &owner)
            }
        }
    }
}
