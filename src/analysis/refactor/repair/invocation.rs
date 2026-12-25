//! Repair a uniquely identified overload. Never reorder side effects or
//! remove their evaluation, even when the changed program would type-check.
use super::{conversion::ordinal, declarations::default_value, *};

impl Repairs<'_> {
    pub(super) fn invocation(&mut self, at: Node<'_>, search: &Search) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let call = parents(at).find(|p| p.kind() == "method_invocation")?;
        let i = t.index(call.child_by_field_name("name")?.start_byte());
        let target = unique(Resolver::new(self.w, f).signatures(i).into_iter())?;
        let m = &target.m;
        if m.flags
            .intersects(Flags::CTOR | Flags::FIELD | Flags::VARARGS)
            || m.name != t.word(i)
            || !m.types.is_empty()
        {
            return None;
        }
        let list = call.child_by_field_name("arguments")?;
        if t.comments
            .iter()
            .any(|c| list.byte_range().contains(&c.start()))
        {
            return None;
        }
        let args = arguments(list);
        let count = args.len();
        let size = m.args.len();
        if count.abs_diff(size) > 1 || count > 32 {
            return None;
        }
        let view = self.w.java(f).filter(|v| !v.partial)?;
        let actual = self.parameter_types(&view, list)?;
        let params = m
            .signature()
            .0
            .iter()
            .map(|ty| {
                target.source.map_or_else(
                    || ty.clone(),
                    |src| self.w.scoped_ty(src, m.token, &m.owner, ty),
                )
            })
            .collect::<Vec<_>>();
        let fits = |arg: usize, param: usize| {
            self.w
                .conversion(f, &actual[arg].0, &params[param])
                .is_some()
        };
        let pure = |n: usize| {
            signature::pure(
                f,
                &(t.index(args[n].start_byte())..t.index(args[n].end_byte() - 1) + 1),
            )
        };
        let broken = Some((f.uri.as_str(), i));
        let method = target
            .source
            .filter(|src| self.editable(src))
            .and_then(|src| Some((src, src.declared_method(m.token)?)));
        let name = &m.name;
        if count == size {
            let mismatch = (0..count).filter(|&j| !fits(j, j)).collect::<Vec<_>>();
            if let [a, b] = mismatch.as_slice()
                && pure(*a)
                && pure(*b)
                && fits(*a, *b)
                && fits(*b, *a)
            {
                let a = args[*a].byte_range();
                let b = args[*b].byte_range();
                let mut patch = Patch::default();
                patch.edit(f, a.clone(), &t.source[b.clone()]).ok()?;
                patch.edit(f, b, &t.source[a]).ok()?;
                self.fixes.push(("Permute arguments".into(), patch));
            }
        } else if count > size {
            if (0..size).all(|j| fits(j, j)) && pure(size) {
                let start = if size == 0 {
                    list.start_byte() + 1
                } else {
                    args[size - 1].end_byte()
                };
                let signature = m
                    .args
                    .iter()
                    .map(|arg| self.source_type(f, arg))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.replace(
                    &format!("Remove redundant arguments to call '{name}({signature})'"),
                    start..list.end_byte() - 1,
                    String::new(),
                );
            }
            if let Some((src, decl)) = method {
                for k in (0..count)
                    .rev()
                    .filter(|&k| (0..size).all(|j| fits(j + usize::from(j >= k), j)))
                    .take(4)
                {
                    let (ty, suggested) = &actual[k];
                    let label = (0..128)
                        .map(|j| {
                            if j == 0 {
                                suggested.clone()
                            } else {
                                format!("{suggested}{j}")
                            }
                        })
                        .find(|label| {
                            !decl.params.iter().any(|p| src.text.word(p.token) == label)
                        })?;
                    let param = self.source_type(src, ty);
                    if let Some(patch) = search.repair_parameters(
                        src,
                        decl,
                        broken,
                        k,
                        Some((&label, &param, default_value(ty))),
                    ) {
                        self.fixes.push((
                            format!(
                                "Add '{param}' as {} parameter to method '{name}'",
                                ordinal(k + 1)
                            ),
                            patch,
                        ));
                    }
                }
            }
        } else {
            // Fill the missing slot at the end when several positions
            // accept the same type. A separate signature fix may remove it.
            let k = (0..size)
                .rev()
                .find(|&k| (0..count).all(|j| fits(j, j + usize::from(j >= k))))?;
            let value = default_value(&params[k]);
            let (pos, arg) = if let Some(next) = args.get(k) {
                (next.start_byte(), format!("{value}, "))
            } else {
                (
                    list.end_byte() - 1,
                    format!("{}{value}", if count == 0 { "" } else { ", " }),
                )
            };
            self.replace(
                &format!("Add missing {} argument", ordinal(k + 1)),
                pos..pos,
                arg,
            );
            if let Some((src, decl)) = method
                && let Some(patch) = search.repair_parameters(src, decl, broken, k, None)
            {
                self.fixes.push((
                    format!("Remove {} parameter from method '{name}'", ordinal(k + 1)),
                    patch,
                ));
            }
        }
        Some(())
    }
}
