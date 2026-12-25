//! Recover the qualifier of an exact inherited reference in target-typed calls.
//! For example, in comparing(Child::inherited), the input is Child even
//! when the selected declaration belongs to Parent.
use super::*;
use ristretto_compiler::{
    ast::{ExprId, LambdaBody, Stmt},
    sema::{MethodRefKind, MethodResolution, UnitSema},
    types::hierarchy::is_erased_subtype,
};

impl View {
    pub(super) fn check_references(&mut self, f: &File, ws: &mut Workspace) {
        if self.projected.contains_key(&self.id) {
            return;
        }
        let (Some(unit), Some(sema)) = (self.db.unit(self.id), self.db.unit_sema(self.id)) else {
            return;
        };
        let prior = self.db.diagnostics(self.id);
        let conversions = prior
            .iter()
            .any(|d| d.code == DiagnosticCode::TYPE_MISMATCH);
        let failed: HashSet<_> = prior
            .iter()
            .filter(|d| {
                matches!(
                    d.code,
                    DiagnosticCode::OVERLOAD | DiagnosticCode::TYPE_MISMATCH
                )
            })
            .map(|d| d.span.range.start)
            .collect();
        if sema.method_ref_targets.is_empty() && failed.is_empty() {
            return;
        }
        let arena = &unit.arena;
        let context = std::sync::OnceLock::new();
        let mut edits = BTreeMap::new();
        let mut calls = Vec::new();
        for e in &arena.exprs {
            let ExprKind::MethodCall(mc) = e.kind else {
                continue;
            };
            let call = arena.method_call(mc);
            if !call.type_args.is_empty() {
                continue;
            }
            let args = arena.expr_list(call.args);
            let name = call.name.span.range.start;
            let bad = failed.contains(&name) || failed.contains(&e.span.range.start);
            if bad
                && let Some(id) = call.receiver
                && let Some((at, hint, desc)) = self.conditional_witness(sema, id)
            {
                edits.insert(at, hint);
                calls.push((at, desc));
                continue;
            }
            let Some(Resolution::Method(r)) = sema.get_resolution(e.id) else {
                if bad && let Some((at, hint, desc)) = self.witness(sema, e, call, args) {
                    edits.insert(at, hint);
                    calls.push((name, desc));
                }
                continue;
            };
            if bad
                && self.jdk > 8
                && let Some(Type::Class(c)) = self.inferred(f, e.id)
                && c.args.is_empty()
                && matches!(&r.return_type,Type::Class(owner) if !owner.args.is_empty() && c.internal_name==owner.internal_name)
            {
                edits.insert(
                    e.span.range.start,
                    format!("({}) ", c.internal_name.as_str().replace(['/', '$'], ".")),
                );
                calls.push((name, r.descriptor));
            }
            if bad
                && conversions
                && let [arg] = args
                && let Some(goal) = context
                    .get_or_init(|| self.inference(f, arena, sema))
                    .targets
                    .get(&e.id)
                && let Some((at, hint, desc)) = self.argument_witness(sema, *arg, r, goal)
            {
                edits.insert(at, hint);
                calls.push((at, desc));
            }
            if conversions
                && args
                    .iter()
                    .any(|&a| matches!(arena.expr(a).kind, ExprKind::Lambda(_)))
                && let Some(recv) = call.receiver
                && let Type::Class(site) = sema.get_type(recv)
                && !site.args.is_empty()
                && let Some(Type::Class(raw)) = self.inferred(f, recv)
                && raw.internal_name == site.internal_name
                && raw.args.is_empty()
            {
                let range = arena.expr(recv).span.range;
                if !edits.contains_key(&range.start)
                    && f.text.source.is_char_boundary(range.start as usize)
                    && f.text.source.is_char_boundary(range.end as usize)
                {
                    let ty = raw.internal_name.as_str().replace(['/', '$'], ".");
                    edits.insert(range.start, format!("(({ty}) "));
                    edits.insert(range.end, ")".to_string());
                    calls.push((call.name.span.range.start, r.descriptor));
                }
            }
            for (i, &id) in args.iter().enumerate() {
                if let Some(text) = self.qualifier(sema, r, i, id) {
                    let start = arena.expr(id).span.range.start;
                    if f.text.source.is_char_boundary(start as usize) {
                        edits.insert(start, text);
                        calls.push((call.name.span.range.start, r.descriptor));
                    }
                }
            }
        }
        if edits.is_empty() || edits.len() > 64 {
            return;
        }
        let (source, map) = projection::SourceMap::insert(&f.text.source, edits);
        ws.set_file(&f.uri, source);
        let db = ws.analysis();
        let Some(id) = db.file_id(Path::new(&f.uri)) else {
            return;
        };
        // Require the same overload and no new errors, even in an
        // incomplete file with other unrelated diagnostics.
        let unchanged = db
            .diagnostics(id)
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .all(|d| {
                prior.iter().any(|old| {
                    old.code == d.code
                        && old.message == d.message
                        && map.generated(old.span.range.start) == d.span.range.start
                })
            });
        if id == self.id
            && unchanged
            && let Some(next) = db.unit_sema(id) && calls.iter().all(|&(at, desc)| {
            let Some(e) = db.innermost_expr_at_offset(id, map.generated(at)) else {
                return false;
            };
            matches!(next.get_resolution(e.id),Some(Resolution::Method(m)) if m.descriptor==desc)
        }) {
            self.inferred.take();
            self.arguments.take();
            self.db = db;
            self.projected.insert(id, Arc::new(map));
        } else {
            ws.set_file(&f.uri, f.text.source.clone());
        }
    }

