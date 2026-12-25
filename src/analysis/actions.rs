//! Edits are built from server-owned diagnostics and the current snapshot.
//! Client diagnostics can be older than the buffer and never supply edit text.
use super::*;
use std::collections::HashSet;

// The diagnostic can also mention an enclosing class or method in
// its location. Only the symbol line describes the missing declaration.
pub(super) fn missing_kind(d: &Value) -> Option<&str> {
    let (_, symbol) = d["message"].as_str()?.split_once("symbol:")?;
    symbol.split_whitespace().next()
}
pub(super) fn requested(p: &Value, kind: &str) -> bool {
    p["context"]["only"].as_array().map_or_else(
        || !kind.starts_with("source."),
        |xs| {
            xs.iter().filter_map(Value::as_str).any(|filter| {
                kind == filter
                    || kind
                        .strip_prefix(filter)
                        .is_some_and(|s| s.starts_with('.'))
            })
        },
    )
}
pub(super) fn import_patch<'a>(
    f: &File,
    edit: &Value,
    names: impl IntoIterator<Item = &'a str>,
) -> Option<refactor::Patch> {
    let mut patch = refactor::Patch::default();
    patch.lexical = true;
    patch.watch.extend(names.into_iter().map(str::to_owned));
    patch
        .edit(f, f.text.bytes(&edit["range"])?, edit["newText"].as_str()?)
        .ok()?;
    Some(patch)
}
impl File {
    /// Move only the declaration. Leave evaluation on the original
    /// branch, including any calls, exceptions and other side effects.
    pub(super) fn bring_into_scope(
        &self,
        b: &crate::syntax::Binding,
        at: usize,
    ) -> Option<Vec<Value>> {
        let t = &self.text;
        if t.lang != Lang::Java
            || b.parameter
            || b.scope.end > at
            || b.value.is_empty()
            || matches!(b.ty.as_str(), "var" | "?")
            || t.word(b.value.start) == "{"
        {
            return None;
        }
        let token = &t.tokens[b.token];
        let binding = t
            .tree
            .get()?
            .root_node()
            .named_descendant_for_byte_range(token.start(), token.end())?;
        let declaration = binding.parent()?.parent()?;
        let branch = declaration.parent()?;
        let condition = branch.parent()?;
        let block = condition.parent()?;
        let name = t.word(b.token);
        if declaration.kind() != "local_variable_declaration"
            || declaration.named_child_count() != 2
            || t.source[declaration.start_byte()..token.start()].trim() != b.ty
            || condition.kind() != "if_statement"
            || branch.kind() != "block"
            || block.kind() != "block"
            || condition.end_byte() > t.tokens.get(at)?.start()
            || block.end_byte() <= t.tokens.get(at)?.start()
            || t.word(b.token + 1) != "="
        {
            return None;
        }
        // Widening a scope must not capture any other use of this name.
        let start = condition.start_byte();
        // The extra assignment makes the variable non-effectively final.
        // Reject both old and newly introduced lambda or class captures.
        for i in t.index(start)..t.index(block.end_byte()) {
            if i != at && t.word(i) != name {
                continue;
            }
            if i != at && i != b.token && !b.scope.contains(&i) {
                return None;
            }
            let mut node =
                block.named_descendant_for_byte_range(t.tokens[i].start(), t.tokens[i].end())?;
            while node != block {
                if matches!(node.kind(), "lambda_expression" | "class_body") {
                    return None;
                }
                node = node.parent()?;
            }
        }
        if self.classes.iter().any(|c| {
            c.flags.contains(Flags::LOCAL)
                && c.token < b.token
                && t.tokens[c.token].start() >= start
                && b.ty.contains(t.word(c.token))
        }) {
            return None;
        }
        let default = match b.ty.as_str() {
            "boolean" => "false",
            "byte" | "short" | "char" | "int" | "long" | "float" | "double" => "0",
            _ => "null",
        };
        let prefix = format!(
            "{} {name} = {default};{}{}",
            b.ty,
            t.line_ending(),
            refactor::indent(t, start)
        );
        Some(vec![
            t.edit(start..start, &prefix),
            t.edit(declaration.start_byte()..token.start(), ""),
        ])
    }
}
impl World {
    pub(super) fn edit_for(&self, f: &File, edits: Vec<Value>) -> Value {
        if self.document_changes {
            json!({"documentChanges":[{"textDocument":{"uri":f.uri,"version":f.ver},"edits":edits}]})
        } else {
            json!({"changes":{&f.uri:edits}})
        }
    }
    pub(super) fn actions(
        &self,
        search: &Search,
        f: &File,
        p: &Value,
    ) -> Result<Value, &'static str> {
        let t = &f.text;
        let region = t.region(&p["range"])?;
        let mut actions = vec![];
        if crate::sources::is_library(&f.uri) {
            return Ok(json!([]));
        }
        if requested(p, "source.organizeImports")
            && let Some(edit) = search.organize_imports(f)
        {
            actions.push(
                json!({"title":"Organize imports","kind":"source.organizeImports","edit":edit}),
            );
        }
        if f.text.lang == Lang::Java && requested(p, "refactor.extract") {
            if !region.is_empty() {
                search.extract_actions(f, p, &mut actions)
            }
            if self.resource_create
                && (!region.is_empty()
                    || t.at(region.start).is_some_and(|i| {
                        f.declared_method(i).is_some() || f.classes.iter().any(|c| c.token == i)
                    }))
                && let Ok(edit) = search.extract_interface(f, p, region.clone())
            {
                actions.push(
                    json!({"kind":"refactor.extract","title":"Extract interface","edit":edit}),
                );
            }
        }
        if f.text.lang == Lang::Java
            && region.is_empty()
            && requested(p, "refactor.inline")
            && let Some(i) = t.at(region.start)
            && (f.binding(i).is_some_and(|b| !b.parameter)
                || f.methods
                    .iter()
                    .any(|m| m.flags.contains(Flags::PRIVATE) && m.name == t.word(i)))
            && let Ok(edit) = search.inline(f, &json!({"position":p["range"]["start"]}))
        {
            actions.push(json!({"kind":"refactor.inline","title":"Inline and remove declaration","edit":edit}));
        }
        if f.text.lang == Lang::Java
            && requested(p, "refactor.rewrite")
            && let Some(action) = search.function_action(f, p, region.clone())
        {
            actions.push(action);
        }
        if f.text.lang == Lang::Java && requested(p, "source.generate") {
            search.generation_actions(f, p, &mut actions);
        }
        let single = requested(p, "quickfix");
        let all = requested(p, "source.addMissingImports");
        if !single && !all {
            return Ok(self.action_list(f, actions));
        }
        let mut words = BTreeMap::new();
        let mut import_at_cursor = single;
        if single {
            for finding in self.inspect(f) {
                if let Some(r) = t.bytes(&finding.note["range"])
                    && region.start <= r.end
                    && region.end >= r.start
                {
                    search.checkpoint()?;
                    search.inspection_actions(f, finding, &mut actions)?;
                }
            }
        }
        let mut generated = BTreeSet::new();
        let diagnostics = self.basic_diagnostics(f);
        let mut fixes = 0;
        for d in &diagnostics {
            let Some(r) = t.bytes(&d["range"]) else {
                continue;
            };
            let in_range = single && region.start <= r.end && region.end >= r.start;
            if in_range
                && f.text.lang == Lang::Java
                && let Some(message) = d["message"].as_str()
            {
                // A whole-document request must not run a compiler pass
                // for every diagnostic. Always handle a focused request.
                // Type creation is a fallback after checking legal imports.
                let missing = d["code"] == "J0100" && missing_kind(d) == Some("class");
                if fixes < 12 && (!missing || self.module(&f.uri).is_some()) {
                    // A blocked import is stronger evidence than an unrelated
                    // accessible class of the same name.
                    let before = actions.len();
                    fixes += search.compiler_fixes(f, d, &diagnostics, &mut actions, missing)?;
                    if missing && actions.len() != before {
                        import_at_cursor &= region.start < r.start || region.start > r.end;
                        continue;
                    }
                }
                let action = match d["code"].as_str() {
                    Some("J0202") if message.contains("does not override abstract method") => {
                        Some(("implement", "Implement missing methods"))
                    }
                    Some("J0300")
                        if message.contains("might not have been initialized")
                            && f.methods
                                .iter()
                                .any(|m| m.field() && m.token == t.index(r.start)) =>
                    {
                        Some(("constructor", "Generate constructor"))
                    }
                    _ => None,
                };
                if let Some((kind, title)) = action
                    && let Some(class) = f.owner(t.index(r.start))
                    && generated.insert((class.token, kind))
                    && let Ok(edit) =
                        search.generate(f, &json!({"position":d["range"]["start"],"kind":kind}))
                {
                    actions.push(
                        json!({"title":title,"kind":"quickfix","diagnostics":[d],"edit":edit}),
                    );
                    continue;
                }
            }
            if d["code"] == "J0100" && (all || in_range) {
                let mut i = t.index(r.start);
                if t.word(i) == "@" {
                    i += 1;
                }
                let name = t.word(i);
                if in_range
                    && t.word(i.wrapping_sub(1)) != "."
                    && let Some(edits) = unique(
                        f.vars
                            .iter()
                            .filter(|b| t.word(b.token) == name)
                            .filter_map(|b| f.bring_into_scope(b, i)),
                    )
                {
                    actions.push(
                        json!({"title":format!("Bring '{name}' into scope"),"kind":"quickfix",
                        "diagnostics":[d],"edit":self.edit_for(f,edits)}),
                    )
                }
                words.entry(i).or_insert(Some(d));
            } else if in_range
                && d["code"] == "J0002"
                && d["message"] == "';' expected"
                && r.is_empty()
            {
                actions.push(json!({"title":"Insert missing semicolon","kind":"quickfix","diagnostics":[d],"isPreferred":true,"edit":self.edit_for(f,vec![t.edit(r,";")])}))
            }
        }
        if import_at_cursor && let Some(i) = t.at(region.start) {
            words.entry(i).or_insert(None);
        }
        let mut seen = HashSet::new();
        let mut missing = BTreeSet::new();
        for (i, d) in words {
            let word = t.word(i);
            if !word.starts_with(char::is_uppercase)
                || t.word(i.wrapping_sub(1)) == "."
                || f.binding(i).is_some()
                || f.imports
                    .iter()
                    .any(|imp| imp.span.contains(&i) || f.import_name(imp) == word)
                || f.type_variable(i, word).is_some()
                || self.visible_type(f, i, word).is_some()
                || !seen.insert(word)
            {
                continue;
            }
            let choices = self.matching_types(f, i, word, true, t.word(i.wrapping_sub(1)) == "@");
            let span = t.tokens[i].bytes();
            let focused = single && region.start <= span.end && region.end >= span.start;
            let java_type = d.filter(|d| t.lang == Lang::Java && missing_kind(d) == Some("class"));
            let mut candidates = vec![];
            for (name, flags, _) in choices {
                let name = name.replace('$', ".");
                let item = f.type_item(self, i, &name, flags);
                let Some(edit) = item.get("additionalTextEdits").and_then(|a| a.get(0)) else {
                    continue;
                };
                let checked = if focused
                    && let Some(problem) = java_type
                    && self.ready
                    && t.errors.is_empty()
                {
                    search.checkpoint()?;
                    let Some(mut patch) = import_patch(f, edit, [word]) else {
                        continue;
                    };
                    patch.repair(f, problem);
                    if let Ok(edit) = patch.finish(search) {
                        edit
                    } else if let Some(path) = f.nested_path(self, i, &name) {
                        // Members of unnamed-package classes and private
                        // nestmates can be accessible but not importable.
                        let mut patch = refactor::Patch::default();
                        patch.repair(f, problem);
                        patch.edit(f, span.clone(), path)?;
                        let Ok(edit) = patch.finish(search) else {
                            continue;
                        };
                        candidates.push((format!("Qualify as {path}"), edit, None));
                        continue;
                    } else {
                        continue;
                    }
                } else {
                    self.edit_for(f, vec![edit.clone()])
                };
                candidates.push((format!("Import {name}"), checked, Some(name)));
            }
            if all
                && d.is_some()
                && let [(_, _, Some(name))] = candidates.as_slice()
            {
                missing.insert(name.clone());
            }
            if focused {
                if candidates.is_empty()
                    && fixes < 12
                    && let Some(d) = java_type
                {
                    fixes += search.compiler_fixes(f, d, &diagnostics, &mut actions, false)?;
                }
                let preferred = candidates.len() == 1;
                for (title, edit, _) in candidates {
                    let mut action = json!({"title":title,"kind":"quickfix","isPreferred":preferred,"edit":edit});
                    if let Some(d) = d {
                        action["diagnostics"] = json!([d]);
                    }
                    actions.push(action);
                }
            }
        }
        let missing = missing.iter().map(String::as_str).collect::<Vec<_>>();
        if let Some(edit) = f.missing_imports(&missing) {
            let checked = if t.lang == Lang::Java && self.ready && t.errors.is_empty() {
                import_patch(f, &edit, missing.iter().map(|n| simple(n)))
                    .and_then(|patch| patch.finish(search).ok())
            } else {
                Some(self.edit_for(f, vec![edit]))
            };
            if let Some(edit) = checked {
                actions.push(json!({"title":"Add unambiguous imports","kind":"source.addMissingImports","edit":edit}))
            }
        }
        Ok(self.action_list(f, actions))
    }

    fn action_list(&self, f: &File, mut actions: Vec<Value>) -> Value {
        // A client that owns its own transactional preview must receive
        // the command alone, otherwise it will apply the edit before asking.
        if self.preview_workspace_edits
            && let Some(version) = f.ver
        {
            for action in &mut actions {
                if action["edit"]["documentChanges"]
                    .as_array()
                    .is_some_and(|docs| {
                        action["kind"] == "refactor.rewrite"
                            || docs.iter().any(|d| {
                                d["textDocument"]["uri"] != f.uri
                                    || d["edits"].as_array().is_some_and(|items| items.len() > 1)
                            })
                    })
                {
                    let edit = action.as_object_mut().unwrap().remove("edit").unwrap();
                    action["command"] = json!({"command":"javaLsp.previewWorkspaceEdit","title":action["title"],
                        "arguments":[edit,{"uri":f.uri,"version":version}]});
                }
            }
        }
        Value::Array(actions)
    }
}

