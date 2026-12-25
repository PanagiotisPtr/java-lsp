//! Intraprocedural Java inspections. Facts and resource ownership are keyed by
//! declarations so an assignment through a shadowed name cannot clear a warning.
mod access;
mod bounds;
pub(super) mod boxing;
mod collections;
mod contracts;
mod control;
mod foreach;
mod paths;
mod pattern;
mod resources;
mod sequence;
pub(super) mod serial;
mod standard;
use super::*;
use std::ops::Range;
use tree_sitter::Node;

pub(super) enum Fix {
    Text(&'static str, Range<usize>, String),
    Pattern(pattern::Pattern),
    Serial(usize),
    Enhanced(Box<foreach::Enhanced>),
}
pub(super) struct Finding {
    pub note: Value,
    pub fix: Option<Fix>,
    pub size_type: Option<String>,
    pub null_guard: bool,
}

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
enum Null {
    #[default]
    Unknown,
    No,
    Maybe,
    Yes,
}
impl Null {
    fn annotated(flags: Flags) -> Self {
        if flags.contains(Flags::NOT_NULL) {
            Self::No
        } else if flags.contains(Flags::NULLABLE) {
            Self::Maybe
        } else {
            Self::Unknown
        }
    }
    fn risk(self) -> bool {
        matches!(self, Self::Maybe | Self::Yes)
    }
}

/// A saved boolean refines a value, even after its original variable
/// has been reassigned. Unknown means the outcome implies nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Guard {
    value: usize,
    yes: Null,
    no: Null,
}

#[derive(Clone, Copy, Default)]
struct State {
    value: Option<usize>,
    guard: Option<Guard>,
    constant: Option<bool>,
    element: Null,
    null: Null,
    cause: Option<usize>,
    tested_type: Option<usize>,
    present: Option<bool>,
    owned: Option<usize>,
    owns_if: Option<(usize, bool)>,
    borrowed: bool,
}
impl From<Null> for State {
    fn from(null: Null) -> Self {
        Self {
            null,
            ..Self::default()
        }
    }
}
impl State {
    // Each arm can acquire a different handle and store it in the same
    // local. A close of that local discharges exactly the taken arm. Two
    // handles acquired *before* the split remain independent.
    fn joined(
        self,
        b: Self,
        left: &BTreeSet<usize>,
        right: &BTreeSet<usize>,
        aliases: &mut BTreeMap<usize, usize>,
    ) -> Self {
        let mut out = self.join(b);
        match (self.owned, b.owned) {
            (Some(a), Some(b)) if a != b && !left.contains(&b) && !right.contains(&a) => {
                resources::link(aliases, b, a);
                out.owned = Some(a);
            }
            (Some(a), None) if !right.contains(&a) => out.owned = Some(a),
            (None, Some(b)) if !left.contains(&b) => out.owned = Some(b),
            _ => (),
        }
        // A flag known on the acquiring arm can exclude the corresponding
        // close obligation later, even after the paths rejoin.
        if (self.constant.is_some() || b.constant.is_some()) && left != right {
            out.owns_if = self
                .constant
                .and_then(|truth| left.difference(right).next().map(|&id| (id, truth)))
                .or_else(|| {
                    b.constant
                        .and_then(|truth| right.difference(left).next().map(|&id| (id, truth)))
                });
        }
        out
    }
    fn join(self, b: Self) -> Self {
        Self {
            value: self.value.filter(|v| Some(*v) == b.value),
            element: if self.element == b.element {
                self.element
            } else {
                Null::Unknown
            },
            constant: self.constant.filter(|v| Some(*v) == b.constant),
            guard: self.guard.filter(|g| Some(*g) == b.guard),
            null: if self.null == b.null {
                self.null
            } else if self.null.risk() || b.null.risk() {
                Null::Maybe
            } else {
                Null::Unknown
            },
            cause: self.cause.or(b.cause),
            tested_type: self.tested_type.filter(|t| Some(*t) == b.tested_type),
            present: self.present.filter(|p| Some(*p) == b.present),
            owns_if: self.owns_if.filter(|p| Some(*p) == b.owns_if),
            borrowed: self.borrowed && b.borrowed,
            owned: if b.null == Null::Yes {
                self.owned
            } else if self.null == Null::Yes || self.owned == b.owned {
                b.owned
            } else {
                None
            },
        }
    }
}

// Token identities count up and synthetic values count down.
#[derive(Default)]
struct Ids(usize);
impl Ids {
    fn fresh(&mut self) -> usize {
        self.0 += 1;
        usize::MAX - self.0
    }
}