    fn witness(
        &self,
        sema: &UnitSema,
        e: &Expr,
        call: &ristretto_compiler::ast::MethodCallExpr,
        args: &[ExprId],
    ) -> Option<(u32, String, ristretto_compiler::Symbol)> {
        let table = self.db.symbols().for_file(self.id);
        let &[arg] = args else { return None };
        let ty = sema.get_type(arg);
        let Type::Class(actual) = ty else { return None };
        let owner = table.get_class_sym(sema.get_type(call.receiver?).internal_symbol())?;
        let methods = || {
            owner.methods.iter().filter(|m| {
                m.name == call.name.name
                    && m.params.len() == 1
                    && !m.type_params.is_empty()
                    && !m.is_bridge_or_synthetic()
            })
        };
        // A raw argument selects a more specific erased overload. Only
        // remove target constraints when a checked conversion is impossible.
        if actual.args.is_empty() && let Some(m)=unique(methods().filter(|m|
            matches!(&m.params[0],Type::Class(c) if c.internal_name==actual.internal_name && !c.args.is_empty() && !c.args.iter().all(|a|*a==TypeArg::unbounded()))))
            && let Type::Class(result)=m.return_type.erasure(){
            return Some((e.span.range.start,format!("({}) ",result.internal_name.as_str().replace(['/','$'],".")),m.descriptor))
        }
        let m = unique(methods())?;
        let mut subst = ahash::AHashMap::new();
        inference::constraints(table, &m.params[0], ty, true, &mut subst);
        let mut names = vec![];
        for p in &m.type_params {
            let t = match subst.get(&p.name)? {
                Type::TypeVar(v) if v.capture_id != 0 => &*v.upper_bound,
                t => t,
            };
            if !matches!(t, Type::Class(_)) || t.is_object() {
                return None;
            }
            names.push(describe(t).replace('$', "."));
        }
        Some((
            call.name.span.range.start,
            format!("<{}>", names.join(",")),
            m.descriptor,
        ))
    }

    // A poly invocation nested in an argument may need an outer return
    // constraint. E.g. collect(toList()) returning Collection<List<T>>
    // from a Stream<ArrayList<T>> must widen its list element to List<T>.
    fn argument_witness(
        &self,
        sema: &UnitSema,
        arg: ExprId,
        r: &MethodResolution,
        goal: &Type,
    ) -> Option<(u32, String, ristretto_compiler::Symbol)> {
        let table = self.db.symbols().for_file(self.id);
        let arena = &self.db.unit(self.id)?.arena;
        let ExprKind::MethodCall(mc) = arena.expr(arg).kind else {
            return None;
        };
        let call = arena.method_call(mc);
        if !call.type_args.is_empty()
            || call.receiver.is_none()
            || !arena.expr_list(call.args).is_empty()
        {
            return None;
        }
        let Resolution::Method(child) = sema.get_resolution(arg)? else {
            return None;
        };
        let owner = table.get_class_sym(r.owner)?;
        let m = binding::method(&owner, r.name.as_str(), r.descriptor.as_str())?;
        let (Type::TypeVar(v), [Type::Class(p)]) = (&m.return_type, m.params.as_slice()) else {
            return None;
        };
        let slot = p
            .args
            .iter()
            .position(|a| matches!(a, TypeArg::Exact(Type::TypeVar(t)) if t.name==v.name))?;
        let factory = table.get_class_sym(child.owner)?;
        let make = binding::method(&factory, child.name.as_str(), child.descriptor.as_str())?;
        let (Type::Class(product), [param]) = (&make.return_type, make.type_params.as_slice())
        else {
            return None;
        };
        if product.internal_name != p.internal_name {
            return None;
        }
        let mut subst = ahash::AHashMap::new();
        inference::constraints(
            table,
            &product.args.get(slot)?.upper_bound(),
            goal,
            false,
            &mut subst,
        );
        let t = subst.get(&param.name)?;
        if !matches!(t, Type::Class(_)) {
            return None;
        }
        Some((
            call.name.span.range.start,
            format!("<{}>", describe(t).replace('$', ".")),
            child.descriptor,
        ))
    }

