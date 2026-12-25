//! Bounded disjunctions for loops that maintain flags alongside nullable
//! values. A bit records one local fact. An unknown bit admits both values.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind<'a> {
    Flag,
    Null,
    Zero,
    Length,
    Character(&'a str),
}

#[derive(Default)]
pub(super) struct Locals<'a>(BTreeMap<usize, (u64, Kind<'a>)>);

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Row {
    known: u64,
    bits: u64,
}
impl Row {
    fn get(self, key: u64) -> Option<bool> {
        (self.known & key != 0).then_some(self.bits & key != 0)
    }
    fn set(&mut self, key: u64, out: Option<bool>) {
        self.bits &= !key;
        if let Some(b) = out {
            self.known |= key;
            if b {
                self.bits |= key
            }
        } else {
            self.known &= !key;
        }
    }
    fn covers(self, b: Self) -> bool {
        self.known & b.known == self.known && (self.bits ^ b.bits) & self.known == 0
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct Paths(Option<Vec<Row>>);

impl Paths {
    pub(super) fn active(&self) -> bool {
        self.0.is_some()
    }
    fn row_filter(&mut self, key: u64, b: bool) {
        if let Some(rows) = &mut self.0 {
            rows.retain_mut(|r| {
                if r.get(key) == Some(!b) {
                    return false;
                }
                r.set(key, Some(b));
                true
            });
        }
    }
    pub(super) fn join(&mut self, other: Self) {
        let (Some(rows), Some(added)) = (&mut self.0, other.0) else {
            self.0 = None;
            return;
        };
        'add: for mut r in added {
            // Paths identical except for one flag represent both values
            // of that flag. Dropping the bit is exact and bounds duplication.
            let mut i = 0;
            while i < rows.len() {
                let a = rows[i];
                let diff = a.bits ^ r.bits;
                if a.covers(r) {
                    continue 'add;
                }
                if a.known == r.known && diff.is_power_of_two() {
                    r.set(diff, None);
                    rows.swap_remove(i);
                    i = 0;
                } else if r.covers(a) {
                    rows.swap_remove(i);
                } else {
                    i += 1;
                }
            }
            if rows.len() >= 24 {
                self.0 = None;
                return;
            }
            rows.push(r)
        }
    }
}

impl<'a> Inspect<'a> {
    pub(super) fn begin_paths(&mut self, m: &Method, env: &mut Flow) {
        self.locals.0.clear();
        let f = self.r.f;
        let t = &f.text;
        if !m
            .body
            .clone()
            .any(|i| matches!(t.word(i), "for" | "while" | "null"))
            || !m
                .body
                .clone()
                .any(|i| matches!(t.word(i), "true" | "false"))
        {
            return;
        }
        for v in f.vars.iter().filter(|v| m.span.contains(&v.token)).take(64) {
            let kind = match &*v.ty {
                "boolean" => Kind::Flag,
                "char" => continue,
                "int"
                    if t.word(v.token.wrapping_sub(2)) == "final"
                        && matches!(v.value.len(), 3 | 5)
                        && t.word(v.value.start + 1) == "."
                        && t.word(v.value.start + 2) == "length"
                        && self.r.expr(v.value.start..v.value.start + 1).is_some_and(
                            |ty| match v.value.len() {
                                3 => ty.ends_with("[]"),
                                _ => ty == "java.lang.String" && t.word(v.value.end - 1) == ")",
                            },
                        ) =>
                {
                    Kind::Length
                }
                "int" | "long" | "byte" | "short" => Kind::Zero,
                ty if primitive(ty) => continue,
                _ => Kind::Null,
            };
            let key = 1u64 << self.locals.0.len();
            self.locals.0.insert(v.token, (key, kind));
        }
        // Remember equality to one character per local for guarded switches.
        for i in m
            .body
            .clone()
            .filter(|&i| matches!(t.word(i + 1), "==" | "!=") && t.word(i + 2).starts_with('\''))
        {
            if self.locals.0.len() < 64
                && let Some(v) = f.binding(i).filter(|v| v.ty == "char")
            {
                let bit = 1u64 << self.locals.0.len();
                self.locals
                    .0
                    .entry(v.token)
                    .or_insert((bit, Kind::Character(t.word(i + 2))));
            }
        }
        if self.locals.0.values().any(|(_, k)| *k == Kind::Flag) {
            env.paths = Paths(Some(vec![Row::default()]));
        }
    }
    // A local declared inside the loop cannot carry facts across the back
    // edge. Project it out before comparing with the previous iteration.
    pub(super) fn forget_body(&self, body: Node<'_>, paths: &mut Paths) {
        let Some(rows) = &mut paths.0 else { return };
        let range = self.at(body)..self.r.f.text.index(body.end_byte());
        let mask = self
            .locals
            .0
            .range(range)
            .fold(0, |bits, (_, (bit, _))| bits | bit);
        for row in rows {
            row.set(mask, None);
        }
    }
    fn slot(&self, n: Node<'_>) -> Option<(u64, Kind<'a>)> {
        if self.locals.0.is_empty() || n.kind() != "identifier" {
            return None;
        }
        self.locals
            .0
            .get(&self.r.f.binding(self.at(n))?.token)
            .copied()
    }
    pub(super) fn remember(&self, key: usize, n: Node<'_>, state: State, env: &mut Flow) {
        let Some(rows) = &mut env.paths.0 else { return };
        let Some((bit, kind)) = self.locals.0.get(&key) else {
            return;
        };
        let fact = match *kind {
            Kind::Flag => match n.kind() {
                "true" => Some(true),
                "false" => Some(false),
                _ => state.constant,
            },
            Kind::Null => match state.null {
                Null::Yes => Some(true),
                Null::No => Some(false),
                _ => None,
            },
            Kind::Character(c) => (n.kind() == "character_literal")
                .then(|| &self.r.f.text.source[n.byte_range()] == c),
            Kind::Zero | Kind::Length => self.src(n).parse::<i64>().ok().map(|x| x == 0),
        };
        for r in rows {
            r.set(*bit, fact)
        }
    }
    pub(super) fn restrict(&self, n: Node<'_>, truth: bool, paths: &mut Paths, depth: usize) {
        if depth >= 12 || !paths.active() {
            return;
        }
        let field = |k| n.child_by_field_name(k);
        let mut descend = |x: Node<'_>, b: bool| self.restrict(x, b, paths, depth + 1);
        match n.kind() {
            "identifier" => {
                if let Some((bit, Kind::Flag)) = self.slot(n) {
                    paths.row_filter(bit, truth)
                }
            }
            "parenthesized_expression" | "unary_expression" => {
                if let Some(c) = first(n) {
                    descend(c, truth ^ self.src(n).starts_with('!'));
                }
            }
            "binary_expression" => {
                let (Some(a), Some(b)) = (field("left"), field("right")) else {
                    return;
                };
                let op = self.op(a);
                if matches!(op, "&&" | "||") {
                    if (op == "&&") == truth {
                        descend(a, truth);
                        descend(b, truth);
                    } else {
                        let mut other = paths.clone();
                        self.restrict(a, truth, paths, depth + 1);
                        self.restrict(a, !truth, &mut other, depth + 1);
                        self.restrict(b, truth, &mut other, depth + 1);
                        paths.join(other);
                    }
                } else if let Some((bit, kind)) = self.slot(a) {
                    if matches!(op, "==" | "!=") {
                        let value = match kind {
                            Kind::Null => "null",
                            Kind::Zero | Kind::Length => "0",
                            Kind::Character(c) => c,
                            Kind::Flag => "true",
                        };
                        if self.src(b) == value {
                            paths.row_filter(bit, truth == (op == "=="))
                        }
                    } else if matches!(kind, Kind::Zero | Kind::Length)
                        && op == "<"
                        && let Some((len, Kind::Length)) = self.slot(b)
                        && let Some(rows) = &mut paths.0
                    {
                        rows.retain(|row| {
                            row.get(bit) != Some(true) || row.get(len) != Some(truth)
                        });
                    }
                }
            }
            _ => (),
        }
    }
    pub(super) fn restrict_case(&self, n: Node<'_>, rule: Node<'_>, paths: &mut Paths) {
        if let Some((bit, Kind::Character(c))) = self.slot(n)
            && let Some(label) = first(rule)
            && let Some(value) = first(label).filter(|v| v.kind() == "character_literal")
            && label.named_child_count() == 1
        {
            paths.row_filter(bit, self.src(value) == c)
        }
    }
    pub(super) fn narrow(&mut self, n: Node<'_>, env: &Flow, mut value: State) -> State {
        let Some(rows) = &env.paths.0 else {
            return value;
        };
        let Some((key, kind)) = self.slot(n) else {
            return value;
        };
        let Some(fact) = rows.first().and_then(|r| r.get(key)) else {
            return value;
        };
        if !rows.iter().all(|r| r.get(key) == Some(fact)) {
            return value;
        }
        if kind == Kind::Null && !fact && value.null.risk() {
            value.null = Null::No
        }
        if kind == Kind::Flag
            && value.constant.is_none()
            && let Some(p) = n.parent().filter(|p| p.kind() == "binary_expression")
            && p.child_by_field_name("right") == Some(n)
            && p.child_by_field_name("left")
                .is_some_and(|a| matches!(self.op(a), "&&" | "||"))
        {
            self.warn(
                n.byte_range(),
                "ConstantValue",
                &format!("Condition is always {fact} when reached"),
                None,
            );
        }
        value
    }
}
