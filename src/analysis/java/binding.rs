//! Keep source declarations distinct from JVM linkage targets and generic
//! invocation types distinct from their erased descriptors.
use super::*;
use ristretto_compiler::{
    Symbol, ast::MethodRefReceiver, sema::SymbolTable, types::hierarchy::is_erased_subtype,
};

/// Capture variables are internal identities. Render their bounds wherever
/// they occur, including the arguments of a generic return type.
pub(super) fn describe(ty: &Type) -> String {
    display(ty, None)
}

fn display(ty: &Type, table: Option<&SymbolTable>) -> String {
    use std::fmt::Write;
    fn render(s: &mut String, ty: &Type, table: Option<&SymbolTable>, depth: u8) {
        if depth > 40 || s.len() > 16384 {
            s.push('?');
            return;
        }
        match ty {
            Type::TypeVar(v) if v.capture_id != 0 => {
                if v.lower_bound.as_deref() == Some(&*v.upper_bound) {
                    render(s, &v.upper_bound, table, depth + 1);
                    return;
                }
                s.push('?');
                if let Some(lower) = v
                    .lower_bound
                    .as_deref()
                    .filter(|t| !matches!(t, Type::Null))
                {
                    s.push_str(" super ");
                    render(s, lower, table, depth + 1);
                } else if v.name.as_str() == "? extends"
                    || !v.name.is_empty()
                        && !v.upper_bound.is_object()
                        && !table
                            .and_then(|t| t.get_class_sym(v.owner))
                            .is_some_and(|c| {
                                c.type_params
                                    .iter()
                                    .any(|p| p.name == v.name && p.upper_bound() == *v.upper_bound)
                            })
                {
                    s.push_str(" extends ");
                    render(s, &v.upper_bound, table, depth + 1);
                }
            }
            Type::Intersection(bounds) => {
                // javac gives an interface-only intersection Object as
                // its implicit superclass when exhibiting an inferred type.
                let mut separator = "";
                if bounds
                    .first()
                    .and_then(|b| table?.get_class_sym(b.internal_symbol()))
                    .is_some_and(|c| c.is_interface())
                {
                    s.push_str("java.lang.Object");
                    separator = " & ";
                }
                for b in bounds.iter() {
                    s.push_str(separator);
                    render(s, b, table, depth + 1);
                    separator = " & ";
                }
            }
            Type::Array(element) => {
                render(s, element, table, depth + 1);
                s.push_str("[]");
            }
            Type::Class(c) => {
                let name = c.internal_name.as_str();
                if name
                    .rsplit_once('$')
                    .is_some_and(|(_, part)| part.parse::<u32>().is_ok())
                    && let Some(cls) = table.and_then(|t| t.get_class_sym(c.internal_name))
                    && cls.is_source
                    && let Some(base) = cls.interfaces.first().or(cls.super_class.as_ref())
                {
                    s.push_str("<anonymous ");
                    render(s, base, table, depth + 1);
                    s.push('>');
                    return;
                }
                let local = name.rsplit_once('$').and_then(|(_, part)| {
                    let simple = part.trim_start_matches(|c: char| c.is_ascii_digit());
                    (simple != part && !simple.is_empty()).then_some(simple)
                });
                if let Some(owner) = &c.owner
                    && let Some((_, inner)) = name.rsplit_once('$')
                {
                    render(s, &Type::Class((**owner).clone()), table, depth + 1);
                    s.push('.');
                    s.push_str(inner);
                } else {
                    s.push_str(&local.unwrap_or(name).replace('/', "."));
                }
                if !c.args.is_empty() {
                    s.push('<');
                    for (i, arg) in c.args.iter().enumerate() {
                        if i != 0 {
                            s.push_str(", ");
                        }
                        match arg {
                            TypeArg::Exact(v) => render(s, v, table, depth + 1),
                            TypeArg::Wildcard { upper: Some(t), .. } => {
                                s.push_str("? extends ");
                                render(s, t, table, depth + 1);
                            }
                            TypeArg::Wildcard { lower: Some(t), .. } => {
                                s.push_str("? super ");
                                render(s, t, table, depth + 1);
                            }
                            _ => s.push('?'),
                        }
                    }
                    s.push('>');
                }
            }
            _ => {
                let _ = write!(s, "{ty}");
            }
        }
    }
    let mut s = String::new();
    render(&mut s, ty, table, 0);
    s
}

