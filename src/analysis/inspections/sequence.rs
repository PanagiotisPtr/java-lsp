//! Java 21 sequenced collections. An indexed call and its named equivalent
//! throw different exceptions on empty lists. Keep track of which branches
//! prove a list is populated, discarding the proof at possible writes.
use super::*;

const CODE: &str = "SequencedCollectionMethodCanBeUsed";

#[derive(Clone, Default)]
pub(super) struct Sizes {
    nonempty: BTreeMap<usize, bool>,
    write: usize,
}

impl Sizes {
    pub(super) fn remove(&mut self, key: usize, at: usize) {
        self.nonempty.remove(&key);
        self.write = self.write.max(at);
    }

    pub(super) fn merge(&mut self, other: &Self) {
        self.nonempty
            .retain(|k, v| other.nonempty.get(k) == Some(v));
        self.write = self.write.max(other.write);
    }
}

impl<'a> Inspect<'a> {
    fn stable_list(&self, n: Node<'_>) -> Option<usize> {
        let obj = unparen(n);
        if !matches!(obj.kind(), "identifier" | "field_access") {
            return None;
        }
        self.binding(obj).filter(|key| !self.volatile.contains(key))
    }

    fn list_value(&self, obj: Node<'_>, env: &Flow) -> Option<usize> {
        let key = self.stable_list(obj)?;
        Some(
            env.vars
                .get(&key)
                .and_then(|state| state.value)
                .unwrap_or(key),
        )
    }

    // Keep an AND/OR refinement from reviving an earlier guard after the
    // other operand may have cleared the collection through an alias.
    pub(super) fn assume_size(&self, n: Node<'_>, truth: bool, env: &mut Flow) -> Option<()> {
        if self.at(n) < env.sizes.write {
            return None;
        }
        let (call, populated) = match n.kind() {
            "method_invocation" if self.src(n.child_by_field_name("name")?) == "isEmpty" => {
                (n, !truth)
            }
            "binary_expression" => {
                let a = unparen(n.child_by_field_name("left")?);
                let b = unparen(n.child_by_field_name("right")?);
                let op = self.src(n.child_by_field_name("operator")?);
                let (call, op, k) = if b.kind() == "method_invocation" {
                    let reverse = match op {
                        ">" => "<",
                        "<" => ">",
                        ">=" => "<=",
                        "<=" => ">=",
                        op => op,
                    };
                    (b, reverse, self.src(a))
                } else {
                    (a, op, self.src(b))
                };
                if call.kind() != "method_invocation"
                    || self.src(call.child_by_field_name("name")?) != "size"
                {
                    return None;
                }
                let size = match (op, k, truth) {
                    ("!=" | ">", "0", v) | (">=", "1", v) => v,
                    ("==" | "<=", "0", v) | ("<", "1", v) => !v,
                    ("==" | ">" | ">=", _, true) | ("!=" | "<" | "<=", _, false)
                        if k.parse::<u32>().ok()? > 0 =>
                    {
                        true
                    }
                    _ => return None,
                };
                (call, size)
            }
            _ => return None,
        };
        let obj = if let Some(arg) = first(call.child_by_field_name("arguments")?) {
            // CollectionUtils.isEmpty also accepts null, so only false
            // proves the list's contents.
            if !populated
                || self
                    .r
                    .at(self.at(call.child_by_field_name("name")?))?
                    .member?
                    .m
                    .owner
                    != "org.springframework.util.CollectionUtils"
            {
                return None;
            }
            arg
        } else {
            call.child_by_field_name("object")?
        };
        let key = self.list_value(obj, env)?;
        env.sizes.nonempty.insert(key, populated);
        Some(())
    }

    pub(super) fn collection_effect(
        &self,
        call: Node<'_>,
        method: Option<&Method>,
        env: &mut Flow,
    ) {
        let spring = method.is_some_and(|m| {
            m.owner == "org.springframework.util.CollectionUtils" && m.name == "isEmpty"
        });
        if spring {
            return;
        }
        let known = method.filter(|m| m.owner.starts_with("java.util."));
        let word = known.map_or("", |m| m.name.as_str());
        if matches!(word, "size" | "isEmpty") {
            return;
        }
        env.sizes.nonempty.clear();
        env.sizes.write = self.r.f.text.index(call.end_byte());
        let obj = if matches!(word, "add" | "addFirst" | "addLast" | "clear") {
            call.child_by_field_name("object")
        } else if method
            .is_some_and(|m| m.owner == "org.springframework.util.Assert" && m.name == "notEmpty")
        {
            call.child_by_field_name("arguments").and_then(first)
        } else {
            None
        };
        if let Some(key) = obj.and_then(|v| self.list_value(v, env)) {
            env.sizes.nonempty.insert(key, word != "clear");
        }
    }

    fn populated(&self, obj: Node<'_>, env: &Flow) -> Option<bool> {
        if let Some(key) = self.list_value(obj, env) {
            return env.sizes.nonempty.get(&key).copied();
        }
        if obj.kind() != "method_invocation" {
            return None;
        }
        let name = obj.child_by_field_name("name")?;
        if !matches!(self.src(name), "of" | "asList" | "singletonList") {
            return None;
        }
        let factory = self.r.at(self.at(name)).filter(|e| e.precise)?.member?.m;
        if !matches!(
            factory.owner.as_str(),
            "java.util.List" | "java.util.Arrays" | "java.util.Collections"
        ) {
            return None;
        }
        let args = java::expected::arguments(obj.child_by_field_name("arguments")?);
        if let [v] = args.as_slice()
            && self.ty(*v).ends_with("[]")
        {
            return None;
        }
        Some(!args.is_empty())
    }

