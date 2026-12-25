//! Java method references have a target signature, not just a result type.
use super::*;
use calls::Argument;

impl Expected<'_> {
    fn returns(&self, ty: &str) -> bool {
        if self.goal.ty == "void" {
            return true;
        }
        if ty == "void" {
            return false;
        }
        if let Some((key, bounds)) = self.goal.bounds.iter().find(|(k, _)| *k == self.goal.ty) {
            let env = types::Substitutions::from([(key.clone(), types::boxed(ty).into())]);
            return bounds.iter().all(|b| {
                self.world
                    .conversion(self.file, ty, &types::replace(b, &env))
                    .is_some()
            });
        }
        self.world
            .conversion(self.file, ty, &self.goal.ty)
            .is_some_and(|cost| cost < 40)
    }

    fn permits(&self, member: &Member) -> bool {
        member.m.throws.iter().all(|exception| {
            let ty = member.source.map_or_else(
                || exception.clone(),
                |src| {
                    self.world
                        .scoped_ty(src, member.m.token, &member.m.owner, exception)
                },
            );
            ["java.lang.RuntimeException", "java.lang.Error"]
                .into_iter()
                .chain(self.goal.throws.iter().map(String::as_str))
                .any(|allowed| self.world.conversion(self.file, &ty, allowed).is_some())
        })
    }
}

impl Resolver<'_> {
    pub(super) fn reference_site(&self, end: usize) -> Option<Site> {
        let t = &self.f.text;
        if t.word(end).ends_with(['>', ']']) {
            let bytes = t.tokens[end].bytes();
            let inner = t
                .tree
                .get()?
                .root_node()
                .named_descendant_for_byte_range(bytes.start, bytes.end)?;
            if let Some(ty) = java::expected::parents(inner).find(|p| {
                matches!(p.kind(), "generic_type" | "array_type") && p.end_byte() == bytes.end
            }) {
                return Some(Site::class(self.w.ty_at(
                    self.f,
                    end,
                    &t.source[ty.byte_range()],
                )));
            }
        }
        let mut site = self.end(end)?;
        site.ty = self.w.reference_type(self.f, end, site.ty);
        Some(site)
    }

    pub(super) fn reference_items(&self, end: usize, at: usize, prefix: &str, items: &mut Items) {
        let Some(site) = self.reference_site(end) else {
            return;
        };
        let goal = items.expected.as_ref();
        let args = goal
            .into_iter()
            .flat_map(|e| &e.goal.params)
            .map(|ty| Argument {
                ty: Some(ty.clone()),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let w = self.w;
        let f = self.f;
        if site.static_
            && let Some(q) = quality("new", prefix)
            && let Some(fits) = self.new_reference(at, &site, goal, &args)
        {
            items
                .rows
                .push(((!fits, q), json!({"label":"new","kind":4,"detail":site.ty})));
        }

        // For T::instanceMethod the first input supplies the receiver.
        // For a raw T, project that input onto T to recover its arguments.
        let receiver = args.first().and_then(|a| a.ty.as_deref());
        let projected = if site.static_ && !site.ty.contains('<') {
            receiver.and_then(|ty| w.supertype(f, ty, &site.ty))
        } else {
            None
        };
        let instance = Site::instance(projected.as_ref().unwrap_or(&site.ty));
        let mut groups = BTreeMap::<(String, bool), Vec<_>>::new();
        let mut members = self.on_site(at, &instance);
        self.witness_methods(at, &mut members);
        for m in members {
            let label = m.exposed(Lang::Java);
            if m.m.field()
                || quality(label, prefix).is_none()
                || m.m.static_() && (!site.static_ || site.ty.contains('<'))
                || m.m.flags.contains(Flags::PROTECTED)
                    && !matches!(f.text.word(end), "this" | "super")
                    && !f
                        .enclosing_sites(at)
                        .any(|(caller, _)| w.supertype(f, &site.ty, caller).is_some())
                    && m.m.package(m.source) != f.pkg
            {
                continue;
            }
            groups
                .entry((label.to_owned(), m.m.static_()))
                .or_default()
                .push(m);
        }
        let mut choices = BTreeMap::new();
        for ((label, static_), methods) in groups {
            let unbound = site.static_ && !static_;
            let detail = methods[0].display(Lang::Java);
            let fits = || {
                let target = goal?;
                let inputs = if unbound {
                    let receiver = receiver?;
                    if types::boxed(receiver) != receiver {
                        return None;
                    }
                    w.conversion(f, receiver, &site.ty)?;
                    args.get(1..)?
                } else {
                    &args
                };
                let selected = self.select(
                    methods,
                    inputs,
                    Some(if static_ { &site } else { &instance }),
                    &[],
                    at,
                )?;
                selected.issue.is_none().then(|| {
                    (
                        target.permits(&selected.member) && target.returns(&selected.result),
                        selected.member.display(Lang::Java),
                    )
                })
            };
            let (count, compatible, text) = choices.entry(label).or_insert((0, false, detail));
            if let Some((accepted, signature)) = fits() {
                *count += 1;
                *compatible = accepted;
                *text = signature;
            }
        }
        // If a static and an unbound instance overload both apply, the
        // method reference is ambiguous even if one has a better result.
        for (label, (count, compatible, detail)) in choices {
            let q = quality(&label, prefix).unwrap_or_default();
            items.rows.push((
                (count != 1 || !compatible, q),
                json!({"label":label,"kind":2,"detail":detail}),
            ));
        }
    }

    fn new_reference(
        &self,
        at: usize,
        site: &Site,
        goal: Option<&Expected>,
        args: &[Argument],
    ) -> Option<bool> {
        let w = self.w;
        let f = self.f;
        let name = types::base(&site.ty);
        if site.ty.ends_with("[]") {
            if f.java_witness(at) != at {
                return None;
            }
            return Some(
                goal.is_some_and(|g| g.returns(&site.ty))
                    && args.len() == 1
                    && w.conversion(f, args[0].ty.as_deref()?, "int").is_some(),
            );
        }
        let flags = w.class_flags_at(f, at, name)?;
        if flags.intersects(Flags::INTERFACE | Flags::ABSTRACT) {
            return None;
        }
        let (_, empty) = w.construction(f, at, name, flags)?;
        let Some(goal) = goal else { return Some(false) };
        if !goal.returns(&site.ty)
            && (site.ty.contains('<') || !goal.goal.ty.contains('<') || !goal.accepts(name))
        {
            return Some(false);
        }
        let mut constructors = w.members(f, at, site, false, true);
        constructors.retain(|m| w.constructor_access(f, at, m.source, &m.m, false));
        self.witness_methods(at, &mut constructors);
        if constructors.is_empty() {
            return Some(empty && args.is_empty());
        }
        Some(
            self.select(constructors, args, Some(site), &[], at)
                .is_some_and(|s| s.issue.is_none() && goal.permits(&s.member)),
        )
    }
}
