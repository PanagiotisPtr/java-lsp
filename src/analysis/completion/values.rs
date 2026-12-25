//! In switch labels an enum constant is implicitly in scope. Everywhere
//! else it needs a legal qualifier, including annotation arguments.
use super::*;
use java::expected::{arguments, parents};
use tree_sitter::Node;

impl Items<'_> {
    fn value(&mut self, rank: u8, item: Value) {
        self.rows.push(((false, rank), item))
    }
}
impl World {
    pub(super) fn contextual_values(
        &self,
        f: &File,
        at: usize,
        prefix: &str,
        items: &mut Items,
    ) -> Option<()> {
        let t = &f.text;
        let prev = at.checked_sub(1)?;
        if t.lang != Lang::Java || !matches!(t.word(prev), "case" | "," | "(" | "=" | "{" | ".") {
            return None;
        }
        let span = t.tokens[prev].bytes();
        let node = t
            .tree
            .get()?
            .root_node()
            .named_descendant_for_byte_range(span.start, span.end)?;
        for p in parents(node) {
            match p.kind() {
                "annotation_argument_list" if t.word(prev) != "." => {
                    return self.annotation_values(f, at, prefix, items, p, node);
                }
                "switch_block" => return self.case_values(f, at, prefix, items, p),
                "argument_list" | "block" | "class_body" => break,
                _ => {}
            }
        }
        None
    }

    fn case_values(
        &self,
        f: &File,
        at: usize,
        prefix: &str,
        items: &mut Items,
        block: Node<'_>,
    ) -> Option<()> {
        let t = &f.text;
        let mut i = at - 1;
        let qualified = t.word(i) == ".";
        // ERROR nodes can own the trailing comma or the entire unfinished
        // label. Walk back only through simple names on this label.
        while matches!(t.word(i), "," | ".") {
            if !id(t.word(i.checked_sub(1)?)) {
                return None;
            }
            i = i.checked_sub(2)?;
        }
        if t.word(i) != "case" {
            return None;
        }
        let selector = block
            .parent()?
            .child_by_field_name("condition")?
            .named_child(0)?;
        let last = t.index(selector.end_byte()).checked_sub(1)?;
        let ty = self
            .java(f)
            .and_then(|v| v.selection(selector.byte_range()))
            .or_else(|| Resolver::new(self, f).end(last).map(|site| site.ty))?;
        let owner = self.class_at(f, at, &ty)?;
        if qualified
            && (self.libraries(f).release < 21 || Resolver::new(self, f).end(at - 2)?.ty != owner)
        {
            return None;
        }
        let mut used = HashSet::new();
        for entry in arguments(block) {
            let Some(label) = entry.named_child(0).filter(|l| l.kind() == "switch_label") else {
                continue;
            };
            for n in arguments(label) {
                let name = t.index(n.end_byte()).checked_sub(1)?;
                if name != at && !n.is_missing() {
                    used.insert(t.word(name));
                }
            }
        }
        self.enum_values(f, at, prefix, &owner, Some(&used), items)
    }

    pub(super) fn enum_values(
        &self,
        f: &File,
        at: usize,
        prefix: &str,
        ty: &str,
        used: Option<&HashSet<&str>>,
        items: &mut Items,
    ) -> Option<()> {
        let flags = self.class_flags_at(f, at, ty)?;
        if !flags.contains(Flags::ENUM) {
            return None;
        }
        let owner = ty.replace('$', ".");
        let mut path = Value::Null;
        let mut hidden = HashSet::new();
        if used.is_none() {
            path = f.completion_type(self, at, ty, flags);
            hidden.extend(
                f.vars
                    .iter()
                    .filter(|v| v.scope.contains(&at))
                    .map(|v| f.text.word(v.token)),
            );
            hidden.extend(
                f.methods
                    .iter()
                    .filter(|m| {
                        m.field()
                            && !m.flags.contains(Flags::ENUM)
                            && f.classes
                                .iter()
                                .any(|c| c.body.contains(&at) && c.name == m.owner)
                    })
                    .map(|m| m.name.as_str()),
            );
        }
        let visible = |s: &str| !hidden.contains(s.split('.').next().unwrap());
        let qualifier = path["insertText"]
            .as_str()
            .or_else(|| path["label"].as_str())
            .unwrap_or(&owner);
        let short = visible(qualifier);
        let qualifier = if short { qualifier } else { &owner };
        let imported = |name: &str| {
            let imports = f
                .imports
                .iter()
                .filter(|i| i.static_)
                .filter_map(|i| i.path.rsplit_once('.'))
                .filter(|&(_, last)| last == "*" || last == name);
            !hidden.contains(name) && unique(imports).is_some_and(|(path, _)| path == owner)
        };
        for m in self.members(f, at, &Site::class(ty), false, false) {
            if !m.m.flags.contains(Flags::ENUM) {
                continue;
            }
            let name = &m.m.name;
            let Some(q) = quality(name, prefix) else {
                continue;
            };
            if used.is_some_and(|u| u.contains(name.as_str())) {
                continue;
            }
            let mut item = json!({"label":name,"kind":20,"detail":ty});
            if used.is_none() && !imported(name) {
                if !visible(qualifier) {
                    continue;
                }
                let value = format!("{qualifier}.{name}");
                item["filterText"] = json!(name);
                // Keep the qualifier when clients filter the insertion against the typed name.
                if self.snippets {
                    item["insertTextFormat"] = json!(2);
                    item["insertText"] = json!(format!("{}$0", value.replace('$', "\\$")));
                } else {
                    item["insertText"] = json!(value);
                }
                if short && let Some(edits) = path.get("additionalTextEdits") {
                    item["additionalTextEdits"] = edits.clone()
                }
            }
            items.value(q, item);
        }
        Some(())
    }

