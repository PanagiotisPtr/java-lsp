//! Control paths for Java loops and branches.
use super::*;

#[derive(Default)]
pub(super) struct Loop<'a> {
    label: Option<&'a str>,
    breaks: Option<Flow>,
    continues: Option<Flow>,
}

impl<'a> Inspect<'a> {
    pub(super) fn jump(&mut self, n: Node<'a>, env: &mut Flow) {
        let exiting = n.kind() == "break_statement";
        let label = first(n).map(|name| self.src(name));
        if label.is_none() && exiting {
            let mut parent = n.parent();
            while let Some(p) = parent {
                match p.kind() {
                    "switch_expression" => return,
                    "for_statement"
                    | "enhanced_for_statement"
                    | "while_statement"
                    | "do_statement" => break,
                    _ => parent = p.parent(),
                }
            }
        }
        let Some(target) = self
            .loops
            .iter_mut()
            .rev()
            .find(|l| label.is_none() || l.label == label)
        else {
            return;
        };
        let destination = if exiting {
            &mut target.breaks
        } else {
            &mut target.continues
        };
        let path = std::mem::take(env);
        if let Some(paths) = destination {
            paths.merge(path, &mut self.ids)
        } else {
            *destination = Some(path)
        }
        env.done = true;
    }

    pub(super) fn iterate(&mut self, n: Node<'a>, env: &mut Flow) -> Option<State> {
        let field = |key| n.child_by_field_name(key);
        let body = field("body")?;
        if n.kind() == "for_statement" {
            self.foreach(n);
        }
        if let Some(init) = field("init") {
            self.eval(init, env);
        }
        if let Some(input) = field("value") {
            self.required(input, env);
        }
        let post = n.kind() == "do_statement";
        let condition = field("condition");
        // Widen facts for reassigned locals at the back edge. A null
        // initializer before the loop does not imply a constant test.
        let f = self.r.f;
        let t = &f.text;
        let start = condition
            .or_else(|| field("update"))
            .map_or(self.at(body), |c| self.at(c).min(self.at(body)));
        // A null test on the first visit also tests the original input
        // (e.g. the head of a linked list), even if later visits advance
        // the cursor through independent nodes.
        let original = if !post
            && let Some(test) = condition.map(unparen)
            && test.kind() == "binary_expression"
            && let Some(a) = test.child_by_field_name("left")
            && self.op(a) == "!="
            && test
                .child_by_field_name("right")
                .is_some_and(|b| b.kind() == "null_literal")
            && let Some(v) = self.binding(a).and_then(|k| env.vars.get(&k)).copied()
        {
            if v.null == Null::Unknown {
                self.refine(a, Null::Maybe, env);
            }
            v.value
        } else {
            None
        };
        for i in start..t.index(n.end_byte()) {
            if (matches!(
                t.word(i + 1),
                "=" | "++"
                    | "--"
                    | "+="
                    | "-="
                    | "*="
                    | "/="
                    | "%="
                    | "&="
                    | "|="
                    | "^="
                    | ">>="
                    | "<<="
                    | ">>>="
            ) || matches!(t.word(i.wrapping_sub(1)), "++" | "--"))
                && let Some(local) = f.binding(i)
                && let Some(v) = env.vars.get_mut(&local.token)
            {
                v.value = Some(self.ids.fresh());
                v.constant = None;
                v.owns_if = None;
                v.guard = None;
                v.present = None;
                v.null = if v.null.risk() {
                    Null::Maybe
                } else {
                    Null::Unknown
                };
            }
        }
        env.sizes = Default::default();
        let mut input = env.clone();
        if self.probing || !self.loops.is_empty() || n.kind() == "enhanced_for_statement" {
            input.paths = Default::default();
        } else if input.paths.active() {
            self.probing = true;
            let mut stable = false;
            for _ in 0..5 {
                let Some((next, _)) = self.iteration(n, input.clone()) else {
                    break;
                };
                let old = input.paths.clone();
                if !next.done {
                    input.paths.join(next.paths)
                }
                if !input.paths.active() || old == input.paths {
                    stable = true;
                    break;
                }
            }
            if !stable {
                input.paths = Default::default();
            }
            self.probing = false;
        }
        if !post && let Some(cond) = condition {
            // The test can observe every visit to the header. Only the
            // original entry paths can skip the body on the first visit.
            let entry = std::mem::replace(&mut env.paths, input.paths);
            let state = self.eval(cond, env);
            self.unbox(cond, state, env);
            input = env.clone();
            env.paths = entry;
        }
        if let Some(value) = original {
            input.refine(value, Null::No, self.at(n));
        }
        let (path, exit) = self.iteration(n, input)?;
        let forever = condition.map_or(n.kind() == "for_statement", |cond| {
            unparen(cond).kind() == "true"
        });
        if forever {
            // A loop without a false edge continues only at an explicit
            // break. Returns in its body still carry resource obligations.
            let mut out = exit.unwrap_or(Flow {
                done: true,
                ..Flow::default()
            });
            out.exits.extend(path.exits);
            if path.done {
                out.exits.extend(path.open)
            }
            *env = out;
            return None;
        }
        if post {
            *env = path;
            let test = condition?;
            let value = self.eval(test, env);
            self.unbox(test, value, env);
        } else {
            env.merge(path, &mut self.ids)
        }
        if let Some(test) = condition {
            self.assume(test, false, env, 0)
        }
        if let Some(exit) = exit {
            env.merge(exit, &mut self.ids)
        }
        None
    }

