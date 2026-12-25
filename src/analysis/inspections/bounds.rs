//! Bounds from the signatures and semantics of standard JDK calls.
use super::*;

fn limit(owner: &str, name: &str) -> Option<i64> {
    let (min, max) = match owner {
        "java.lang.Integer" => (i32::MIN as i64, i32::MAX as i64),
        "java.lang.Long" => (i64::MIN, i64::MAX),
        "java.lang.Short" => (i16::MIN as i64, i16::MAX as i64),
        "java.lang.Byte" => (i8::MIN as i64, i8::MAX as i64),
        "java.lang.Character" => (0, u16::MAX as i64),
        _ => return None,
    };
    match name {
        "MIN_VALUE" => Some(min),
        "MAX_VALUE" => Some(max),
        _ => None,
    }
}

// A standalone call or void-compatible lambda cannot be replaced by a
// literal. Folding a loop condition could also make its body unreachable.
fn replaceable(n: Node<'_>) -> bool {
    for parent in std::iter::successors(n.parent(), |p| p.parent()) {
        match parent.kind() {
            "parenthesized_expression" | "binary_expression" | "unary_expression" => continue,
            "return_statement"
            | "variable_declarator"
            | "assignment_expression"
            | "if_statement" => return true,
            _ => return false,
        }
    }
    false
}

fn decimal(input: &str) -> Option<i64> {
    let s = input.trim_end_matches(['l', 'L']);
    let digits = s.trim_start_matches(['+', '-']);
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    } // octal
    s.parse().ok()
}

impl Inspect<'_> {
    fn integer(&self, n: Node<'_>) -> Option<i64> {
        if matches!(n.kind(), "decimal_integer_literal" | "unary_expression") {
            return decimal(self.src(n));
        }
        let name = match n.kind() {
            "field_access" => {
                // A static field selected through an expression may evaluate side effects.
                let obj = n.child_by_field_name("object")?;
                self.r.w.class_at(self.r.f, self.at(obj), self.src(obj))?;
                n.child_by_field_name("field")?
            }
            "identifier" => n,
            _ => return None,
        };
        let member = self.r.at(self.at(name))?.member?;
        let m = &member.m;
        if !m
            .flags
            .contains(Flags::STATIC | Flags::FINAL | Flags::FIELD)
            || !matches!(
                m.result.as_str(),
                "int" | "long" | "short" | "byte" | "char"
            )
        {
            return None;
        }
        if let Some(value) = limit(&m.owner, &m.name) {
            return Some(value);
        }
        let f = member.source?;
        let i = m.body.start;
        if m.body.len() == 3 && f.text.word(i + 1) == "." {
            let owner = self.r.w.class_at(f, i, f.text.word(i))?;
            return limit(&owner, f.text.word(i + 2));
        }
        decimal(f.text.code(&m.body))
    }

    pub(super) fn fixed_result(
        &mut self,
        n: Node<'_>,
        name: Node<'_>,
        m: &Method,
        args: &[(Node<'_>, State)],
    ) -> Option<()> {
        match (m.owner.as_str(), m.name.as_str(), args) {
            ("java.lang.Math" | "java.lang.StrictMath", op @ ("min" | "max"), [(a, _), (b, _)])
                if matches!(m.result.as_str(), "int" | "long") =>
            {
                let field = if op == "min" {
                    "MAX_VALUE"
                } else {
                    "MIN_VALUE"
                };
                let bound = limit(types::boxed(&m.result), field)?;
                for (value, other) in [(*a, *b), (*b, *a)] {
                    if self.integer(other) == Some(bound) {
                        // Preserve unboxing, numeric promotion and precedence.
                        let fix = (value.kind() == "identifier"
                            && self.ty(value) == m.result
                            && replaceable(n))
                        .then(|| {
                            self.fix(n.byte_range(), "Remove redundant bound", self.src(value))
                        })
                        .flatten();
                        self.warn(
                            name.byte_range(),
                            "DataFlowIssue",
                            &format!("The result of {op} is always {}", self.src(value)),
                            fix,
                        );
                        break;
                    }
                }
            }
            ("java.lang.Class", "isAssignableFrom", [(arg, _)]) => {
                let class = |node: Node<'_>| {
                    if node.kind() != "class_literal" {
                        return None;
                    }
                    self.r.w.class_at(
                        self.r.f,
                        self.at(node),
                        self.src(node).strip_suffix(".class")?,
                    )
                };
                let base = class(n.child_by_field_name("object")?)?;
                let child = class(*arg)?;
                // Only a proven supertype is conclusive on a partial classpath.
                self.r.w.supertype(self.r.f, &child, &base)?;
                let negated = n
                    .parent()
                    .filter(|p| p.kind() == "unary_expression" && self.src(*p).starts_with('!'));
                let target = negated.unwrap_or(n);
                let value = if negated.is_some() { "false" } else { "true" };
                self.warn(
                    target.byte_range(),
                    "ConstantValue",
                    &format!("Condition is always {value}"),
                    replaceable(target)
                        .then(|| self.fix(target.byte_range(), "Replace constant condition", value))
                        .flatten(),
                );
            }
            _ => (),
        }
        Some(())
    }
}

