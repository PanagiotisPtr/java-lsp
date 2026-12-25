//! Ownership of resources created on the current control path.
use super::*;

pub(super) fn link(aliases: &mut BTreeMap<usize, usize>, from: usize, to: usize) {
    for id in aliases.values_mut() {
        if *id == from {
            *id = to
        }
    }
    aliases.insert(from, to);
}

pub(super) fn factory(item: Option<&Member<'_>>) -> bool {
    let Some(item) = item else { return false };
    let m = &item.m;
    matches!(
        (m.owner.as_str(), m.name.as_str()),
        (
            "java.nio.file.Files",
            "list"
                | "lines"
                | "walk"
                | "find"
                | "newBufferedReader"
                | "newBufferedWriter"
                | "newInputStream"
                | "newOutputStream"
                | "newDirectoryStream"
                | "newByteChannel"
        ) | ("java.sql.DriverManager", "getConnection")
            | ("java.nio.file.FileSystems", "newFileSystem")
            | (
                "java.lang.Class" | "java.lang.ClassLoader" | "java.lang.Module",
                "getResourceAsStream"
            )
            | ("java.lang.ClassLoader", "getSystemResourceAsStream")
    ) || m.flags.contains(Flags::MUST_CLOSE)
        || item.source.is_some_and(|f| {
            f.annotated(
                m.span.start..m.token,
                "com.google.errorprone.annotations.MustBeClosed",
            )
            .is_some()
        })
}

