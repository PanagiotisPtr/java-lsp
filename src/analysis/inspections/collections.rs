//! Check calls that the compiler accepts because their argument type erases
//! to Object. Recover the receiver's actual Collection<E> or Map<K, V>.
use super::*;

const COLLECTION: &str = "java.util.Collection";
const MAP: &str = "java.util.Map";

impl<'a> Inspect<'a> {
    fn element(&self, obj: Node<'a>, parent: &str, slot: usize) -> Option<String> {
        let sup = self.r.w.supertype(self.r.f, &self.ty(obj), parent)?;
        let arg = *types::arguments(&sup).get(slot)?;
        let bound = arg.strip_prefix("? extends ").unwrap_or(arg);
        (!bound.starts_with('?')
            && (bound.contains('.')
                || bound.ends_with("[]")
                || self.r.f.type_variable(self.at(obj), bound).is_some()))
        .then(|| bound.to_owned())
    }

    pub(super) fn collection_reference(&mut self, n: Node<'a>) -> Option<()> {
        let obj = first(n)?;
        let name = n.named_child(n.named_child_count().checked_sub(1)?)?;
        let word = self.src(name);
        let (parent, slot) = match word {
            "contains" | "indexOf" | "lastIndexOf" => (COLLECTION, 0),
            "containsKey" | "get" => (MAP, 0),
            "containsValue" => (MAP, 1),
            _ => return None,
        };
        let expected = self.element(obj, parent, slot)?;
        let f = self.r.f;
        let view = self.r.w.java(f)?;
        let (args, _) = view.functional_signature(f, n.byte_range())?;
        let [actual] = args.as_slice() else {
            return None;
        };
        self.check_element(name, word, types::boxed(actual), &expected);
        Some(())
    }
    pub(super) fn collection_call(
        &mut self,
        obj: Node<'a>,
        m: &Method,
        arg: Node<'a>,
        tested: Option<usize>,
    ) {
        let word = m.name.as_str();
        let bulk = matches!(word, "containsAll" | "removeAll" | "retainAll");
        let (parent, slot) = match word {
            "containsKey" | "get" | "getOrDefault" => (MAP, 0),
            "containsValue" => (MAP, 1),
            "indexOf"
            | "lastIndexOf"
            | "contains"
            | "containsAll"
            | "removeAll"
            | "retainAll"
            | "removeFirstOccurrence"
            | "removeLastOccurrence"
            | "toArray" => (COLLECTION, 0),
            "remove" if m.owner.ends_with("Map") => (MAP, 0),
            "remove" => (COLLECTION, 0),
            _ => return,
        };
        // List.remove(int) consumes an index. A custom overload need not
        // operate on the elements at all.
        if arg.kind() == "null_literal"
            || !(bulk
                || word == "toArray"
                || m.args.first().is_some_and(|s| s == "java.lang.Object"))
        {
            return;
        }
        let Some(expected) = self.element(obj, parent, slot) else {
            return;
        };
        // An Object parameter forwarded directly to a delegated
        // Collection method has the same deliberately broad contract.
        if arg.kind() == "identifier"
            && let Some(local) = self.r.f.binding(self.at(arg))
            && local.parameter
            && let Some(enclosing) = self.r.f.enclosing(self.at(arg))
            && enclosing.name == word
            && (enclosing.params.len() == 1
                || obj
                    .parent()
                    .and_then(|call| call.parent())
                    .is_some_and(|p| p.kind() == "return_statement"))
            && enclosing.params[0].token == local.token
            && self
                .r
                .f
                .annotation(enclosing.span.start, enclosing.token, "Override")
                .is_some()
        {
            return;
        }
        if let Some(i) = tested {
            let f = self.r.f;
            let base = types::base(&expected);
            if self.r.w.ty_at(f, i, f.text.word(i)) == base {
                return;
            }
        }
        let ty = self.ty(arg);
        if word == "toArray" {
            if let Some(component) = ty.strip_suffix("[]")
                && (component.contains('.') || expected == "java.lang.Object")
                && self
                    .r
                    .w
                    .conversion(self.r.f, &expected, component)
                    .is_none()
            {
                self.warn(
                    arg.byte_range(),
                    "SuspiciousToArrayCall",
                    &format!("Array of {component} may not hold elements of type {expected}"),
                    None,
                );
            }
            return;
        }
        let actual = if bulk {
            let Some(v) = self.element(arg, COLLECTION, 0) else {
                return;
            };
            v
        } else {
            types::boxed(&ty).to_owned()
        };
        self.check_element(arg, word, &actual, &expected);
    }