// A value ID denotes one assignment. Rebinding a local also invalidates
// bounds that referred to the length of its old string.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Term {
    Assigned(usize),
    Length(usize),
    Number(i64),
}
use Term::*;

impl Term {
    fn before(self, other: Self, strict: bool) -> bool {
        match (self, other) {
            (Number(a), Number(b)) => a < b || !strict && a == b,
            _ => !strict && self == other,
        }
    }
}

/// A bounded set of facts of the form a <= b or a < b.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Order {
    left: Term,
    right: Term,
    strict: bool,
}
impl Order {
    fn inverse(self) -> Self {
        Self {
            left: self.right,
            right: self.left,
            strict: !self.strict,
        }
    }
    // Normalize strict integer bounds, e.g. x > 7 implies x >= 8.
    fn normalize(mut self) -> Self {
        if self.strict {
            if let Number(a) = self.left
                && a < i64::MAX
            {
                self.left = Number(a + 1);
                self.strict = false;
            } else if let Number(b) = self.right
                && b > i64::MIN
            {
                self.right = Number(b - 1);
                self.strict = false;
            }
        }
        self
    }
    fn known(self, env: &Flow) -> bool {
        let test = self.normalize();
        let mut todo = vec![(test.left, false)];
        let mut i = 0;
        while let Some(&(id, strict)) = todo.get(i) {
            if id.before(test.right, test.strict && !strict) {
                return true;
            }
            for edge in &env.order {
                let edge = edge.normalize();
                if id.before(edge.left, false) {
                    let next = (edge.right, strict || edge.strict || id != edge.left);
                    if !todo.contains(&next) {
                        todo.push(next)
                    }
                }
            }
            i += 1;
        }
        false
    }
}

impl Inspect<'_> {
    fn term(&self, env: &Flow, n: Node<'_>) -> Option<Term> {
        if n.kind() == "identifier"
            && let Some(local) = self.r.f.binding(self.at(n))
        {
            return matches!(
                local.ty.as_str(),
                "int" | "char" | "short" | "byte" | "long"
            )
            .then(|| env.vars.get(&local.token)?.value.map(Assigned))
            .flatten();
        }
        if n.kind() == "method_invocation" && self.src(n).ends_with(".length()") {
            let obj = n.child_by_field_name("object")?;
            let id = env.vars.get(&self.binding(obj)?)?.value?;
            return (self.ty(obj) == "java.lang.String").then_some(Length(id));
        }
        self.integer(n).map(Number)
    }
    fn relation(&self, env: &Flow, l: Node<'_>, op: &str, r: Node<'_>) -> Option<Order> {
        if !matches!(op, "<" | "<=" | ">" | ">=") {
            return None;
        }
        let (a, b) = (self.term(env, l)?, self.term(env, r)?);
        if a == b || matches!((a, b), (Number(_), Number(_))) {
            return None;
        }
        let (left, right) = if op.starts_with('<') { (a, b) } else { (b, a) };
        Some(Order {
            left,
            right,
            strict: op.len() == 1,
        })
    }

    pub(super) fn assume_order(
        &self,
        env: &mut Flow,
        l: Node<'_>,
        op: &str,
        r: Node<'_>,
        truth: bool,
    ) {
        if env.order.len() >= 24 {
            return;
        }
        if let Some(rel) = self.relation(env, l, op, r) {
            env.order.push(if truth { rel } else { rel.inverse() })
        } else if !env.order.is_empty()
            && matches!(op, "==" | "!=")
            && (op == "!=") == truth
            && let Some(test) = self.relation(env, l, "<=", r)
        {
            for edge in &mut env.order {
                if (edge.left == test.left && edge.right == test.right)
                    || (edge.left == test.right && edge.right == test.left)
                {
                    edge.strict = true;
                }
            }
        }
    }

    pub(super) fn check_order(
        &mut self,
        env: &Flow,
        expr: Node<'_>,
        l: Node<'_>,
        op: &str,
        r: Node<'_>,
    ) {
        if env.order.is_empty() {
            return;
        }
        let Some(test) = self.relation(env, l, op, r) else {
            return;
        };
        let yes = test.known(env);
        if yes || test.inverse().known(env) {
            self.warn(
                expr.byte_range(),
                "ConstantValue",
                &format!("Condition is always {yes} when reached"),
                None,
            );
        }
    }
    pub(super) fn search_bound(
        &mut self,
        m: &Method,
        receiver: State,
        result: &mut State,
        env: &mut Flow,
    ) {
        // Searching for a code point yields -1 or an index strictly
        // inside this String. An empty substring can match at length().
        if m.owner == "java.lang.String"
            && matches!(m.name.as_str(), "indexOf" | "lastIndexOf")
            && m.args.first().is_some_and(|s| s == "int")
            && env.order.len() < 24
            && let Some(id) = receiver.value
        {
            let at = self.ids.fresh();
            result.value = Some(at);
            env.order.push(Order {
                left: Assigned(at),
                right: Length(id),
                strict: true,
            });
        }
    }
}
