//! Match loops over a single array or Iterable. The enhanced loop evaluates
//! its source once and fetches the next element before any statement runs.
use super::*;
use refactor::Patch;

const CODE: &str = "ForCanBeForeach";
const TITLE: &str = "Replace with enhanced for loop";

pub(in crate::analysis) struct Enhanced {
    header: Range<usize>,
    input: Range<usize>,
    element: String,
    reads: Vec<Range<usize>>,
    // The first statement can already name the element.
    local: Option<(usize, Range<usize>)>,
}

fn field<'a>(n: Node<'a>, name: &str) -> Option<Node<'a>> {
    n.child_by_field_name(name).map(unparen)
}

struct Traversal<'a> {
    input: Node<'a>,
    element: Option<String>,
    reads: Vec<Node<'a>>,
}

impl<'a> Inspect<'a> {
    fn no_args(&self, n: Node<'a>, method: &str) -> Option<Node<'a>> {
        (n.kind() == "method_invocation"
            && self.src(field(n, "name")?) == method
            && field(n, "arguments")?.named_child_count() == 0)
            .then_some(())?;
        n.child_by_field_name("object")
    }

    pub(super) fn foreach(&mut self, n: Node<'a>) -> Option<()> {
        if self.probing || self.r.w.disabled_inspections.contains(CODE) {
            return None;
        }
        let f = self.r.f;
        let t = &f.text;
        let init = field(n, "init")?;
        let var = field(init, "declarator")?;
        let name = field(var, "name")?;
        let body = field(n, "body")?;
        let head = self.at(n) + 1;
        let close = f.pair(head)?;
        if (head..self.at(name)).any(|i| t.word(i) == "@") {
            return None;
        }
        let header = t.tokens[head].end()..t.tokens[close].start();
        let indices = (self.at(body)..t.index(body.end_byte()))
            .filter(|&i| t.name(i) == self.src(name))
            .collect::<Vec<_>>();
        if indices.is_empty()
            || indices
                .iter()
                .any(|&i| f.binding(i).is_none_or(|b| b.token != self.at(name)))
        {
            return None;
        }
        let ty = field(init, "type")?;
        let value = field(var, "value")?;
        let traversal = if self.src(value) == "0" && matches!(self.src(ty), "int" | "var") {
            self.by_index(n, name, indices)?
        } else {
            let [i] = indices.as_slice() else { return None };
            let next = body
                .named_descendant_for_byte_range(t.tokens[*i].start(), t.tokens[*i].end())?
                .parent()?;
            self.by_iterator(n, name, next)?
        };
        let Traversal {
            input,
            element,
            reads,
        } = traversal;
        let first_read = reads[0];
        let safe = element.is_some()
            && self.first_read(first_read, body)
            && reads.windows(2).all(|pair| {
                let op = t.index(pair[0].end_byte());
                self.at(pair[1]) == op + 1
                    && [
                        "+", "-", "*", "/", "%", "&", "|", "^", "==", "!=", "<", ">", "<=", ">=",
                    ]
                    .contains(&t.word(op))
            });
        let message = if element.is_none() {
            "An enhanced for loop uses the list iterator instead of indexed access"
        } else if !safe {
            "An enhanced for loop fetches the element before the loop body runs"
        } else {
            TITLE
        };
        let fix = element.filter(|_| safe).map(|element| {
            let local = if reads.len() == 1 {
                self.element_local(first_read)
            } else {
                None
            };
            Fix::Enhanced(Box::new(Enhanced {
                header,
                input: input.byte_range(),
                element: self.r.w.java_spelling(f, &element),
                local,
                reads: reads.iter().map(|n| n.byte_range()).collect(),
            }))
        });
        self.warn(t.tokens[self.at(n)].bytes(), CODE, message, fix);
        Some(())
    }

    fn by_index(&self, n: Node<'a>, name: Node<'a>, indices: Vec<usize>) -> Option<Traversal<'a>> {
        let f = self.r.f;
        let t = &f.text;
        let init = field(n, "init")?;
        let test = field(n, "condition")?;
        let body = field(n, "body")?;
        let mut reads = Vec::with_capacity(indices.len());
        let update = field(n, "update")?;
        if self.op(field(test, "left")?) != "<"
            || self.src(field(test, "left")?) != self.src(name)
            || update.kind() != "update_expression"
            || !self.src(update).contains("++")
            || self.src(first(update)?) != self.src(name)
            || n.children_by_field_name("update", &mut n.walk()).count() != 1
        {
            return None;
        }
        let mut end = field(test, "right")?;
        let mut start = self.at(n);
        if end.kind() == "identifier" {
            let bound = f.binding(self.at(end))?;
            let span = t.token_bytes(&bound.value)?;
            start = bound.value.start;
            end = unparen(
                t.tree
                    .get()?
                    .root_node()
                    .named_descendant_for_byte_range(span.start, span.end)?,
            );
            if (bound.value.end..t.index(body.end_byte()))
                .any(|k| t.name(k) == t.name(bound.token) && refactor::writes(t, k))
            {
                return None;
            }
        }
        if init
            .children_by_field_name("declarator", &mut init.walk())
            .skip(1)
            .any(|v| !v.byte_range().contains(&end.start_byte()))
        {
            return None;
        }
        let array = end.kind() == "field_access" && self.src(field(end, "field")?) == "length";
        let input = if array {
            field(end, "object")?
        } else {
            self.no_args(end, "size")?
        };
        if input.kind() != "identifier" {
            return None;
        }
        let binding = self.binding(input)?;
        // An arbitrary call in the body can replace a non-final field.
        if f.declared_method(binding)
            .is_some_and(|m| !m.flags.contains(Flags::FINAL))
        {
            return None;
        }
        let source = self.ty(input);
        let element = if array {
            Some(source.strip_suffix("[]")?.to_owned())
        } else {
            self.r.w.supertype(f, &source, "java.util.List")?;
            None
        };
        for i in indices {
            let ident =
                body.named_descendant_for_byte_range(t.tokens[i].start(), t.tokens[i].end())?;
            reads.push(self.indexed_read(ident, array, binding)?);
        }
        if (start..t.index(body.end_byte())).any(|i| {
            t.name(i) == self.src(input)
                && (refactor::writes(t, i)
                    || (i >= self.at(body) && reads.iter().all(|a| self.at(*a) != i)))
        }) {
            return None;
        }
        Some(Traversal {
            input,
            element,
            reads,
        })
    }
    fn indexed_read(&self, ident: Node<'a>, array: bool, binding: usize) -> Option<Node<'a>> {
        let access = if array {
            let a = ident.parent()?;
            if a.kind() != "array_access" || field(a, "index")? != ident {
                return None;
            }
            a
        } else {
            let args = ident.parent()?;
            let call = args.parent()?;
            if args.kind() != "argument_list"
                || args.named_child_count() != 1
                || self.src(field(call, "name")?) != "get"
            {
                return None;
            }
            call
        };
        let base = field(access, if array { "array" } else { "object" })?;
        if base.kind() != "identifier" || self.binding(base)? != binding {
            return None;
        }
        let p = java::expected::parents(access)
            .skip(1)
            .find(|p| p.kind() != "parenthesized_expression")?;
        if p.kind() == "update_expression"
            || p.kind() == "assignment_expression" && field(p, "left") == Some(access)
        {
            return None;
        }
        Some(access)
    }
    fn by_iterator(&self, n: Node<'a>, name: Node<'a>, next: Node<'a>) -> Option<Traversal<'a>> {
        let f = self.r.f;
        let init = field(n, "init")?;
        let ty = field(init, "type")?;
        let value = field(field(init, "declarator")?, "value")?;
        let test = field(n, "condition")?;
        if n.child_by_field_name("update").is_some()
            || init
                .children_by_field_name("declarator", &mut init.walk())
                .count()
                != 1
            || self.src(self.no_args(test, "hasNext")?) != self.src(name)
        {
            return None;
        }
        if self.src(self.no_args(next, "next")?) != self.src(name) {
            return None;
        }
        let input = self.no_args(value, "iterator")?;
        self.r
            .w
            .supertype(f, &self.ty(input), "java.lang.Iterable")?;
        let declared = if self.src(ty) == "var" {
            self.ty(value)
        } else {
            self.r.w.ty_at(f, self.at(ty), self.src(ty))
        };
        if types::base(&declared) != "java.util.Iterator" {
            return None;
        }
        let element = match types::arguments(&declared).as_slice() {
            [arg] if !arg.starts_with("? super ") && *arg != "?" => {
                arg.strip_prefix("? extends ").unwrap_or(arg)
            }
            _ => "java.lang.Object",
        };
        Some(Traversal {
            input,
            element: Some(element.to_owned()),
            reads: vec![next],
        })
    }
    fn element_local(&self, read: Node<'_>) -> Option<(usize, Range<usize>)> {
        let v = read.parent()?;
        let decl = v.parent()?;
        let name = field(v, "name")?;
        if v.kind() != "variable_declarator"
            || decl.kind() != "local_variable_declaration"
            || field(v, "value")? != read
            || decl
                .children_by_field_name("declarator", &mut decl.walk())
                .count()
                != 1
            || self.src(decl).contains('@')
            || self.src(field(decl, "type")?) == "var"
            || self.op(name) != "="
        {
            return None;
        }
        Some((self.at(name), decl.byte_range()))
    }

    // Only read locals on the way to next(). An arbitrary receiver,
    // condition or argument could throw or mutate the iterator first.
    fn first_read(&self, mut n: Node<'a>, body: Node<'a>) -> bool {
        let local = |v: Node| v.kind() == "identifier" && self.r.f.binding(self.at(v)).is_some();
        while n != body {
            let Some(p) = n.parent() else {
                return false;
            };
            let at = |s| p.child_by_field_name(s) == Some(n);
            let safe = match p.kind() {
                "block" | "argument_list" => {
                    first(p) == Some(n) && (p.kind() != "block" || p == body)
                }
                "local_variable_declaration" => at("declarator"),
                "variable_declarator"
                | "parenthesized_expression"
                | "cast_expression"
                | "expression_statement"
                | "return_statement"
                | "field_access"
                | "unary_expression" => true,
                "assignment_expression" => {
                    at("left")
                        || p.child_by_field_name("left").is_some_and(|lhs| {
                            local(unparen(lhs))
                                && (self.op(lhs) == "=" || primitive(&self.ty(unparen(lhs))))
                        })
                }
                "if_statement" | "ternary_expression" => at("condition"),
                "array_access" => at("array") || field(p, "array").is_some_and(local),
                "binary_expression" => {
                    at("left")
                        || p.child_by_field_name("left").is_some_and(|lhs| {
                            let v = unparen(lhs);
                            !matches!(self.op(lhs), "&&" | "||")
                                && (v.kind().ends_with("_literal")
                                    || (local(v) && primitive(&self.ty(v))))
                        })
                }
                "method_invocation" => {
                    at("object")
                        || field(p, "object").is_none_or(|o| local(o) || o.kind() == "this")
                }
                _ => false,
            };
            if !safe {
                return false;
            }
            n = p;
        }
        true
    }
}

impl Enhanced {
    pub(in crate::analysis) fn patch(self, f: &File) -> Option<Patch> {
        let t = &f.text;
        if t.comments.iter().any(|c| {
            self.header.contains(&c.start()) || self.reads.iter().any(|r| r.contains(&c.start()))
        }) {
            return None;
        }
        let mut patch = Patch::default();
        patch.lexical = true;
        let input = &t.source[self.input.clone()];
        let declaration = if let Some((name, span)) = self.local {
            let decl = &t.source[span.start..t.tokens[name].end()];
            patch.anchor(
                f,
                name,
                self.header.start,
                t.tokens[name].start() - span.start,
            );
            patch.watch.insert(t.name(name).to_owned());
            patch
                .edit(f, refactor::remove_declaration(t, span).ok()?, "")
                .ok()?;
            decl.to_owned()
        } else {
            let hint = crate::syntax::singular(input)
                .filter(|s| s.len() > 1 && crate::text::identifier(s, Lang::Java));
            let scope = f.enclosing(t.index(self.header.start))?.span.clone();
            let mut used = scope.map(|i| t.name(i).to_owned()).collect();
            let name = refactor::fresh(&mut used, hint.as_deref().unwrap_or("element"));
            for span in self.reads {
                boxing::check(&mut patch, f, span.clone());
                patch.edit(f, span, &name).ok()?;
            }
            format!("{} {name}", self.element)
        };
        let prefix = format!("{declaration} : ");
        // Keep the receiver's binding when moving it into the new header.
        for i in t.index(self.input.start)..t.index(self.input.end) {
            let start = t.tokens[i].start();
            patch.anchor(
                f,
                i,
                self.header.start,
                prefix.len() + start - self.input.start,
            );
            if t.word(i + 1) == "(" {
                patch.check(f, i);
            }
        }
        patch
            .edit(f, self.header, format!("{prefix}{input}"))
            .ok()?;
        Some(patch)
    }
}