impl Search<'_> {
    fn inspection_actions(
        &self,
        f: &File,
        finding: inspections::Finding,
        actions: &mut Vec<Value>,
    ) -> Result<(), &'static str> {
        let t = &f.text;
        let note = finding.note;
        let command = |title: &str, command: &str, args: Value| {
            json!({"title":title,"kind":"quickfix","diagnostics":[note],
            "command":{"command":command,"title":title,"arguments":args}})
        };
        if self.w.show_document
            && let Some(location) = note["relatedInformation"][0]
                .as_object()
                .and_then(|v| v.get("location"))
            && let Some(src) = location["uri"].as_str().and_then(|u| self.w.files.get(u))
        {
            actions.push(command(
                "Find cause",
                "javaLsp.showCause",
                json!([src.uri, src.ver, location["range"]]),
            ));
        }
        if let Some(ty) = finding.size_type {
            actions.push(command(
                &format!("Ignore size() checks on {ty} for this session"),
                "javaLsp.ignoreSizeType",
                json!([ty]),
            ));
        }
        let (title, span, patch) = match finding.fix {
            Some(inspections::Fix::Text(title, span, change)) => {
                let mut patch = refactor::Patch::default();
                patch.edit(f, span.clone(), change)?;
                if matches!(
                    note["code"].as_str(),
                    Some("UnnecessaryBoxing" | "UnnecessaryUnboxing")
                ) {
                    inspections::boxing::check(&mut patch, f, span.clone());
                }
                (title, Some(span), patch)
            }
            Some(inspections::Fix::Enhanced(loop_)) => {
                let Some(patch) = loop_.patch(f) else {
                    return Ok(());
                };
                ("Replace with enhanced for loop", None, patch)
            }
            Some(inspections::Fix::Serial(token)) => {
                let Some(patch) = inspections::serial::patch(self.w, f, token) else {
                    return Ok(());
                };
                ("Annotate with @Serial", None, patch)
            }
            Some(inspections::Fix::Pattern(pattern)) => {
                let Some(patch) = pattern.patch(f) else {
                    return Ok(());
                };
                ("Replace cast with pattern variable", None, patch)
            }
            None => return Ok(()),
        };
        let Ok(edit) = patch.finish(self) else {
            return Ok(());
        };
        actions.push(json!({"title":title,"kind":"quickfix","diagnostics":[note],"isPreferred":true,"edit":edit}));
        let Some(span) = span else { return Ok(()) };
        if !finding.null_guard && note["code"] != "StringEquality" {
            return Ok(());
        }
        let Some(n) = t.tree.get().and_then(|tree| {
            tree.root_node()
                .named_descendant_for_byte_range(span.start, span.end)
        }) else {
            return Ok(());
        };
        let mut more = |title: &str, span: std::ops::Range<usize>, change: String| {
            let mut patch = refactor::Patch::default();
            patch.edit(f, span, change)?;
            if let Ok(edit) = patch.finish(self) {
                actions.push(
                    json!({"title":title,"kind":"quickfix","diagnostics":[note],"edit":edit}),
                );
            }
            self.checkpoint()
        };
        if note["code"] == "StringEquality"
            && let (Some(a), Some(b)) = (
                n.child_by_field_name("left"),
                n.child_by_field_name("right"),
            )
        {
            let neg = if t.word(t.index(a.end_byte())) == "!=" {
                "!"
            } else {
                ""
            };
            return more(
                "Use equals() for a non-null receiver",
                span,
                format!(
                    "{neg}({}).equals({})",
                    &t.source[a.byte_range()],
                    &t.source[b.byte_range()]
                ),
            );
        }
        if !finding.null_guard {
            return Ok(());
        }
        let Ok(stmt) = refactor::before(f, n) else {
            return Ok(());
        };
        if !matches!(stmt.kind(), "return_statement" | "expression_statement")
            || t.comments
                .iter()
                .any(|c| stmt.byte_range().contains(&c.start()))
        {
            return Ok(());
        }
        let indent = refactor::indent(t, stmt.start_byte());
        let nl = t.line_ending();
        let sep = format!("{nl}{indent}");
        let mut prelude = String::new();
        let value = if n.kind() == "identifier" && f.binding(t.index(span.start)).is_some() {
            &t.source[span.clone()]
        } else {
            let Some(ty) = self.w.java(f).and_then(|v| v.selection(span.clone())) else {
                return Ok(());
            };
            if t.source.contains("checkedValue") {
                return Ok(());
            }
            prelude = format!(
                "final {ty} checkedValue = {};{sep}",
                &t.source[span.clone()]
            );
            "checkedValue"
        };
        let rewrite = |range: std::ops::Range<usize>| {
            format!(
                "{}{}{}",
                &t.source[range.start..span.start],
                value,
                &t.source[span.end..range.end]
            )
        };
        let statement = rewrite(stmt.byte_range());
        more(
            "Assert that the value is non-null",
            stmt.byte_range(),
            format!("{prelude}assert {value} != null;{sep}{statement}"),
        )?;
        let mut tail = String::new();
        if stmt.kind() == "return_statement" {
            let Some(m) = f.enclosing(t.index(span.start)) else {
                return Ok(());
            };
            let fallback = match m.result.as_str() {
                "boolean" => "false",
                "byte" | "short" | "char" | "int" | "long" | "float" | "double" => "0",
                _ if m.flags.contains(Flags::NOT_NULL) => return Ok(()),
                "String" | "java.lang.String" => "\"\"",
                _ => "null",
            };
            let Some(expr) = stmt.named_child(0) else {
                return Ok(());
            };
            let returned = rewrite(expr.byte_range());
            more(
                "Return a default value with a conditional expression",
                stmt.byte_range(),
                format!("{prelude}return {value} != null ? {returned} : {fallback};"),
            )?;
            tail = format!("{sep}return {fallback};");
        }
        let unit = if indent.contains('\t') { "\t" } else { "    " };
        more(
            "Surround with a non-null check",
            stmt.byte_range(),
            format!("{prelude}if ({value} != null) {{{sep}{unit}{statement}{sep}}}{tail}"),
        )
    }
}