#[derive(Clone)]
pub(crate) struct Call<'a> {
    pub name: &'a str,
    pub owner: String,
    pub descriptor: &'a str,
    pub result: String,
    pub args: Vec<String>,
    pub span: Option<Span>,
}
impl View {
    pub(super) fn display(&self, t: &Type) -> String {
        display(t, Some(self.db.symbols().for_file(self.id)))
    }
    pub(super) fn read_type(&self, f: &File, i: usize, ty: &Type) -> String {
        // Only a read undergoes capture conversion. If the upper and
        // lower bounds coincide there is only one possible type.
        if let Type::Class(site) = ty
            && site
                .args
                .iter()
                .any(|a| matches!(a, TypeArg::Wildcard { lower: Some(_), .. }))
            && !matches!(f.text.word(i + 1), "." | "::" | "=")
        {
            let table = self.db.symbols().for_file(self.id);
            return self.display(&Type::Class(inference::captured(table, site)));
        }
        self.display(ty)
    }
    pub(super) fn argument_position(&self, expr: &Expr, generic: bool) -> bool {
        let Some(unit) = self.db.unit(self.id) else {
            return false;
        };
        let Some(sema) = self.db.unit_sema(self.id) else {
            return false;
        };
        let positions = self.arguments.get_or_init(|| {
            let arena = &unit.arena;
            let mut ids = vec![0; arena.exprs.len()];
            let mut pending = Vec::new();
            for node in &arena.exprs {
                let args = match &node.kind {
                    ExprKind::MethodCall(call) => arena.method_call(*call).args,
                    ExprKind::NewClass(n) => n.args,
                    _ => continue,
                };
                for (i,&id) in arena.expr_list(args).iter().enumerate() {
                    let keeps_capture = matches!(sema.get_resolution(node.id),Some(Resolution::Method(r))
                        if matches!(r.param_types.get(i),Some(Type::TypeVar(v)) if v.capture_id!=0));
                    pending.push((id, if keeps_capture {3} else {1}));
                }
            }
            while let Some((i, kind)) = pending.pop() {
                let Some(slot) = ids.get_mut(i.0 as usize) else {
                    continue;
                };
                if *slot >= kind {
                    continue;
                }
                *slot = kind;
                match arena.expr(i).kind {
                    ExprKind::Paren(inner) => pending.push((inner, kind)),
                    ExprKind::Conditional {
                        then_expr,
                        else_expr,
                        ..
                    } => pending.extend([(then_expr, 2), (else_expr, 2)]),
                    _ => (),
                }
            }
            ids
        });
        // Native javac 8 projects poly expressions (generic invocations
        // and conditionals). Later releases project direct arguments too.
        match positions.get(expr.id.0 as usize) {
            Some(1) => generic || self.jdk > 8,
            Some(2) => true,
            Some(3) => !generic && self.jdk > 8,
            _ => false,
        }
    }
    fn call_result(&self, expr: &Expr, ty: &Type, generic: bool) -> String {
        if let Type::TypeVar(v) = ty
            && v.capture_id != 0
            && self.argument_position(expr, generic)
        {
            return self.display(&v.upper_bound);
        }
        self.display(ty)
    }
    pub fn type_name(&self, f: &File, start: usize, i: usize) -> Option<String> {
        let path: Vec<_> = (start..=i).step_by(2).map(|p| f.text.word(p)).collect();
        self.resolve_type(f, i, &path)
    }
    pub fn resolve_type(&self, f: &File, i: usize, path: &[&str]) -> Option<String> {
        use ristretto_compiler::sema::enter::{TypeNameResolution, resolve_type_name_checked};
        let at = self.byte(f.text.tokens.get(i)?.start());
        let table = self.db.symbols().for_file(self.id);
        // Anonymous and local classes may live inside a lambda body,
        // beyond the member declarations in the compilation unit.
        let local = f
            .owner(i)
            .filter(|c| c.flags.contains(Flags::LOCAL))
            .and_then(|_| {
                table
                    .source_classes_iter()
                    .filter(|c| c.file_id == self.id && c.span.range.contains(at))
                    .min_by_key(|c| c.span.range.end - c.span.range.start)
                    .map(|c| c.internal_name.to_string())
            });
        let caller = local
            .or_else(|| self.db.enclosing_class_at(self.id, at))
            .unwrap_or_default();
        let TypeNameResolution::Found(name) =
            resolve_type_name_checked(path, &caller, self.id, table)
        else {
            return None;
        };
        Some(name.replace('/', "."))
    }
    /// JVM field references can name the qualifying subclass. Source
    /// navigation and references must agree on the declaring class.
    pub fn field(&self, f: &File, i: usize) -> Option<(String, &'static str, String, Span)> {
        let t = f.text.tokens.get(i)?;
        let expr = self
            .db
            .innermost_expr_at_offset(self.id, self.byte(t.start()))?;
        if self.byte(t.end() - 1) + 1 != expr.span.range.end {
            return None;
        }
        let unit = self.db.unit_sema(self.id)?;
        let Resolution::Field {
            owner,
            name,
            descriptor,
            decl_span,
            ..
        } = unit.get_resolution(expr.id)?
        else {
            return None;
        };
        if name.as_str() != f.text.word(i) {
            return None;
        }
        let table = self.db.symbols().for_file(self.id);
        let class = ristretto_compiler::types::ClassType::simple(*owner);
        let actual = table
            .lookup_field(&class, name.as_str())
            .map_or(*owner, |(field, _)| field.owner);
        let ty = self
            .inferred(f, expr.id)
            .unwrap_or_else(|| unit.get_type(expr.id));
        Some((
            actual.replace('/', "."),
            descriptor.as_str(),
            self.read_type(f, i, ty),
            *decl_span,
        ))
    }
    pub fn call<'a>(&'a self, f: &File, token: usize) -> Option<Call<'a>> {
        let at = self.byte(f.text.tokens.get(token)?.start());
        if let Some(c) = self.recovered().calls.get(&at) {
            return Some(c.clone());
        }
        let unit = self.db.unit_sema(self.id)?;
        if matches!(f.text.word(token), "this" | "super")
            && f.text.word(token + 1) == "("
            && let Some((_, Resolution::Method(r))) = unit
                .ctor_call_resolutions
                .iter()
                .filter(|(span, _)| span.range.contains(at))
                .min_by_key(|(span, _)| span.range.end - span.range.start)
        {
            let class = self.db.symbols().for_file(self.id).get_class_sym(r.owner);
            let declared = class
                .as_ref()
                .and_then(|c| method(c, "<init>", r.descriptor.as_str()));
            let params = r.param_types.iter().enumerate().map(|(i, t)| {
                if f.text.word(token) == "this"
                    && let Type::Class(c) = t
                    && c.args.is_empty()
                    && let Some(p @ Type::Class(_)) = declared.and_then(|m| m.params.get(i))
                    && !p.contains_type_var()
                    && p.internal_symbol() == c.internal_name
                {
                    return self.display(p);
                }
                self.display(t)
            });
            return Some(Call {
                name: "<init>",
                owner: r.owner.replace('/', "."),
                descriptor: r.descriptor.as_str(),
                result: "void".into(),
                args: params.collect(),
                span: declared
                    .map(|m| m.span)
                    .or(Some(r.decl_span))
                    .filter(|s| !s.file.is_synthetic()),
            });
        }
        let expr = self.db.innermost_expr_at_offset(self.id, at)?;
        // An anonymous class expression encloses its entire body. Its
        // constructor only owns the final name of the instantiated type.
        let id = match &expr.kind {
            ExprKind::NewClass(n) => match &n.ty {
                ristretto_compiler::ast::TypeRef::Named { segments, .. } => {
                    Some(&segments.last()?.name)
                }
                _ => None,
            },
            ExprKind::MethodCall(call) => {
                Some(&self.db.unit(self.id)?.arena.method_call(*call).name)
            }
            ExprKind::MethodRef(r) => Some(&r.name),
            _ => None,
        };
        if id.is_some_and(|id| id.span.range.start != at) {
            return None;
        }
        let name = f.text.word(token);
        let (owner, symbol, descriptor, ty, args, span) =
            if let Some(r) = unit.method_ref_targets.get(&expr.id) {
                (
                    r.owner.as_str(),
                    r.method_name.as_str(),
                    r.method_descriptor.as_str(),
                    &r.implementation_return,
                    &r.implementation_params,
                    None,
                )
            } else if let Some(Resolution::Method(r)) = unit.get_resolution(expr.id) {
                (
                    r.owner.as_str(),
                    r.name.as_str(),
                    r.descriptor.as_str(),
                    &r.return_type,
                    &r.param_types,
                    Some(r.decl_span),
                )
            } else {
                return self.delegating_reference(f, token);
            };
        if name != symbol
            && (symbol != "<init>"
                || name != "new"
                    && owner
                        .rsplit(['/', '$'])
                        .next()
                        .map(|s| s.trim_start_matches(|c: char| c.is_ascii_digit()))
                        != Some(name))
        {
            return None;
        }
        let mut declaring = owner;
        let mut generic = false;
        let mut span = span.filter(|s| !s.file.is_synthetic());
        if let Some(cls) = self.declaring_class(expr, owner, symbol, descriptor)
            && let Some(m) = method(&cls, symbol, descriptor)
        {
            declaring = cls.internal_name.as_str();
            generic = !m.type_params.is_empty();
            span = cls.is_source.then_some(m.span);
        }
        Some(Call {
            name: symbol,
            owner: declaring.replace('/', "."),
            descriptor,
            result: if symbol == "<init>" && matches!(expr.kind, ExprKind::NewClass(_)) {
                let ty = self
                    .inferred(f, expr.id)
                    .unwrap_or_else(|| unit.get_type(expr.id));
                // Diamond on an anonymous class carries both its inferred
                // base and the synthetic subclass in the compiler's type.
                if let Type::Intersection(bounds) = ty
                    && let Some(base) = bounds.first()
                    && matches!(&expr.kind,ExprKind::NewClass(n) if n.anonymous_body.is_some())
                {
                    format!("<anonymous {}>", self.display(base))
                } else {
                    self.display(ty)
                }
            } else if symbol == "<init>" {
                owner.replace('/', ".")
            } else if symbol == "getClass" && descriptor == "()Ljava/lang/Class;" {
                // JLS 15.12.2.6. getClass's invocation type depends on the
                // erased receiver, unlike the method signature Class<?>.
                self.display(unit.get_type(expr.id))
            } else {
                self.call_result(expr, self.inferred(f, expr.id).unwrap_or(ty), generic)
            },
            args: self
                .refinements(f)
                .args
                .get(&expr.id)
                .unwrap_or(args)
                .iter()
                .map(|t| self.display(t))
                .collect(),
            span,
        })
    }
}

