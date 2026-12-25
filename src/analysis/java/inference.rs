//! Refine the compiler's invocation types before showing them to the client.
//! The JVM descriptor alone loses wildcard identity, target typing and the
//! distinction between raw and parameterized receivers.
use super::*;
use ahash::AHashMap;
use ristretto_compiler::{
    Symbol,
    ast::{AstArena, ExprId, LambdaBody, LambdaParams, Stmt, TypeRef},
    sema::{MethodRefKind, MethodResolution, SymbolTable, UnitSema},
    types::{ClassType, hierarchy::project_supertype},
};

#[derive(Default)]
pub(super) struct Refinements {
    types: HashMap<ExprId, Type>,
    pub args: HashMap<ExprId, Vec<Type>>,
}

impl View {
    pub(super) fn inference<'a>(
        &'a self,
        f: &File,
        arena: &'a AstArena,
        sema: &'a UnitSema,
    ) -> Inference<'a> {
        let mut cx = Inference {
            view: self,
            table: self.db.symbols().for_file(self.id),
            arena,
            sema,
            targets: HashMap::new(),
            changes: HashMap::new(),
            receivers: HashMap::new(),
            deferred: HashSet::new(),
            nested: HashSet::new(),
            locals: HashMap::new(),
            returns: HashMap::new(),
        };
        cx.targets(f);
        cx
    }

    // Use the contextual interface when the lambda body or method
    // reference itself is unresolved. The failed expression has no type.
    pub(in crate::analysis) fn functional_signature(
        &self,
        f: &File,
        bytes: std::ops::Range<usize>,
    ) -> Option<(Vec<String>, String)> {
        let goal = self.functional_goal(f, bytes)?;
        Some((goal.params, goal.ty))
    }

    pub(in crate::analysis) fn functional_goal(
        &self,
        f: &File,
        bytes: std::ops::Range<usize>,
    ) -> Option<expected::Goal> {
        let arena = &self.db.unit(self.id)?.arena;
        let sema = self.db.unit_sema(self.id)?;
        let id = arena
            .exprs
            .iter()
            .rev()
            .find(|e| {
                let r = arena.expr_span(e.id).range;
                self.original(r.start, r.end).as_ref() == Some(&bytes)
            })?
            .id;
        let table = self.db.symbols().for_file(self.id);
        let inferred;
        let sam = if let Some(lambda) = sema.lambda_targets.get(&id) {
            lambda
        } else {
            let cx = self.inference(f, arena, sema);
            inferred = table.resolve_functional_interface(
                cx.targets.get(&id).unwrap_or_else(|| sema.get_type(id)),
            )?;
            &inferred
        };
        let args = sam
            .sam_param_types
            .iter()
            .map(|t| self.display(t))
            .collect();
        Some(expected::Goal {
            params: args,
            ty: self.display(&sam.sam_return_type),
            throws: sam.sam_throws.iter().map(|t| self.display(t)).collect(),
            ..Default::default()
        })
    }

    pub(super) fn inferred(&self, f: &File, id: ExprId) -> Option<&Type> {
        self.refinements(f).types.get(&id)
    }

    pub(super) fn refinements(&self, f: &File) -> &Refinements {
        self.inferred.get_or_init(|| {
            let (Some(unit), Some(sema)) = (self.db.unit(self.id), self.db.unit_sema(self.id))
            else {
                return Refinements::default();
            };
            let mut args = HashMap::new();
            let mut cx = self.inference(f, &unit.arena, sema);
            // Arena order is postorder. A changed receiver or argument
            // feeds its enclosing expression in the same pass.
            for e in &unit.arena.exprs {
                let t = if let ExprKind::MethodCall(mc) = e.kind
                    && let Some(Resolution::Method(r)) = sema.get_resolution(e.id)
                    && (r.return_type.is_reference()
                        || r.param_types.iter().any(Type::is_reference))
                {
                    cx.invoke(e, unit.arena.method_call(mc), r, &mut args)
                        .filter(|t| *t != r.return_type && !t.is_error())
                } else if let ExprKind::NewClass(n) = &e.kind {
                    cx.diamond(e, n, &mut args)
                } else {
                    cx.expression(e)
                };
                if let Some(t) = t {
                    if let Some(parent) = cx.receivers.get(&e.id).copied()
                        && let Type::Class(c) = &t
                        && !c.args.is_empty()
                    {
                        cx.forward(parent, c);
                    }
                    cx.changes.insert(e.id, t);
                }
            }
            // Invocation constraints can refine lambda parameter types
            // after the argument body has already been visited.
            for (id, params) in &args {
                let ids = match &unit.arena.expr(*id).kind {
                    ExprKind::MethodCall(mc) => unit.arena.method_call(*mc).args,
                    ExprKind::NewClass(n) => n.args,
                    _ => continue,
                };
                for (&arg, t) in unit.arena.expr_list(ids).iter().zip(params) {
                    if let ExprKind::Lambda(l) = &unit.arena.expr(arg).kind
                        && let Type::Class(site) = t
                    {
                        cx.lambda_inputs(&l.params, site.clone());
                    }
                }
            }
            if !args.is_empty() && !cx.locals.is_empty() {
                for e in &unit.arena.exprs {
                    if let Some(Resolution::Local { decl_span, .. }) = sema.get_resolution(e.id)
                        && let Some(t) = cx.locals.get(decl_span)
                    {
                        cx.changes.insert(e.id, t.clone());
                    }
                }
            }
            Refinements {
                types: cx.changes,
                args,
            }
        })
    }
}

