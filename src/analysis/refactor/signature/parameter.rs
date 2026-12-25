//! Extract an expression into a new argument at each call site. Only total,
//! side-effect-free operations on unchanged primitive parameters can move.
//! Bind effectful arguments once, in their original invocation order.
use super::*;
use extract::EditResult;
use ristretto_compiler::sema::const_eval::ConstValue;

const UNSAFE: &str = "The expression cannot safely be evaluated by each caller";

pub(super) struct Expression {
    pub(super) inputs: Vec<(usize, Range<usize>)>,
    constant: Option<ConstValue>,
}

// Re-emit the value for a foreign caller. Java octal numerals, suffixes
// and escapes do not have portable spellings. Kotlin also interpolates $.
fn literal(v: &ConstValue, lang: Lang) -> EditResult<String> {
    use ConstValue::*;
    Ok(match v {
        Int(n) => n.to_string(),
        Long(n) if *n != i64::MIN => format!("{n}L"),
        Float(x) if x.is_finite() => format!("{x:?}f"),
        Double(x) if x.is_finite() => format!("{x:?}"),
        Bool(b) => b.to_string(),
        Char(_) | String(_) => {
            let (quote, s) = match v {
                Char(c) => ('\'', char::from_u32((*c).into()).ok_or(UNSAFE)?.to_string()),
                String(s) => ('"', std::string::String::from_utf16(s).map_err(|_| UNSAFE)?),
                _ => unreachable!(),
            };
            let mut out = quote.to_string();
            for c in s.chars() {
                match c {
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c.is_control() => return Err(UNSAFE),
                    c => {
                        if c == quote
                            || c == '\\'
                            || c == '$' && quote == '"' && lang == Lang::Kotlin
                        {
                            out.push('\\');
                        }
                        out.push(c)
                    }
                }
            }
            out.push(quote);
            out
        }
        _ => return Err(UNSAFE),
    })
}

impl Parameter {
    pub(super) fn initial(
        &self,
        lang: Lang,
        mut operand: impl FnMut(usize) -> EditResult<String>,
    ) -> EditResult<String> {
        let value = self.default_value.as_deref().ok_or(UNSAFE)?;
        let Some(expr) = &self.extracted else {
            return default_argument(value, lang).map(str::to_owned);
        };
        if lang != Lang::Java {
            let constant = expr
                .constant
                .as_ref()
                .filter(|_| expr.inputs.is_empty())
                .ok_or("The expression requires Java syntax at every call")?;
            return literal(constant, lang);
        }
        let mut result = value.to_owned();
        for (i, range) in expr.inputs.iter().rev() {
            result.replace_range(range.clone(), &operand(*i)?);
        }
        Ok(result)
    }
}

impl Plan {
    pub(super) fn uses(&self, index: usize) -> bool {
        self.parameters
            .iter()
            .filter_map(|p| p.extracted.as_ref())
            .any(|expr| expr.inputs.iter().any(|(i, _)| *i == index))
    }
}