pub(super) fn method<'a>(cls: &'a ClassSymbol, name: &str, desc: &str) -> Option<&'a MethodSymbol> {
    cls.methods.iter().find(|m| {
        m.name.as_str() == name && m.descriptor.as_str() == desc && !m.is_bridge_or_synthetic()
    })
}

impl View {
    pub(super) fn declaring_class(
        &self,
        expr: &Expr,
        owner: &str,
        name: &str,
        desc: &str,
    ) -> Option<Arc<ClassSymbol>> {
        let table = self.db.symbols().for_file(self.id);
        let class = table.get_class(owner)?;
        if name == "<init>" {
            return Some(class);
        }
        let direct = method(&class, name, desc);
        if (class.is_interface() || owner == "java/lang/Object")
            && direct.is_none_or(|m| !m.is_static() && !m.is_private())
        {
            let recv = match &expr.kind {
                ExprKind::MethodCall(id) => self.db.unit(self.id)?.arena.method_call(*id).receiver,
                ExprKind::MethodRef(r) => match r.receiver {
                    MethodRefReceiver::Expr(e) => Some(e),
                    _ => None,
                },
                _ => None,
            };
            let site = if let Some(id) = recv {
                table.get_class_sym(self.db.unit_sema(self.id)?.get_type(id).internal_symbol())
            } else if matches!(expr.kind, ExprKind::MethodCall(_)) {
                self.db
                    .enclosing_class_at(self.id, expr.span.range.start)
                    .and_then(|n| table.get_class(&n))
            } else {
                None
            };
            let site = site.as_ref().unwrap_or(&class);
            if site.is_interface()
                && site.internal_name != class.internal_name
                && method(site, name, desc).is_some()
            {
                return Some(site.clone());
            }
            if site.is_interface()
                && !site.interfaces.is_empty()
                && (site.internal_name != class.internal_name || direct.is_none())
                && let Some(parent) = inherited(table, site, name, desc, self.jdk)
            {
                return Some(parent);
            }
        }
        if direct.is_some() {
            return Some(class);
        }
        let candidate = table
            .collect_methods(
                &ristretto_compiler::types::ClassType::simple(class.internal_name),
                name,
            )
            .into_iter()
            .find(|c| c.symbol.descriptor.as_str() == desc)?;
        table.get_class_sym(candidate.symbol.owner)
    }
}