#[derive(Clone, Default)]
struct Flow {
    vars: BTreeMap<usize, State>,
    paths: paths::Paths,
    sizes: sequence::Sizes,
    order: Vec<bounds::Order>,
    open: BTreeSet<usize>,
    alternatives: BTreeMap<usize, usize>,
    exits: BTreeSet<usize>,
    done: bool,
}
impl Flow {
    fn store(&mut self, key: usize, at: usize, mut state: State) {
        self.sizes.remove(key, at);
        state.value.get_or_insert(at);
        self.vars.insert(key, state);
    }
    fn refine(&mut self, value: usize, null: Null, at: usize) {
        if null == Null::Unknown {
            return;
        }
        for (k, v) in &mut self.vars {
            // A saved predicate also becomes known when a later test
            // excludes one of its possible results.
            if let Some(g) = v.guard.filter(|g| g.value == value) {
                let excluded = match null {
                    Null::No => Null::Yes,
                    Null::Yes => Null::No,
                    _ => Null::Unknown,
                };
                if excluded != Null::Unknown && (g.no == excluded || g.yes == excluded) {
                    v.constant = Some(g.no == excluded);
                }
            }
            if v.value.unwrap_or(*k) == value {
                // On the null arm a conditionally acquired resource
                // was never created, so the path owes no close.
                if null == Null::Yes
                    && v.null == Null::Maybe
                    && let Some(key) = v.owned
                {
                    self.open
                        .retain(|i| self.alternatives.get(i).unwrap_or(i) != &key);
                }
                v.null = null;
                v.cause = null.risk().then_some(at);
            }
        }
    }
    fn release(&mut self, state: State) {
        if let Some(key) = state.owned {
            if self.alternatives.is_empty() {
                self.open.remove(&key);
            } else {
                let key = self.alternatives.get(&key).copied().unwrap_or(key);
                self.open
                    .retain(|i| self.alternatives.get(i).unwrap_or(i) != &key);
            }
        }
    }
    fn merge(&mut self, mut other: Self, ids: &mut Ids) {
        if self.done && !other.done {
            std::mem::swap(self, &mut other);
        }
        self.alternatives.append(&mut other.alternatives);
        self.exits.append(&mut other.exits);
        if other.done && !self.done {
            self.exits.append(&mut other.open);
            return;
        }
        self.paths.join(other.paths);
        self.sizes.merge(&other.sizes);
        self.order.retain(|x| other.order.contains(x));
        for (k, v) in &mut self.vars {
            *v = v.joined(
                other.vars.get(k).copied().unwrap_or_default(),
                &self.open,
                &other.open,
                &mut self.alternatives,
            );
            // A saved guard cannot refine a different value after a join.
            v.value.get_or_insert_with(|| ids.fresh());
        }
        self.open.append(&mut other.open);
    }
}

struct Inspect<'a> {
    nullable: BTreeMap<usize, Option<usize>>,
    volatile: BTreeSet<usize>,
    fields: BTreeMap<&'a str, BTreeMap<&'a str, usize>>,
    access: access::Access<'a>,
    ids: Ids,
    locals: paths::Locals<'a>,
    probing: bool,
    loops: Vec<control::Loop<'a>>,
    r: Resolver<'a>,
    found: Vec<Finding>,
    guards: BTreeMap<usize, Guard>,
    nonempty: BTreeMap<usize, Guard>,
    resources: BTreeMap<usize, (Node<'a>, Node<'a>)>,
    returns: Null,
    defaults: Flags,
    primitive: bool,
    depth: usize,
}