pub(super) fn transfers(
    w: &World,
    item: &Member<'_>,
    index: usize,
    args: &[(Node<'_>, State)],
    budget: &mut u8,
) -> bool {
    let m = &item.m;
    if m.owner.starts_with("java.util.")
        && matches!(
            m.name.as_str(),
            "add" | "put" | "offer" | "push" | "set" | "addFirst" | "addLast" | "putIfAbsent"
        )
    {
        return true;
    }
    let Some(param) = m.params.get(index) else {
        return false;
    };
    if param.will_close {
        return true;
    }
    let Some(f) = item.source else { return false };
    let from = if index == 0 {
        m.token + 1
    } else {
        m.params[index - 1].token + 1
    };
    if f.annotated(from..param.token, "javax.annotation.WillClose")
        .is_some()
    {
        return true;
    }
    consumes(w, f, m, param.token, args, budget).is_some()
}

// Prove that a non-null input is closed on normal exit. Only follow
// unconditional statements, with a shared budget for delegation chains.
fn consumes(
    w: &World,
    f: &File,
    m: &Method,
    param: usize,
    args: &[(Node<'_>, State)],
    budget: &mut u8,
) -> Option<()> {
    *budget = budget.checked_sub(1)?;
    if m.body.len() > 512 || f.text.lang != Lang::Java {
        return None;
    }
    let t = &f.text;
    let is_arg = |i| f.binding(i).is_some_and(|b| b.token == param);
    let mut i = m.body.start + 1;
    let mut end = m.body.end.checked_sub(1)?;
    while i < end {
        match t.word(i) {
            "if" if is_arg(i + 2)
                && t.word(i + 3) == "=="
                && t.word(i + 4) == "null"
                && t.word(i + 5) == ")"
                && t.word(i + 6) == "{"
                && matches!(t.word(i + 7), "return" | "throw") =>
            {
                i = f.pair(i + 6)? + 1;
                continue;
            }
            "if" if t.word(i + 3) == ")" && t.word(i + 4) == "{" => {
                let key = f.binding(i + 2)?.token;
                let arg = m.params.iter().position(|p| p.token == key)?;
                if args.get(arg)?.1.constant != Some(true)
                    || (m.body.start..i).any(|j| {
                        t.word(j + 1) == "=" && f.binding(j).is_some_and(|b| b.token == key)
                    })
                {
                    return None;
                }
                end = f.pair(i + 4)?;
                i += 5;
                continue;
            }
            "try" => {
                let mut block = i + 1;
                if t.word(block) == "(" {
                    let close = f.pair(block)?;
                    for j in block + 1..close {
                        if is_arg(j)
                            && matches!(t.word(j - 1), "(" | ";")
                            && matches!(t.word(j + 1), ";" | ")")
                        {
                            return Some(());
                        }
                    }
                    block = close + 1;
                }
                let mut after = f.pair(block)? + 1;
                while t.word(after) == "catch" {
                    after = f.pair(f.pair(after + 1)? + 1)? + 1;
                }
                if t.word(after) == "finally" {
                    block = after + 1
                }
                i = block + 1;
                end = f.pair(block)?;
                continue;
            }
            "if" | "switch" | "throw" | "while" | "for" | "do" | "synchronized" => return None,
            _ => (),
        }
        let returning = t.word(i) == "return";
        i += usize::from(returning);
        if is_arg(i)
            && [".", "close", "(", ")", ";"]
                .iter()
                .enumerate()
                .all(|(j, s)| t.word(i + 1 + j) == *s)
        {
            return Some(());
        }
        // Only a call that forms the whole statement can consume a
        // parameter. A nested call could be short-circuited or conditional.
        if t.word(i + 1) == "(" && t.word(f.pair(i + 1)? + 1) == ";" {
            for (index, r) in f.arguments(i + 1, false)?.iter().enumerate() {
                if r.len() == 1
                    && is_arg(r.start)
                    && let Some(target) = Resolver::outline(w, f)
                        .at(i)
                        .filter(|e| e.precise)
                        .and_then(|e| e.member)
                    && transfers(w, &target, index, &[], budget)
                {
                    return Some(());
                }
            }
        }
        if returning {
            return None;
        }
        while i < end && t.word(i) != ";" {
            if matches!(t.word(i), "{" | "->" | ":") || is_arg(i) && t.word(i + 1) == "=" {
                return None;
            }
            if matches!(t.word(i), "(" | "[") {
                i = f.pair(i)?
            }
            i += 1;
        }
        i += 1;
    }
    None
}

impl<'a> Inspect<'a> {
    pub(super) fn acquire(
        &mut self,
        n: Node<'a>,
        name: Node<'a>,
        values: &[(Node<'a>, State)],
        env: &mut Flow,
        result: &mut State,
        factory: bool,
    ) {
        if result.null == Null::Unknown {
            result.null = Null::No;
        }
        let key = self.at(name);
        let mut wrapped = None;
        if !factory {
            let ty = self.ty(n);
            if self
                .r
                .w
                .supertype(self.r.f, &ty, "java.lang.AutoCloseable")
                .is_none()
            {
                return;
            }
            // A wrapper around an in-memory stream has no external handle.
            // Suppress edits that would close shared System streams too.
            let name = types::base(&ty);
            if matches!(
                name,
                "java.io.ByteArrayInputStream"
                    | "java.io.ByteArrayOutputStream"
                    | "java.io.StringWriter"
                    | "java.io.StringReader"
                    | "java.io.CharArrayReader"
                    | "java.io.CharArrayWriter"
            ) || values.first().is_some_and(|(_, v)| v.borrowed)
                && (name.starts_with("java.io.")
                    || name == "java.util.Scanner"
                    || [
                        "java.io.ObjectInputStream",
                        "java.io.ObjectOutputStream",
                        "java.io.FilterInputStream",
                        "java.io.FilterOutputStream",
                    ]
                    .iter()
                    .any(|base| self.r.w.supertype(self.r.f, &ty, base).is_some()))
            {
                result.borrowed = true;
                return;
            }
            // The wrapper and its input refer to the same external handle.
            if name.starts_with("java.io.") || name == "java.util.Scanner" {
                wrapped = values.first().and_then(|(_, v)| v.owned);
            }
        }
        for (_, v) in values {
            env.release(*v);
        }
        if let Some(input) = wrapped {
            link(&mut env.alternatives, input, key);
        }
        env.open.insert(key);
        result.owned = Some(key);
        self.resources.insert(key, (name, n));
    }
    pub(super) fn protect(&mut self, n: Node<'a>, env: &mut Flow) {
        // An earlier return bypasses this entire try, including its finally.
        let mut escaped = std::mem::take(&mut env.exits);
        let mut before = env.clone();
        let mut cleanup = None;
        for child in n.named_children(&mut n.walk()) {
            match child.kind() {
                "resource_specification" => {
                    self.eval(child, env);
                    before = env.clone();
                }
                "catch_clause" => {
                    let mut handler = before.clone();
                    self.eval(child, &mut handler);
                    env.merge(handler, &mut self.ids);
                }
                "finally_clause" => cleanup = Some(child),
                _ => {
                    self.eval(child, env);
                }
            }
        }
        if let Some(body) = cleanup {
            // An exception can reach finally before a resource or its
            // cleanup flag has been assigned, even when the catch rethrows.
            env.paths.join(before.paths);
            for (key, value) in &mut env.vars {
                if let Some(prior) = before.vars.get(key)
                    && (value.owned.is_some() && prior.null == Null::Yes
                        || value.constant != prior.constant)
                {
                    *value = value.join(*prior);
                }
            }
            let done = std::mem::take(&mut env.done);
            let mut exits = std::mem::take(&mut env.exits);
            let prior = std::mem::take(&mut env.open);
            env.open.extend(prior.iter());
            env.open.extend(exits.iter());
            self.eval(body, env);
            exits.retain(|key| env.open.contains(key));
            for key in &exits {
                if !prior.contains(key) {
                    env.open.remove(key);
                }
            }
            env.exits.append(&mut exits);
            env.done |= done;
        }
        env.exits.append(&mut escaped);
    }

    pub(super) fn leaks(&mut self, env: Flow) {
        for key in env.exits.union(&env.open) {
            if let Some((name, n)) = self.resources.remove(key) {
                self.warn(
                    name.byte_range(),
                    "AutoCloseableResource",
                    "Resource is not closed on every path",
                    self.wrap(n),
                );
            }
        }
    }

    fn wrap(&self, n: Node<'_>) -> Option<Fix> {
        let var = n.parent()?;
        let t = &self.r.f.text;
        if var.kind() == "method_invocation" && var.child_by_field_name("object") == Some(n) {
            // A stream pipeline can be closed after a terminal operation.
            // Never put a lazy iterator or returned stream inside this scope.
            let stmt = refactor::before(self.r.f, n).ok()?;
            if !matches!(stmt.kind(), "return_statement" | "expression_statement") {
                return None;
            }
            let tail = first(stmt)?;
            let method = tail.child_by_field_name("name")?;
            if !matches!(
                self.src(method),
                "count"
                    | "toList"
                    | "toArray"
                    | "forEach"
                    | "forEachOrdered"
                    | "anyMatch"
                    | "allMatch"
                    | "noneMatch"
                    | "findFirst"
                    | "findAny"
            ) || !self.ty(n).starts_with("java.util.stream.")
            {
                return None;
            }
            let name = ["stream", "resource", "openedStream"]
                .into_iter()
                .find(|s| !(0..t.tokens.len()).any(|i| t.word(i) == *s))?;
            let ty = if self.r.w.libraries(self.r.f).release >= 10 {
                "var".to_owned()
            } else {
                self.ty(n)
            };
            let indent = refactor::indent(t, stmt.start_byte());
            let unit = if indent.contains('\t') { "\t" } else { "    " };
            let nl = t.line_ending();
            let text = format!(
                "try ({ty} {name} = {}) {{{nl}{indent}{unit}{}{name}{}{nl}{indent}}}",
                self.src(n),
                &t.source[stmt.start_byte()..n.start_byte()],
                &t.source[n.end_byte()..stmt.end_byte()]
            );
            return self.fix(stmt.byte_range(), "Surround with try-with-resources", &text);
        }
        let decl = var.parent()?;
        let body = decl.parent()?;
        if var.kind() != "variable_declarator"
            || decl.kind() != "local_variable_declaration"
            || body.kind() != "block"
            || decl
                .named_children(&mut decl.walk())
                .filter(|n| n.kind() == "variable_declarator")
                .count()
                != 1
        {
            return None;
        }
        let key = self.at(var.child_by_field_name("name")?);
        if (t.index(decl.end_byte())..t.index(body.end_byte()))
            .any(|i| t.word(i + 1) == "=" && self.r.f.binding(i).is_some_and(|v| v.token == key))
        {
            return None;
        }
        let indent = &t.source[t.line_start(t.row(decl.start_byte()))..decl.start_byte()];
        let rest = &t.source[decl.end_byte()..body.end_byte().checked_sub(1)?];
        if !indent.trim().is_empty() || rest.contains("\"\"\"") || !rest.contains('\n') {
            return None;
        }
        let nl = t.line_ending();
        let unit = if indent.contains('\t') { "\t" } else { "    " };
        let mut replacement = format!("try ({}) {{", self.src(decl).strip_suffix(';')?);
        for (i, line) in rest.trim_end().lines().enumerate() {
            if i > 0 {
                replacement.push_str(nl);
                if !line.is_empty() {
                    replacement.push_str(unit)
                }
            }
            replacement.push_str(line);
        }
        replacement.push_str(&format!("{nl}{indent}}}"));
        let end = decl.end_byte() + rest.trim_end().len();
        Some(Fix::Text(
            "Surround with try-with-resources",
            decl.start_byte()..end,
            replacement,
        ))
    }
}
