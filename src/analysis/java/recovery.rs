//! Independently check candidates where a failed overload dropped part
//! of the expression tree. Keep the original errors unless all constraints
//! of an alternative can be established.
use super::*;
use ristretto_compiler::{
    ast::{AstArena, ExprId, MethodCallExpr, MethodRefReceiver},
    sema::{SymbolTable, TypeParamSymbol, UnitSema, env::is_exception_covered},
    types::{ClassType, hierarchy::is_assignable},
};

#[derive(Default)]
pub(super) struct Bindings {
    pub calls: HashMap<u32, Call<'static>>,
    pub handled: HashSet<usize>,
}

impl View {
    pub(super) fn recovered(&self) -> &Bindings {
        self.recovered.get_or_init(|| {
            let mut found = Bindings::default();
            let errors = self.db.diagnostics(self.id);
            if !errors.iter().any(|d| d.severity == Severity::Error) {
                return found;
            }
            let (Some(unit), Some(sema)) = (self.db.unit(self.id), self.db.unit_sema(self.id))
            else {
                return found;
            };
            let cx = Check {
                view: self,
                arena: &unit.arena,
                sema,
                table: self.db.symbols().for_file(self.id),
            };
            for (i, d) in errors.iter().enumerate() {
                if !matches!(
                    d.code,
                    DiagnosticCode::OVERLOAD | DiagnosticCode::TYPE_MISMATCH
                ) {
                    continue;
                }
                let at = d.span.range.start;
                let Some(e) = self.db.innermost_expr_at_offset(self.id, at) else {
                    continue;
                };
                let ExprKind::MethodCall(mc) = e.kind else {
                    continue;
                };
                let call = cx.arena.method_call(mc);
                if call.name.span.range.start != at || !call.type_args.is_empty() {
                    continue;
                }
                if d.code == DiagnosticCode::TYPE_MISMATCH {
                    if d.message.contains("does not conform to upper bound")
                        && cx.consumer(e.id, call).is_some()
                    {
                        found.handled.insert(i);
                    }
                    continue;
                }
                if d.message.starts_with("no suitable method found")
                    && let Some((outer, pos, inner)) = cx.nested(e.id, call)
                {
                    found.calls.insert(at, outer);
                    found.calls.insert(pos, inner);
                    found.handled.insert(i);
                }
                if d.message.ends_with("is ambiguous")
                    && let Some((outer, pos, inner)) = cx.functional(call)
                {
                    let arg = cx.arena.expr_list(call.args)[0];
                    let span = cx.arena.expr(arg).span.range;
                    for (n, item) in errors.iter().enumerate() {
                        if item.code == DiagnosticCode::TYPE_MISMATCH
                            && item.message.ends_with("is not a functional interface")
                            && (span.start..span.end).contains(&item.span.range.start)
                        {
                            found.handled.insert(n);
                        }
                    }
                    found.calls.insert(at, outer);
                    found.calls.insert(pos, inner);
                    found.handled.insert(i);
                }
            }
            found
        })
    }
}
struct Check<'a> {
    view: &'a View,
    arena: &'a AstArena,
    sema: &'a UnitSema,
    table: &'a SymbolTable,
}
impl Check<'_> {
    fn receiver(&self, id: ExprId) -> Option<&ClassType> {
        if let Type::Class(site) = self.sema.get_type(id) {
            Some(site)
        } else {
            None
        }
    }

    // If the only constraint on E is a consumer accepting its upper
    // bound, use E itself. Choosing Object would violate E extends F<E>.
    fn consumer(&self, id: ExprId, call: &MethodCallExpr) -> Option<()> {
        let Resolution::Method(r) = self.sema.get_resolution(id)? else {
            return None;
        };
        let owner = self.table.get_class_sym(r.owner)?;
        let m = binding::method(&owner, r.name.as_str(), r.descriptor.as_str())?;
        let p = recursive(m)?;
        if m.return_type != Type::Void {
            return None;
        }
        let (param, &arg) = unique(
            m.params
                .iter()
                .zip(self.arena.expr_list(call.args))
                .filter(|(t, _)| t.contains_type_var()),
        )?;
        let sam = self.table.resolve_functional_interface(param)?;
        let target = self.sema.method_ref_targets.get(&arg)?;
        let [Type::TypeVar(t)] = sam.sam_param_types.as_slice() else {
            return None;
        };
        let [accepts] = target.implementation_params.as_slice() else {
            return None;
        };
        (p.name == t.name
            && sam.sam_return_type == Type::Void
            && !accepts.is_error()
            && is_assignable(self.table, accepts, &p.upper_bound()))
        .then_some(())
    }

    // Propagate the same fresh variable through outer(inner(value), n).
    // Both methods must declare identical recursive bounds, with no
    // argument or assignment requiring a narrower instantiation.
    fn nested(
        &self,
        id: ExprId,
        call: &MethodCallExpr,
    ) -> Option<(Call<'static>, u32, Call<'static>)> {
        let args = self.arena.expr_list(call.args);
        let (&first, rest) = args.split_first()?;
        let ExprKind::MethodCall(mc) = self.arena.expr(first).kind else {
            return None;
        };
        let source = self.arena.method_call(mc);
        if !source.type_args.is_empty() {
            return None;
        }
        let Resolution::Method(r) = self.sema.get_resolution(first)? else {
            return None;
        };
        let cls = self.view.declaring_class(
            self.arena.expr(first),
            r.owner.as_str(),
            r.name.as_str(),
            r.descriptor.as_str(),
        )?;
        let inner = binding::method(&cls, r.name.as_str(), r.descriptor.as_str())?;
        let a = recursive(inner)?;
        if inner.params.iter().any(Type::contains_type_var) || !variable(&inner.return_type, a) {
            return None;
        }
        let site = if let Some(recv) = call.receiver {
            self.table
                .get_class_sym(self.receiver(recv)?.internal_name)?
        } else {
            self.table.get_class(
                &self
                    .view
                    .db
                    .enclosing_class_at(self.view.id, call.name.span.range.start)?,
            )?
        };
        let outer = unique(
            site.methods
                .iter()
                .filter(|m| m.name == call.name.name && m.params.len() == args.len()),
        )?;
        let b = recursive(outer)?;
        if !outer.is_public() && site.file_id != self.view.id
            || !outer.throws.is_empty()
            || !variable(outer.params.first()?, b)
            || !variable(&outer.return_type, b)
            || a.bounds
                .iter()
                .map(describe)
                .ne(b.bounds.iter().map(describe))
            || !outer.params[1..].iter().zip(rest).all(|(param, &id)| {
                let t = self.sema.get_type(id);
                !param.contains_type_var() && !t.is_error() && is_assignable(self.table, param, t)
            })
        {
            return None;
        }
        let assigned = self.arena.exprs.iter().find_map(|e| match e.kind {
            ExprKind::Assign { target, value, .. } if value == id => {
                Some(self.sema.get_type(target))
            }
            _ => None,
        })?;
        if assigned.is_error() || !is_assignable(self.table, assigned, &b.upper_bound()) {
            return None;
        }
        Some((
            bind(outer, &outer.params, &outer.return_type),
            source.name.span.range.start,
            bind(inner, &r.param_types, &inner.return_type),
        ))
    }

    // A reference cannot target an unconstrained type variable. Among
    // overloads f(T) and f(Producer<? extends T>) only the latter is
    // potentially applicable when a generic reference produces T.
    fn functional(&self, call: &MethodCallExpr) -> Option<(Call<'static>, u32, Call<'static>)> {
        let &[id] = self.arena.expr_list(call.args) else {
            return None;
        };
        let ExprKind::MethodRef(r) = &self.arena.expr(id).kind else {
            return None;
        };
        let MethodRefReceiver::Expr(recv) = r.receiver else {
            return None;
        };
        if !matches!(self.arena.expr(recv).kind, ExprKind::This(None)) || !r.type_args.is_empty() {
            return None;
        }
        let site = self.receiver(call.receiver?)?;
        let methods = self.table.collect_methods(site, call.name.name.as_str());
        let mut applicable = None;
        for m in methods
            .iter()
            .filter(|m| m.symbol.is_public() && m.subst_params.len() == 1)
        {
            if m.symbol.is_static() || m.symbol.is_varargs() || !m.symbol.type_params.is_empty() {
                return None;
            }
            let p = &m.subst_params[0];
            if p.erasure().is_object() {
                continue;
            }
            let sam = self.table.resolve_functional_interface(p)?;
            if applicable.is_some() || !m.subst_throws.is_empty() {
                return None;
            }
            applicable = Some((m, sam));
        }
        let (outer, sam) = applicable?;
        let owner = self
            .view
            .db
            .enclosing_class_at(self.view.id, r.name.span.range.start)?;
        let cls = self.table.get_class(&owner)?;
        let inner = unique(
            cls.methods
                .iter()
                .filter(|m| m.name == r.name.name && !m.is_static()),
        )?;
        let [v] = inner.type_params.as_slice() else {
            return None;
        };
        if !v.upper_bound().is_object()
            || !matches!(&inner.return_type,Type::TypeVar(t) if t.name==v.name)
            || inner.params.len() != sam.sam_param_types.len()
            || !inner
                .params
                .iter()
                .zip(&sam.sam_param_types)
                .all(|(p, a)| !p.contains_type_var() && is_assignable(self.table, p, a))
            || inner
                .throws
                .iter()
                .any(|ex| !is_exception_covered(self.table, ex, &sam.sam_throws))
        {
            return None;
        }
        Some((
            bind(&outer.symbol, &outer.subst_params, &outer.subst_return),
            r.name.span.range.start,
            bind(inner, &inner.params, &sam.sam_return_type),
        ))
    }
}

fn bind(m: &MethodSymbol, params: &[Type], result: &Type) -> Call<'static> {
    Call {
        owner: m.owner.as_str().replace('/', "."),
        name: m.name.as_str(),
        descriptor: m.descriptor.as_str(),
        result: describe(result),
        args: params.iter().map(describe).collect(),
        span: (!m.span.file.is_synthetic()).then_some(m.span),
    }
}

fn variable(t: &Type, p: &TypeParamSymbol) -> bool {
    matches!(t,Type::TypeVar(v) if v.name==p.name)
}

pub(super) fn recursive(m: &MethodSymbol) -> Option<&TypeParamSymbol> {
    let [p] = m.type_params.as_slice() else {
        return None;
    };
    p.bounds
        .iter()
        .any(|b| {
            matches!(b,Type::Class(c) if c.args.iter().any(|arg|match arg {
                TypeArg::Exact(v)=>variable(v,p),
                TypeArg::Wildcard{lower:Some(t),..}=>variable(t,p),
                _=>false,
            }))
        })
        .then_some(p)
}