    pub(super) fn array_call(&mut self, word: &str, args: &[(Node<'a>, State)]) {
        let [(array, _), .., (value, _)] = args else {
            return;
        };
        if !matches!(args.len(), 2 | 4) || value.kind() == "null_literal" {
            return;
        }
        let ty = self.ty(*array);
        let Some(expected) = ty
            .strip_suffix("[]")
            .filter(|component| !primitive(component))
        else {
            return;
        };
        let raw = self.ty(*value);
        let actual = types::boxed(&raw);
        if !self.incompatible(expected, actual) {
            return;
        }
        let fix = if expected == "java.lang.String" && primitive(&raw) {
            self.fix(
                value.byte_range(),
                "Convert to string",
                &format!("java.lang.String.valueOf({})", self.src(*value)),
            )
        } else {
            self.numeric_literal(*value, actual, expected)
        };
        self.warn(
            value.byte_range(),
            "SuspiciousArrayMethodCall",
            &format!("Arrays.{word}() uses a value of type {actual} with an array of {expected}"),
            fix,
        );
    }

    fn numeric_literal(&self, arg: Node<'_>, actual: &str, expected: &str) -> Option<Fix> {
        (expected == "java.lang.Long"
            && actual == "java.lang.Integer"
            && arg.kind() == "decimal_integer_literal")
            .then(|| {
                self.fix(
                    arg.byte_range(),
                    "Use a long literal",
                    &format!("{}L", self.src(arg)),
                )
            })
            .flatten()
    }

    fn check_element(&mut self, arg: Node<'a>, word: &str, actual: &str, expected: &str) {
        let w = self.r.w;
        let f = self.r.f;
        if actual.is_empty()
            || actual == "null"
            || actual.starts_with('?')
            || !(actual.contains('.') || actual.ends_with("[]"))
            || w.conversion(f, actual, expected).is_some()
            || types::base(actual) == types::base(expected) && !actual.ends_with("[]")
        {
            return;
        }
        let fix = self.numeric_literal(arg, actual, expected);
        self.warn(
            arg.byte_range(),
            "SuspiciousMethodCalls",
            &format!("Suspicious {word}() argument of type {actual}, expected {expected}"),
            fix,
        );
    }

    fn incompatible(&self, left: &str, right: &str) -> bool {
        let w = self.r.w;
        let f = self.r.f;
        let (a, b) = (types::base(left), types::base(right));
        if !a.contains('.')
            || !b.contains('.')
            || left.ends_with("[]")
            || right.ends_with("[]")
            || w.conversion(f, left, right).is_some()
            || w.conversion(f, right, left).is_some()
        {
            return false;
        }
        if a == b {
            return matches!(
                a,
                "java.util.List" | "java.util.Set" | "java.util.Map" | "java.util.Optional"
            ) && types::arguments(left)
                .iter()
                .zip(types::arguments(right))
                .any(|(x, y)| {
                    !x.starts_with('?')
                        && !y.starts_with('?')
                        && x.contains('.')
                        && y.contains('.')
                        && w.conversion(f, x, y).is_none()
                        && w.conversion(f, y, x).is_none()
                });
        }
        if matches!(
            (a, b),
            ("java.util.Set", "java.util.List") | ("java.util.List", "java.util.Set")
        ) {
            return true;
        }
        let (Some(x), Some(y)) = (w.class_flags(f, a), w.class_flags(f, b)) else {
            return false;
        };
        (x | y).contains(Flags::FINAL) || !(x | y).contains(Flags::INTERFACE)
    }

    fn stable(&self, node: Node<'a>) -> bool {
        if let Some(key) = self.binding(node) {
            return !self.volatile.contains(&key);
        }
        if node.kind() == "array_access" {
            return node
                .child_by_field_name("array")
                .and_then(|n| self.binding(n))
                .is_some_and(|k| !self.volatile.contains(&k))
                && node
                    .child_by_field_name("index")
                    .is_some_and(|i| matches!(i.kind(), "identifier" | "decimal_integer_literal"));
        }
        if node.kind() == "method_invocation"
            && let Some(obj) = node.child_by_field_name("object")
            && let Some(name) = node.child_by_field_name("name")
        {
            return self.binding(obj).is_some()
                && match self.src(name) {
                    "toString" => matches!(
                        types::base(&self.ty(obj)),
                        "java.lang.String" | "java.lang.StringBuilder" | "java.lang.StringBuffer"
                    ),
                    "get" => {
                        self.r
                            .w
                            .supertype(self.r.f, &self.ty(obj), "java.util.List")
                            .is_some()
                            && node
                                .child_by_field_name("arguments")
                                .and_then(first)
                                .is_some_and(|v| {
                                    matches!(v.kind(), "identifier" | "decimal_integer_literal")
                                })
                    }
                    _ => false,
                };
        }
        matches!(node.kind(), "this" | "string_literal" | "class_literal")
    }

    pub(super) fn equality(
        &mut self,
        call: Node<'a>,
        name: Node<'a>,
        m: &Method,
        args: &[(Node<'a>, State)],
    ) {
        let (a, b) = match args {
            [(b, _)]
                if m.args
                    .first()
                    .is_some_and(|t| t == "java.lang.Object" || t == "Object") =>
            {
                let Some(obj) = call.child_by_field_name("object") else {
                    return;
                };
                (obj, *b)
            }
            [(a, _), (b, _)]
                if matches!(m.owner.as_str(), "java.util.Objects" | "java.util.Arrays") =>
            {
                (*a, *b)
            }
            _ => return,
        };
        if self.src(a) == self.src(b) && self.stable(a) {
            self.warn(
                name.byte_range(),
                "EqualsWithItself",
                "An expression is compared with itself",
                None,
            );
            return;
        }
        let (left, right) = (self.ty(a), self.ty(b));
        if self.incompatible(&left, &right) {
            self.warn(
                name.byte_range(),
                "EqualsBetweenInconvertibleTypes",
                &format!("Comparison between incompatible types {left} and {right}"),
                None,
            );
            if args.len() == 1 && (left == "java.lang.String" || boxed_class(&left)) {
                self.warn(
                    call.byte_range(),
                    "ConstantValue",
                    "Result of equals() is always false",
                    None,
                );
            }
        }
    }
}
