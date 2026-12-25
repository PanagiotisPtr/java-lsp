//! Java library contracts that require both resolved owners and flow facts.
use super::*;

pub(super) fn optional(ty: &str) -> bool {
    !ty.ends_with("[]")
        && matches!(
            types::base(ty),
            "java.util.Optional"
                | "java.util.OptionalInt"
                | "java.util.OptionalLong"
                | "java.util.OptionalDouble"
        )
}

impl<'a> Inspect<'a> {
    pub(super) fn optional_null(&mut self, value: Node<'a>, owner: &File, ty: &str, at: usize) {
        if ty.ends_with("[]") || !simple(types::base(ty)).starts_with("Optional") {
            return;
        }
        let ty = self.r.w.ty_at(owner, at, ty);
        if !optional(&ty) {
            return;
        }
        let mut todo = vec![value];
        while let Some(node) = todo.pop() {
            match node.kind() {
                "ternary_expression" => todo.extend(
                    ["consequence", "alternative"]
                        .iter()
                        .filter_map(|s| node.child_by_field_name(s)),
                ),
                "parenthesized_expression" => todo.extend(first(node)),
                "null_literal" => {
                    let replacement = format!("{}.empty()", types::base(&ty));
                    self.warn(
                        node.byte_range(),
                        "OptionalAssignedToNull",
                        "Use an empty Optional instead of null",
                        self.fix(
                            node.byte_range(),
                            "Replace null with empty Optional",
                            &replacement,
                        ),
                    );
                }
                _ => {}
            }
        }
    }

    fn optional_factory(&mut self, call: Node<'a>, name: Node<'a>, arg: Node<'a>, value: State) {
        let prefix = if call.child_by_field_name("object").is_some() {
            ""
        } else {
            "java.util.Optional."
        };
        let empty = || {
            self.fix(
                name.start_byte()..call.end_byte(),
                "Replace with Optional.empty()",
                &format!("{prefix}empty()"),
            )
        };
        if self.src(name) == "ofNullable" {
            let (msg, fix) = match value.null {
                Null::Yes => {
                    // Only remove an expression if evaluation cannot have a side effect.
                    let fix = if matches!(arg.kind(), "identifier" | "null_literal")
                        && (arg.kind() == "null_literal"
                            || self.r.f.binding(self.at(arg)).is_some())
                    {
                        empty()
                    } else {
                        None
                    };
                    ("Optional.ofNullable always returns an empty value", fix)
                }
                _ if value.null == Null::No || primitive(&self.ty(arg)) => (
                    "The argument of Optional.ofNullable cannot be null",
                    self.fix(
                        name.byte_range(),
                        "Replace with Optional.of()",
                        &format!("{prefix}of"),
                    ),
                ),
                _ => return,
            };
            self.warn(arg.byte_range(), "OptionalOfNullableMisuse", msg, fix);
        } else if self.src(name) == "of" && value.null.risk() {
            self.warn(
                arg.byte_range(),
                "DataFlowIssue",
                "Optional.of does not accept null",
                if arg.kind() == "null_literal" {
                    empty()
                } else {
                    self.fix(
                        name.byte_range(),
                        "Use Optional.ofNullable()",
                        &format!("{prefix}ofNullable"),
                    )
                },
            );
        }
    }

    pub(super) fn array_display(
        &mut self,
        value: Node<'a>,
        span: Node<'a>,
        target: Node<'a>,
        hash: bool,
    ) {
        let ty = self.ty(value);
        if !ty.ends_with("[]") {
            return;
        }
        let (code, msg, title, method) = if hash {
            (
                "ArrayHashCode",
                "Array hashCode uses the array identity",
                "Hash array elements",
                if ty.ends_with("[][]") {
                    "deepHashCode"
                } else {
                    "hashCode"
                },
            )
        } else {
            (
                "ImplicitArrayToString",
                "Array string conversion does not show the elements",
                "Display array elements",
                if ty.ends_with("[][]") {
                    "deepToString"
                } else {
                    "toString"
                },
            )
        };
        let replacement = format!("java.util.Arrays.{method}({})", self.src(value));
        self.warn(
            span.byte_range(),
            code,
            msg,
            self.fix(target.byte_range(), title, &replacement),
        );
    }