    // Infer a lower bound from each branch before combining the return
    // types. Capturing the conditional's wildcard first loses the join.
    fn conditional_witness(
        &self,
        sema: &UnitSema,
        recv: ExprId,
    ) -> Option<(u32, String, ristretto_compiler::Symbol)> {
        let table = self.db.symbols().for_file(self.id);
        let arena = &self.db.unit(self.id)?.arena;
        let ExprKind::MethodCall(mc) = arena.expr(recv).kind else {
            return None;
        };
        let call = arena.method_call(mc);
        let &[id] = arena.expr_list(call.args) else {
            return None;
        };
        if !call.type_args.is_empty() || call.receiver.is_none() {
            return None;
        }
        let ExprKind::Lambda(l) = &arena.expr(id).kind else {
            return None;
        };
        let Resolution::Method(r) = sema.get_resolution(recv)? else {
            return None;
        };
        let Type::Class(result) = &r.return_type else {
            return None;
        };
        let [arg] = result.args.as_slice() else {
            return None;
        };
        let upper = match arg {
            TypeArg::Wildcard { upper: Some(t), .. } => &**t,
            TypeArg::Exact(Type::TypeVar(v)) if v.capture_id != 0 => &*v.upper_bound,
            _ => return None,
        };
        let owner = table.get_class_sym(r.owner)?;
        let m = binding::method(&owner, r.name.as_str(), r.descriptor.as_str())?;
        let [t] = m.type_params.as_slice() else {
            return None;
        };
        let sam = table.resolve_functional_interface(m.params.first()?)?;
        let value = match l.body {
            LambdaBody::Expr(value) => value,
            LambdaBody::Block(b) => arena.stmts.iter().find_map(|s| match s {
                Stmt::Return {
                    value: Some(v),
                    span,
                } if span.range.start >= b.span.range.start
                    && span.range.end <= b.span.range.end
                    && matches!(arena.expr(*v).kind, ExprKind::Conditional { .. }) =>
                {
                    Some(*v)
                }
                _ => None,
            })?,
        };
        let ExprKind::Conditional {
            then_expr,
            else_expr,
            ..
        } = arena.expr(value).kind
        else {
            return None;
        };
        let branch = |id| {
            let mut vars = ahash::AHashMap::new();
            inference::constraints(
                table,
                &sam.sam_return_type,
                sema.get_type(id),
                true,
                &mut vars,
            );
            vars.remove(&t.name)
        };
        let lub = ristretto_compiler::types::hierarchy::lub(
            table,
            &branch(then_expr)?,
            &branch(else_expr)?,
        );
        if lub != *upper || !matches!(lub, Type::Class(_)) {
            return None;
        }
        Some((
            call.name.span.range.start,
            format!("<{}>", describe(&lub).replace('$', ".")),
            r.descriptor,
        ))
    }

    fn qualifier(
        &self,
        sema: &UnitSema,
        r: &MethodResolution,
        i: usize,
        id: ExprId,
    ) -> Option<String> {
        let target = sema.method_ref_targets.get(&id)?;
        if !matches!(target.kind, MethodRefKind::UnboundInstance) {
            return None;
        }
        let Type::Class(site) = target.functional.sam_param_types.first()? else {
            return None;
        };
        let Type::Class(goal) = r.param_types.get(i)? else {
            return None;
        };
        let table = self.db.symbols().for_file(self.id);
        let mut goal = goal.clone();
        let mut args = goal.args.to_vec();
        let mut change = false;
        for arg in &mut args {
            if let TypeArg::Wildcard {
                lower: Some(bound), ..
            } = arg
                && bound.internal_symbol() != site.internal_name
                && bound.internal_symbol().as_str() == target.owner
                && is_erased_subtype(table, site.internal_name, bound.internal_symbol())
            {
                *arg = TypeArg::Exact(Type::Class(site.clone()));
                change = true;
            }
        }
        if !change {
            return None;
        }
        goal.args = args.into();
        let ty = Type::Class(goal);
        if table.resolve_functional_interface(&ty)?.sam_param_types
            != target.functional.sam_param_types
        {
            return None;
        }
        Some(format!("({})", describe(&ty).replace('$', ".")))
    }
}
