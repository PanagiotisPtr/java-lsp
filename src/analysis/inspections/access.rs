//! Track each field independently for each known receiver. Straight-line
//! getters read the same slot as direct access, including inherited fields.
use super::*;

#[derive(Default)]
pub(super) struct Access<'a> {
    slots: BTreeMap<(usize, &'a str, &'a str, bool), usize>,
    // Expression end -> the slot assigned during evaluation. This lets
    // guards refine the exact value without evaluating an expression twice.
    uses: BTreeMap<usize, usize>,
}

impl<'a> Inspect<'a> {
    pub(super) fn binding(&self, n: Node<'_>) -> Option<usize> {
        let f = self.r.f;
        let name = match n.kind() {
            "identifier" => {
                if let Some(b) = f.binding(self.at(n)) {
                    return Some(b.token);
                }
                n
            }
            "field_access" if n.child_by_field_name("object")?.kind() == "this" => {
                n.child_by_field_name("field")?
            }
            "assignment_expression" => return self.binding(n.child_by_field_name("left")?),
            "parenthesized_expression" => return self.binding(first(n)?),
            "field_access" | "method_invocation" => {
                return self.access.uses.get(&n.end_byte()).copied();
            }
            _ => return None,
        };
        let owner = &f.owner(self.at(name))?.name;
        self.fields
            .get(owner.as_str())
            .and_then(|fields| fields.get(self.src(name)))
            .or_else(|| self.access.uses.get(&n.end_byte()))
            .copied()
    }

    pub(super) fn read(&mut self, n: Node<'_>, env: &mut Flow) -> Option<State> {
        // An earlier evaluation (e.g. at the loop back edge) may have used
        // a different receiver. Always compute that receiver again.
        self.access.uses.remove(&n.end_byte());
        let k = self.binding(n)?;
        let state = env.vars.get(&k)?;
        if self.volatile.contains(&k) {
            return Some(State {
                value: None,
                ..*state
            });
        }
        Some(*state)
    }

    pub(super) fn refine(&self, v: Node<'_>, null: Null, env: &mut Flow) {
        if let Some(k) = self.binding(v)
            && !self.volatile.contains(&k)
        {
            let at = self.at(v);
            let id = *env.vars.entry(k).or_default().value.get_or_insert(k);
            env.refine(id, null, at);
        }
    }

    fn base(&self, n: Node<'_>, env: &Flow) -> Option<usize> {
        let Some(obj) = n
            .child_by_field_name("object")
            .filter(|o| o.kind() != "this")
        else {
            return Some(self.r.f.owner(self.at(n))?.token);
        };
        let key = self.binding(obj)?;
        if self.volatile.contains(&key) {
            return None;
        }
        env.vars.get(&key).map_or(Some(key), |v| v.value)
    }

    fn field_slot(
        &mut self,
        n: Node<'a>,
        name: Node<'a>,
        item: &Member<'a>,
        env: &Flow,
    ) -> Option<usize> {
        let base = self.base(n, env)?;
        let m = &item.m;
        let field = if m.field() {
            if m.flags.contains(Flags::VOLATILE) {
                return None;
            }
            item.source.and_then(|f| f.declared_method(m.token))
        } else {
            Some(getter(item)?)
        };
        let (owner, prop) = if let Some(field) = field {
            if let Some(c) = self.r.f.owner(self.at(n))
                && base == c.token
                && field.owner == c.name
            {
                return Some(field.token);
            }
            (field.owner.as_str(), field.name.as_str())
        } else {
            ("", self.src(name))
        };
        let slots = &mut self.access.slots;
        if slots.len() >= 128 {
            return None;
        }
        Some(
            *slots
                .entry((base, owner, prop, field.is_some_and(|f| !f.field())))
                .or_insert_with(|| self.ids.fresh()),
        )
    }

    pub(super) fn remember_access(
        &mut self,
        n: Node<'a>,
        name: Node<'a>,
        item: &Member<'a>,
        mut v: State,
        env: &mut Flow,
    ) -> State {
        if (v.null == Null::Maybe
            || item.m.field() && v.null == Null::Unknown && !primitive(&item.m.result))
            && let Some(key) = self.field_slot(n, name, item, env)
        {
            self.access.uses.insert(n.end_byte(), key);
            v.value = Some(key);
            v = *env.vars.entry(key).or_insert(v);
        }
        v
    }