// javac visits interfaces by decreasing inheritance depth. For a tie
// between override-equivalent abstract declarations the first pair is
// merged in reverse lookup order (JLS 15.12.2.5 permits either choice).
fn inherited(
    table: &SymbolTable,
    site: &ClassSymbol,
    name: &str,
    desc: &str,
    jdk: u8,
) -> Option<Arc<ClassSymbol>> {
    if jdk < 18
        && let Some(object) = table.get_class_sym(Symbol::OBJECT)
        && method(&object, name, desc).is_some_and(MethodSymbol::is_public)
    {
        return Some(object);
    }
    let mut ranked = HashMap::new();
    fn rank(
        table: &SymbolTable,
        c: &ClassSymbol,
        seen: &mut HashMap<Symbol, (usize, Arc<ClassSymbol>)>,
        depth: usize,
    ) -> usize {
        if depth > 64 {
            return 0;
        }
        let mut max = 0;
        for ty in &c.interfaces {
            let id = ty.internal_symbol();
            let level = if let Some((level, _)) = seen.get(&id) {
                *level
            } else if let Some(parent) = table.get_class_sym(id) {
                seen.insert(id, (0, parent.clone()));
                let next = rank(table, &parent, seen, depth + 1);
                seen.insert(id, (next, parent));
                next
            } else {
                continue;
            };
            max = max.max(level);
        }
        max + 1
    }
    rank(table, site, &mut ranked, 0);
    let mut matches: Vec<_> = ranked
        .into_values()
        .filter(|(_, c)| method(c, name, desc).is_some_and(|m| !m.is_static() && !m.is_private()))
        .collect();
    if matches.len() <= 1 {
        return matches.pop().map(|(_, c)| c);
    }
    matches.sort_unstable_by(|(a, c), (b, d)| {
        b.cmp(a).then_with(|| {
            let order = c.internal_name.as_str().cmp(d.internal_name.as_str());
            if jdk < 21 { order.reverse() } else { order }
        })
    });
    let mut first: Option<Arc<ClassSymbol>> = None;
    for (_, c) in matches {
        if let Some(ref prev) = first {
            if !is_erased_subtype(table, prev.internal_name, c.internal_name) {
                return Some(c);
            }
        } else {
            first = Some(c);
        }
    }
    first
}
