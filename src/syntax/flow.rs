//! Narrow a local's type on branches where the condition proves a fact.
//! Keep ranges in token coordinates so closed files need no retained CST.
use super::*;
use tree_sitter::Node;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Refinement {
    token: usize,
    scope: Range<usize>,
    fact: Fact,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Fact {
    NonNull,
    Null,
    Is(String),
}
fn exits(n: Node<'_>) -> bool {
    let tail = if n.kind() == "block" {
        n.named_child(n.named_child_count().saturating_sub(1))
            .unwrap_or(n)
    } else {
        n
    };
    matches!(
        tail.kind(),
        "return_statement"
            | "throw_statement"
            | "return_expression"
            | "throw_expression"
            | "continue_statement"
            | "break_statement"
    )
}
impl File {
    pub(super) fn result_body(&mut self, n: Node<'_>) -> Option<()> {
        match n.kind() {
            "xml_expression" if self.text.lang == Lang::Scala => {
                let r = self.span(n);
                let name = match n.named_child(0)?.kind() {
                    "xml_element" if n.named_child_count() == 1 => "scala.xml.Elem",
                    "xml_comment" => "scala.xml.Comment",
                    _ => "scala.xml.NodeSeq",
                };
                self.bodies
                    .insert((r.start, r.end), Body::Ascribed(0..0, name.into()));
            }
            "ascription_expression" if self.text.lang == Lang::Scala => {
                let r = self.span(n);
                let value = self.span(n.named_child(0)?);
                if value.end < r.end {
                    let body = if let Some(t) = n.child_by_field_name("type") {
                        if let Some(block) = n.child_by_field_name("return_type")
                            && block.kind() == "structural_type"
                            && value.len() == 1
                            && self.text.word(self.span(t).end) == "=>"
                            && let Some(last) =
                                block.named_child(block.named_child_count().checked_sub(1)?)
                        {
                            // A block-final unparenthesized lambda x: A => { ... }
                            // has the same syntax tree as a type ascription.
                            self.vars.push(Binding {
                                token: value.start,
                                ty: self.ty(Some(t)),
                                scope: self.span(block),
                                parameter: true,
                                value: 0..0,
                                component: 0,
                            });
                            Body::Lambda(vec![value.start], self.span(last))
                        } else {
                            Body::Ascribed(value, self.ty(Some(t)))
                        }
                    } else {
                        // An annotation such as : @unchecked preserves the type.
                        Body::Result(value)
                    };
                    self.bodies.insert((r.start, r.end), body);
                }
            }
            "assignment_expression" | "while_expression" | "do_while_expression"
                if self.text.lang == Lang::Scala =>
            {
                let r = self.span(n);
                self.bodies.insert((r.start, r.end), Body::Result(0..0));
            }
            "block" | "indented_block" | "if_expression" | "case_block" | "match_expression"
            | "for_expression" | "when_expression" | "try_expression" | "lambda_literal" => {
                let span = self.span(n);
                let last = |node: Node<'_>| {
                    node.named_children(&mut node.walk())
                        .filter(|c| !c.kind().contains("comment"))
                        .last()
                        .map(|c| {
                            // Declarations and statements at the end of a
                            // block have Unit as their result.
                            if matches!(
                                c.kind(),
                                "val_definition"
                                    | "var_definition"
                                    | "function_definition"
                                    | "object_definition"
                                    | "class_definition"
                                    | "assignment"
                                    | "property_declaration"
                                    | "function_declaration"
                                    | "class_declaration"
                                    | "for_statement"
                                    | "while_statement"
                                    | "do_while_statement"
                            ) {
                                0..0
                            } else {
                                self.span(c)
                            }
                        })
                };
                let body = match n.kind() {
                    "try_expression" if self.text.lang == Lang::Scala => {
                        let mut alternatives = vec![self.span(n.child_by_field_name("body")?)];
                        if let Some(handler) = n
                            .named_children(&mut n.walk())
                            .find(|c| c.kind() == "catch_clause")
                            && let Some(cases) = handler.named_child(0)
                        {
                            alternatives.push(self.span(cases));
                        }
                        Body::Branches(alternatives)
                    }
                    "lambda_literal" => {
                        let params = n.named_child(0).filter(|c| c.kind() == "lambda_parameters");
                        let args = params
                            .map(|v| {
                                v.named_children(&mut v.walk())
                                    .map(|p| self.span(p).start)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let result = last(n)
                            .filter(|r| params.is_none_or(|p| *r != self.span(p)))
                            .unwrap_or_default();
                        Body::Lambda(args, result)
                    }
                    "for_expression" => {
                        let enums = n
                            .named_children(&mut n.walk())
                            .find(|c| c.kind() == "enumerators")?;
                        let body = self.span(n.child_by_field_name("body")?);
                        if self.text.word(body.start.wrapping_sub(1)) == "yield" {
                            let input = self.span(enums.named_child(0)?.named_child(1)?);
                            Body::Yield(input, body)
                        } else {
                            Body::Result(0..0)
                        }
                    }
                    "match_expression"
                        if n.child_by_field_name("value")
                            .is_some_and(|v| v.kind() == "assignment_expression") =>
                    {
                        Body::Result(0..0)
                    }
                    "case_block" => Body::Branches(
                        n.named_children(&mut n.walk())
                            .filter(|c| c.kind() == "case_clause")
                            .filter_map(last)
                            .collect(),
                    ),
                    "if_expression" if self.text.lang == Lang::Kotlin => {
                        let parts = n
                            .named_children(&mut n.walk())
                            .filter(|v| !v.kind().contains("comment"))
                            .skip(1)
                            .map(|p| self.span(p))
                            .collect::<Vec<_>>();
                        if parts.len() == 2 {
                            Body::Branches(parts)
                        } else {
                            Body::Result(0..0)
                        }
                    }
                    "when_expression" => Body::Branches(
                        n.named_children(&mut n.walk())
                            .filter(|c| c.kind() == "when_entry")
                            .filter_map(last)
                            .collect(),
                    ),
                    "try_expression" => Body::Branches(
                        n.named_children(&mut n.walk())
                            .filter_map(|c| match c.kind() {
                                "block" => Some(self.span(c)),
                                "catch_block" => last(c),
                                _ => None,
                            })
                            .collect(),
                    ),
                    "if_expression" => {
                        if let Some(other) = n.child_by_field_name("alternative") {
                            Body::Branches(vec![
                                self.span(n.child_by_field_name("consequence")?),
                                self.span(other),
                            ])
                        } else {
                            Body::Result(0..0)
                        }
                    }
                    _ => {
                        let value = last(n).unwrap_or_default();
                        if value == span {
                            return None;
                        }
                        Body::Result(value)
                    }
                };
                self.bodies.insert((span.start, span.end), body);
            }
            _ => return None,
        }
        Some(())
    }
    pub fn refinement(&self, i: usize) -> Option<&Fact> {
        let t = &self.text;
        if self.refinements.is_empty() || t.word(i + 1) == "=" {
            return None;
        }
        let start = self.name_start(i);
        let r = self.refinements.iter().rev().find(|r| {
            if !r.scope.contains(&i) || t.word(r.token) != t.word(i) {
                return false;
            }
            // A guard on a.key says nothing about b.key, or about a
            // different local a that shadows the original receiver.
            let root = self.name_start(r.token);
            i - start == r.token - root
                && (0..i - start)
                    .step_by(2)
                    .all(|n| t.word(start + n) == t.word(root + n))
                && self.binding(start).map(|v| v.token) == self.binding(root).map(|v| v.token)
        })?;
        let modified = (r.token + 1..i).any(|j| {
            (t.word(j) == t.word(i) || start != i && t.word(j) == t.word(start))
                && (matches!(t.word(j + 1), "++" | "--")
                    || j + 2 < i && matches!(t.word(j + 1), "=" | "+=" | "-="))
        });
        (!modified).then_some(&r.fact)
    }

    /// Nested receiver tests refine the same immutable value, so each
    /// test can contribute bounds to later tests inside its branch.
    pub fn receiver_casts(&self, i: usize, from: usize) -> impl Iterator<Item = &str> {
        self.refinements.iter().filter_map(move |r| match &r.fact {
            Fact::Is(ty)
                if r.token >= from && r.scope.contains(&i) && self.text.word(r.token) == "this" =>
            {
                Some(ty.as_str())
            }
            _ => None,
        })
    }
    // A hard cast or !! either fails or proves a fact for later reads.
    // Stop at a parent which can skip the expression or catch its failure.
    pub(super) fn assertion(&mut self, n: Node<'_>, parents: &[Node<'_>]) -> Option<()> {
        let span = self.span(n);
        let token = span.start;
        if !id(self.text.word(token)) {
            return None;
        }
        let fact = match self.text.word(token + 1) {
            "as" => Fact::Is(self.text.source[n.child_by_field_name("right")?.byte_range()].into()),
            "!!" => Fact::NonNull,
            _ => return None,
        };
        let mut end = span.end;
        for &parent in parents.iter().rev() {
            match parent.kind() {
                "value_argument"
                | "value_arguments"
                | "parenthesized_expression"
                | "navigation_expression"
                | "assignment"
                | "property_declaration" => (),
                "if_expression"
                    if parent.child_by_field_name("condition")?.end_byte() >= n.end_byte() => {}
                "call_expression"
                    if !(self.span(parent).start..token).any(|i| self.text.word(i) == "?.") => {}
                "lambda_literal" | "block" => {
                    end = self.span(parent).end;
                    break;
                }
                _ => break,
            }
            end = self.span(parent).end;
        }
        if span.end < end {
            self.refinements.push(Refinement {
                token,
                scope: span.end..end,
                fact,
            });
        }
        Some(())
    }
    pub(super) fn when_entry(&mut self, entry: Node<'_>, when: Node<'_>) {
        let Some(check) = entry.child_by_field_name("condition") else {
            return;
        };
        let test = self.span(check);
        // A comma separates alternative conditions. Only a sole guard
        // is known to hold throughout the arm.
        if !matches!(self.text.word(test.end), "if" | "->") {
            return;
        }
        let scope = test.end..self.span(entry).end;
        let rest = scope.end..self.span(when).end;
        if !when
            .named_child(0)
            .is_some_and(|n| n.kind() == "when_subject")
        {
            self.narrow(check, true, scope, 0);
            self.narrow(check, false, rest, 0);
            return;
        }
        let Some(subject) = when
            .named_child(0)
            .filter(|n| n.kind() == "when_subject")
            .and_then(|n| n.named_child(0))
            .and_then(|n| {
                if n.kind() == "variable_declaration" {
                    n.named_child(0)
                } else {
                    Some(n)
                }
            })
            .filter(|n| matches!(n.kind(), "identifier" | "this_expression"))
        else {
            return;
        };
        let token = self.span(subject).start;
        match self.text.word(test.start) {
            "null" => self.refinements.push(Refinement {
                token,
                scope: rest,
                fact: Fact::NonNull,
            }),
            "is" if check.kind() == "type_test"
                && let Some(ty) = check.named_child(0) =>
            {
                self.refinements.push(Refinement {
                    token,
                    scope,
                    fact: Fact::Is(self.text.source[ty.byte_range()].into()),
                })
            }
            _ => (),
        }
    }
    pub(super) fn condition(&mut self, node: Node<'_>, ancestors: &[Node<'_>]) {
        if node.kind() == "binary_expression" {
            if let (Some(a), Some(b)) = (
                node.child_by_field_name("left"),
                node.child_by_field_name("right"),
            ) {
                let op = self.text.word(self.span(a).end);
                if matches!(op, "&&" | "||") {
                    self.narrow(a, op == "&&", self.span(b), 0)
                }
            }
            return;
        }
        let Some(cond) = node.child_by_field_name("condition") else {
            return;
        };
        let Some(yes) = node
            .child_by_field_name("consequence")
            .or_else(|| node.child_by_field_name("body"))
            .or_else(|| cond.next_named_sibling())
        else {
            return;
        };
        let no = node
            .child_by_field_name("alternative")
            .or_else(|| yes.next_named_sibling());
        self.narrow(cond, true, self.span(yes), 0);
        if let Some(alt) = no {
            self.narrow(cond, false, self.span(alt), 0)
        }
        if matches!(node.kind(), "if_statement" | "if_expression")
            && ancestors
                .last()
                .is_some_and(|n| matches!(n.kind(), "block" | "constructor_body" | "function_body"))
        {
            let yes_exit = exits(yes);
            let no_exit = no.is_some_and(exits);
            if yes_exit != no_exit {
                let end = self.scope_end(ancestors);
                self.narrow(cond, no_exit, self.span(node).end..end, 0)
            }
        }
    }
    fn narrow(&mut self, n: Node<'_>, truth: bool, scope: Range<usize>, depth: usize) {
        if depth > 20 || scope.is_empty() {
            return;
        }
        let mut r = self.span(n);
        while self.text.word(r.start) == "(" && self.pair(r.start) == r.end.checked_sub(1) {
            r.start += 1;
            r.end -= 1
        }
        if r.is_empty() {
            return;
        }
        match n.kind() {
            "parenthesized_expression" | "unary_expression" => {
                if let Some(child) = n.named_child(0) {
                    self.narrow(
                        child,
                        truth ^ (self.text.word(r.start) == "!" && n.kind() == "unary_expression"),
                        scope,
                        depth + 1,
                    )
                }
                return;
            }
            "binary_expression" => {
                if let (Some(a), Some(b)) = (
                    n.child_by_field_name("left"),
                    n.child_by_field_name("right"),
                ) {
                    let op = self.text.word(self.span(a).end);
                    if matches!(op, "&&" | "||") {
                        if truth == (op == "&&") {
                            self.narrow(a, truth, scope.clone(), depth + 1);
                            self.narrow(b, truth, scope, depth + 1)
                        }
                        return;
                    }
                }
            }
            _ => (),
        }
        let t = &self.text;
        let mut token = r.start;
        if t.lang == Lang::Kotlin {
            while token + 2 < r.end && t.word(token + 1) == "." && id(t.word(token + 2)) {
                token += 2;
            }
        }
        let op = t.word(token + 1);
        let fact = if (token + 3 == r.end
            || t.lang == Lang::Kotlin
                && t.word(token) == "null"
                && self.name_start(r.end - 1) == token + 2)
            && matches!(op, "==" | "!=" | "===" | "!==")
            && (t.word(token + 2) == "null" || t.word(token) == "null")
        {
            if t.word(token) == "null" {
                token = r.end - 1
            }
            if truth == op.starts_with('!') {
                Fact::NonNull
            } else {
                Fact::Null
            }
        } else if t.lang == Lang::Kotlin
            && matches!(op, "is" | "!is")
            && truth == (op == "!is")
            && t.word(r.end - 1) == "?"
        {
            // Null would have matched the nullable target.
            Fact::NonNull
        } else if matches!(op, "is" | "!is" | "instanceof")
            && truth == (op != "!is")
            && r.end >= token + 3
        {
            let name = if self.text.lang == Lang::Kotlin && r.end > token + 3 {
                &t.source[t.tokens[token + 2].start()..t.tokens[r.end - 1].end()]
            } else {
                t.word(token + 2)
            };
            Fact::Is(name.to_owned())
        } else if r.len() >= 4
            && t.word(r.end - 3) == "("
            && matches!(t.word(r.end - 4), "isNull" | "nonNull")
        {
            token = r.end - 2;
            if truth == (t.word(r.end - 4) == "nonNull") {
                Fact::NonNull
            } else {
                Fact::Null
            }
        } else {
            return;
        };
        if id(t.word(token)) {
            // A non-null safe-call result proves that its immutable
            // receiver cast succeeded, even when stored in a local val.
            if t.lang == Lang::Kotlin
                && t.word(token.wrapping_sub(1)) != "."
                && matches!(fact, Fact::NonNull)
                && let Some(b) = self
                    .vars
                    .iter()
                    .rev()
                    .find(|b| b.scope.contains(&token) && t.word(b.token) == t.word(token))
                && t.word(b.token.wrapping_sub(1)) == "val"
                && !b.value.is_empty()
            {
                let v = &b.value;
                let start = v.start + usize::from(t.word(v.start) == "(");
                let end = if start > v.start {
                    self.pair(v.start).unwrap_or(start)
                } else {
                    v.end
                };
                if start + 2 < end
                    && end <= v.end
                    && (end == v.end || end + 1 == v.end || t.word(end + 1) == "?.")
                    && id(t.word(start))
                    && t.word(start + 1) == "as?"
                    && !(start + 2..end).any(|j| matches!(t.word(j), "?:" | "==" | "!=" | "+"))
                {
                    let ty = &t.source[t.tokens[start + 2].start()..t.tokens[end - 1].end()];
                    self.refinements.push(Refinement {
                        token: start,
                        scope: scope.clone(),
                        fact: Fact::Is(ty.to_owned()),
                    });
                }
            }
            self.refinements.push(Refinement { token, scope, fact })
        }
    }
}