impl World {
    pub(super) fn inspect(&self, f: &File) -> Vec<Finding> {
        let t = &f.text;
        if t.lang != Lang::Java
            || !t.errors.is_empty()
            || self.disabled_inspections.contains("*")
            || crate::sources::is_library(&f.uri)
        {
            return vec![];
        }
        let Some(tree) = t.tree.get() else {
            return vec![];
        };
        let mut check = Inspect {
            nullable: contracts::inferred(f),
            volatile: BTreeSet::new(),
            fields: BTreeMap::new(),
            access: Default::default(),
            ids: Ids::default(),
            locals: Default::default(),
            probing: false,
            loops: vec![],
            r: Resolver::new(self, f),
            found: vec![],
            guards: BTreeMap::new(),
            nonempty: BTreeMap::new(),
            resources: BTreeMap::new(),
            returns: Null::Unknown,
            defaults: self.null_scope(f),
            primitive: false,
            depth: 0,
        };
        check.conversions(tree.root_node());
        let mut initial = BTreeMap::<&str, Flow>::new();
        for m in f.methods.iter().filter(|m| m.field()) {
            check
                .fields
                .entry(&m.owner)
                .or_default()
                .insert(&m.name, m.token);
            if (simple(types::base(&m.result)).starts_with("Optional")
                || t.word(m.token + 1) == "=" && m.span.clone().any(|i| t.word(i) == "::"))
                && let Some(byte) = t.tokens.get(m.token).map(|tok| tok.bytes())
                && let Some(decl) = tree
                    .root_node()
                    .named_descendant_for_byte_range(byte.start, byte.end)
                    .and_then(|n| n.parent())
                && let Some(value) = decl.child_by_field_name("value")
            {
                if value.kind() == "method_reference" {
                    check.collection_reference(value);
                } else {
                    check.optional_null(value, f, &m.result, m.token);
                }
            }
            if m.flags.contains(Flags::VOLATILE) {
                check.volatile.insert(m.token);
            }
            if m.flags.intersects(Flags::NOT_NULL | Flags::NULLABLE) {
                let mut v =
                    check.annotation(m.span.start..m.token, &m.result, Null::annotated(m.flags));
                v.cause = v.null.risk().then_some(m.token);
                initial
                    .entry(&m.owner)
                    .or_default()
                    .store(m.token, m.token, v);
            }
        }
        for m in &f.methods {
            check.serial(m);
            if m.field() || m.origin != Origin::Declared {
                continue;
            }
            check.signature(m);
            let ret = check.annotation(m.span.start..m.token, &m.result, Null::annotated(m.flags));
            if m.flags.contains(Flags::ABSTRACT) {
                continue;
            }
            let Some(bytes) = t.token_bytes(&m.body) else {
                continue;
            };
            let Some(body) = tree
                .root_node()
                .named_descendant_for_byte_range(bytes.start, bytes.end)
            else {
                continue;
            };
            let mut env = initial.get(m.owner.as_str()).cloned().unwrap_or_default();
            check.returns =
                if ret.null == Null::Unknown && m.flags.scoped(check.defaults).non_null_api() {
                    Null::No
                } else {
                    ret.null
                };
            check.primitive = primitive(&m.result);
            let mut start = m.token + 1;
            for (param, ty) in m.params.iter().zip(&m.args) {
                let null = match param.nullable {
                    Some(true) => Null::Maybe,
                    Some(false) => Null::No,
                    None => Null::Unknown,
                };
                let mut state = check.annotation(start..param.token, ty, null);
                start = param.token + 1;
                // Closing a wrapper would also close the caller's stream.
                state.borrowed = matches!(
                    simple(ty),
                    "InputStream" | "OutputStream" | "Reader" | "Writer"
                ) && self.ty_at(f, param.token, ty).starts_with("java.io.");
                state.cause = state.null.risk().then_some(param.token);
                env.store(param.token, param.token, state);
            }
            check.access = Default::default();
            check.nonempty.clear();
            check.guards.clear();
            check.begin_paths(m, &mut env);
            check.eval(body, &mut env);
            check.leaks(env);
        }
        check.found
    }
}

