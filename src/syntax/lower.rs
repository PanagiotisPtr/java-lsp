//! Lower the three concrete grammars into a small, language-aware outline.
//! The iterative cursor avoids recursion on malformed or deeply nested input.
use super::*;
use tree_sitter::Node;

fn child<'t>(n: Node<'t>, kind: &str) -> Option<Node<'t>> {
    n.named_children(&mut n.walk()).find(|c| c.kind() == kind)
}
fn name(n: Node<'_>) -> Option<Node<'_>> {
    n.child_by_field_name("name")
        .or_else(|| child(n, "identifier"))
}
fn is_type(n: Node<'_>) -> bool {
    n.kind().ends_with("_type")
        || n.kind().ends_with("type_identifier")
        || matches!(n.kind(), "wildcard" | "type_parameter")
}
fn type_node(n: Node<'_>) -> Option<Node<'_>> {
    n.child_by_field_name("type")
        .or_else(|| n.named_children(&mut n.walk()).find(|c| is_type(*c)))
}

impl File {
    fn token(&self, n: Node<'_>) -> usize {
        self.text.index(n.start_byte())
    }
    pub(super) fn span(&self, n: Node<'_>) -> Range<usize> {
        self.token(n)..self.text.index(n.end_byte())
    }
    // Kotlin's grammar may parse one or more annotation lines as
    // siblings of the declaration, particularly after a function body.
    fn declaration_span(&self, n: Node<'_>) -> Range<usize> {
        let mut r = self.span(n);
        if self.text.lang == Lang::Kotlin {
            let t = &self.text;
            while let Some(mut i) = r.start.checked_sub(1) {
                if t.word(i) == ")" {
                    let Some(name) = self.pair(i).and_then(|j| j.checked_sub(1)) else {
                        break;
                    };
                    i = name;
                }
                while i >= 2 && t.word(i - 1) == "." {
                    i -= 2
                }
                if i == 0 || t.word(i - 1) != "@" || t.word(i) == "file" {
                    break;
                }
                r.start = i - 1;
            }
        }
        r
    }
    fn raw(&self, n: Node<'_>) -> &str {
        &self.text.source[n.byte_range()]
    }
    pub(super) fn ty(&self, n: Option<Node<'_>>) -> String {
        let Some(n) = n else { return "?".into() };
        let raw = self.raw(n).trim();
        if self.text.lang == Lang::Scala
            && (n.kind() == "infix_type"
                || raw.contains("<:<")
                || raw.contains("=:=")
                || raw.contains("=>>")
                || raw.contains("})#"))
        {
            return self.scala_type(n, 0);
        }
        if !raw.contains('/') {
            return raw.into();
        }
        // Operators and brackets in comments cannot take part in the type.
        let mut bytes = n.byte_range();
        let comments = &self.text.comments;
        let first = comments.partition_point(|c| c.end() <= bytes.start);
        let mut text = String::new();
        for c in &comments[first..] {
            if c.start() >= bytes.end {
                break;
            }
            if c.start() >= bytes.start && c.end() <= bytes.end {
                text.push_str(&self.text.source[bytes.start..c.start()]);
                text.push(' ');
                bytes.start = c.end();
            }
        }
        text.push_str(&self.text.source[bytes]);
        text.trim().into()
    }
    // A <:< F[B] is an application of a type constructor. Lower the
    // parsed tree before '<' can be mistaken for a JVM generic delimiter.
    fn scala_type(&self, n: Node<'_>, depth: u8) -> String {
        if depth >= 32 {
            return "?".into();
        }
        let lower = |node| self.scala_type(node, depth + 1);
        // Scala 2 encodes a type lambda as a projection out of a
        // structural type. Preserve the same binders as Scala 3's =>>.
        if n.kind() == "projected_type"
            && let Some(item) = n
                .child_by_field_name("type")
                .and_then(|t| child(t, "structural_type"))
                .and_then(|t| child(t, "type_definition"))
            && let Some(key) = name(item)
            && let Some(selector) = n.child_by_field_name("selector")
            && self.raw(selector) == self.raw(key)
            && let Some(params) = item.child_by_field_name("type_parameters")
            && let Some(body) = item.child_by_field_name("type")
        {
            return format!("{} =>> {}", self.raw(params), lower(body));
        }
        if n.kind() == "type_lambda"
            && let Some(body) = n.child_by_field_name("return_type")
        {
            return format!(
                "{} =>> {}",
                self.raw(n)
                    .split_once("=>>")
                    .map_or("[]", |(p, _)| p.trim()),
                lower(body)
            );
        }
        if n.kind() == "infix_type"
            && let Some(op) = n.child_by_field_name("operator")
            && !matches!(self.raw(op), "|" | "&" | "with")
            && let Some(a) = n.child_by_field_name("left")
            && let Some(b) = n.child_by_field_name("right")
        {
            let name = self.raw(op);
            let name = scala::encode(name).unwrap_or_else(|| name.into());
            return format!("{name}[{}, {}]", lower(a), lower(b));
        }
        let raw = self.raw(n);
        if n.named_child_count() == 0 {
            return if n.kind() == "type_identifier" {
                scala::encode(raw).unwrap_or_else(|| raw.into())
            } else if n.kind().contains("comment") {
                " ".into()
            } else {
                raw.into()
            };
        }
        let mut start = n.start_byte();
        let mut text = String::new();
        for c in n.named_children(&mut n.walk()) {
            text.push_str(&self.text.source[start..c.start_byte()]);
            text.push_str(&lower(c));
            start = c.end_byte();
        }
        text.push_str(&self.text.source[start..n.end_byte()]);
        text
    }
    pub(super) fn flags(&self, header: Range<usize>) -> Flags {
        let mut flags = Flags::empty();
        for i in header {
            flags |= match self.text.word(i) {
                "public" => Flags::PUBLIC,
                "private" | "protected"
                    if self.text.lang == Lang::Scala
                        && self.text.word(i + 1) == "["
                        && self.text.word(i + 2) != "this" =>
                {
                    if self.text.word(i) == "protected" {
                        Flags::PROTECTED | Flags::QUALIFIED
                    } else {
                        Flags::QUALIFIED
                    }
                }
                "private" => Flags::PRIVATE,
                "protected" => Flags::PROTECTED,
                "internal"
                    if self.text.lang == Lang::Kotlin
                        && self.text.word(i.wrapping_sub(1)) != "." =>
                {
                    Flags::INTERNAL
                }
                "expect" if self.text.lang == Lang::Kotlin => Flags::EXPECT,
                "actual" if self.text.lang == Lang::Kotlin => Flags::ACTUAL,
                "static" | "const" => Flags::STATIC,
                "final" | "val" => Flags::FINAL,
                "volatile" if self.text.lang == Lang::Java => Flags::VOLATILE,
                "abstract" => Flags::ABSTRACT,
                "open" if self.text.lang == Lang::Kotlin => Flags::UNSTABLE_PROPERTY,
                "enum" => Flags::ENUM,
                "fun" if self.text.lang == Lang::Kotlin && self.text.word(i + 1) == "interface" => {
                    Flags::FUN_INTERFACE
                }
                "interface" | "trait" => Flags::INTERFACE | Flags::ABSTRACT,
                "sealed" => Flags::SEALED,
                "case" | "data" => Flags::DATA,
                "implicit" | "given" => Flags::IMPLICIT,
                "default" => Flags::DEFAULT,
                "override" | "Override" => Flags::OVERRIDE,
                "infix" => Flags::INFIX,
                "operator" if self.text.lang == Lang::Kotlin => Flags::OPERATOR,
                "Deprecated" | "deprecated" => Flags::DEPRECATED,
                "LowPriorityInOverloadResolution" if self.text.lang == Lang::Kotlin => {
                    Flags::LOW_PRIORITY
                }
                "HIDDEN"
                    if self.text.lang == Lang::Kotlin
                        && self.text.word(i.wrapping_sub(2)) == "DeprecationLevel" =>
                {
                    Flags::KOTLIN_HIDDEN
                }
                "hiddenSince"
                    if self.text.lang == Lang::Kotlin
                        && self.text.word(i + 1) == "="
                        && self.text.word(i + 2).trim_matches('"').starts_with("1.") =>
                {
                    Flags::KOTLIN_HIDDEN
                }
                "Nullable" | "CheckForNull"
                    if matches!(self.text.word(i.wrapping_sub(1)), "@" | ".") =>
                {
                    Flags::NULLABLE
                }
                "NotNull" | "Nonnull" | "NonNull"
                    if matches!(self.text.word(i.wrapping_sub(1)), "@" | ".") =>
                {
                    Flags::NOT_NULL
                }
                "annotation" if self.text.word(i + 1) == "class" => Flags::ANNOTATION,
                _ => Flags::empty(),
            };
        }
        if !flags.intersects(Flags::ACCESS) && self.text.lang != Lang::Java {
            flags |= Flags::PUBLIC
        }
        flags
    }

    fn types(&self, n: Node<'_>) -> Vec<TypeParam> {
        let Some(list) = child(n, "type_parameters") else {
            return vec![];
        };
        let mut params = Vec::<TypeParam>::new();
        for param in list.named_children(&mut list.walk()) {
            match param.kind() {
                "upper_bound" | "lower_bound" => {
                    if let Some(p) = params.last_mut() {
                        let ty = self.ty(type_node(param));
                        if param.kind() == "upper_bound" {
                            p.bounds.push(ty)
                        } else {
                            p.lower = Some(ty)
                        }
                    }
                    continue;
                }
                "context_bound" | "view_bound" | "type_parameters" | "annotation" => continue,
                _ => (),
            }
            let ident = match param.kind() {
                "identifier" | "type_identifier" => param,
                _ => {
                    let Some(id) = name(param).or_else(|| child(param, "type_identifier")) else {
                        continue;
                    };
                    id
                }
            };
            let mut bounds = vec![];
            if let Some(bound) = child(param, "type_bound") {
                bounds.extend(
                    bound
                        .named_children(&mut bound.walk())
                        .filter(|c| is_type(*c))
                        .map(|c| self.ty(Some(c))),
                );
            } else if let Some(bound) = child(param, "non_nullable_type") {
                bounds.extend(
                    bound
                        .named_children(&mut bound.walk())
                        .filter(|n| is_type(*n))
                        .map(|n| self.ty(Some(n))),
                );
            } else if let Some(bound) = child(param, "upper_bound")
                .and_then(type_node)
                .or_else(|| child(param, "user_type"))
                .or_else(|| child(param, "nullable_type"))
            {
                bounds.push(self.ty(Some(bound)));
            }
            let variance = match self.text.word(self.token(ident).wrapping_sub(1)) {
                "+" | "out" => 1,
                "-" | "in" => -1,
                _ => 0,
            };
            params.push(TypeParam {
                token: self.token(ident),
                name: self.raw(ident).into(),
                lower: child(param, "lower_bound")
                    .and_then(type_node)
                    .map(|p| self.ty(Some(p))),
                bounds,
                variance,
            })
        }
        if let Some(constraints) = child(n, "type_constraints") {
            for clause in constraints.named_children(&mut constraints.walk()) {
                if let Some(name) = name(clause)
                    && let Some(bound) = type_node(clause)
                    && let Some(param) = params.iter_mut().find(|p| p.name == self.raw(name))
                {
                    param.bounds.push(self.ty(Some(bound)));
                }
            }
        }
        params
    }

    fn bases(&self, n: Node<'_>) -> Vec<String> {
        let mut bases = vec![];
        for clause in n.named_children(&mut n.walk()) {
            if !matches!(
                clause.kind(),
                "superclass"
                    | "super_interfaces"
                    | "extends_interfaces"
                    | "extends_clause"
                    | "delegation_specifiers"
            ) {
                continue;
            }
            let list = child(clause, "type_list").unwrap_or(clause);
            for item in list.named_children(&mut list.walk()) {
                let t = if item.kind() == "delegation_specifier" {
                    type_node(child(item, "constructor_invocation").unwrap_or(item))
                } else {
                    is_type(item).then_some(item)
                };
                if let Some(ty) = t {
                    bases.push(self.ty(Some(ty)))
                }
            }
        }
        bases
    }

    fn anonymous_bases(&self, n: Node<'_>, body: usize) -> (Vec<String>, Option<usize>) {
        let mut bases = vec![];
        let mut call = None;
        let list = child(n, "compound_type").unwrap_or(n);
        for item in list.named_children(&mut list.walk()) {
            let ty = if item.kind() == "applied_constructor_type" {
                call = child(item, "arguments");
                type_node(item)
            } else if item.kind() == "arguments" {
                call = Some(item);
                None
            } else {
                is_type(item).then_some(item)
            };
            if let Some(t) = ty {
                bases.push(self.ty(Some(t)));
            }
        }
        let close = call
            .map(|c| self.span(c).end)
            .filter(|&j| j > 0 && j <= body);
        (bases, close.map(|j| j - 1))
    }

    fn class(&mut self, n: Node<'_>, ancestors: &[Node<'_>]) -> Option<()> {
        let span = self.declaration_span(n);
        let companion = n.kind() == "companion_object";
        let anon = matches!(n.kind(), "class_body" | "template_body");
        let token = if companion || anon {
            span.start
        } else {
            self.token(name(n)?)
        };
        let word = self.text.name(token);
        if word.is_empty() {
            return None;
        }
        let mut flags = self.flags(span.start..token);
        let parent = self.owner(token);
        if self.text.lang == Lang::Kotlin
            && let Some(c) = parent
        {
            // Nested expect/actual companions often omit the modifier.
            flags |= c.flags & (Flags::EXPECT | Flags::ACTUAL);
        }
        if anon
            || ancestors.last().is_some_and(|p| {
                matches!(
                    p.kind(),
                    "block" | "constructor_body" | "indented_block" | "case_clause"
                )
            })
        {
            flags |= Flags::LOCAL
        } else if parent.is_some_and(|c| c.flags.contains(Flags::INTERFACE)) {
            flags |= Flags::PUBLIC | Flags::STATIC
        }
        flags |= match n.kind() {
            "record_declaration" => Flags::RECORD | Flags::FINAL,
            "object_declaration" | "object_definition" => Flags::OBJECT,
            "package_object" => Flags::OBJECT | Flags::FACADE,
            "companion_object" => Flags::OBJECT | Flags::COMPANION,
            "annotation_type_declaration" => Flags::INTERFACE | Flags::ANNOTATION,
            _ => Flags::empty(),
        };
        let local = if companion {
            name(n)
                .map_or("Companion", |id| self.text.name(self.token(id)))
                .to_owned()
        } else if n.kind() == "package_object" {
            format!("{word}.package")
        } else if anon {
            // Equal token offsets in two source files still name different classes.
            format!("$anonymous{:x}", crate::cache::hash((&self.uri, token)))
        } else if self.text.lang == Lang::Scala {
            scala::encode(word).unwrap_or_else(|| word.into())
        } else {
            word.to_owned()
        };
        let body = if anon {
            span.clone()
        } else {
            n.child_by_field_name("body")
                .or_else(|| child(n, "class_body"))
                .or_else(|| child(n, "enum_class_body"))
                .map_or(span.end..span.end, |b| self.span(b))
        };
        let (parents, call) = if anon && self.text.lang == Lang::Scala {
            self.anonymous_bases(*ancestors.last()?, token)
        } else if anon && self.text.lang == Lang::Java {
            (
                vec![self.ty(ancestors.last().copied().and_then(type_node))],
                None,
            )
        } else {
            (self.bases(if anon { *ancestors.last()? } else { n }), None)
        };
        let mut types = self.types(n);
        let mut inner = None;
        if let Some(outer) = parent
            && (self.text.lang == Lang::Kotlin
                && (span.start..token).any(|i| self.text.word(i) == "inner")
                || self.text.lang == Lang::Scala
                    && !outer.flags.contains(Flags::OBJECT)
                    && !flags.contains(Flags::LOCAL)
                    && !anon)
        {
            inner = Some(types.len());
            for p in &outer.types {
                if !types.iter().any(|q| q.name == p.name) {
                    types.push(p.clone());
                }
            }
        }
        let owner = parent.map_or_else(|| self.package_at(token), |c| c.name.as_str());
        // Local classes are not members. Keep a distinct key for each
        // block, shared by a Scala class and its companion. A Java name
        // becomes visible only from its own declaration onward.
        let full = if self.text.lang != Lang::Kotlin && flags.contains(Flags::LOCAL) && !anon {
            let mut scope = self.span(*ancestors.last()?);
            let name = qualified(owner, &format!("$local{}.{local}", scope.start));
            if self.text.lang == Lang::Java {
                scope.start = span.start;
            }
            self.local_classes.push((self.classes.len(), scope));
            name
        } else {
            qualified(owner, &local)
        };
        if let Some(close) = call {
            self.scala.anon_calls.push((token, close));
        }
        self.classes.push(Class {
            name: full.clone(),
            token,
            span: span.clone(),
            body: body.clone(),
            flags,
            parents,
            types,
            inner,
        });
        if !anon
            && !flags.intersects(Flags::INTERFACE | Flags::OBJECT)
            && (self.text.lang != Lang::Java || flags.contains(Flags::RECORD))
        {
            let primary = child(n, "primary_constructor");
            // A class that declares only secondary constructors has no
            // implicit no-arg constructor, even if they all have parameters.
            if primary.is_none()
                && self.text.lang == Lang::Kotlin
                && child(n, "class_body")
                    .and_then(|b| child(b, "secondary_constructor"))
                    .is_some()
            {
                return Some(());
            }
            let access = primary.map_or(flags, |p| {
                let r = self.span(p);
                let end = r
                    .clone()
                    .find(|&j| self.text.word(j) == "(")
                    .unwrap_or(r.end);
                self.flags(r.start..end)
            });
            let mut ctor = Method {
                flags: Flags::CTOR | (access & Flags::ACCESS),
                token,
                owner: full.clone(),
                name: local,
                result: full,
                span: span.start..body.start,
                body,
                ..Method::default()
            };
            self.parameters(primary.unwrap_or(n), &mut ctor, Some(flags));
            self.methods.push(ctor)
        }
        Some(())
    }

    pub(super) fn member_owner(&mut self, at: usize, flags: &mut Flags) -> String {
        if let Some(c) = self.owner(at) {
            if c.flags.contains(Flags::INTERFACE) && !flags.intersects(Flags::ACCESS) {
                *flags |= Flags::PUBLIC
            }
            if c.flags.contains(Flags::OBJECT) && self.text.lang == Lang::Scala {
                *flags |= Flags::STATIC
            }
            return c.name.clone();
        }
        *flags |= Flags::STATIC;
        let package = self.package_at(at);
        if let Some(c) = self.classes.iter().find(|c| {
            c.flags.contains(Flags::FACADE)
                && !c.flags.contains(Flags::OBJECT)
                && c.name.rsplit_once('.').map_or("", |x| x.0) == package
        }) {
            return c.name.clone();
        }
        let stem = self
            .uri
            .rsplit('/')
            .next()
            .unwrap_or("")
            .split('.')
            .next()
            .unwrap_or("");
        let mut facade = Flags::PUBLIC | Flags::FACADE;
        let file_name = match self.text.lang {
            Lang::Kotlin => {
                let mut chars = stem.chars();
                let base = format!(
                    "{}{}Kt",
                    chars.next().unwrap_or('_').to_uppercase(),
                    chars.as_str()
                );
                let mut name = base;
                let t = &self.text;
                for i in 0..at {
                    if t.word(i) != "@" || t.word(i + 1) != "file" || t.word(i + 2) != ":" {
                        continue;
                    }
                    let mut j = i + 3;
                    while j < at && t.word(j + 1) == "." {
                        j += 2
                    }
                    match t.word(j) {
                        "JvmMultifileClass" => facade |= Flags::MULTIFILE,
                        "JvmName" if t.word(j + 1) == "(" => {
                            let s = t.word(j + 2).trim_matches('"');
                            if id(s) {
                                name = s.into();
                            }
                        }
                        _ => (),
                    }
                }
                name
            }
            Lang::Scala => format!("{stem}$package"),
            Lang::Java => stem.into(),
        };
        let name = qualified(package, &file_name);
        self.classes.push(Class {
            name: name.clone(),
            token: at,
            span: 0..0,
            body: 0..0,
            flags: facade,
            parents: vec![],
            types: vec![],
            inner: None,
        });
        name
    }

    fn parameters(&mut self, n: Node<'_>, m: &mut Method, class: Option<Flags>) {
        for (group, list) in n
            .named_children(&mut n.walk())
            .filter(|p| {
                matches!(
                    p.kind(),
                    "parameters"
                        | "formal_parameters"
                        | "class_parameters"
                        | "function_value_parameters"
                )
            })
            .enumerate()
        {
            let first = self.text.word(self.token(list) + 1);
            if self.text.lang == Lang::Scala {
                m.flags.set(Flags::EMPTY_CLAUSE, first == ")")
            }
            let implicit = matches!(first, "implicit" | "using");
            for param in list.named_children(&mut list.walk()) {
                if implicit && is_type(param) {
                    m.args.push(self.ty(Some(param)));
                    m.params.push(Param {
                        token: self.token(param),
                        group: group as u8,
                        implicit: true,
                        ..Param::default()
                    });
                    continue;
                }
                if !matches!(
                    param.kind(),
                    "formal_parameter" | "spread_parameter" | "parameter" | "class_parameter"
                ) {
                    continue;
                }
                let Some(id) =
                    name(param).or_else(|| child(param, "variable_declarator").and_then(name))
                else {
                    continue;
                };
                let token = self.token(id);
                if token >= self.text.tokens.len() {
                    continue;
                }
                let passing = match type_node(param).map(|p| p.kind()) {
                    Some("repeated_parameter_type") => Passing::Repeated,
                    Some("lazy_parameter_type") => Passing::ByName,
                    _ => Passing::Value,
                };
                let varargs = param.kind() == "spread_parameter"
                    || self.text.word(token.wrapping_sub(1)) == "vararg"
                    || child(param, "modifiers").is_some_and(|n| self.raw(n).contains("vararg"));
                let optional = param.child_by_field_name("default_value").is_some()
                    || self.text.word(self.span(param).end) == "="
                    || param.children(&mut param.walk()).any(|n| n.kind() == "=");
                let mut ty = self.ty(type_node(param));
                if passing == Passing::Repeated {
                    ty = format!("scala.Seq[{}]", ty.trim_end_matches('*').trim_end());
                }
                if varargs {
                    m.flags |= Flags::VARARGS;
                    ty = if self.text.lang == Lang::Kotlin && crate::types::function(&ty).is_some()
                    {
                        format!("Array<out {ty}>")
                    } else {
                        ty.trim_end_matches('*').to_string() + "[]"
                    }
                }
                if let Some(d) = child(param, "dimensions") {
                    ty.push_str(self.raw(d))
                }
                let end = if class.is_some() {
                    m.body.end
                } else {
                    m.span.end
                };
                let local = ty.trim_start_matches("=>").trim_start();
                let local = if varargs
                    && self.text.lang == Lang::Kotlin
                    && matches!(local, "UInt[]" | "ULong[]" | "UByte[]" | "UShort[]")
                {
                    format!("{}Array", local.trim_end_matches("[]"))
                } else {
                    local.to_owned()
                };
                self.vars.push(Binding {
                    token,
                    ty: local,
                    scope: token + 1..end,
                    value: if optional
                        && self.text.lang == Lang::Kotlin
                        && param.kind() == "parameter"
                    {
                        param.next_named_sibling().map_or(0..0, |v| self.span(v))
                    } else {
                        0..0
                    },
                    parameter: true,
                    component: 0,
                });
                if let Some(class) = class {
                    let span = self.span(param);
                    let mut flags = self.flags(span.start..token);
                    let property = class.intersects(Flags::RECORD | Flags::DATA)
                        || (span.start..token).any(|i| matches!(self.text.word(i), "val" | "var"));
                    if property {
                        if class.contains(Flags::RECORD) {
                            flags |= Flags::PUBLIC | Flags::FINAL
                        }
                        if self.text.lang == Lang::Scala
                            && !(span.start..token).any(|i| self.text.word(i) == "var")
                        {
                            flags |= Flags::FINAL
                        }
                        self.methods.push(Method {
                            flags: flags
                                | Flags::PROPERTY
                                | Flags::FIELD
                                | (class & Flags::ANNOTATION),
                            token,
                            owner: m.owner.clone(),
                            name: self.text.name(token).into(),
                            result: ty.clone(),
                            span,
                            ..Method::default()
                        });
                    }
                }
                let annotated = self.flags(self.token(param)..token);
                let nullable = if annotated.intersects(Flags::NOT_NULL | Flags::NULLABLE) {
                    Some(annotated.contains(Flags::NULLABLE))
                } else {
                    (self.text.lang == Lang::Kotlin && ty != "?")
                        .then(|| crate::types::nullable(&ty))
                };
                m.params.push(Param {
                    token,
                    nullable,
                    optional,
                    group: group as u8,
                    extension: self.text.lang == Lang::Kotlin
                        && crate::types::receiver_function(&ty),
                    passing: if varargs && self.text.lang == Lang::Kotlin {
                        Passing::Repeated
                    } else {
                        passing
                    },
                    implicit,
                    ..Param::default()
                });
                m.args.push(ty);
            }
        }
        // Scala context bounds become evidence in the trailing implicit
        // parameter list (visible explicitly to JVM callers).
        if self.text.lang == Lang::Scala
            && let Some(list) = child(n, "type_parameters")
        {
            let mut variable = None;
            let mut at = m
                .params
                .iter()
                .position(|p| p.implicit)
                .unwrap_or(m.params.len());
            let group = m
                .params
                .last()
                .map_or(0, |p| p.group.saturating_add(u8::from(!p.implicit)));
            let mut count = 0;
            for item in list.named_children(&mut list.walk()) {
                match item.kind() {
                    "identifier" => variable = Some(self.raw(item)),
                    "covariant_type_parameter" | "contravariant_type_parameter" => {
                        variable = name(item).map(|p| self.raw(p))
                    }
                    "context_bound"
                        if let (Some(key), Some(bound)) = (variable, type_node(item)) =>
                    {
                        count += 1;
                        m.args.insert(at, format!("{}[{key}]", self.raw(bound)));
                        m.params.insert(
                            at,
                            Param {
                                token: self.token(bound),
                                name: Some(format!("evidence${count}")),
                                implicit: true,
                                group,
                                ..Param::default()
                            },
                        );
                        at += 1;
                    }
                    _ => (),
                }
            }
        }
        // Only a trailing vararg is exposed as ACC_VARARGS to JVM callers.
        if self.text.lang == Lang::Kotlin
            && m.params
                .last()
                .is_some_and(|p| p.passing != Passing::Repeated)
        {
            m.flags.remove(Flags::VARARGS);
        }
    }

    fn method(&mut self, n: Node<'_>, ancestors: &[Node<'_>]) -> Option<()> {
        let span = self.declaration_span(n);
        let given = n.kind() == "given_definition";
        let secondary = n.kind() == "secondary_constructor";
        let token = if secondary {
            span.clone().find(|&i| self.text.word(i) == "constructor")?
        } else if given {
            self.token(n.child_by_field_name("name").unwrap_or(n))
        } else {
            self.token(name(n)?)
        };
        let mut flags = self.flags(span.start..token);
        let owner = self.member_owner(token, &mut flags);
        let ctor = secondary
            || self.text.lang == Lang::Scala && self.text.word(token) == "this"
            || matches!(
                n.kind(),
                "constructor_declaration" | "compact_constructor_declaration"
            );
        if ctor {
            flags |= Flags::CTOR
        }
        if given {
            flags |= Flags::GIVEN | Flags::IMPLICIT;
            if child(n, "with_template_body").is_some() {
                flags |= Flags::SCALA_ONLY | Flags::FIELD;
            }
        }
        if ancestors.iter().any(|a| a.kind() == "given_definition") {
            flags |= Flags::LOCAL;
        }
        let scope = ancestors.last().filter(|a| {
            matches!(
                a.kind(),
                "block"
                    | "constructor_body"
                    | "indented_block"
                    | "case_clause"
                    | "lambda_literal"
                    | "lambda_expression"
            )
        });
        if scope.is_some() {
            flags |= Flags::LOCAL
        }
        let name = if ctor {
            simple(&owner)
        } else {
            self.text.name(token)
        };
        if name.is_empty() {
            return None;
        }
        let body = n
            .child_by_field_name("body")
            .or_else(|| child(n, "function_body"))
            .or_else(|| child(n, "block"));
        if body.is_none() && !ctor && !flags.contains(Flags::STATIC) {
            flags |= Flags::ABSTRACT
        }
        let mut body = body.map_or(0..0, |b| self.span(b));
        if self.text.word(body.start) == "=" && !body.is_empty() {
            body.start += 1
        }
        let result = if ctor {
            owner.clone()
        } else {
            let ty = match self.text.lang {
                Lang::Java => n.child_by_field_name("type"),
                Lang::Scala => n.child_by_field_name("return_type"),
                Lang::Kotlin => n
                    .named_children(&mut n.walk())
                    .find(|c| is_type(*c) && self.token(*c) > token),
            };
            if ty.is_some() {
                self.ty(ty)
            } else if self.text.lang == Lang::Kotlin && body.is_empty()
                || self.text.lang != Lang::Java
                    && !body.is_empty()
                    && self.text.word(body.start) == "{"
                    && self.text.word(body.start.wrapping_sub(1)) != "="
            {
                "Unit".into()
            } else if body.len() == 1 {
                self.text
                    .literal(self.text.word(body.start))
                    .unwrap_or("?")
                    .to_owned()
            } else {
                "?".into()
            }
        };
        let receiver = match self.text.lang {
            Lang::Kotlin => self.kotlin_receiver(n, token),
            Lang::Scala => ancestors
                .iter()
                .rev()
                .find(|p| p.kind() == "extension_definition")
                .and_then(|n| child(*n, "parameters"))
                .and_then(|p| child(p, "parameter"))
                .and_then(type_node)
                .map(|t| self.ty(Some(t))),
            _ => None,
        };
        let mut m = Method {
            flags,
            token,
            owner: owner.clone(),
            name: name.into(),
            result,
            types: self.types(n),
            span,
            body,
            receiver,
            ..Method::default()
        };
        if self.text.lang == Lang::Java
            && let Some(list) = child(n, "throws")
        {
            m.throws = list
                .named_children(&mut list.walk())
                .filter(|n| is_type(*n))
                .map(|n| self.ty(Some(n)))
                .collect();
        }
        if self.text.lang == Lang::Scala && !ctor {
            m.encode_scala_name();
        }
        if given && n.child_by_field_name("name").is_none() {
            for part in m
                .result
                .split(|c: char| !crate::text::ident(c))
                .filter(|s| !s.is_empty())
            {
                m.name.push('_');
                m.name.push_str(part);
            }
        }
        if self.text.lang == Lang::Scala
            && m.receiver.is_some()
            && let Some(ext) = ancestors
                .iter()
                .rev()
                .find(|p| p.kind() == "extension_definition")
        {
            m.types.splice(0..0, self.types(*ext));
        }
        if self.text.lang == Lang::Kotlin
            && !self.text.kotlin.is_empty()
            && let Some(open) = (m.span.start..token)
                .find(|&j| self.text.word(j) == "context" && self.text.word(j + 1) == "(")
                .map(|i| i + 1)
            && let Some(contexts) = self.arguments(open, true)
        {
            for arg in contexts {
                if arg.len() < 3 || self.text.word(arg.start + 1) != ":" {
                    continue;
                }
                let token = arg.start;
                let range =
                    self.text.tokens[token + 2].start()..self.text.tokens[arg.end - 1].end();
                let ty = self.text.source[range].to_owned();
                self.vars.push(Binding {
                    token,
                    ty: ty.clone(),
                    scope: m.body.clone(),
                    value: 0..0,
                    parameter: true,
                    component: 0,
                });
                m.params.push(Param {
                    token,
                    implicit: true,
                    nullable: Some(crate::types::nullable(&ty)),
                    ..Param::default()
                });
                m.args.push(ty);
            }
        }
        self.parameters(n, &mut m, None);
        if let Some(node) = scope {
            self.functions.push((self.methods.len(), self.span(*node)))
        }
        self.methods.push(m);
        Some(())
    }

    pub(super) fn scope_end(&self, ancestors: &[Node<'_>]) -> usize {
        ancestors
            .iter()
            .enumerate()
            .rev()
            .find(|(_, p)| {
                matches!(
                    p.kind(),
                    "block"
                        | "constructor_body"
                        | "lambda_expression"
                        | "lambda_literal"
                        | "for_statement"
                        | "for_expression"
                        | "try_with_resources_statement"
                        | "catch_clause"
                        | "switch_rule"
                        | "case_clause"
                        | "indented_block"
                        | "function_body"
                )
            })
            .map_or(self.text.tokens.len(), |(i, p)| {
                if self.text.lang == Lang::Kotlin
                    && p.kind() == "block"
                    && i > 0
                    && ancestors[i - 1].kind() == "do_while_statement"
                {
                    // Kotlin's loop condition sees declarations in its body.
                    self.span(ancestors[i - 1]).end
                } else {
                    self.span(*p).end
                }
            })
    }

    fn kotlin_receiver(&self, n: Node<'_>, token: usize) -> Option<String> {
        n.named_children(&mut n.walk())
            .find(|c| is_type(*c) && self.token(*c) < token)
            .map(|c| self.ty(Some(c)))
    }

    fn lower_variable(
        &mut self,
        n: Node<'_>,
        ancestors: &[Node<'_>],
        component: u16,
    ) -> Option<()> {
        let mut parent = *ancestors.last()?;
        let (decl, id, ty, value) = match n.kind() {
            "variable_declarator" if parent.kind() != "spread_parameter" => (
                parent,
                name(n)?,
                type_node(parent),
                n.child_by_field_name("value"),
            ),
            "property_declaration" => {
                let var = child(n, "variable_declaration")?;
                let value = var.next_named_sibling().and_then(|v| {
                    if v.kind() == "getter" {
                        child(v, "function_body").and_then(|f| f.named_child(0))
                    } else {
                        Some(v)
                    }
                });
                (n, name(var)?, type_node(var), value)
            }
            "val_definition" | "var_definition" | "val_declaration" | "var_declaration" => {
                let id = n.child_by_field_name("pattern").or_else(|| name(n))?;
                if !matches!(id.kind(), "identifier" | "identifiers") {
                    return None;
                }
                (n, id, type_node(n), n.child_by_field_name("value"))
            }
            "instanceof_expression" => (
                n,
                n.child_by_field_name("name")?,
                n.child_by_field_name("right"),
                None,
            ),
            "record_pattern_component" | "type_pattern" => {
                (n, child(n, "identifier")?, type_node(n), None)
            }
            // try (alreadyDeclared) is a use, not a local declaration.
            "resource" if n.child_by_field_name("value").is_none() => return None,
            "resource" | "enhanced_for_statement" | "catch_formal_parameter" => {
                (n, name(n)?, type_node(n), n.child_by_field_name("value"))
            }
            "enumerator" => (n, n.named_child(0)?, None, n.named_child(1)),
            "setter" => {
                let v = child(parent, "variable_declaration")?;
                (n, name(n)?, type_node(n).or_else(|| type_node(v)), None)
            }
            "catch_block" => (n, name(n)?, type_node(n), None),
            "variable_declaration" if component > 0 => {
                let pattern = parent;
                parent = *ancestors.iter().rev().nth(1)?;
                let id = name(n)?;
                if self.raw(id) == "_" {
                    return None;
                }
                let value = (parent.kind() != "lambda_parameters")
                    .then(|| pattern.next_named_sibling())
                    .flatten();
                (n, id, type_node(n), value)
            }
            "variable_declaration"
                if matches!(
                    parent.kind(),
                    "for_statement" | "lambda_parameters" | "when_subject"
                ) =>
            {
                let iterable = n
                    .next_named_sibling()
                    .filter(|_| parent.kind() != "lambda_parameters");
                (n, name(n)?, type_node(n), iterable)
            }
            "extension_definition" => {
                let p = child(child(n, "parameters")?, "parameter")?;
                (n, name(p)?, type_node(p), None)
            }
            _ => return None,
        };
        // Each name in Scala's var i, j = 0 has the same initializer
        // and optional type. Tuple patterns have separate components.
        let group = id.kind() == "identifiers";
        let mut cursor = id.walk();
        let mut names = id
            .named_children(&mut cursor)
            .filter(|n| n.kind() == "identifier");
        let mut next = if group { names.next() } else { Some(id) };
        while let Some(id) = next {
            next = if group { names.next() } else { None };
            let token = self.token(id);
            if token >= self.text.tokens.len() {
                return None;
            }
            let mut ty = self.ty(ty);
            if let Some(d) = child(n, "dimensions") {
                ty.push_str(self.raw(d))
            }
            let value = value.map_or(0..0, |v| {
                let mut span = self.span(v);
                // In a braced Scala body the parser can include a
                // dedented statement in a multiline val initializer.
                if v.kind() == "indented_block" && v.named_child_count() > 1 {
                    let col = n.start_position().column;
                    let mut cursor = v.walk();
                    let mut children = v
                        .named_children(&mut cursor)
                        .filter(|c| !c.kind().contains("comment"));
                    if let Some(first) = children.next() {
                        let mut last = first;
                        for node in children {
                            if node.start_position().column <= col {
                                break;
                            }
                            last = node;
                        }
                        span.end = self.span(last).end;
                    }
                }
                // The Scala grammar can split an infix RHS after a line
                // break into a postfix call and a separate parenthesized
                // expression. A semicolon still disambiguates the two.
                if self.text.lang == Lang::Scala
                    && v.kind() == "postfix_expression"
                    && let Some(next) = n.next_named_sibling()
                    && next.kind() == "parenthesized_expression"
                    && self.token(next) == span.end
                    && span.len() > 1
                {
                    let operator = span.end - 1;
                    span.end = self.span(next).end;
                    self.operators.push((operator, span.clone()));
                }
                span
            });
            if ty == "?"
                && value.len() == 1
                && let Some(lit) = self.text.literal(self.text.word(value.start))
            {
                ty = lit.into()
            }
            let top_field = parent.kind() == "local_variable_declaration"
                && ancestors
                    .iter()
                    .rev()
                    .nth(1)
                    .is_some_and(|p| p.kind() == "program")
                && self.compact();
            if top_field
                || n.kind() != "extension_definition"
                    && matches!(
                        parent.kind(),
                        "field_declaration"
                            | "constant_declaration"
                            | "class_body"
                            | "template_body"
                            | "source_file"
                            | "compilation_unit"
                            | "enum_class_body"
                            | "with_template_body"
                    )
            {
                let span = self.declaration_span(decl);
                let mut flags = self.flags(span.start..token) | Flags::FIELD;
                if self.text.lang != Lang::Java {
                    flags |= Flags::PROPERTY
                }
                if self.text.lang == Lang::Scala
                    && matches!(n.kind(), "val_declaration" | "var_declaration")
                {
                    flags |= Flags::ABSTRACT
                }
                if parent.kind() == "constant_declaration" {
                    flags |= Flags::STATIC | Flags::FINAL
                }
                let owner = self.member_owner(token, &mut flags);
                let receiver = if n.kind() == "property_declaration" {
                    if child(n, "getter").is_some()
                        || child(n, "property_delegate").is_some()
                        || self
                            .owner(token)
                            .is_some_and(|c| c.flags.contains(Flags::INTERFACE))
                    {
                        flags |= Flags::UNSTABLE_PROPERTY;
                    }
                    self.kotlin_receiver(n, token)
                } else {
                    None
                };
                self.methods.push(Method {
                    flags,
                    owner,
                    types: if receiver.is_some() {
                        self.types(n)
                    } else {
                        vec![]
                    },
                    receiver,
                    name: self.text.name(token).into(),
                    token,
                    result: ty,
                    span,
                    body: value,
                    ..Method::default()
                });
            } else {
                let mut end = self.scope_end(ancestors);
                let mut start = token + 1;
                if matches!(n.kind(), "catch_block" | "setter") {
                    end = self.span(n).end;
                } else if self.text.lang == Lang::Kotlin && !value.is_empty() {
                    if parent.kind() == "when_subject" {
                        end = self
                            .span(
                                *ancestors
                                    .iter()
                                    .rev()
                                    .find(|p| p.kind() == "when_expression")?,
                            )
                            .end;
                    } else if parent.kind() == "for_statement"
                        && value.end + 1 == end
                        && self.text.word(end) != ";"
                    {
                        // The Kotlin grammar sometimes leaves a newline-separated
                        // unbraced body as the sibling of the loop header.
                        if let Some(body) =
                            std::iter::successors(parent.next_named_sibling(), |n| {
                                n.next_named_sibling()
                            })
                            .find(|n| !n.kind().ends_with("comment"))
                        {
                            end = self.span(body).end;
                        }
                    }
                    // In val size = size the RHS still sees the receiver's property.
                    start = value.end;
                } else if n.kind() == "resource" {
                    start = self.span(n).end;
                    end = self
                        .span(
                            ancestors
                                .iter()
                                .rev()
                                .find(|p| p.kind() == "try_with_resources_statement")?
                                .child_by_field_name("body")?,
                        )
                        .end;
                } else if matches!(n.kind(), "enhanced_for_statement" | "extension_definition") {
                    end = self.span(n).end;
                    if let Some(body) = n.child_by_field_name("body") {
                        start = self.token(body)
                    }
                } else if n.kind() == "instanceof_expression"
                    && let Some(cond) = ancestors
                        .iter()
                        .rev()
                        .find(|a| matches!(a.kind(), "if_statement" | "while_statement"))
                {
                    let negated = ancestors
                        .iter()
                        .rev()
                        .take_while(|a| a != &cond)
                        .filter(|a| {
                            a.kind() == "unary_expression" && self.raw(**a).starts_with('!')
                        })
                        .count()
                        % 2
                        == 1;
                    if negated {
                        start = self.span(*cond).end;
                    } else {
                        end = self
                            .span(cond.child_by_field_name("consequence").unwrap_or(*cond))
                            .end
                    }
                }
                self.vars.push(Binding {
                    token,
                    ty,
                    scope: start..end,
                    value,
                    parameter: false,
                    component,
                })
            }
        }
        Some(())
    }

    fn lambda(&mut self, n: Node<'_>) -> Option<()> {
        let params = n.child_by_field_name("parameters")?;
        let end = self.span(n).end;
        let scala = self.text.lang == Lang::Scala;
        let mut add = |id: Node<'_>, ty: Option<Node<'_>>| {
            let token = self.token(id);
            if token < self.text.tokens.len() {
                self.vars.push(Binding {
                    token,
                    ty: self.ty(ty),
                    scope: token + 1..end,
                    value: 0..0,
                    parameter: true,
                    component: 0,
                })
            }
        };
        if params.kind() == "identifier" {
            let ty = n.named_child(1).filter(|p| is_type(*p) && scala);
            add(params, ty);
            if ty.is_some()
                && let Some(last) = n.named_child(n.named_child_count().checked_sub(1)?)
            {
                let r = self.span(n);
                self.bodies.insert(
                    (r.start, r.end),
                    Body::Lambda(vec![self.token(params)], self.span(last)),
                );
            }
        } else {
            for p in params.named_children(&mut params.walk()) {
                if p.kind() == "identifier" {
                    add(p, None)
                } else if let Some(i) = name(p) {
                    add(i, type_node(p))
                }
            }
        }
        Some(())
    }

    fn import(&mut self, n: Node<'_>) {
        let span = self.span(n);
        let scope_end = n
            .parent()
            .map_or(self.text.tokens.len(), |p| self.span(p).end);
        let t = &self.text;
        // The Java grammar tokenizes JEP 511 as an ordinary import with
        // a stray identifier. Only accept the complete dotted production.
        let first = span.start + 2;
        if t.lang == Lang::Java
            && t.word(first - 1) == "module"
            && span.end > first + 1
            && t.word(span.end - 1) == ";"
            && (span.end - first).is_multiple_of(2)
            && (first..span.end - 1).all(|j| {
                if (j - first).is_multiple_of(2) {
                    id(t.word(j))
                } else {
                    t.word(j) == "."
                }
            })
        {
            let path: String = (first..span.end - 1).map(|i| t.word(i)).collect();
            self.imports.push(Import {
                path: format!("module {path}"),
                scope_end,
                alias: None,
                static_: false,
                span,
            });
            self.text
                .errors
                .retain(|(e, _)| e.start() < n.start_byte() || e.end() > n.end_byte());
            return;
        }
        let static_ = t.word(span.start + 1) == "static";
        let mut i = span.start + 1 + usize::from(static_);
        let mut path = String::new();
        let mut group = String::new();
        while i < span.end {
            let word = t.word(i);
            match word {
                "{" => group = std::mem::take(&mut path),
                ";" | "," | "}" => {}
                _ => {
                    path.push_str(t.name(i));
                    let alias = matches!(t.word(i + 1), "as" | "=>") && i + 2 < span.end;
                    if alias || i + 1 == span.end || matches!(t.word(i + 1), "," | "}" | ";") {
                        self.imports.push(Import {
                            path: format!("{group}{path}"),
                            scope_end,
                            alias: alias.then_some(i + 2),
                            static_,
                            span: span.clone(),
                        });
                        if alias {
                            i += 2
                        }
                        path.clear()
                    }
                }
            }
            i += 1;
        }
    }

    fn visit(&mut self, n: Node<'_>, parents: &[Node<'_>]) -> Option<()> {
        if self.text.lang == Lang::Scala
            && self.scala3.is_none()
            && (matches!(
                n.kind(),
                "given_definition"
                    | "opaque_modifier"
                    | "extension_definition"
                    | "enum_definition"
                    | "end_marker"
                    | "export_declaration"
            ) || n.kind() == "template_body" && self.text.word(self.token(n)) == ":"
                || n.kind() == "parameters" && self.text.word(self.token(n) + 1) == "using"
                || n.kind() == "namespace_wildcard" && self.raw(n) == "given")
        {
            let at = self.token(n);
            if at < self.text.tokens.len() {
                self.scala3 = Some(at)
            }
        }
        match n.kind() {
            "infix_expression" | "range_expression" | "index_expression" | "in_expression"
            | "binary_expression"
                if self.text.lang == Lang::Kotlin
                    && (n.kind() != "binary_expression"
                        || matches!(
                            self.text.word(self.span(n.named_child(0)?).end),
                            "+" | "-" | "*" | "/" | "%"
                        )) =>
            {
                let op = self.span(n.named_child(0)?).end;
                let mut range = self.span(n);
                if n.kind() == "index_expression"
                    && self.text.word(range.end) == "="
                    && let Some(parent) = parents.last().filter(|p| p.kind() == "assignment")
                {
                    range.end = self.span(*parent).end;
                }
                if range.start < op && op + 1 < range.end {
                    self.operators.push((op, range));
                }
            }
            // The grammar can parse Map<K,V>(n) and ArrayList<T>(n)
            // as comparisons. Pair adjacent generic arguments before
            // interpreting < or > as a comparison, even outside a call.
            "binary_expression"
                if self.text.lang == Lang::Kotlin
                    && self.text.word(self.span(n.named_child(0)?).end) == "<" =>
            {
                let start = self.span(n.named_child(0)?).end;
                if start == 0 || !id(self.text.word(start - 1)) {
                    return None;
                }
                let tokens = &self.text.tokens;
                if tokens[start - 1].end() != tokens[start].start() {
                    return None;
                }
                let mut depth = 1;
                for i in start + 1..(start + 96).min(tokens.len()) {
                    match self.text.word(i) {
                        "<" => depth += 1,
                        ">" => {
                            depth -= 1;
                            if depth == 0 {
                                if self.text.word(i + 1) == "{"
                                    || self.text.word(i + 1) == "("
                                        && tokens[i].end() == tokens[i + 1].start()
                                {
                                    self.pairs[start] = i as u32 + 1;
                                    self.pairs[i] = start as u32 + 1;
                                }
                                break;
                            }
                        }
                        "." | "," | "?" | "*" => (),
                        s if !id(s) => break,
                        _ => (),
                    }
                }
            }
            "type_arguments" | "type_parameters" => {
                let r = self.span(n);
                if r.len() >= 2
                    && self.text.word(r.start) == "<"
                    && self.text.word(r.end - 1) == ">"
                {
                    self.pairs[r.start] = r.end as u32;
                    self.pairs[r.end - 1] = r.start as u32 + 1;
                }
            }
            "as_expression" | "unary_expression" if self.text.lang == Lang::Kotlin => {
                self.assertion(n, parents);
            }
            "when_entry" => self.when_entry(n, parents.last().copied()?),
            "if_expression" | "if_statement" | "binary_expression" | "while_statement"
            | "ternary_expression" => self.condition(n, parents),
            "type_identifier" => self.type_tokens.push(self.token(n) as u32),
            "identifier"
                if self.text.lang != Lang::Java
                    && parents.last().is_some_and(|p| {
                        matches!(
                            p.kind(),
                            "user_type"
                                | "type_parameter"
                                | "type_parameters"
                                | "type_constraint"
                                | "covariant_type_parameter"
                                | "contravariant_type_parameter"
                        )
                    }) =>
            {
                self.type_tokens.push(self.token(n) as u32)
            }
            "instance_expression"
                if child(n, "compound_type").is_some() && child(n, "template_body").is_none() =>
            {
                let r = self.span(n);
                let (bases, call) = self.anonymous_bases(n, r.end);
                if bases.len() > 1 {
                    self.bodies
                        .insert((r.start, r.end), Body::Mixin(call, bases.join(" with ")));
                }
            }
            "package_declaration" | "package_header" | "package_clause" => {
                let first = n.child_by_field_name("name").or_else(|| {
                    n.named_children(&mut n.walk())
                        .find(|c| c.kind().ends_with("identifier"))
                })?;
                let start = self.token(n);
                let name = qualified(
                    self.package_at(start),
                    &self
                        .span(first)
                        .map(|i| self.text.name(i))
                        .collect::<String>(),
                );
                if self.text.lang == Lang::Scala {
                    let end = if n.child_by_field_name("body").is_some() {
                        self.span(n).end
                    } else {
                        self.pkg.clone_from(&name);
                        usize::MAX
                    };
                    self.scala.packages.push((start..end, name));
                } else {
                    self.pkg = name
                }
            }
            "import" | "import_declaration" => self.import(n),
            "package_object" => {
                self.class(n, parents)?;
                let span = self.span(n);
                let path = qualified(self.package_at(span.start), self.raw(name(n)?));
                self.scala.packages.push((span, path));
            }
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "annotation_type_declaration"
            | "record_declaration"
            | "class_definition"
            | "object_definition"
            | "trait_definition"
            | "enum_definition"
            | "object_declaration"
            | "companion_object" => {
                self.class(n, parents)?;
            }
            "class_body" | "template_body"
                if parents.last().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "object_creation_expression" | "object_literal" | "instance_expression"
                    )
                }) =>
            {
                self.class(n, parents)?;
            }
            "method_declaration"
            | "constructor_declaration"
            | "annotation_type_element_declaration"
            | "compact_constructor_declaration"
            | "function_declaration"
            | "function_definition"
            | "given_definition"
            | "secondary_constructor" => {
                self.method(n, parents)?;
            }
            "variable_declarator"
            | "catch_block"
            | "setter"
            | "property_declaration"
            | "val_definition"
            | "var_definition"
            | "val_declaration"
            | "var_declaration"
            | "instanceof_expression"
            | "record_pattern_component"
            | "type_pattern"
            | "resource"
            | "enhanced_for_statement"
            | "catch_formal_parameter"
            | "enumerator"
            | "variable_declaration"
            | "extension_definition" => {
                self.lower_variable(n, parents, 0)?;
            }
            "multi_variable_declaration" => {
                // A skipped '_' still consumes a component.
                let mut scope = parents.to_vec();
                scope.push(n);
                let mut cursor = n.walk();
                let items = n
                    .named_children(&mut cursor)
                    .filter(|v| v.kind() == "variable_declaration");
                for (component, v) in (1..=u16::MAX).zip(items) {
                    self.lower_variable(v, &scope, component);
                }
            }
            "lambda_expression" => {
                self.lambda(n)?;
            }
            "enum_constant" | "simple_enum_case" | "enum_entry" => {
                let token = self.token(name(n)?);
                if token >= self.text.tokens.len() {
                    return None;
                }
                let owner = self.owner(token)?.name.clone();
                self.methods.push(Method {
                    flags: if self.text.lang == Lang::Scala {
                        Flags::SCALA_ONLY
                    } else {
                        Flags::empty()
                    } | Flags::ENUM
                        | Flags::PUBLIC
                        | Flags::STATIC
                        | Flags::FINAL
                        | Flags::FIELD,
                    token,
                    name: self.text.word(token).into(),
                    result: owner.clone(),
                    owner,
                    span: self.span(n),
                    ..Method::default()
                })
            }
            // Some annotated Kotlin aliases parse as a top-level infix
            // expression assignment, even without any grammar errors.
            "assignment" if self.text.lang == Lang::Kotlin => {
                let left = self.span(n.child_by_field_name("left")?);
                let token = left.end.checked_sub(1)?;
                if token > left.start
                    && self.text.word(token - 1) == "typealias"
                    && parents.len() == 1
                {
                    self.aliases
                        .push((token, self.ty(n.child_by_field_name("right"))));
                } else if self.text.word(left.end) == "=" {
                    self.operators.push((left.end, self.span(n)));
                }
            }
            "type_alias" | "type_definition" => {
                let token = self.token(
                    n.child_by_field_name("name")
                        .or_else(|| n.child_by_field_name("type"))?,
                );
                if token < self.text.tokens.len() {
                    if self.text.lang == Lang::Scala
                        && let Some(scope) = parents.last()
                        && matches!(scope.kind(), "block" | "indented_block" | "case_clause")
                    {
                        self.scala.local_aliases.push((token, self.span(*scope)))
                    }
                    self.aliases.push((
                        token,
                        self.ty(n.named_child(n.named_child_count().checked_sub(1)?)),
                    ))
                }
            }
            _ => (),
        }
        Some(())
    }
    pub(super) fn lower(&mut self, root: Node<'_>) {
        // Declare the implicit class before any nested types, fields or
        // methods. Instance members in compact files are not static.
        if self.text.lang == Lang::Java
            && child(root, "method_declaration").is_some()
            && let Some(n) = root.named_children(&mut root.walk()).find(|n| {
                !matches!(
                    n.kind(),
                    "line_comment" | "block_comment" | "import_declaration" | "package_declaration"
                )
            })
            && let start = self.token(n)
            && start < self.text.tokens.len()
        {
            self.member_owner(start, &mut Flags::empty());
            let c = &mut self.classes[0];
            c.flags = Flags::FACADE | Flags::FINAL;
            c.span = start..self.text.tokens.len();
            c.body = c.span.clone();
        }
        let mut parents = vec![];
        let mut cursor = root.walk();
        loop {
            let n = cursor.node();
            if n.is_named() && !n.is_missing() {
                if self.text.lang == Lang::Scala {
                    self.scala_node(n, &parents);
                }
                if self.text.lang != Lang::Java {
                    self.result_body(n);
                }
                self.visit(n, &parents);
                if cursor.goto_first_child() {
                    parents.push(n);
                    continue;
                }
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return;
                }
                parents.pop();
            }
        }
    }
}