    fn iteration(&mut self, n: Node<'a>, mut path: Flow) -> Option<(Flow, Option<Flow>)> {
        let field = |key| n.child_by_field_name(key);
        let post = n.kind() == "do_statement";
        let condition = field("condition");
        if !post && let Some(cond) = condition {
            self.assume(cond, true, &mut path, 0);
        }
        let label = n
            .parent()
            .filter(|p| p.kind() == "labeled_statement")
            .and_then(first)
            .map(|v| self.src(v));
        self.loops.push(Loop {
            label,
            ..Loop::default()
        });
        self.eval(field("body")?, &mut path);
        let flow = self.loops.pop()?;
        if let Some(next) = flow.continues {
            path.merge(next, &mut self.ids)
        }
        if let Some(update) = field("update") {
            self.eval(update, &mut path);
        }
        self.forget_body(field("body")?, &mut path.paths);
        Some((path, flow.breaks))
    }

    pub(super) fn assume(&self, n: Node<'_>, truth: bool, env: &mut Flow, depth: u8) {
        if depth == 0 {
            self.restrict(n, truth, &mut env.paths, 0);
        }
        if depth > 16 {
            return;
        }
        let field = |s: &str| n.child_by_field_name(s);
        self.assume_size(n, truth, env);
        let mut nullable =
            |v: Node<'_>, nonnull| self.refine(v, if nonnull { Null::No } else { Null::Yes }, env);
        match n.kind() {
            "identifier" | "field_access" => {
                if let Some(k) = self.binding(n).filter(|k| !self.volatile.contains(k)) {
                    // A final local captured by an anonymous class is
                    // outside the method's own initial parameter set.
                    let v = env.vars.entry(k).or_default();
                    v.constant = Some(truth);
                    if let Some((id, when)) = v.owns_if
                        && when != truth
                    {
                        env.open.remove(&id);
                    }
                    if let Some(g) = v.guard {
                        env.refine(g.value, if truth { g.yes } else { g.no }, self.at(n));
                    }
                }
            }
            "parenthesized_expression" | "unary_expression" => {
                if let Some(child) = first(n) {
                    self.assume(child, truth ^ self.src(n).starts_with('!'), env, depth + 1);
                }
            }
            "binary_expression" => {
                let (Some(a), Some(b)) = (field("left"), field("right")) else {
                    return;
                };
                let op = self.op(a);
                if matches!(op, "==" | "!=") {
                    if b.kind() == "null_literal" {
                        nullable(a, truth == (op == "!="))
                    } else if a.kind() == "null_literal" {
                        nullable(b, truth == (op == "!="))
                    } else {
                        self.assume_order(env, a, op, b, truth);
                    }
                } else if (op == "&&" && truth) || (op == "||" && !truth) {
                    self.assume(a, truth, env, depth + 1);
                    self.assume(b, truth, env, depth + 1);
                } else {
                    self.assume_order(env, a, op, b, truth)
                }
            }
            "assignment_expression" => {
                if let Some(lhs) = field("left") {
                    self.assume(lhs, truth, env, depth + 1)
                }
            }
            "instanceof_expression" if truth => {
                if let Some(x) = field("left") {
                    nullable(x, true);
                    if let Some(test) = field("right")
                        && let Some(key) = self.binding(x)
                        && let Some(state) = env.vars.get_mut(&key)
                    {
                        state.tested_type = Some(self.at(test));
                    }
                }
                if let Some(name) = field("name") {
                    let k = self.at(name);
                    env.store(k, k, Null::No.into());
                }
            }
            "method_invocation" => {
                let Some(name) = field("name").map(|v| self.src(v)) else {
                    return;
                };
                if let Some(g) = self.guards.get(&n.end_byte()) {
                    env.refine(g.value, if truth { g.yes } else { g.no }, self.at(n));
                } else if matches!(name, "isPresent" | "isEmpty")
                    && let Some(k) = field("object").and_then(|v| self.binding(v))
                {
                    env.vars.entry(k).or_default().present = Some(truth == (name == "isPresent"));
                }
            }
            _ => (),
        }
    }

    pub(super) fn unbox(&mut self, n: Node<'a>, value: State, env: &mut Flow) {
        if !value.null.risk() {
            return;
        }
        let n = unparen(n);
        let ty = self.ty(n);
        if calls::value(Lang::Java, &ty) != ty {
            self.null_warning(n, n, value, "Unboxing may throw NullPointerException");
            self.refine(n, Null::No, env);
        }
    }