    pub(super) fn library_call(
        &mut self,
        call: Node<'a>,
        name: Node<'a>,
        item: &Member<'_>,
        args: &[(Node<'a>, State)],
    ) {
        let m = &item.m;
        let owner = m.owner.as_str();
        let word = self.src(name);
        let object = call.child_by_field_name("object");
        if let Some(&(arg, state)) = args.first() {
            if owner == "java.util.Optional" && matches!(word, "ofNullable" | "of") {
                self.optional_factory(call, name, arg, state);
            }
            if owner == "java.lang.String"
                && matches!(word, "replaceAll" | "split")
                && self.src(arg) == r#"".""#
            {
                self.warn(
                    arg.byte_range(),
                    "ReplaceAllDot",
                    "The regular expression '.' matches any character",
                    self.fix(arg.byte_range(), "Match a literal dot", r#""\\.""#),
                );
            }
            if m.args.first().is_some_and(|s| s == "java.lang.Object") {
                match (owner, word) {
                    ("java.lang.String", "valueOf") => self.array_display(arg, arg, call, false),
                    ("java.lang.StringBuilder" | "java.lang.StringBuffer", "append")
                    | ("java.io.PrintStream" | "java.io.PrintWriter", "print" | "println") => {
                        self.array_display(arg, arg, arg, false)
                    }
                    _ => {}
                }
            }
        }
        if owner == "java.util.Arrays" && matches!(word, "binarySearch" | "fill") {
            self.array_call(word, args);
        }
        if word == "equals" {
            self.equality(call, name, m, args);
        }
        if let Some(obj) = object {
            if args.is_empty() && matches!(word, "toString" | "hashCode") {
                self.array_display(obj, name, call, word == "hashCode");
            } else if let Some((arg, state)) = args.first() {
                self.collection_call(obj, m, *arg, state.tested_type);
            }
        }
        if m.result != "void"
            && self.discarded(call)
            && check_result(item)
            && !(word.starts_with("parse") && self.handles_number_format(call))
        {
            let message = format!("Result of {}.{}() is ignored", simple(owner), word);
            let fix = object
                .filter(|v| {
                    v.kind() == "identifier"
                        && owner == "java.lang.String"
                        && m.result == owner
                        && word != "toString"
                        && !m.static_()
                        && self.r.f.binding(self.at(*v)).is_some()
                        && call
                            .parent()
                            .is_some_and(|p| p.kind() == "expression_statement")
                })
                .and_then(|v| {
                    self.fix(
                        call.byte_range(),
                        "Assign result to the original variable",
                        &format!("{} = {}", self.src(v), self.src(call)),
                    )
                });
            self.warn(name.byte_range(), "IgnoreResultOfCall", &message, fix);
        }
    }
    // Parsing for validation is a statement when the failure is handled.
    fn handles_number_format(&self, call: Node<'_>) -> bool {
        let mut cur = call;
        while let Some(p) = cur.parent() {
            if matches!(
                p.kind(),
                "method_declaration" | "lambda_expression" | "class_body"
            ) {
                break;
            }
            if matches!(p.kind(), "try_statement" | "try_with_resources_statement")
                && p.child_by_field_name("body") == Some(cur)
                && p.named_children(&mut p.walk())
                    .filter(|n| n.kind() == "catch_clause")
                    .filter_map(first)
                    .any(|n| {
                        let t = &self.r.f.text;
                        (self.at(n)..t.index(n.end_byte())).any(|i| {
                            matches!(
                                t.word(i),
                                "NumberFormatException"
                                    | "IllegalArgumentException"
                                    | "RuntimeException"
                                    | "Exception"
                                    | "Throwable"
                            )
                        })
                    })
            {
                return true;
            }
            cur = p;
        }
        false
    }

    fn discarded(&self, n: Node<'_>) -> bool {
        let Some(p) = n.parent() else { return false };
        match p.kind() {
            "expression_statement" => !p.parent().is_some_and(|v| v.kind() == "switch_rule"),
            "lambda_expression" => self
                .r
                .w
                .java(self.r.f)
                .and_then(|v| v.functional_signature(self.r.f, p.byte_range()))
                .is_some_and(|(_, result)| result == "void"),
            _ => false,
        }
    }
}

fn check_result(item: &Member<'_>) -> bool {
    let m = &item.m;
    let owner = m.owner.as_str();
    let word = m.name.as_str();
    if let Some(src) = item.source {
        return src
            .annotation(m.span.start, m.token, "CheckReturnValue")
            .is_some();
    }
    if owner.starts_with("java.util.stream.") {
        return !matches!(word, "onClose" | "parallel" | "sequential" | "unordered");
    }
    if owner.starts_with("java.util.")
        && matches!(
            word,
            "contains"
                | "containsAll"
                | "containsKey"
                | "containsValue"
                | "isEmpty"
                | "size"
                | "indexOf"
                | "lastIndexOf"
                | "toArray"
        )
    {
        return true;
    }
    match owner {
        "java.lang.String" => !matches!(word, "intern" | "getBytes"),
        "java.lang.Object" => matches!(word, "equals" | "hashCode" | "toString" | "getClass"),
        "java.lang.Class" => {
            word.starts_with("is")
                || matches!(
                    word,
                    "getClassLoader"
                        | "getName"
                        | "getSimpleName"
                        | "getCanonicalName"
                        | "getMethods"
                        | "getFields"
                        | "getConstructors"
                        | "getDeclaredMethods"
                        | "getDeclaredFields"
                        | "getDeclaredConstructors"
                )
        }
        "java.lang.Math"
        | "java.lang.StrictMath"
        | "java.math.BigDecimal"
        | "java.math.BigInteger" => word != "random",
        cls if boxed_class(cls) => true,
        "java.util.Arrays" => word != "parallelPrefix",
        "java.util.Objects" => !word.starts_with("require") && !word.starts_with("check"),
        "java.io.InputStream"
        | "java.io.Reader"
        | "java.io.FileInputStream"
        | "java.io.BufferedInputStream"
        | "java.io.BufferedReader" => matches!(word, "read" | "skip" | "readNBytes"),
        "java.io.File" => matches!(
            word,
            "mkdir"
                | "mkdirs"
                | "renameTo"
                | "delete"
                | "createNewFile"
                | "setWritable"
                | "setExecutable"
                | "setReadable"
                | "setReadOnly"
                | "setLastModified"
        ),
        _ => false,
    }
}
