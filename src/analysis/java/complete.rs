//! Java completion uses the caller's access rights and instantiated
//! receiver. A snapshot can reuse results across repeated requests, and
//! across sites that share a caller and receiver.
use super::*;
use ristretto_compiler::{CompletionItem, CompletionKind, types::ClassType};

#[derive(Hash, Eq, PartialEq)]
struct Key {
    receiver: ClassType,
    caller: String,
    static_: bool,
    base: bool,
}
type Entries = Arc<[CompletionItem]>;
pub(super) struct Cache(Mutex<LruCache<Key, (Entries, usize)>>);
impl Default for Cache {
    fn default() -> Self {
        Self(Mutex::new(LruCache::new(12.try_into().unwrap())))
    }
}

impl View {
    fn candidates(&self, receiver: &ClassType, caller: &str, static_: bool, base: bool) -> Entries {
        let key = Key {
            receiver: receiver.clone(),
            caller: caller.into(),
            static_,
            base,
        };
        if let Ok(mut cache) = self.completions.0.lock()
            && let Some((entries, _)) = cache.get(&key)
        {
            return entries.clone();
        }
        let mut rows = self
            .db
            .member_completions_for(self.id, receiver, caller, static_, base);
        if !static_ {
            // Access through a value should not suggest static helpers.
            // A private member in the same nest is not inherited by super.
            let table = self.db.symbols().for_file(self.id);
            rows.retain(|row| match row.kind {
                CompletionKind::Field => table
                    .lookup_field_accessible_ex(receiver, &row.label, caller, base)
                    .is_some_and(|(m, _)| !m.is_static() && (!base || !m.is_private())),
                _ => {
                    let methods = table.collect_methods(receiver, &row.label);
                    let visible = |m: &MethodSymbol| !m.is_static() && (!base || !m.is_private());
                    if methods.iter().all(|m| visible(&m.symbol)) {
                        return true;
                    }
                    methods.iter().any(|m| {
                        visible(&m.symbol)
                            && row.detail.as_ref().is_some_and(|s| {
                                let args = m
                                    .subst_params
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                s.starts_with(&format!("({args})"))
                            })
                    })
                }
            });
        }
        // Keep overloads with distinct result types until the assignment
        // context is known. A no-argument overload also changes the snippet.
        fn shape(m: &CompletionItem) -> (bool, &str) {
            let detail = m.detail.as_deref().unwrap_or("");
            (detail.starts_with("()"), completion::output(detail))
        }
        rows.dedup_by(|a, b| a.kind == b.kind && a.label == b.label && shape(a) == shape(b));
        let entries: Arc<[_]> = rows.into();
        let bytes = std::mem::size_of_val(&*entries)
            + entries
                .iter()
                .map(|m| m.label.capacity() + m.detail.as_ref().map_or(0, String::capacity))
                .sum::<usize>();
        // A wide class like Spark's functions can consume more than
        // one average entry. Share the byte budget across receivers.
        const LIMIT: usize = 768 * 1024;
        if bytes <= LIMIT
            && let Ok(mut cache) = self.completions.0.lock()
        {
            cache.put(key, (entries.clone(), bytes));
            let mut used: usize = cache.iter().map(|(_, (_, bytes))| *bytes).sum();
            while used > LIMIT {
                used -= cache.pop_lru().unwrap().1.1;
            }
        }
        entries
    }