    fn annotation_values(
        &self,
        f: &File,
        at: usize,
        prefix: &str,
        items: &mut Items,
        list: Node<'_>,
        node: Node<'_>,
    ) -> Option<()> {
        let t = &f.text;
        let open = t.index(list.start_byte());
        let owner = Resolver::new(self, f).annotation_owner(open)?;
        if !self
            .class_flags_at(f, at, &owner)?
            .contains(Flags::ANNOTATION)
        {
            return None;
        }
        let mut key = if t.word(at - 1) == "=" {
            Some(t.word(at.checked_sub(2)?))
        } else {
            None
        };
        let mut used = HashSet::new();
        for n in arguments(list) {
            if let Some(k) = n.child_by_field_name("key") {
                let token = t.index(k.start_byte());
                if k.end_byte() <= t.tokens[at - 1].start()
                    && t.tokens[at - 1].end() <= n.end_byte()
                {
                    key = Some(t.word(token));
                } else if token != at {
                    used.insert(t.word(token));
                }
            }
        }
        let array = parents(node)
            .take_while(|p| *p != list)
            .any(|p| p.kind() == "element_value_array_initializer");
        let first = open + 1 == at;
        let eq = t.word(at + usize::from(id(t.word(at)))) == "=";
        let mut complete = true;
        for m in self.members(f, at, &Site::instance(&owner), false, false) {
            let name = m.m.name.as_str();
            if m.m.owner != owner
                || m.m.field()
                || m.m.static_()
                || !m.m.args.is_empty()
                || used.contains(name)
            {
                continue;
            }
            let ty = m.m.signature().1;
            if key.is_none()
                && !array
                && let Some(q) = quality(name, prefix)
            {
                let mut add = |label: &str, text: &str| {
                    let mut item = json!({"label":label,"kind":10,"detail":ty,"insertText":text});
                    // Some clients truncate plain completion words at a space.
                    if self.snippets && !eq {
                        let slot = if matches!(ty, "String" | "java.lang.String") {
                            "\"$0\""
                        } else {
                            "$0"
                        };
                        item["insertTextFormat"] = json!(2);
                        item["insertText"] = json!(format!("{}{slot}", text.replace('$', "\\$")));
                    }
                    items.value(q, item)
                };
                if eq {
                    add(name, name)
                } else if ty == "boolean" {
                    for val in ["true", "false"] {
                        let label = format!("{name} = {val}");
                        add(&label, &label);
                    }
                } else {
                    add(name, &format!("{name} = "));
                }
            }
            if !eq
                && (key == Some(name)
                    || key.is_none() && name == "value" && (first || array) && used.is_empty())
            {
                let ty = m.source.map_or_else(
                    || ty.to_owned(),
                    |s| self.scoped_ty(s, m.m.token, &owner, ty),
                );
                let ty = ty.strip_suffix("[]").unwrap_or(&ty);
                if ty == "boolean" {
                    for val in ["false", "true"] {
                        if let Some(q) = quality(val, prefix) {
                            items.value(q, json!({"label":val,"kind":12}))
                        }
                    }
                    complete = true;
                } else {
                    complete = self.enum_values(f, at, prefix, ty, None, items).is_some();
                }
            }
        }
        (complete || eq).then_some(())
    }
}