    pub(super) fn required(&mut self, n: Node<'a>, env: &mut Flow) -> State {
        let n = unparen(n);
        let state = self.eval(n, env);
        if state.null.risk() {
            self.null_warning(n, n, state, "Dereference may throw NullPointerException");
            self.refine(n, Null::No, env);
        }
        state
    }

    pub(super) fn switch(&mut self, n: Node<'a>, env: &mut Flow) -> Option<State> {
        let cond = n.child_by_field_name("condition")?;
        let selector = first(cond).unwrap_or(cond);
        let body = n.child_by_field_name("body")?;
        let cases = body
            .named_children(&mut body.walk())
            .filter_map(|rule| {
                let label = first(rule).filter(|x| x.kind() == "switch_label")?;
                let is_null = label
                    .named_children(&mut label.walk())
                    .any(|x| x.kind() == "null_literal");
                Some((rule, is_null, self.src(label).contains("default")))
            })
            .collect::<Vec<_>>();
        let has_null = cases.iter().any(|(_, null, _)| *null);
        if has_null {
            self.eval(selector, env);
        } else {
            self.required(selector, env);
        }
        let mut branches = None::<Flow>;
        let mut result = None::<State>;
        for (rule, is_null, other) in cases {
            let mut arm = env.clone();
            self.restrict_case(selector, rule, &mut arm.paths);
            if !is_null || !other {
                self.refine(
                    selector,
                    if is_null { Null::Yes } else { Null::No },
                    &mut arm,
                );
            }
            for child in rule
                .named_children(&mut rule.walk())
                .filter(|x| x.kind() != "switch_label")
            {
                if child.kind() == "expression_statement"
                    && rule.kind() == "switch_rule"
                    && let Some(expr) = first(child)
                {
                    let value = self.eval(expr, &mut arm);
                    result = Some(result.map_or(value, |prev| prev.join(value)));
                } else {
                    self.eval(child, &mut arm);
                }
            }
            if let Some(paths) = &mut branches {
                paths.merge(arm, &mut self.ids)
            } else {
                branches = Some(arm)
            }
        }
        if let Some(mut paths) = branches {
            if !self.src(body).contains("default")
                && n.parent().is_some_and(|p| p.kind() == "block")
            {
                paths.merge(std::mem::take(env), &mut self.ids);
            }
            *env = paths;
        }
        result
    }

    fn immutable_empty(&self, n: Node<'_>) -> bool {
        let name = match n.kind() {
            "field_access" => n.child_by_field_name("field"),
            "method_invocation"
                if n.child_by_field_name("arguments")
                    .is_some_and(|args| first(args).is_none()) =>
            {
                n.child_by_field_name("name")
            }
            _ => None,
        };
        let Some(m) = name.and_then(|x| self.r.at(self.at(x))?.member) else {
            return false;
        };
        matches!(
            (m.m.owner.as_str(), m.m.name.as_str()),
            (
                "java.util.Collections",
                "EMPTY_SET" | "EMPTY_LIST" | "EMPTY_MAP" | "emptySet" | "emptyList" | "emptyMap"
            ) | ("java.util.Set" | "java.util.List" | "java.util.Map", "of")
        )
    }

    pub(super) fn branch(&mut self, n: Node<'a>, env: &mut Flow) -> Option<State> {
        let condition = n.child_by_field_name("condition")?;
        let yes = n.child_by_field_name("consequence")?;
        let test = self.eval(condition, env);
        self.unbox(condition, test, env);
        if let Some(truth) = test.constant {
            let node = unparen(condition);
            if matches!(
                node.kind(),
                "identifier" | "field_access" | "unary_expression"
            ) {
                self.warn(
                    node.byte_range(),
                    "ConstantValue",
                    &format!("Condition is always {truth} when reached"),
                    None,
                );
            }
        }
        let mut no = env.clone();
        self.assume(condition, true, env, 0);
        self.assume(condition, false, &mut no, 0);
        let a = self.eval(yes, env);
        let b = n
            .child_by_field_name("alternative")
            .map(|alt| self.eval(alt, &mut no))
            .unwrap_or_default();
        let mut result = a.joined(b, &env.open, &no.open, &mut no.alternatives);
        // x == null ? null : nonNullValue has the same nullness as x.
        if let Some(g) = test.guard
            && a.null == g.yes
            && b.null == g.no
            && matches!(
                (a.null, b.null),
                (Null::No, Null::Yes) | (Null::Yes, Null::No)
            )
        {
            result.value = Some(g.value);
        }
        // A successful membership test excludes the immutable empty arm
        // of a conditional (even if the other collection was modified).
        if n.kind() == "ternary_expression"
            && let Some(g) = test.guard
            && let Some(other) = n.child_by_field_name("alternative")
        {
            for (arm, needed) in [(yes, g.no), (other, g.yes)] {
                if needed != Null::Unknown && self.immutable_empty(arm) {
                    let id = self.ids.fresh();
                    self.nonempty.insert(
                        id,
                        Guard {
                            yes: needed,
                            no: Null::Unknown,
                            ..g
                        },
                    );
                    result.value = Some(id);
                    break;
                }
            }
        }
        env.merge(no, &mut self.ids);
        Some(result)
    }
}