    pub fn complete(&self, w: &World, f: &File, end: usize, prefix: &str) -> Option<Vec<Value>> {
        let at = self.byte(f.text.tokens.get(end)?.end().checked_sub(1)?);
        let e = self.db.innermost_expr_at_offset(self.id, at)?;
        let sema = self.db.unit_sema(self.id)?;
        let static_ = matches!(sema.get_resolution(e.id), Some(Resolution::Type(_)));
        let caller = self.db.enclosing_class_at(self.id, at).unwrap_or_default();
        let base = f.text.word(end) == "super";
        let table = self.db.symbols().for_file(self.id);
        let utility = |name: &str| {
            let short = simple(name);
            if f.vars
                .iter()
                .any(|b| b.scope.contains(&end) && f.text.word(b.token) == short)
                || f.type_parameters(end).any(|(_, p)| p.name == short)
                || w.visible_type(f, end, short)
                    .is_some_and(|resolved| resolved != name)
                || table
                    .lookup_field_accessible(&ClassType::simple(&caller), short, &caller)
                    .is_some()
            {
                json!({"insertText":name})
            } else {
                f.type_item(w, end, name, Flags::PUBLIC)
            }
        };
        let ty = self
            .inferred(f, e.id)
            .unwrap_or_else(|| sema.get_type(e.id));
        let mut sites = vec![ty];
        let object = ClassType::simple("java/lang/Object");
        let mut rows = Vec::new();
        let mut stream = None;
        let mut array = None;
        let mut valid = false;
        for _ in 0..32 {
            let Some(t) = sites.pop() else { break };
            let receiver = match t {
                Type::Class(c) => c,
                Type::TypeVar(v) => {
                    sites.push(&v.upper_bound);
                    continue;
                }
                Type::Intersection(bounds) => {
                    sites.extend(bounds.iter().rev());
                    continue;
                }
                Type::Array(elem) => {
                    for (label, kind, detail) in [
                        ("length", 5, "int".into()),
                        ("clone", 2, format!("() -> {}", self.display(t))),
                    ] {
                        if completion::quality(label, prefix).is_some() {
                            rows.push(json!({"label":label,"kind":kind,"detail":detail}));
                        }
                    }
                    if !prefix.is_empty()
                        && let Some(range) = self.original(e.span.range.start, e.span.range.end)
                        && range.end == f.text.tokens[end].end()
                    {
                        stream = match elem.to_string().as_str() {
                            "int" => Some(ClassType::simple("java/util/stream/IntStream")),
                            "long" => Some(ClassType::simple("java/util/stream/LongStream")),
                            "double" => Some(ClassType::simple("java/util/stream/DoubleStream")),
                            _ if elem.is_reference() => Some(ClassType::parameterized(
                                "java/util/stream/Stream",
                                vec![TypeArg::Exact((**elem).clone())],
                            )),
                            _ => None,
                        };
                        array = Some(range);
                    }
                    &object
                }
                _ => continue,
            };
            let name = receiver.internal_name.as_str().replace('/', ".");
            if w.source(f, &name).is_none() && !w.binary_visible(f, &name) {
                return Some(vec![]);
            }
            if static_ {
                rows.extend(w.nested_types(f, end + 1, &name, prefix));
            }
            let items = self.candidates(receiver, &caller, static_, base);
            valid |= !items.is_empty();
            let preview = (!w.preview_enabled(&f.uri))
                .then(|| w.libraries(f).preview_members(&name))
                .flatten();
            for item in items
                .iter()
                .filter(|item| completion::quality(&item.label, prefix).is_some())
            {
                if preview
                    .as_ref()
                    .is_some_and(|c| c.preview_only(&item.label))
                {
                    continue;
                }
                let kind = if item.kind == CompletionKind::Field {
                    5
                } else {
                    2
                };
                rows.push(json!({"label":item.label,"kind":kind,"detail":item.detail}));
                if name == "java.lang.String"
                    && matches!(item.label.as_str(), "toUpperCase" | "toLowerCase")
                {
                    let mut locale = utility("java.util.Locale");
                    let actual = locale
                        .get("insertText")
                        .and_then(Value::as_str)
                        .unwrap_or("Locale");
                    let label = format!("{}(Locale.ROOT)", item.label);
                    locale["insertText"] = json!(format!("{}({actual}.ROOT)", item.label));
                    locale["kind"] = json!(2);
                    locale["label"] = json!(label);
                    locale["detail"] = json!("(java.util.Locale) -> java.lang.String");
                    locale["documentation"] = json!("Use the language-neutral locale.");
                    rows.push(locale);
                }
            }
            if !static_
                && !prefix.is_empty()
                && stream.is_none()
                && items.iter().any(|m| m.label == "stream")
            {
                stream = table
                    .collect_methods(receiver, "stream")
                    .into_iter()
                    .find_map(|m| {
                        if !m.symbol.is_public()
                            || m.symbol.is_static()
                            || !m.subst_params.is_empty()
                        {
                            return None;
                        }
                        let Type::Class(result) = m.subst_return else {
                            return None;
                        };
                        result
                            .internal_name
                            .starts_with("java/util/stream/")
                            .then_some(result)
                    });
            }
        }
        if let Some(stream) = stream {
            let mut edits = vec![];
            if let Some(r) = &array {
                let item = utility("java.util.Arrays");
                let name = item["insertText"].as_str().unwrap_or("Arrays");
                if let Some(imports) = item["additionalTextEdits"].as_array() {
                    edits.extend_from_slice(imports)
                }
                edits.push(f.text.edit(r.start..r.start, &format!("{name}.stream(")));
                edits.push(f.text.edit(r.end..r.end, ")"));
            }
            for m in self.candidates(&stream, &caller, false, false).iter() {
                if m.kind != CompletionKind::Method
                    || completion::quality(&m.label, prefix).is_none()
                    || m.detail.as_ref().is_some_and(|s| s.ends_with(" -> void"))
                    || matches!(
                        m.label.as_str(),
                        "toString" | "hashCode" | "equals" | "getClass"
                    )
                {
                    continue;
                }
                let insert = if array.is_some() {
                    m.label.clone()
                } else {
                    format!("stream().{}", m.label)
                };
                let mut row = json!({"label":m.label,"detail":format!("stream().{}{}",m.label,m.detail.as_deref().unwrap_or("")),
                    "kind":2,"insertText":insert});
                if !edits.is_empty() {
                    row["additionalTextEdits"] = json!(edits)
                }
                rows.push(row);
            }
        }
        (valid || !rows.is_empty()).then_some(rows)
    }
}