    // Forget facts about a field after a call that assigns it. Do not
    // change local aliases: they retain the value read before this call.
    pub(super) fn apply_writes(
        &mut self,
        n: Node<'_>,
        item: &Member<'a>,
        args: &[(Node<'_>, State)],
        env: &mut Flow,
    ) {
        let Some(f) = item.source else { return };
        let m = &item.m;
        if m.body.is_empty() || f.text.lang != Lang::Java || m.body.len() > 2048 {
            return;
        }
        let t = &f.text;
        let site = self.at(n);
        let here = self.r.f.owner(site);
        let base = self.base(n, env);
        for at in m
            .body
            .clone()
            .filter(|&i| t.word(i + 1) == "=" && f.binding(i).is_none())
        {
            let target =
                if t.word(at.wrapping_sub(1)) == "." && t.word(at.wrapping_sub(2)) != "this" {
                    f.binding(at.wrapping_sub(2))
                        .and_then(|b| m.params.iter().position(|p| p.token == b.token))
                        .and_then(|j| args.get(j)?.1.value)
                } else {
                    base
                };
            let Some(target) = target else { continue };
            let field = t.word(at);
            let direct = here
                .filter(|o| o.token == target)
                .and_then(|o| self.fields.get(o.name.as_str())?.get(field));
            for key in
                direct
                    .into_iter()
                    .chain(
                        self.access
                            .slots
                            .iter()
                            .filter_map(|(&(id, _, name, _), k)| {
                                (target == id && name == field).then_some(k)
                            }),
                    )
            {
                if let Some(state) = env.vars.get_mut(key) {
                    let null = if t.word(at + 2) == "null"
                        || self
                            .r
                            .f
                            .declared_method(*key)
                            .is_none_or(|m| m.flags.contains(Flags::NULLABLE))
                    {
                        Null::Maybe
                    } else {
                        Null::Unknown
                    };
                    *state = State {
                        value: Some(self.ids.fresh()),
                        cause: Some(site),
                        ..null.into()
                    };
                }
            }
        }
    }

    pub(super) fn read_field(
        &mut self,
        n: Node<'a>,
        name: Node<'a>,
        env: &mut Flow,
    ) -> Option<State> {
        let member = self.r.at(self.at(name))?.member?;
        let m = &member.m;
        if !m.field() {
            return None;
        }
        let v = State {
            borrowed: m.owner == "java.lang.System"
                && matches!(m.name.as_str(), "in" | "out" | "err"),
            ..Null::annotated(m.flags).into()
        };
        Some(self.remember_access(n, name, &member, v, env))
    }
}

fn getter<'a>(item: &Member<'a>) -> Option<&'a Method> {
    let f = item.source?;
    let m = &item.m;
    if !m.args.is_empty() || f.text.lang != Lang::Java {
        return None;
    }
    let t = &f.text;
    let mut i = m.body.start + 2;
    let mut end = m.body.end.checked_sub(2)?;
    if t.word(i - 1) != "return" || t.word(end) != ";" {
        return None;
    }
    while i < end && t.word(i) == "(" && f.pair(i) == Some(end - 1) {
        i += 1;
        end -= 1;
    }
    if t.word(i) == "this" && t.word(i + 1) == "." {
        i += 2
    }
    let field = f.methods.iter().find(|field| {
        field.field()
            && field.name == t.word(i)
            && field.owner == m.owner
            && !field.flags.contains(Flags::VOLATILE)
    })?;
    if end == i + 1 {
        return Some(field);
    }
    // A type projection of a final field is stable too. The null arm
    // means its identity must stay distinct from the original field.
    if field.flags.contains(Flags::FINAL)
        && t.word(i + 1) == "instanceof"
        && let Some(test) = (i + 3..end).find(|j| t.word(*j) == "?")
        && end == test + 4
        && t.word(test - 1) == t.word(test + 1)
        && t.word(test + 2) == ":"
        && t.word(test + 3) == "null"
        && (i + 2..test).all(|j| t.word(j) == "." || t.word(j).chars().all(ident))
    {
        return f.declared_method(m.token);
    }
    None
}