pub(super) struct Inference<'a> {
    view: &'a View,
    table: &'a SymbolTable,
    arena: &'a AstArena,
    sema: &'a UnitSema,
    pub(super) targets: HashMap<ExprId, Type>,
    changes: HashMap<ExprId, Type>,
    receivers: HashMap<ExprId, ExprId>,
    deferred: HashSet<ExprId>,
    nested: HashSet<ExprId>,
    locals: HashMap<Span, Type>,
    returns: HashMap<ExprId, ExprId>,
}

impl Inference<'_> {
    fn targets(&mut self, f: &File) {
        for local in &self.arena.local_vars {
            if matches!(local.ty, TypeRef::Var(_)) {
                continue;
            }
            for v in &local.declarators {
                if let (Some(i), Some(t)) = (v.init, self.sema.get_local_decl_type(v.name.span)) {
                    self.targets.insert(i, t.clone());
                }
            }
        }
        let methods: HashMap<_, _> = self
            .table
            .source_classes_iter()
            .filter(|c| c.file_id == self.view.id)
            .flat_map(|c| {
                c.methods
                    .iter()
                    .map(|m| (m.span.range.start, &m.return_type))
            })
            .collect();
        let mut returns = Vec::new();
        for stmt in &self.arena.stmts {
            // An explicit this(...) or super(...) invocation supplies the
            // target for nested poly expressions just like a method call.
            if let Stmt::ExplicitConstructorCall(c) = stmt
                && let Some(Resolution::Method(r)) = self.sema.ctor_call_resolutions.get(&c.span)
            {
                self.targets.extend(
                    self.arena
                        .expr_list(c.args)
                        .iter()
                        .copied()
                        .zip(r.param_types.iter().cloned()),
                );
            }
            if let Stmt::Return {
                value: Some(id),
                span,
            } = stmt
                && let Some(range) = self.view.original(span.range.start, span.range.end)
            {
                returns.push((span.range.start, *id));
                let i = f.text.index(range.start);
                if let Some(m) = f.methods.iter().rev().find(|m| m.body.contains(&i))
                    && let Some(token) = f.text.tokens.get(m.token)
                    && let Some(t) = methods.get(&self.view.byte(token.start()))
                {
                    self.targets.insert(*id, (*t).clone());
                }
            }
        }
        let mut nested = HashSet::new();
        for e in self.arena.exprs.iter().rev() {
            match &e.kind {
                ExprKind::MethodCall(mc) => {
                    let call = self.arena.method_call(*mc);
                    let args = self.arena.expr_list(call.args);
                    if args.is_empty() {
                        continue;
                    }
                    let lambda = args
                        .iter()
                        .any(|&a| matches!(self.arena.expr(a).kind, ExprKind::Lambda(_)));
                    let calls = args
                        .iter()
                        .any(|&a| matches!(self.arena.expr(a).kind, ExprKind::MethodCall(_)));
                    if (calls || lambda)
                        && let Some(recv) = call.receiver
                    {
                        self.receivers.insert(recv, e.id);
                    }
                    let Some(Resolution::Method(r)) = self.sema.get_resolution(e.id) else {
                        continue;
                    };
                    if self.poly(e.id) {
                        if calls && (9..25).contains(&self.view.jdk) {
                            self.deferred.extend(args);
                        }
                        if !lambda && self.targets.get(&e.id).is_none_or(Type::is_object) {
                            continue;
                        }
                        if self.view.jdk >= 13
                            && lambda
                            && args.len() == 1
                            && self.view.argument_position(e, true)
                        {
                            nested.insert(args[0]);
                        }
                    }
                    for (&id, ty) in args.iter().zip(&r.param_types) {
                        if !is_capture(ty) {
                            self.targets.insert(id, ty.clone());
                        }
                    }
                }
                ExprKind::Assign { target, value, .. } => {
                    self.targets
                        .insert(*value, self.sema.get_type(*target).clone());
                }
                ExprKind::Lambda(l) => {
                    let target = self
                        .targets
                        .get(&e.id)
                        .and_then(|t| self.table.resolve_functional_interface(t))
                        .map(|sam| sam.sam_return_type)
                        .or_else(|| {
                            self.sema
                                .lambda_targets
                                .get(&e.id)
                                .map(|t| t.sam_return_type.clone())
                        });
                    let Some(t) = target else { continue };
                    match l.body {
                        LambdaBody::Expr(value) => {
                            self.returns.insert(e.id, value);
                            self.targets.insert(value, t);
                        }
                        LambdaBody::Block(block) => {
                            let mut single = None;
                            let mut count = 0;
                            for &(start, id) in &returns {
                                if (block.span.range.start..block.span.range.end).contains(&start) {
                                    self.targets.insert(id, t.clone());
                                    single = Some(id);
                                    count += 1;
                                }
                            }
                            if count == 1
                                && let Some(id) = single
                            {
                                self.returns.insert(e.id, id);
                            }
                        }
                    }
                    if nested.contains(&e.id)
                        && let Some(&v) = self.returns.get(&e.id)
                    {
                        self.nested.insert(v);
                    }
                }
                ExprKind::Paren(value) => {
                    if let Some(t) = self.targets.get(&e.id).cloned() {
                        self.targets.insert(*value, t);
                    }
                }
                ExprKind::Conditional {
                    then_expr,
                    else_expr,
                    ..
                } => {
                    if let Some(t) = self.targets.get(&e.id).cloned() {
                        self.targets.insert(*then_expr, t.clone());
                        self.targets.insert(*else_expr, t);
                    } else if self.view.argument_position(e, true) {
                        for (&id, &other) in [(then_expr, else_expr), (else_expr, then_expr)] {
                            if matches!(self.arena.expr(id).kind, ExprKind::MethodCall(_))
                                && let ty @ Type::Class(_) = self.sema.get_type(other)
                            {
                                self.targets.insert(id, ty.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn expression(&self, e: &Expr) -> Option<Type> {
        match &e.kind {
            ExprKind::Paren(inner) => self.changes.get(inner).cloned(),
            ExprKind::Conditional {
                then_expr,
                else_expr,
                ..
            } => {
                let Type::Class(c) = self.sema.get_type(e.id) else {
                    return None;
                };
                if !matches!(self.actual(*then_expr), Type::Class(_))
                    || !matches!(self.actual(*else_expr), Type::Class(_))
                    || !c.args.iter().any(|a| *a == TypeArg::unbounded())
                    || self.actual(*then_expr) == self.actual(*else_expr)
                {
                    return None;
                }
                let mut ty = c.clone();
                let mut args = ty.args.to_vec();
                for a in &mut args {
                    if *a == TypeArg::unbounded() {
                        *a = TypeArg::Wildcard {
                            upper: Some(Arc::new(Type::object())),
                            lower: None,
                        }
                    }
                }
                ty.args = args.into();
                Some(Type::Class(ty))
            }
            ExprKind::FieldAccess { .. } | ExprKind::Ident(_) => {
                if let Some(Resolution::Local { decl_span, .. }) = self.sema.get_resolution(e.id) {
                    return self.locals.get(decl_span).cloned();
                }
                let Resolution::Field {
                    owner,
                    name,
                    is_static: true,
                    ty: Type::Class(c),
                    ..
                } = self.sema.get_resolution(e.id)?
                else {
                    return None;
                };
                if !c.args.is_empty() {
                    return None;
                }
                let cls = self.table.get_class_sym(*owner)?;
                let f = cls.fields.iter().find(|f| f.name == *name)?;
                matches!(&f.ty,Type::Class(decl) if decl.internal_name==c.internal_name && !decl.args.is_empty()).then(||f.ty.clone())
            }
            _ => None,
        }
    }

    // Receivers are evaluated before arguments. Feed a more precise
    // receiver into inferred lambda parameters and nested poly invocations
    // before visiting their bodies, preserving the capture identity.
    fn forward(&mut self, parent: ExprId, site: &ClassType) -> Option<()> {
        let e = self.arena.expr(parent);
        let ExprKind::MethodCall(mc) = e.kind else {
            return None;
        };
        let Resolution::Method(r) = self.sema.get_resolution(parent)? else {
            return None;
        };
        if r.is_static {
            return None;
        }
        let cls = self.view.declaring_class(
            e,
            r.owner.as_str(),
            r.name.as_str(),
            r.descriptor.as_str(),
        )?;
        let m = binding::method(&cls, r.name.as_str(), r.descriptor.as_str())?;
        let base = project_supertype(self.table, site, cls.internal_name)?;
        let mut subst =
            ristretto_compiler::types::hierarchy::build_type_param_subst(self.table, &base);
        subst.retain(|name, _| !declares(m, *name));
        if subst.is_empty() {
            return None;
        }
        let call = self.arena.method_call(mc);
        for ((param, goal), &id) in m
            .params
            .iter()
            .zip(&r.param_types)
            .zip(self.arena.expr_list(call.args))
        {
            constraints(self.table, param, goal, false, &mut subst);
            let Type::Class(ty) = param.substitute(&subst) else {
                continue;
            };
            match &self.arena.expr(id).kind {
                ExprKind::Lambda(l) => self.lambda_inputs(&l.params, ty),
                ExprKind::MethodCall(_) => {
                    self.targets.insert(id, Type::Class(ty));
                }
                _ => {}
            }
        }
        Some(())
    }

    fn lambda_inputs(&mut self, params: &LambdaParams, mut ty: ClassType) {
        let params = match params {
            LambdaParams::SingleInferred(p) => std::slice::from_ref(p),
            LambdaParams::Inferred(ps) => ps.as_slice(),
            LambdaParams::Typed(_) => return,
        };
        ty.args = ty
            .args
            .iter()
            .map(|a| match a {
                TypeArg::Wildcard { lower: Some(t), .. } => TypeArg::Exact((**t).clone()),
                _ => a.clone(),
            })
            .collect::<Vec<_>>()
            .into();
        if let Some(sam) = self.table.resolve_functional_interface(&Type::Class(ty)) {
            for (p, t) in params.iter().zip(sam.sam_param_types) {
                self.locals.insert(p.span, t);
            }
        }
    }

    /// The invocation type for diamond creation is erased after an
    /// unchecked conversion. Otherwise preserve capture variables from
    /// the arguments unless the assignment context fixes a wider type.
    fn diamond(
        &self,
        e: &Expr,
        n: &ristretto_compiler::ast::NewClassExpr,
        args: &mut HashMap<ExprId, Vec<Type>>,
    ) -> Option<Type> {
        let TypeRef::Named { segments, .. } = &n.ty else {
            return None;
        };
        if !segments.last()?.type_args.as_ref()?.is_empty() || n.anonymous_body.is_some() {
            return None;
        }
        let Resolution::Method(r) = self.sema.get_resolution(e.id)? else {
            return None;
        };
        let ty = self.sema.get_type(e.id);
        let Type::Class(site) = ty else { return None };
        let cls = self.table.get_class_sym(r.owner)?;
        let m = binding::method(&cls, "<init>", r.descriptor.as_str())?;
        let mut subst = Vars::new();
        let fixed = self.view.jdk == 8
            || matches!(self.targets.get(&e.id),Some(Type::Class(c)) if !c.args.is_empty() && c.args.iter().all(|a|matches!(a, TypeArg::Exact(_))));
        for (p, &arg) in m.params.iter().zip(self.arena.expr_list(n.args)) {
            let (Type::Class(p), Type::Class(a)) = (p, self.actual(arg)) else {
                continue;
            };
            if p.args.is_empty() || self.functional(arg) {
                continue;
            }
            let Some(a) = project_supertype(self.table, &captured(self.table, a), p.internal_name)
            else {
                continue;
            };
            if a.is_raw && !p.args.iter().all(|a| *a == TypeArg::unbounded()) {
                return Some(ty.erasure());
            }
            for (formal, actual) in p.args.iter().zip(a.args.iter()) {
                let TypeArg::Exact(t) = actual else { continue };
                let Type::TypeVar(v) = formal.upper_bound() else {
                    continue;
                };
                if is_capture(t)
                    && (!fixed || matches!(formal, TypeArg::Exact(_)))
                    && cls.type_params.iter().any(|p| p.name == v.name)
                    && !declares(m, v.name)
                {
                    subst.insert(v.name, t.clone());
                }
            }
        }
        let default = ristretto_compiler::sema::env::default_class_type(&cls);
        let Type::Class(generic) = &default else {
            return None;
        };
        for ((p, arg), actual) in cls
            .type_params
            .iter()
            .zip(generic.args.iter())
            .zip(site.args.iter())
        {
            if let TypeArg::Exact(Type::Class(c)) = actual
                && c.args.is_empty()
                && p.bounds
                    .iter()
                    .any(|b| b.contains_type_var() && b.internal_symbol() == c.internal_name)
            {
                subst.insert(p.name, arg.upper_bound());
            }
        }
        if subst.is_empty() {
            return None;
        }
        constraints(self.table, &default, ty, false, &mut subst);
        let mut out = site.clone();
        let mut params = site.args.to_vec();
        for (p, a) in cls.type_params.iter().zip(&mut params) {
            if let Some(t) = subst.get(&p.name) {
                *a = TypeArg::Exact(t.clone());
            }
        }
        out.args = params.into();
        args.insert(
            e.id,
            m.params.iter().map(|p| p.substitute(&subst)).collect(),
        );
        Some(Type::Class(out))
    }

    fn poly(&self, id: ExprId) -> bool {
        let Some(Resolution::Method(r)) = self.sema.get_resolution(id) else {
            return false;
        };
        self.table
            .get_class_sym(r.owner)
            .and_then(|c| {
                binding::method(&c, r.name.as_str(), r.descriptor.as_str())
                    .map(|m| !m.type_params.is_empty())
            })
            .unwrap_or(false)
    }

    fn actual(&self, id: ExprId) -> &Type {
        self.changes
            .get(&id)
            .unwrap_or_else(|| self.sema.get_type(id))
    }
    fn receiver(
        &self,
        id: ExprId,
        cls: &ClassSymbol,
        m: &MethodSymbol,
        result: &Type,
        vars: &mut Vars,
    ) -> Option<Type> {
        let site = self.actual(id);
        // A raw receiver erases every non-static member (JLS 4.8).
        if let Type::Class(c) = site
            && !cls.type_params.is_empty()
        {
            let owner = cls.internal_name;
            if c.is_raw || c.args.is_empty() && c.internal_name == owner {
                return Some(m.return_type.erasure());
            }
            if (self.changes.contains_key(&id)
                || c.args.iter().any(|a| matches!(a, TypeArg::Wildcard { .. })))
                && let Some(base) = project_supertype(self.table, &captured(self.table, c), owner)
            {
                for (p, a) in cls.type_params.iter().zip(base.args.iter()) {
                    if !declares(m, p.name) {
                        vars.insert(p.name, a.upper_bound());
                    }
                }
            }
        }
        // A recursive capture such as S extends Self<S> can reappear as
        // the uninstantiated S after another call in a fluent chain.
        if let (Type::TypeVar(a), Type::TypeVar(b)) = (site, result)
            && a.capture_id != 0
        {
            if a.owner == b.owner && b.capture_id != 0 {
                return Some(site.clone());
            }
            if b.capture_id == 0 && let Type::Class(c) = &*a.upper_bound
            && let Some(base)=project_supertype(self.table,c,cls.internal_name)
            && cls.type_params.iter().zip(base.args.iter()).any(|(param,arg)| {
                param.name==b.name && matches!(arg,TypeArg::Exact(Type::TypeVar(v)) if v.capture_id==a.capture_id)
            }) {return Some(site.clone());}
        }
        None
    }

    fn target(&self, id: ExprId, m: &MethodSymbol, result: &Type, vars: &mut Vars) -> Option<Type> {
        for t in &m.type_params {
            if let [Type::TypeVar(bound)] = t.bounds.as_slice()
                && let Some(cap) = vars.get(&bound.name).filter(|v| is_capture(v))
            {
                vars.insert(t.name, cap.clone());
            }
        }
        let goal = self.targets.get(&id);
        if !m.params.iter().any(Type::contains_type_var) {
            let mut inferred = Vars::new();
            constraints(self.table, &m.return_type, result, false, &mut inferred);
            if let Some(t) = recovery::recursive(m)
                && inferred.get(&t.name) == Some(&t.upper_bound().erasure())
            {
                return Some(m.return_type.clone());
            }
            let target = goal.filter(|t| !t.is_object() && !t.is_error())?;
            if m.params.is_empty() || inferred.values().any(Type::is_object) {
                let mut goals = Vars::new();
                constraints(self.table, &m.return_type, target, false, &mut goals);
                for (v, t) in goals {
                    if !t.is_object() && inferred.get(&v).is_some_and(|existing| existing.is_object()
                    || matches!(&t,Type::TypeVar(cap) if cap.capture_id!=0 && *cap.upper_bound==*existing)) {
                    vars.insert(v,t);
                }
                }
            }
        }
        // javac integrates a nested poly lambda's single return expression
        // into the outer invocation rather than finalizing it in isolation.
        if self.nested.contains(&id)
            && let (Some(Type::Class(expected)), Type::Class(actual), Type::Class(formal)) =
                (goal, result, &m.return_type)
            && expected.internal_name == actual.internal_name
            && let (
                [TypeArg::Wildcard { upper: Some(t), .. }],
                [TypeArg::Exact(a)],
                [TypeArg::Exact(Type::TypeVar(v))],
            ) = (
                expected.args.as_slice(),
                actual.args.as_slice(),
                formal.args.as_slice(),
            )
            && declares(m, v.name)
            && !t.is_object()
            && ristretto_compiler::types::hierarchy::is_subtype(self.table, a, t)
        {
            vars.insert(v.name, (**t).clone());
        }
        None
    }

    fn constructor(&self, id: ExprId, param: &Type, m: &MethodSymbol) -> Option<(Symbol, Type)> {
        let target = self.sema.method_ref_targets.get(&id)?;
        if !matches!(target.kind, MethodRefKind::Constructor)
            || !target.implementation_params.is_empty()
        {
            return None;
        }
        let expected = &target.functional.sam_return_type;
        let Type::Class(goal) = expected else {
            return None;
        };
        let ctor = self.table.get_class(&target.owner)?;
        if ctor.internal_name == goal.internal_name {
            return None;
        }
        let sam = self.table.resolve_functional_interface(param)?;
        let Type::TypeVar(v) = sam.sam_return_type else {
            return None;
        };
        if !declares(m, v.name) {
            return None;
        }
        let bounds = ctor
            .type_params
            .iter()
            .map(|p| (p.name, p.upper_bound()))
            .collect::<Vec<_>>();
        let args = ristretto_compiler::types::inference::infer_diamond_type_args(
            self.table,
            ctor.internal_name,
            &bounds,
            &[],
            &[],
            Some(expected),
        );
        Some((
            v.name,
            Type::Class(ClassType::parameterized(ctor.internal_name, args)),
        ))
    }

    fn functional(&self, id: ExprId) -> bool {
        matches!(
            self.arena.expr(id).kind,
            ExprKind::Lambda(_) | ExprKind::MethodRef(_)
        )
    }

    fn synthetic_cast(&self, id: ExprId) -> bool {
        // A witness for an inherited reference constrains the receiver,
        // but must never contribute an extra capture.
        let arg = self.arena.expr(id);
        matches!(arg.kind, ExprKind::Cast { .. })
            && self
                .view
                .projected
                .get(&self.view.id)
                .is_some_and(|map| map.original(arg.span.range.start).is_none())
    }

    fn invoke(
        &self,
        e: &Expr,
        call: &ristretto_compiler::ast::MethodCallExpr,
        r: &MethodResolution,
        args: &mut HashMap<ExprId, Vec<Type>>,
    ) -> Option<Type> {
        let name = r.name.as_str();
        let desc = r.descriptor.as_str();
        let cls = self.view.declaring_class(e, r.owner.as_str(), name, desc)?;
        let m = binding::method(&cls, name, desc)?;
        let values = self.arena.expr_list(call.args);
        if m.is_polymorphic_signature
            || m.is_varargs()
                && matches!(
                    r.owner.as_str(),
                    "java/lang/invoke/MethodHandle" | "java/lang/invoke/VarHandle"
                )
        {
            // MethodHandle and VarHandle access modes use the static types
            // of the actual arguments in the call site descriptor.
            args.insert(
                e.id,
                values
                    .iter()
                    .map(|&id| match self.actual(id) {
                        Type::Null => {
                            Type::Class(ClassType::simple(Symbol::intern("java/lang/Void")))
                        }
                        arg => arg.erasure(),
                    })
                    .collect(),
            );
            return None;
        }
        if m.return_type.is_object() && !r.return_type.is_object() && name != "clone" {
            if !m.params.iter().any(Type::contains_type_var) && m.params != r.param_types {
                args.insert(e.id, m.params.clone());
            }
            return Some(Type::object());
        }
        if m.type_params.is_empty() && cls.type_params.is_empty()
            || !m.return_type.contains_type_var()
                && !m.params.iter().any(Type::contains_type_var)
                && !matches!(&m.return_type,Type::Class(c) if !c.args.is_empty())
        {
            return None;
        }
        let mut subst = Vars::new();
        if let Some(recv) = call.receiver
            && !m.is_static()
            && let Some(t) = self.receiver(recv, &cls, m, &r.return_type, &mut subst)
        {
            return Some(t);
        }
        let generic = !m.type_params.is_empty() && call.type_args.is_empty();
        if generic && let Some(t) = self.target(e.id, m, &r.return_type, &mut subst) {
            return Some(t);
        }
        let fixed = self.view.jdk == 8
            || matches!(self.targets.get(&e.id), Some(Type::Class(c)) if c.args.iter().any(|a|matches!(a, TypeArg::Exact(_))));
        if generic
            && m.return_type == Type::Void
            && recovery::recursive(m).is_some()
            && m.params.iter().zip(values).all(|(p, &id)| {
                !p.contains_type_var()
                    || self.functional(id)
                        && self
                            .table
                            .resolve_functional_interface(p)
                            .is_some_and(|s| s.sam_return_type == Type::Void)
            })
        {
            args.insert(e.id, m.params.clone());
            return None;
        }
        let mut raw = false;
        let mut equal = Vars::new();
        for (param, &id) in m.params.iter().zip(values) {
            if self.synthetic_cast(id) {
                continue;
            }
            if self.sema.method_ref_targets.contains_key(&id) {
                if generic
                    && self.view.argument_position(e, true)
                    && let Some((v, t)) = self.constructor(id, param, m)
                {
                    subst.insert(v, t);
                }
                continue;
            }
            // A lambda contributes constraints through its functional return type.
            let sam;
            let lambda = matches!(self.arena.expr(id).kind, ExprKind::Lambda(_));
            let (param, id) = if lambda {
                let Some(&value) = self.returns.get(&id) else {
                    continue;
                };
                let Some(ft) = self.table.resolve_functional_interface(param) else {
                    continue;
                };
                sam = ft;
                (&sam.sam_return_type, value)
            } else {
                (param, id)
            };
            let arg = match self.actual(id) {
                Type::TypeVar(v) if !lambda && matches!(param, Type::Class(_)) => &*v.upper_bound,
                t => t,
            };
            match (param, arg) {
                (Type::Class(p), Type::Class(a)) if !p.args.is_empty() => {
                    let Some(a) =
                        project_supertype(self.table, &captured(self.table, a), p.internal_name)
                    else {
                        continue;
                    };
                    if unchecked(m, p, &a, generic, &mut subst) {
                        raw = true;
                        break;
                    }
                    if !generic {
                        continue;
                    }
                    for (formal, actual) in p.args.iter().zip(a.args.iter()) {
                        let (TypeArg::Exact(t), Some(name)) = (actual, input(m, formal, &subst))
                        else {
                            continue;
                        };
                        let invariant = matches!(formal, TypeArg::Exact(_));
                        if invariant && !lambda && !is_capture(t) {
                            equal.insert(name, t.clone());
                        }
                        if (is_capture(t) || self.changes.contains_key(&id))
                            && (invariant || !fixed)
                        {
                            subst.insert(name, t.clone());
                        }
                    }
                }
                (Type::Array(p), Type::Array(a))
                    if generic
                        && let Type::TypeVar(v) = &**p
                        && declares(m, v.name)
                        && (values.len() > 1 || unbounded_arg(a)) =>
                {
                    equal.insert(v.name, (**a).clone());
                }
                (Type::TypeVar(v), _) if generic && declares(m, v.name) => {
                    if let Type::TypeVar(cap) = arg
                        && cap.capture_id != 0
                        && !lambda
                        && (!self.poly(id)
                            || self.view.argument_position(self.arena.expr(id), true))
                    {
                        subst.insert(v.name, (*cap.upper_bound).clone());
                    } else if (self.changes.contains_key(&id) || lambda && is_capture(arg))
                        && !fixed
                    {
                        subst.insert(v.name, arg.clone());
                    }
                }
                _ => {}
            }
        }
        for (name, t) in equal {
            if subst.get(&name).is_some_and(is_capture) || unbounded_arg(&t) {
                subst.insert(name, t);
            }
        }
        // Some javac versions retain open variables when testing a
        // nested functional argument against an enclosing poly call.
        let deferred = generic
            && m.type_params.len() > 1
            && self.deferred.contains(&e.id)
            && values.iter().all(|&id| {
                self.functional(id)
                    && self
                        .sema
                        .method_ref_targets
                        .get(&id)
                        .is_none_or(|t| !matches!(t.kind, MethodRefKind::Constructor))
            });
        if subst.is_empty() && !raw && !deferred {
            return None;
        }
        let result = if raw {
            if matches!(&m.return_type,Type::TypeVar(v) if declares(m,v.name)) {
                m.return_type.erasure()
            } else {
                r.return_type.erasure()
            }
        } else {
            constraints(
                self.table,
                &m.return_type,
                &r.return_type,
                false,
                &mut subst,
            );
            m.return_type.substitute(&subst)
        };
        if m.params.iter().any(Type::contains_type_var) {
            if !raw && !deferred {
                for (p, t) in m.params.iter().zip(&r.param_types) {
                    constraints(self.table, p, t, false, &mut subst);
                }
            }
            let params: Vec<_> = m.params.iter().map(|p| p.substitute(&subst)).collect();
            if params != r.param_types {
                args.insert(e.id, params);
            }
        }
        Some(result)
    }
}

type Vars = AHashMap<Symbol, Type>;

fn declares(m: &MethodSymbol, name: Symbol) -> bool {
    m.type_params.iter().any(|v| v.name == name)
}

fn input(m: &MethodSymbol, formal: &TypeArg, vars: &Vars) -> Option<Symbol> {
    let v = match formal {
        TypeArg::Exact(Type::TypeVar(v)) => v,
        TypeArg::Wildcard { upper: Some(t), .. } => {
            let Type::TypeVar(v) = &**t else { return None };
            v
        }
        TypeArg::Wildcard { lower: Some(t), .. } => {
            // Consume a lower bound only if no input already fixed the
            // variable, e.g. assertThat(T, Matcher<? super T>).
            let Type::TypeVar(v) = &**t else { return None };
            if vars.contains_key(&v.name)
                || m.params
                    .iter()
                    .any(|p| matches!(p,Type::TypeVar(x) if x.name==v.name))
            {
                return None;
            }
            v
        }
        _ => return None,
    };
    declares(m, v.name).then_some(v.name)
}

fn unchecked(
    m: &MethodSymbol,
    p: &ClassType,
    a: &ClassType,
    generic: bool,
    vars: &mut Vars,
) -> bool {
    let raw = raw_bound(m, p, a);
    if !raw && (!a.is_raw || p.args.iter().all(|arg| *arg == TypeArg::unbounded())) {
        return false;
    }
    if generic {
        // With no argument constraints instantiate the upper bounds before
        // erasure, leaving a recursive bound as its original variable.
        if recovery::recursive(m).is_none() {
            for v in &m.type_params {
                vars.insert(v.name, v.upper_bound());
            }
        }
        if raw {
            for (f, t) in p.args.iter().zip(a.args.iter()) {
                if let (TypeArg::Exact(Type::TypeVar(v)), TypeArg::Exact(t)) = (f, t) {
                    vars.insert(v.name, t.clone());
                }
            }
        }
    }
    true
}

fn unbounded_arg(t: &Type) -> bool {
    matches!(t,Type::Class(c) if c.args.contains(&TypeArg::unbounded()))
}

fn is_capture(ty: &Type) -> bool {
    matches!(ty,Type::TypeVar(t) if t.capture_id!=0)
}

// Preserve the source wildcard. A capture's implicit declaration bound
// (e.g. E extends Enum<E>) is not an explicit '? extends Enum<E>'.
pub(super) fn captured(table: &SymbolTable, site: &ClassType) -> ClassType {
    let mut c = ristretto_compiler::types::hierarchy::capture_conversion(table, site);
    if c == *site {
        return c;
    }
    let mut args = c.args.to_vec();
    for (t, a) in args.iter_mut().zip(site.args.iter()) {
        if let (TypeArg::Exact(Type::TypeVar(v)), TypeArg::Wildcard { upper, .. }) = (t, a) {
            v.name = if upper.is_some() {
                Symbol::intern("? extends")
            } else {
                Symbol::EMPTY
            };
        }
    }
    c.args = args.into();
    c
}

/// Follow a parameter's class hierarchy for an argument constraint,
/// or a result's hierarchy for a target-type constraint.
pub(super) fn constraints(
    table: &SymbolTable,
    formal: &Type,
    actual: &Type,
    input: bool,
    vars: &mut AHashMap<Symbol, Type>,
) {
    match (formal, actual) {
        (Type::TypeVar(v), _) => {
            vars.entry(v.name).or_insert_with(|| actual.boxed());
        }
        (Type::Class(p), Type::Class(a)) => {
            let projected;
            let (p, a) = if p.internal_name == a.internal_name {
                (p, a)
            } else if input {
                let Some(c) = project_supertype(table, a, p.internal_name) else {
                    return;
                };
                projected = c;
                (p, &projected)
            } else {
                let Some(c) = project_supertype(table, p, a.internal_name) else {
                    return;
                };
                projected = c;
                (&projected, a)
            };
            for (x, y) in p.args.iter().zip(a.args.iter()) {
                if let (
                    TypeArg::Wildcard { lower: Some(s), .. },
                    TypeArg::Wildcard { lower: Some(t), .. },
                ) = (x, y)
                {
                    constraints(table, s, t, input, vars);
                } else if let TypeArg::Wildcard { lower: Some(t), .. } = y
                    && is_capture(t)
                {
                    constraints(table, &x.upper_bound(), t, input, vars);
                } else {
                    constraints(table, &x.upper_bound(), &y.upper_bound(), input, vars);
                }
            }
        }
        (Type::Array(p), Type::Array(a)) => constraints(table, p, a, input, vars),
        _ => {}
    }
}

// Inferring E extends Enum<E> from a raw Enum requires unchecked
// conversion, even if the argument's outer Class is parameterized.
fn raw_bound(m: &MethodSymbol, formal: &ClassType, actual: &ClassType) -> bool {
    formal
        .args
        .iter()
        .zip(actual.args.iter())
        .any(|(param, arg)| {
            let TypeArg::Exact(Type::TypeVar(v)) = param else {
                return false;
            };
            let ty = arg.upper_bound();
            let top = if let Type::TypeVar(a) = &ty {
                &*a.upper_bound
            } else {
                &ty
            };
            let Type::Class(c) = top else { return false };
            c.args.is_empty()
                && m.type_params.iter().any(|t| {
                    t.name == v.name
                        && t.bounds.iter().any(|b| {
                            matches!(b,Type::Class(bound)
                if bound.internal_name==c.internal_name && !bound.args.is_empty())
                        })
                })
        })
}