fn boxed_class(ty: &str) -> bool {
    ty.starts_with("java.lang.") && calls::value(Lang::Java, ty) != ty
}
fn primitive(ty: &str) -> bool {
    types::boxed(ty) != ty && ty != "void"
}
fn unparen(mut n: Node<'_>) -> Node<'_> {
    while n.kind() == "parenthesized_expression"
        && let Some(inner) = first(n)
    {
        n = inner;
    }
    n
}
fn first(n: Node<'_>) -> Option<Node<'_>> {
    n.named_children(&mut n.walk())
        .find(|x| !x.kind().ends_with("comment"))
}

impl<'a> Inspect<'a> {
    fn type_use(&self, name: &str) -> bool {
        let w = self.r.w;
        let f = self.r.f;
        let Some(name) = w.class_name(f, name) else {
            return false;
        };
        if let Some((_, src, token)) = w.source(f, &name) {
            return src
                .classes
                .iter()
                .find(|c| c.token == token)
                .is_some_and(|c| (c.span.start..token).any(|i| src.text.word(i) == "TYPE_USE"));
        }
        w.libraries(f)
            .declared(&name)
            .is_some_and(|c| c.flags.contains(Flags::TYPE_USE))
    }
    fn annotation(&mut self, header: Range<usize>, ty: &str, null: Null) -> State {
        if null == Null::Unknown {
            return State::default();
        }
        let element = ty.trim_end_matches("[]").trim();
        if !primitive(element) && ty == element {
            return null.into();
        }
        let f = self.r.f;
        let t = &f.text;
        if let Some(at) = ["Nullable", "NotNull", "Nonnull", "NonNull", "CheckForNull"]
            .iter()
            .find_map(|name| f.annotation(header.start, header.end, name))
        {
            let mut from = at;
            while from >= 2 && t.word(from - 1) == "." {
                from -= 2;
            }
            // A TYPE_USE annotation before the element type applies to the
            // element. In int @Nullable [] it applies to the array reference.
            if ty != element {
                let name = (from..=at).map(|i| t.word(i)).collect::<String>();
                if ty.contains('@') || !self.type_use(&name) {
                    return null.into();
                }
            }
            if primitive(element) {
                if let Some(span) = t.token_bytes(&(from.saturating_sub(1)..at + 1)) {
                    self.warn(
                        span.clone(),
                        "NullableProblems",
                        "Primitive types cannot have nullability annotations",
                        self.fix(span, "Remove nullability annotation", ""),
                    );
                }
                return State::default();
            }
            return State {
                element: null,
                ..State::default()
            };
        }
        null.into()
    }
    fn src(&self, n: Node<'_>) -> &'a str {
        &self.r.f.text.source[n.byte_range()]
    }
    fn at(&self, n: Node<'_>) -> usize {
        self.r.f.text.index(n.start_byte())
    }
    fn ty(&self, n: Node<'_>) -> String {
        let t = &self.r.f.text;
        let end = t.index(n.end_byte());
        if let Some(operator) = n.child_by_field_name("operator")
            && n.kind() == "binary_expression"
            && let Some(view) = self.r.w.java(self.r.f)
            && let Some((ty, _)) =
                view.expression_type(self.r.f, end.saturating_sub(1), operator.start_byte())
        {
            return ty;
        }
        self.r.expr(self.at(n)..end).unwrap_or_default()
    }
    fn op(&self, left: Node<'_>) -> &'a str {
        let t = &self.r.f.text;
        t.word(t.index(left.end_byte()))
    }
    fn fix(&self, span: Range<usize>, title: &'static str, change: &str) -> Option<Fix> {
        let t = &self.r.f.text;
        if t.comments.iter().any(|c| span.contains(&c.start())) {
            return None;
        }
        Some(Fix::Text(title, span, change.to_owned()))
    }
    fn warn(&mut self, span: Range<usize>, code: &'static str, message: &str, fix: Option<Fix>) {
        let f = self.r.f;
        let t = &f.text;
        if self.probing || self.found.len() >= 100 || self.r.w.disabled_inspections.contains(code) {
            return;
        }
        let matches = |s: &str| {
            s.contains(code)
                || s.contains("\"all\"")
                || code == "DataFlowIssue" && s.contains("ConstantConditions")
        };
        let i = t.index(span.start);
        let suppressed = |start, end| {
            f.annotation(start, end, "SuppressWarnings")
                .and_then(|a| f.pair(a + 1).map(|stop| t.code(&(a + 2..stop))))
                .is_some_and(matches)
        };
        if f.declared_method(i)
            .or_else(|| f.enclosing(i))
            .is_some_and(|m| suppressed(m.span.start, m.token))
            || f.classes
                .iter()
                .any(|c| c.span.contains(&i) && suppressed(c.span.start, c.token))
        {
            return;
        }
        if let Some(row) = t.row(span.start).checked_sub(1) {
            let prev = &t.source[t.line_start(row)..t.line_start(row + 1)];
            if prev.trim_start().starts_with("//noinspection") && matches(prev) {
                return;
            }
        }
        let note = json!({"range":t.span(span),"message":message,"severity":2,"code":code,"source":"java-lsp"});
        self.found.push(Finding {
            note,
            fix,
            size_type: None,
            null_guard: false,
        });
    }
    fn null_warning(&mut self, where_: Node<'_>, value: Node<'_>, state: State, msg: &str) {
        if state.null.risk() {
            let fix = (state.null == Null::Maybe)
                .then(|| {
                    self.fix(
                        value.byte_range(),
                        "Check for null with Objects.requireNonNull",
                        &format!("java.util.Objects.requireNonNull({})", self.src(value)),
                    )
                })
                .flatten();
            let index = self.found.len();
            self.warn(where_.byte_range(), "DataFlowIssue", msg, fix);
            let Some(finding) = self.found.get_mut(index) else {
                return;
            };
            finding.null_guard = true;
            if let Some(token) = state.cause {
                let f = self.r.f;
                let (src, at) = self.r.at(token).and_then(|e| e.decl).unwrap_or((f, token));
                let why = if src.text.word(at) == "null" {
                    "This path sets the value to null"
                } else {
                    "The value may be null here"
                };
                if at < src.text.tokens.len() {
                    finding.note["relatedInformation"] = json!([{"location":{"uri":src.uri,"range":src.text.range(at)},"message":why}]);
                }
            }
        }
    }

    fn binary(&mut self, n: Node<'a>, env: &mut Flow) -> Option<State> {
        let a = n.child_by_field_name("left")?;
        let b = n.child_by_field_name("right")?;
        let op = self.op(a);
        let x = self.eval(a, env);
        if matches!(op, "&&" | "||") {
            self.unbox(a, x, env);
            let mut other = env.clone();
            self.assume(a, op == "&&", &mut other, 0);
            let y = self.eval(b, &mut other);
            self.unbox(b, y, &mut other);
            env.merge(other, &mut self.ids);
            return None;
        }
        let y = self.eval(b, env);
        self.check_order(env, n, a, op, b);
        if op == "+" && self.ty(n) == "java.lang.String" {
            self.array_display(a, a, a, false);
            self.array_display(b, b, b, false);
        }
        let eq = op == "==";
        if eq || op == "!=" {
            let val = if b.kind() == "null_literal" {
                Some((a, x))
            } else if a.kind() == "null_literal" {
                Some((b, y))
            } else {
                None
            };
            if let Some((node, v)) = val {
                if standard::optional(&self.ty(node)) {
                    self.warn(
                        n.byte_range(),
                        "OptionalAssignedToNull",
                        "Optional is compared to null",
                        None,
                    );
                }
                if v.null == Null::Unknown {
                    // The explicit check is evidence that the unguarded
                    // path and any aliases may carry a null value.
                    self.refine(node, Null::Maybe, env);
                }
                if matches!(v.null, Null::No | Null::Yes) {
                    let result = (v.null == Null::Yes) == eq;
                    self.warn(
                        n.byte_range(),
                        "ConstantValue",
                        &format!("Condition is always {result}"),
                        None,
                    );
                }
                return Some(State {
                    guard: v.value.map(|value| Guard {
                        value,
                        yes: if eq { Null::Yes } else { Null::No },
                        no: if eq { Null::No } else { Null::Yes },
                    }),
                    ..State::default()
                });
            } else if self.ty(a) == "java.lang.String" && self.ty(b) == "java.lang.String" {
                let start = self.r.f.text.index(a.end_byte());
                let span = self.r.f.text.tokens.get(start)?.bytes();
                let replacement = format!(
                    "{}java.util.Objects.equals({}, {})",
                    if eq { "" } else { "!" },
                    self.src(a),
                    self.src(b)
                );
                let fix = self.fix(n.byte_range(), "Compare strings by value", &replacement);
                self.warn(
                    span,
                    "StringEquality",
                    "String comparison uses reference identity",
                    fix,
                );
            }
        }
        if x.null.risk() || y.null.risk() {
            let converts = |other| match op {
                "+" => self.ty(other) != "java.lang.String",
                "==" | "!=" => primitive(&self.ty(other)),
                _ => true,
            };
            let (left, right) = (x.null.risk() && converts(b), y.null.risk() && converts(a));
            if left {
                self.unbox(a, x, env)
            }
            if right {
                self.unbox(b, y, env)
            }
        }
        if (self.src(b) == "0" && matches!(op, "==" | "!=" | ">" | "<=")
            || self.src(b) == "1" && matches!(op, "<" | ">="))
            && a.kind() == "method_invocation"
            && let Some(method) = a.child_by_field_name("name").map(|n| self.src(n))
            && matches!(method, "size" | "length")
            && a.child_by_field_name("arguments")
                .is_some_and(|v| first(v).is_none())
            && let Some(obj) = a.child_by_field_name("object")
        {
            let ty = self.ty(obj);
            let w = self.r.w;
            let f = self.r.f;
            let sub = |target| {
                w.supertype(f, &ty, target).is_some()
                    || f.type_variable(self.at(obj), &ty).is_some_and(|p| {
                        p.bounds
                            .iter()
                            .any(|b| w.supertype(f, &w.ty(f, b), target).is_some())
                    })
            };
            let supported = if method == "length" {
                ty == "java.lang.String"
                    || (w.libraries(f).release >= 15 && sub("java.lang.CharSequence"))
            } else {
                ["java.util.Collection", "java.util.Map"]
                    .iter()
                    .any(|base| sub(base))
            };
            if supported && !w.ignored_size_types.contains(types::base(&ty)) {
                let negated = if matches!(op, "!=" | ">" | ">=") {
                    "!"
                } else {
                    ""
                };
                let fix = self.fix(
                    n.byte_range(),
                    "Use isEmpty()",
                    &format!("{negated}{}.isEmpty()", self.src(obj)),
                );
                let index = self.found.len();
                self.warn(
                    n.byte_range(),
                    "SizeReplaceableByIsEmpty",
                    "Use isEmpty() to check for an empty value",
                    fix,
                );
                if let Some(finding) = self.found.get_mut(index) {
                    finding.size_type = Some(types::base(&ty).into())
                }
            }
        }
        None
    }

    fn constant(&mut self, node: Node<'_>, value: &str) {
        let at = self.found.len();
        self.warn(
            node.byte_range(),
            "ConstantValue",
            &format!("Value is always {value}"),
            None,
        );
        if let Some(item) = self.found.get_mut(at) {
            item.note["severity"] = json!(3);
        }
    }
    fn returned(&mut self, n: Node<'a>, env: &mut Flow) {
        if let Some(value) = first(n) {
            let state = self.eval(value, env);
            if n.kind() == "return_statement" {
                if state.null.risk()
                    && let Some(m) = self.r.f.enclosing(self.at(n))
                {
                    self.optional_null(value, self.r.f, &m.result, m.token);
                }
                if state.null == Null::Yes && value.kind() == "identifier" {
                    self.constant(value, "null");
                }
                if self.primitive {
                    self.unbox(value, state, env);
                } else if self.returns == Null::No {
                    self.null_warning(value, value, state, "A non-null method may return null")
                }
                if let Some(b) = state.constant
                    && value.kind() == "identifier"
                {
                    self.constant(value, &b.to_string());
                }
            }
            env.release(state);
        }
        env.done = true;
    }

    fn call(&mut self, n: Node<'a>, env: &mut Flow) -> Option<State> {
        let constructor = n.kind() == "object_creation_expression";
        let name = n.child_by_field_name(if constructor { "type" } else { "name" })?;
        let word = self.src(name);
        let object = n.child_by_field_name("object");
        let receiver = object.map(|obj| self.eval(obj, env)).unwrap_or_default();
        let resolved = (!constructor)
            .then(|| self.r.at(self.at(name)))
            .flatten()
            .filter(|e| e.precise)
            .and_then(|e| e.member);
        let method = resolved.as_ref().map(|m| &m.m);
        let owner = method.map_or("", |m| m.owner.as_str());
        if let Some(obj) = object
            && !method.is_some_and(Method::static_)
        {
            self.null_warning(
                name,
                obj,
                receiver,
                "Method invocation may throw NullPointerException",
            );
            if receiver.null.risk() {
                self.refine(obj, Null::No, env)
            }
        }
        let args = n.child_by_field_name("arguments")?;
        let mut values = vec![];
        for arg in args
            .named_children(&mut args.walk())
            .filter(|v| !v.kind().ends_with("comment"))
        {
            values.push((arg, self.eval(arg, env)))
        }
        let mut result = State::default();
        if let Some(m) = method {
            self.fixed_result(n, name, m, &values);
            self.search_bound(m, receiver, &mut result, env);
            result.null = Null::annotated(m.flags);
            if types::nullable(&m.result)
                || matches!(
                    (owner, word),
                    (
                        "java.lang.Class" | "java.lang.ClassLoader" | "java.lang.Module",
                        "getResourceAsStream" | "getResource"
                    ) | (
                        "java.lang.ClassLoader",
                        "getSystemResourceAsStream" | "getSystemResource"
                    )
                )
            {
                result.null = Null::Maybe;
            } else if result.null == Null::Unknown {
                if matches!(
                    (owner, word),
                    (
                        "java.lang.Class",
                        "getName" | "getSimpleName" | "getTypeName"
                    ) | ("java.lang.Object", "getClass")
                ) {
                    result.null = Null::No;
                } else if let Some(param) = self.nullable.get(&m.token)
                    && resolved
                        .as_ref()
                        .and_then(|item| item.source)
                        .is_some_and(|s| std::ptr::eq(s, self.r.f))
                {
                    result.null =
                        param
                            .and_then(|i| values.get(i))
                            .map_or(Null::Maybe, |(_, v)| {
                                if v.null.risk() { v.null } else { Null::Unknown }
                            });
                }
            }
            for (i, (arg, value)) in values.iter().enumerate() {
                if value.null.risk()
                    && let Some(ty) = m.args.get(i)
                {
                    let owner = resolved.as_ref().and_then(|r| r.source).unwrap_or(self.r.f);
                    self.optional_null(*arg, owner, ty, m.token);
                }
                let required = match m.params.get(i).and_then(|p| p.nullable) {
                    Some(explicit) => !explicit,
                    None if m.params.get(i).is_some_and(|p| p.checked) => true,
                    None => {
                        value.null.risk()
                            && i < m.args.len()
                            && resolved
                                .as_ref()
                                .is_some_and(|item| self.r.w.contract_flags(item).non_null_api())
                    }
                };
                if arg.kind() == "identifier" && !required {
                    if value.null == Null::Yes {
                        self.constant(*arg, "null");
                    } else if let Some(b) = value.constant {
                        self.constant(*arg, &b.to_string());
                    }
                }
                if m.args.get(i).is_some_and(|t| primitive(t)) {
                    self.unbox(*arg, *value, env);
                } else if required {
                    let expr = if arg.kind() == "cast_expression" {
                        arg.child_by_field_name("value").unwrap_or(*arg)
                    } else {
                        *arg
                    };
                    self.null_warning(expr, expr, *value, "A non-null parameter may receive null");
                }
            }
        }
        if result.null.risk() {
            result.cause = Some(self.at(name));
        }
        if let Some(obj) = object {
            if word == "close" && values.is_empty() {
                env.release(receiver);
            }
            if word == "equals"
                && let [(arg, _)] = values.as_slice()
            {
                let left = self.ty(obj);
                if left.ends_with("[]") && self.ty(*arg).ends_with("[]") {
                    let eq = if left.ends_with("[][]") {
                        "deepEquals"
                    } else {
                        "equals"
                    };
                    let fix = (left == self.ty(*arg))
                        .then(|| {
                            self.fix(
                                n.byte_range(),
                                "Compare array elements",
                                &format!(
                                    "java.util.Arrays.{eq}({}, {})",
                                    self.src(obj),
                                    self.src(*arg)
                                ),
                            )
                        })
                        .flatten();
                    self.warn(
                        name.byte_range(),
                        "ArrayEquals",
                        "Array equality compares references",
                        fix,
                    );
                }
            }
            if resolved.is_none() && values.is_empty() && matches!(word, "toString" | "hashCode") {
                self.array_display(obj, name, n, word == "hashCode");
            }
            if matches!(word, "get" | "getAsInt" | "getAsLong" | "getAsDouble")
                && values.is_empty()
                && receiver.present != Some(true)
                && standard::optional(&self.ty(obj))
            {
                let fix = (self.r.w.libraries(self.r.f).release >= 10)
                    .then(|| self.fix(name.byte_range(), "Use orElseThrow()", "orElseThrow"))
                    .flatten();
                self.warn(
                    name.byte_range(),
                    "OptionalGetWithoutIsPresent",
                    "Optional value may be absent",
                    fix,
                );
            }
        }
        if let Some(item) = &resolved {
            self.sequence(n, name, &item.m, &values, env);
            self.library_call(n, name, item, &values);
            self.apply_writes(n, item, &values, env);
            result = self.remember_access(n, name, item, result, env);
            self.postcondition(item, name, &values, env, &mut result);
            if matches!(word, "contains" | "containsKey" | "containsValue")
                && owner.starts_with("java.util.")
            {
                result.guard = receiver
                    .value
                    .and_then(|id| self.nonempty.get(&id).copied());
            }
            if let Some(g) = result.guard {
                self.guards.insert(n.end_byte(), g);
            }
        }
        self.collection_effect(n, method, env);
        if owner.starts_with("java.util.Optional") {
            result.present = match word {
                "empty" => Some(false),
                "of" => Some(true),
                "ofNullable" if values.first().is_some_and(|(_, v)| v.null == Null::No) => {
                    Some(true)
                }
                _ => None,
            };
        }
        if receiver.owned.is_some()
            && owner.starts_with("java.util.stream.")
            && self.ty(n).starts_with("java.util.stream.")
        {
            result.owned = receiver.owned;
            result.null = Null::No;
        }
        if values.iter().any(|(_, v)| v.owned.is_some())
            && let Some(item) = &resolved
        {
            for (i, (_, v)) in values.iter().enumerate() {
                if v.owned.is_some() && resources::transfers(self.r.w, item, i, &values, &mut 6) {
                    env.release(*v);
                }
            }
        }
        let factory = resources::factory(resolved.as_ref());
        if constructor || factory {
            self.acquire(n, name, &values, env, &mut result, factory)
        }
        Some(result)
    }

    fn eval(&mut self, n: Node<'a>, env: &mut Flow) -> State {
        if self.depth >= 80 || env.done || self.found.len() >= 100 {
            return State::default();
        }
        self.depth += 1;
        let mut v = self.visit(n, env).unwrap_or_default();
        if v.null.risk() && v.cause.is_none() {
            v.cause = Some(self.at(n))
        }
        self.depth -= 1;
        v
    }

    fn visit(&mut self, n: Node<'a>, env: &mut Flow) -> Option<State> {
        let field = |s: &str| n.child_by_field_name(s);
        match n.kind() {
            "identifier" => {
                if let Some(state) = self.read(n, env) {
                    return Some(self.narrow(n, env, state));
                }
                if self.r.f.binding(self.at(n)).is_none() {
                    return self.read_field(n, n, env);
                }
            }
            "true" | "false" => {
                return Some(State {
                    constant: Some(n.kind() == "true"),
                    ..State::default()
                });
            }
            "null_literal" => return Some(Null::Yes.into()),
            "string_literal" | "this" | "class_literal" | "array_initializer" => {
                return Some(Null::No.into());
            }
            "parenthesized_expression" => return Some(self.eval(first(n)?, env)),
            "cast_expression" => return Some(self.eval(field("value")?, env)),
            "binary_expression" => return self.binary(n, env),
            "unary_expression" | "update_expression" => {
                let input = first(n)?;
                let value = self.eval(input, env);
                self.unbox(input, value, env);
                if n.kind() == "update_expression"
                    && let Some(key) = self.binding(input)
                {
                    self.remember(key, n, State::default(), env);
                    env.store(key, self.at(n), State::default());
                }
                if self.src(n).starts_with('!') {
                    return Some(State {
                        constant: value.constant.map(|v| !v),
                        guard: value.guard.map(|g| Guard {
                            yes: g.no,
                            no: g.yes,
                            ..g
                        }),
                        ..State::default()
                    });
                }
            }
            "assert_statement" => {
                if let Some(test) = first(n) {
                    self.eval(test, env);
                    self.assume(test, true, env, 0);
                }
            }
            "if_statement" | "ternary_expression" => return self.branch(n, env),
            "for_statement" | "while_statement" | "do_statement" | "enhanced_for_statement" => {
                return self.iterate(n, env);
            }
            "continue_statement" | "break_statement" => self.jump(n, env),
            "synchronized_statement" => {
                self.required(first(n)?, env);
                self.eval(field("body")?, env);
            }
            "method_reference" => {
                self.collection_reference(n);
                self.required(first(n)?, env);
                return Some(Null::No.into());
            }
            "switch_expression" => return self.switch(n, env),
            "method_invocation" | "object_creation_expression" => return self.call(n, env),
            "return_statement" | "throw_statement" => self.returned(n, env),
            "variable_declarator" | "resource" => {
                let value = field("value")
                    .or_else(|| (n.kind() == "resource").then(|| first(n)).flatten())?;
                let mut v = self.eval(value, env);
                if value.kind() == "cast_expression"
                    && let Some(tested) = v.tested_type
                {
                    self.pattern(n, value, tested);
                }
                if v.null.risk()
                    && let Some(decl) = n.parent()
                    && let Some(ty) = decl.child_by_field_name("type")
                {
                    self.optional_null(value, self.r.f, self.src(ty), self.at(ty));
                    if primitive(self.src(ty)) {
                        self.unbox(value, v, env);
                        v = State::default();
                    } else if ["NotNull", "NonNull", "Nonnull"]
                        .iter()
                        .any(|a| self.r.f.annotation(self.at(decl), self.at(ty), a).is_some())
                    {
                        self.null_warning(
                            value,
                            value,
                            v,
                            "A non-null variable may be assigned null",
                        );
                    }
                }
                if n.kind() == "resource" {
                    env.release(v)
                }
                if let Some(name) = field("name") {
                    self.remember(self.at(name), value, v, env);
                    env.store(self.at(name), self.at(value), v);
                }
            }
            "assignment_expression" => {
                let lhs = field("left")?;
                let rhs = field("right")?;
                // Resolve the target receiver before evaluating the RHS.
                if lhs.kind() == "field_access"
                    || (lhs.kind() == "identifier" && self.binding(lhs).is_none())
                {
                    self.eval(lhs, env);
                }
                let target = self.binding(lhs);
                let right = self.eval(rhs, env);
                if right.null.risk() {
                    self.optional_null(rhs, self.r.f, &self.ty(lhs), self.at(lhs));
                }
                let v = if self.op(lhs) == "=" {
                    right
                } else {
                    State::default()
                };
                if let Some(key) = target {
                    if lhs.kind() == "field_access" || self.r.f.binding(self.at(lhs)).is_none() {
                        env.release(v);
                        if self.r.f.declared_method(key).is_some_and(|m| {
                            m.field()
                                && (m.flags.contains(Flags::NOT_NULL)
                                    || !m.flags.contains(Flags::NULLABLE)
                                        && m.flags.scoped(self.defaults).non_null_field())
                        }) {
                            self.null_warning(rhs, rhs, v, "A non-null field may be assigned null");
                        }
                    }
                    if matches!(rhs.kind(), "true" | "false")
                        && self.op(lhs) == "="
                        && self
                            .r
                            .f
                            .binding(self.at(lhs))
                            .is_some_and(|b| b.ty == "boolean")
                        && env
                            .vars
                            .get(&key)
                            .is_some_and(|prev| prev.constant == v.constant)
                    {
                        self.warn(
                            lhs.byte_range(),
                            "DataFlowIssue",
                            "Variable already has this value",
                            None,
                        );
                    }
                    // A second read of a volatile field can observe another
                    // thread's write, even on adjacent source lines.
                    if !self.volatile.contains(&key) {
                        self.remember(key, if self.op(lhs) == "=" { rhs } else { n }, v, env);
                        env.store(key, self.at(rhs), v);
                    }
                } else {
                    env.release(v);
                }
                return Some(v);
            }
            "field_access" | "array_access" => {
                let obj = field("object").or_else(|| field("array"))?;
                let v = self.eval(obj, env);
                self.null_warning(
                    if n.kind() == "array_access" { n } else { obj },
                    obj,
                    v,
                    "Dereference may throw NullPointerException",
                );
                if v.null.risk() {
                    self.refine(obj, Null::No, env)
                }
                if let Some(state) = self.read(n, env) {
                    return Some(state);
                }
                if let Some(index) = field("index") {
                    self.eval(index, env);
                    return Some(v.element.into());
                } else if let Some(name) = field("field") {
                    return self.read_field(n, name, env);
                }
            }
            "try_statement" | "try_with_resources_statement" => self.protect(n, env),
            "lambda_expression" => {
                let mut local = Flow {
                    vars: env.vars.clone(),
                    ..Flow::default()
                };
                let outer = std::mem::take(&mut self.returns);
                let primitive = std::mem::take(&mut self.primitive);
                let result = self.eval(field("body")?, &mut local);
                local.release(result);
                self.returns = outer;
                self.primitive = primitive;
                self.leaks(local);
            }
            "class_declaration" | "class_body" | "interface_declaration" | "record_declaration" => {
            }
            _ => {
                for child in n.named_children(&mut n.walk()) {
                    self.eval(child, env);
                    if env.done {
                        break;
                    }
                }
            }
        }
        None
    }
}