    fn zero_index(&self, n: Node<'_>) -> bool {
        use ristretto_compiler::sema::const_eval::ConstValue::*;
        let n = unparen(n);
        if self.src(n) == "0" {
            return true;
        }
        if n.kind() == "decimal_integer_literal" || self.src(n).contains('(') {
            return false;
        }
        let Some(view) = &self.r.java else {
            return false;
        };
        view.expression_id(n.byte_range())
            .and_then(|id| view.db.unit_sema(view.id)?.get_const(id))
            .is_some_and(|v| matches!(v, Int(0) | Byte(0) | Short(0) | Char(0)))
    }

    // Keep positional reads together, e.g. comparing row.get(0) with
    // row.get(1). Restrict the check to the same block and declaration.
    fn numbered(&self, obj: Node<'_>) -> Option<bool> {
        let f = self.r.f;
        let t = &f.text;
        let var = f.binding(self.at(unparen(obj)))?.token;
        let block = java::expected::parents(obj).find(|n| n.kind() == "block")?;
        Some((self.at(block)..t.index(block.end_byte())).any(|i| {
            t.word(i) == t.word(var)
                && t.word(i + 1) == "."
                && t.word(i + 2) == "get"
                && t.word(i + 3) == "("
                && t.word(i + 5) == ")"
                && t.word(i + 4).parse::<u32>().is_ok_and(|n| n > 0)
                && f.binding(i).is_some_and(|v| v.token == var)
        }))
    }

    fn last_index(&self, obj: Node<'_>, arg: Node<'_>) -> Option<bool> {
        let arg = unparen(arg);
        if self.zero_index(arg) {
            return Some(false);
        }
        if arg.kind() != "binary_expression"
            || self.src(arg.child_by_field_name("operator")?) != "-"
            || self.src(unparen(arg.child_by_field_name("right")?)) != "1"
        {
            return None;
        }
        let left = unparen(arg.child_by_field_name("left")?);
        if left.kind() != "method_invocation"
            || self.src(left.child_by_field_name("name")?) != "size"
            || first(left.child_by_field_name("arguments")?).is_some()
        {
            return None;
        }
        let target = left.child_by_field_name("object")?;
        (self.stable_list(obj)? == self.stable_list(target)?).then_some(true)
    }

    pub(super) fn sequence(
        &mut self,
        call: Node<'a>,
        name: Node<'a>,
        m: &Method,
        args: &[(Node<'a>, State)],
        env: &Flow,
    ) -> Option<()> {
        if !matches!(m.name.as_str(), "get" | "remove" | "next" | "add")
            || !m.owner.starts_with("java.util.")
        {
            return None;
        }
        let mut start = name.start_byte();
        let receiver = call.child_by_field_name("object")?;
        let (obj, action, argument, guard) = match (m.name.as_str(), args) {
            ("next", []) if receiver.kind() == "method_invocation" => {
                let iterator = receiver.child_by_field_name("name")?;
                if self.src(iterator) != "iterator"
                    || first(receiver.child_by_field_name("arguments")?).is_some()
                {
                    return None;
                }
                start = iterator.start_byte();
                (
                    receiver.child_by_field_name("object")?,
                    "getFirst",
                    "",
                    false,
                )
            }
            ("add", [(at, _), (value, _)])
                if self.zero_index(*at) && m.args.first()?.as_str() == "int" =>
            {
                (receiver, "addFirst", self.src(*value), false)
            }
            ("get" | "remove", [(index, _)]) if m.args.first()?.as_str() == "int" => {
                let last = self.last_index(receiver, *index)?;
                if !last && m.name == "get" && self.numbered(receiver) == Some(true) {
                    return None;
                }
                let action = match (m.name.as_str(), last) {
                    ("get", false) => "getFirst",
                    ("get", true) => "getLast",
                    (_, false) => "removeFirst",
                    (_, true) => "removeLast",
                };
                (receiver, action, "", true)
            }
            _ => return None,
        };
        let ty = self.ty(obj);
        let target = if m.name == "next" {
            "java.util.SequencedCollection"
        } else {
            "java.util.List"
        };
        let f = self.r.f;
        let w = self.r.w;
        w.supertype(f, &ty, target)?;
        if !types::base(&ty).starts_with("java.util.")
            && w.select_members(
                f,
                self.at(name),
                &Site::instance(&ty),
                false,
                false,
                Some(action),
            )
            .iter()
            .any(|a| {
                !a.m.owner.starts_with("java.util.")
                    && a.m.args.len() == usize::from(action == "addFirst")
            })
        {
            return None;
        }
        let populated = self.populated(obj, env);
        let safe = !guard || populated == Some(true);
        if populated == Some(false) && guard {
            self.warn(
                name.byte_range(),
                "DataFlowIssue",
                "The list is empty at this access",
                None,
            );
        }
        if w.libraries(f).release < 21 {
            return None;
        }
        let title = match action {
            "addFirst" => "Use addFirst()",
            "getFirst" => "Use getFirst()",
            "getLast" => "Use getLast()",
            "removeFirst" => "Use removeFirst()",
            _ => "Use removeLast()",
        };
        let fix = if safe {
            self.fix(
                start..call.end_byte(),
                title,
                &format!("{action}({argument})"),
            )
        } else {
            None
        };
        let message = if safe {
            title.to_string()
        } else {
            format!(
                "{action}() is available for nonempty lists. Empty lists throw a different exception"
            )
        };
        self.warn(name.byte_range(), CODE, &message, fix);
        Some(())
    }
}