impl Search<'_> {
    pub(in crate::analysis::refactor) fn extract_parameter(
        &self,
        f: &File,
        m: &Method,
        view: &java::View,
        node: Node<'_>,
        name: &str,
        delegate: bool,
    ) -> EditResult<Value> {
        let t = &f.text;
        let ty = view
            .selection(node.byte_range())
            .ok_or("Select an expression with a denotable type")?;
        let ty = ty.as_str();
        if callable(f, m.token).is_none()
            || m.params.len() != m.args.len()
            || m.params.len() >= 255
            || !extract::constant_type(ty)
            || node.kind() == "identifier"
        {
            return Err(
                "Choose a primitive expression or string literal in a declared Java method",
            );
        }
        let span = node.byte_range();
        if span.len() > 2048 || t.comments.iter().any(|c| span.contains(&c.start())) {
            return Err(UNSAFE);
        }
        // Turning a part of an interned constant into a runtime concatenation
        // changes string identity even if the characters remain the same.
        let sema = view.db.unit_sema(view.id).ok_or(UNSAFE)?;
        for p in java::expected::parents(node)
            .skip(1)
            .take_while(|p| p.kind() != "block")
        {
            match p.kind() {
                "parenthesized_expression" | "unary_expression" | "cast_expression" => {}
                "binary_expression" => {
                    if view
                        .expression_id(p.byte_range())
                        .is_some_and(|id| matches!(sema.get_const(id), Some(ConstValue::String(_))))
                    {
                        return Err("The selection is part of an interned string constant");
                    }
                }
                // A constant int can narrow to the type of the other
                // operand. An int parameter would widen the whole result.
                "ternary_expression" => {
                    if ["consequence", "alternative"]
                        .iter()
                        .filter_map(|s| p.child_by_field_name(s))
                        .filter_map(|a| view.selection(a.byte_range()))
                        .any(|ty| {
                            matches!(calls::value(Lang::Java, &ty), "byte" | "short" | "char")
                        })
                    {
                        return Err("The selection could change the conditional type");
                    }
                }
                "variable_declarator" => {
                    if let Some(decl) = p.parent()
                        && (t.index(decl.start_byte())..t.index(p.start_byte()))
                            .any(|j| t.word(j) == "final")
                    {
                        return Err("The initializer may be used as a compile-time constant");
                    }
                    break;
                }
                "switch_label" | "annotation" | "element_value_pair" => return Err(UNSAFE),
                _ => break,
            }
        }
        let mut inputs = vec![];
        let mut string = false;
        let mut nodes = vec![node];
        while let Some(n) = nodes.pop() {
            match n.kind() {
                "identifier" => {
                    let at = t.index(n.start_byte());
                    let var = f.binding(at).ok_or(UNSAFE)?;
                    let i = m
                        .params
                        .iter()
                        .position(|v| v.token == var.token)
                        .ok_or(UNSAFE)?;
                    if types::boxed(&m.args[i]) == m.args[i] || i >= fixed_len(m) {
                        return Err(UNSAFE);
                    }
                    inputs.push((i, n.start_byte() - span.start..n.end_byte() - span.start));
                }
                "parenthesized_expression"
                | "unary_expression"
                | "binary_expression"
                | "ternary_expression" => {
                    if n.child_by_field_name("operator")
                        .is_some_and(|op| matches!(&t.source[op.byte_range()], "/" | "%"))
                    {
                        return Err(UNSAFE);
                    }
                    nodes.extend(n.named_children(&mut n.walk()));
                }
                "string_literal" => string = true,
                "true" | "false" => {}
                kind if kind.ends_with("_literal") && kind != "null_literal" => {}
                _ => return Err(UNSAFE),
            }
        }
        if !inputs.is_empty() {
            if string
                || types::boxed(ty) == ty
                || m.body.clone().any(|i| {
                    extract::writes(t, i)
                        && f.binding(i).is_some_and(|b| {
                            inputs.iter().any(|(j, _)| m.params[*j].token == b.token)
                        })
                })
            {
                return Err(UNSAFE);
            }
            inputs.sort_unstable_by_key(|(_, span)| span.start);
        }
        let ty = self.w.java_spelling(f, ty);
        if delegate {
            return self.delegate_parameter(f, m, node, name, &ty);
        }
        let value = &t.source[span.clone()];
        let mut parameters = unchanged(m);
        parameters.insert(
            fixed_len(m),
            Parameter {
                name: Some(name.into()),
                ty: Some(ty),
                default_value: Some(value.into()),
                extracted: Some(Expression {
                    constant: view
                        .expression_id(span.clone())
                        .and_then(|id| sema.get_const(id))
                        .cloned(),
                    inputs,
                }),
                ..Default::default()
            },
        );
        let plan = Plan {
            parameters,
            rename: None,
            adapt_references: true,
        };
        let mut patch = self.signature_patch(f, m, plan, None)?;
        patch.watch.insert(name.into());
        patch.edit(f, span, name)?;
        patch.finish(self)
    }
}
