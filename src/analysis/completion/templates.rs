//! Java live and postfix templates. Only replace a complete receiver on
//! the cursor line. A second edit removes the receiver before the prefix,
//! so clients can filter the menu by the text after the dot as usual.
use super::*;
use crate::text::identifier;

const LIVE: &str =
    "main psvm psf psfs psfi prsf sout soutv soutp soutm souf serr fori ifn inn iter itar";
const POSTFIX: &str = "if else while assert not null nn notnull for iter fori forr var sout soutv souf serr opt reqnonnull par stream toList toSet return throw twr switch lambda synchronized arg cast castvar format inst instanceof";

pub(super) fn available(prefix: &str, postfix: bool) -> bool {
    let keys = if postfix { POSTFIX } else { LIVE };
    !prefix.is_empty() && keys.split_whitespace().any(|k| k.starts_with(prefix))
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('$', "\\$")
}

struct Slot<'a> {
    w: &'a World,
    f: &'a File,
    prefix: &'a str,
    start: usize,
    key: usize,
    end: usize,
}
impl Slot<'_> {
    fn push(&self, items: &mut Items, name: &str, code: String) {
        if !name.starts_with(self.prefix) {
            return;
        }
        let t = &self.f.text;
        let mut row = json!({"kind":15,"label":name,"detail":if self.key==self.start {"Java live template"} else {"Java postfix template"},
            "insertTextFormat":2,"insertText":code});
        // Preserve the concrete method when a template has the same
        // abbreviation (for example a stream conversion named toList).
        if items
            .rows
            .iter()
            .any(|(_, existing)| existing["kind"] != 15 && existing["label"] == name)
        {
            row["filterText"] = json!(name);
            row["label"] = json!(format!("{name} (template)"));
        }
        if self.key != self.start {
            row["additionalTextEdits"] = json!([t.edit(self.start..self.key, "")]);
        }
        items.push(u8::from(name != self.prefix) + 1, row);
    }

    fn line(&self, items: &mut Items, name: &str, code: String) {
        let semi = if self.f.text.word(self.f.text.index(self.end)) == ";" {
            ""
        } else {
            ";"
        };
        self.push(items, name, format!("{code}{semi}$0"))
    }

    fn block(&self, items: &mut Items, name: &str, header: String) {
        let (line, unit) = self.spacing();
        self.push(items, name, format!("{header} {{{line}{unit}$0{line}}}"))
    }

    fn spacing(&self) -> (String, &'static str) {
        let t = &self.f.text;
        let indent = refactor::indent(t, self.start);
        let unit = if indent.contains('\t') { "\t" } else { "    " };
        let line = if self.w.completion_edits {
            "\n".to_owned()
        } else {
            format!("{}{indent}", t.line_ending())
        };
        (line, unit)
    }
    fn local(&self, hint: &str) -> String {
        let f = self.f;
        let used = |name: &str| {
            f.vars.iter().any(|b| f.text.word(b.token) == name)
                || f.methods.iter().any(|m| m.field() && m.name == name)
        };
        if !used(hint) {
            return hint.into();
        }
        (2..)
            .map(|i| format!("{hint}{i}"))
            .find(|s| !used(s))
            .unwrap()
    }

    fn local_type(&self, ty: &str) -> Option<String> {
        if self.w.libraries(self.f).release >= 10 {
            Some("var".into())
        } else if !ty.is_empty() && !ty.starts_with(['?', '<']) && !ty.contains(['&', '#']) {
            Some(escape(&self.w.java_spelling(self.f, ty)))
        } else {
            None
        }
    }

    fn loop_over(&self, items: &mut Items, expr: &str, ty: &str, postfix: bool) {
        let array = ty.strip_suffix("[]");
        let generic = if array.is_none() {
            self.w.supertype(self.f, ty, "java.lang.Iterable")
        } else {
            None
        };
        let element = array.or_else(|| {
            generic.as_ref().map(|t| {
                types::arguments(t)
                    .first()
                    .copied()
                    .unwrap_or("java.lang.Object")
            })
        });
        if let Some(elem) = element {
            let item = self.local("item");
            let elem = elem.strip_prefix("? extends ").unwrap_or(elem);
            let element = if elem.starts_with('?') {
                "java.lang.Object"
            } else {
                elem
            };
            if let Some(ty) = self.local_type(element) {
                let header = format!("for ({ty} ${{1:{item}}} : {expr})");
                self.block(items, "iter", header.clone());
                if postfix {
                    self.block(items, "for", header)
                }
            }
        }
        let count = if array.is_some() {
            format!("{expr}.length")
        } else if generic.is_some()
            && self
                .w
                .supertype(self.f, ty, "java.util.Collection")
                .is_some()
        {
            format!("{expr}.size()")
        } else if matches!(
            ty,
            "int" | "short" | "byte" | "java.lang.Integer" | "java.lang.Short" | "java.lang.Byte"
        ) {
            expr.to_owned()
        } else {
            return;
        };
        let i = self.local("i");
        if postfix {
            let size = self.local("size");
            self.block(
                items,
                "fori",
                format!("for (int {i} = 0, {size} = {count}; {i} < {size}; {i}++)"),
            );
            self.block(
                items,
                "forr",
                format!("for (int {i} = {count} - 1; {i} >= 0; {i}--)"),
            );
        } else if array.is_some() {
            self.block(
                items,
                "itar",
                format!("for (int {i} = 0; {i} < {count}; {i}++)"),
            );
        }
    }

    fn live(&self, items: &mut Items, at: usize, statement: bool) {
        let f = self.f;
        let t = &f.text;
        if !statement {
            if let Some(owner)=f.owner(at)
                && f.methods.iter().all(|m| m.owner!=owner.name || m.name!="main" ||
                    !matches!(m.args.as_slice(), [ty] if matches!(ty.as_str(),"String[]"|"java.lang.String[]"))) {
                for key in ["main","psvm"] {
                    self.block(items,key,"public static void main(String[] args)".into());
                }
            }
            self.line(
                items,
                "psfi",
                "public static final int ${1:NAME} = ${2:0}".into(),
            );
            self.line(
                items,
                "psfs",
                "public static final String ${1:NAME} = \"$2\"".into(),
            );
            self.line(
                items,
                "psf",
                "public static final ${1:Type} ${2:NAME} = $3".into(),
            );
            self.line(
                items,
                "prsf",
                "private static final ${1:Type} ${2:NAME} = $3".into(),
            );
            return;
        }
        self.line(items, "sout", "System.out.println($1)".into());
        self.line(items, "serr", "System.err.println($1)".into());
        self.line(items, "souf", "System.out.printf(\"$1\"$2)".into());
        if let Some(m) = f.enclosing_methods(at).next() {
            let method = escape(&format!("{}.{}", simple(&m.owner), m.name));
            self.line(items, "soutm", format!("System.out.println(\"{method}\")"));
            let params = m
                .params
                .iter()
                .map(|p| {
                    let s = escape(t.name(p.token));
                    format!("\"{s} = \" + {s}")
                })
                .collect::<Vec<_>>()
                .join(" + \", \" + ");
            self.line(items, "soutp", format!("System.out.println({params})"));
        }
        let i = self.local("i");
        self.block(
            items,
            "fori",
            format!("for (int {i} = 0; {i} < ${{1:limit}}; {i}++)"),
        );
        let mut first = true;
        for b in f
            .vars
            .iter()
            .rev()
            .filter(|b| b.scope.contains(&at) && !b.value.contains(&at) && b.token < at)
        {
            let expr = escape(t.word(b.token));
            if first {
                self.line(
                    items,
                    "soutv",
                    format!("System.out.println(\"{expr} = \" + {expr})"),
                );
                first = false;
            }
            if self.prefix.starts_with('i') {
                let before = items.rows.len();
                let ty = Resolver::new(self.w, f).binding(b, b.token).site.ty;
                if !matches!(ty.as_str(), "?" | "void") && types::boxed(&ty) == ty {
                    self.block(items, "ifn", format!("if ({expr} == null)"));
                    self.block(items, "inn", format!("if ({expr} != null)"));
                    if self.prefix.starts_with("it") {
                        self.loop_over(items, &expr, &ty, false);
                    }
                }
                if items.rows.len() > before && self.prefix != "it" {
                    break;
                }
            } else {
                break;
            }
        }
    }

    fn introduce(&self, items: &mut Items, expr: &str, ty: &str, statement: bool) -> Option<()> {
        let local = self.local_type(ty)?;
        let short = simple(types::base(ty));
        let base = if ty.ends_with("[]") {
            "values".into()
        } else if short == "String" {
            "text".into()
        } else {
            short
                .chars()
                .take(1)
                .flat_map(char::to_lowercase)
                .chain(short.chars().skip(1))
                .collect::<String>()
        };
        let name = self.local(if identifier(&base, Lang::Java) && !base.contains('$') {
            &base
        } else {
            "value"
        });
        let decl = format!("{local} ${{1:{name}}} = {expr}");
        if statement {
            self.line(items, "var", decl);
            self.line(
                items,
                "castvar",
                format!("${{1:Type}} ${{2:{name}}} = ($1) {expr}"),
            );
            return Some(());
        }
        // Inserting before an earlier argument or a computed receiver
        // changes evaluation order. Only hoist a direct first operand.
        let t = &self.f.text;
        let i = t.index(self.start);
        let prior = i.checked_sub(1)?;
        let first = match t.word(prior) {
            "return" | "throw" => prior,
            "(" if prior > 0 && identifier(t.word(prior - 1), Lang::Java) => prior - 1,
            _ => return None,
        };
        if !matches!(t.word(first.checked_sub(1)?), "{" | ";" | "}")
            || self.f.enclosing_methods(first).next().is_none()
        {
            return None;
        }
        let start = t.tokens[first].start();
        let prefix = &t.source[start..self.start];
        if prefix.contains(['\n', '\r', '/']) {
            return None;
        }
        let slot = Slot { start, ..*self };
        let (line, _) = slot.spacing();
        slot.push(items, "var", format!("{decl};{line}{}$1$0", escape(prefix)));
        Some(())
    }

    fn switch(&self, items: &mut Items, expr: &str, ty: &str, statement: bool) {
        let release = self.w.libraries(self.f).release;
        if ty.ends_with("[]")
            || !(matches!(
                types::boxed(ty),
                "java.lang.Character"
                    | "java.lang.String"
                    | "java.lang.Integer"
                    | "java.lang.Byte"
                    | "java.lang.Short"
            ) || release >= 21 && types::boxed(ty) == ty
                || self
                    .w
                    .class_flags(self.f, types::base(ty))
                    .is_some_and(|f| f.contains(Flags::ENUM)))
        {
            return;
        }
        let (line, unit) = self.spacing();
        let body = if statement {
            if release >= 14 {
                "default -> { $0 }"
            } else {
                "default: $0break;"
            }
        } else if release >= 14 {
            let value = items
                .expected
                .as_ref()
                .map_or("null", |e| refactor::default_value(&e.goal.ty));
            return self.push(
                items,
                "switch",
                format!("switch ({expr}) {{{line}{unit}default -> ${{1:{value}}};{line}}}$0"),
            );
        } else {
            return;
        };
        self.push(
            items,
            "switch",
            format!("switch ({expr}) {{{line}{unit}{body}{line}}}"),
        );
    }

    fn postfix(&self, items: &mut Items, at: usize, statement: bool) {
        let w = self.w;
        let f = self.f;
        let Some(site) = Resolver::new(w, f).end(at) else {
            return;
        };
        let ty = site.ty.as_str();
        if site.static_ || matches!(ty, "?" | "" | "null" | "<error>") {
            return;
        }
        let raw = f.text.source[self.start..f.text.tokens[at].end()].trim();
        if raw == "super" || raw.contains(['\n', '\r']) || raw.len() > 2048 {
            return;
        }
        let expr = escape(raw);
        if statement && self.prefix.starts_with("la") {
            let (target, name) = if ty == "void" {
                ("Runnable".into(), self.local("task"))
            } else {
                let ty = escape(&w.java_spelling(f, types::boxed(ty)));
                (
                    format!("java.util.function.Supplier<{ty}>"),
                    self.local("supplier"),
                )
            };
            self.line(
                items,
                "lambda",
                format!("{target} ${{1:{name}}} = () -> {expr}"),
            );
        }
        if ty == "void" {
            return;
        }
        if self.prefix.starts_with("va") || self.prefix.starts_with("ca") {
            self.introduce(items, &expr, ty, statement);
        }
        if self.prefix.starts_with("sw") {
            self.switch(items, &expr, ty, statement)
        }
        let reference = types::boxed(ty) == ty;
        let bool_ = types::boxed(ty) == "java.lang.Boolean";
        let array = ty.strip_suffix("[]");
        self.push(items, "par", format!("({expr})$0"));
        self.push(items, "arg", format!("${{1:method}}({expr})$0"));
        self.push(items, "cast", format!("((${{1:Type}}) {expr})$0"));
        if bool_ {
            self.push(items, "not", format!("!{expr}$0"));
        }
        let optional = match ty {
            "int" => "OptionalInt.of",
            "long" => "OptionalLong.of",
            "double" => "OptionalDouble.of",
            _ if reference => "Optional.ofNullable",
            _ => "Optional.of",
        };
        self.push(items, "opt", format!("java.util.{optional}({expr})$0"));
        if ty == "java.lang.String" {
            let code = if w.libraries(f).release >= 15 {
                format!("{expr}.formatted($1)$0")
            } else {
                format!("String.format({expr}, $1)$0")
            };
            self.push(items, "format", code);
        }
        if reference {
            self.push(
                items,
                "reqnonnull",
                format!("java.util.Objects.requireNonNull({expr})$0"),
            );
        }
        if let Some(elem) = array {
            let objects = types::boxed(elem) == elem;
            if objects || matches!(elem, "int" | "long" | "double") {
                self.push(
                    items,
                    "stream",
                    format!("java.util.Arrays.stream({expr})$0"),
                );
            }
            if objects {
                self.push(
                    items,
                    "toList",
                    format!("java.util.Arrays.asList({expr})$0"),
                );
            }
        } else if self.prefix.starts_with("to")
            && w.supertype(f, ty, "java.util.Collection").is_some()
        {
            self.push(
                items,
                "toList",
                format!("new java.util.ArrayList<>({expr})$0"),
            );
            self.push(items, "toSet", format!("new java.util.HashSet<>({expr})$0"));
        }
        if !statement {
            return;
        }
        if bool_ {
            self.block(items, "if", format!("if ({expr})"));
            self.block(items, "else", format!("if (!{expr})"));
            self.block(items, "while", format!("while ({expr})"));
            self.line(items, "assert", format!("assert {expr}"));
        }
        if reference {
            self.block(items, "null", format!("if ({expr} == null)"));
            for key in ["nn", "notnull"] {
                self.block(items, key, format!("if ({expr} != null)"));
            }
            for key in ["inst", "instanceof"] {
                self.block(items, key, format!("if ({expr} instanceof ${{1:Type}})"));
            }
            self.block(items, "synchronized", format!("synchronized ({expr})"));
            if self.prefix.starts_with("th") && w.supertype(f, ty, "java.lang.Throwable").is_some()
            {
                self.line(items, "throw", format!("throw {expr}"));
            }
            if self.prefix.starts_with("tw")
                && w.supertype(f, ty, "java.lang.AutoCloseable").is_some()
                && let Some(local) = self.local_type(ty)
            {
                let name = self.local("resource");
                self.block(
                    items,
                    "twr",
                    format!("try ({local} ${{1:{name}}} = {expr})"),
                );
            }
        }
        if self.prefix.starts_with("re")
            && let Some(m) = f.enclosing_methods(at).next()
            && m.result != "void"
            && w.conversion(f, ty, &w.ty_at(f, at, &m.result))
                .is_some_and(|c| c < 40)
        {
            self.line(items, "return", format!("return {expr}"));
        }
        if self.prefix.starts_with("fo") || self.prefix.starts_with("it") {
            self.loop_over(items, &expr, ty, true)
        }
        self.line(items, "sout", format!("System.out.println({expr})"));
        self.line(items, "serr", format!("System.err.println({expr})"));
        self.line(
            items,
            "souf",
            format!("System.out.printf(\"%s%n\", {expr})"),
        );
        let label = escape(&raw.replace('\\', "\\\\").replace('"', "\\\""));
        self.line(
            items,
            "soutv",
            format!("System.out.println(\"{label} = \" + {expr})"),
        );
    }
}

impl World {
    pub(super) fn templates(
        &self,
        f: &File,
        key: usize,
        end: usize,
        prefix: &str,
        items: &mut Items,
    ) -> Option<()> {
        let t = &f.text;
        let at = t.index(key);
        let postfix = key > 0 && t.source[..key].ends_with('.');
        let token = t.tokens.get(at)?;
        if token.start() != key || token.end() != end {
            return None;
        }
        let mut start = key;
        let receiver = if postfix {
            let last = at.checked_sub(2)?;
            if t.word(at - 1) != "." || t.tokens.get(last)?.end() != key - 1 {
                return None;
            }
            let node = t
                .tree
                .get()?
                .root_node()
                .named_descendant_for_byte_range(t.tokens.get(last)?.start(), end)?;
            if !matches!(node.kind(), "field_access" | "scoped_type_identifier")
                || node.end_byte() != end
            {
                return None;
            }
            start = node.start_byte();
            Some(last)
        } else {
            None
        };
        let prev = t.word(t.index(start).checked_sub(1)?);
        let tail = &t.source[end..];
        let standalone = matches!(prev, "{" | ";" | "}")
            && (matches!(t.word(at + 1), "" | "}" | ";")
                || tail.split('\n').next()?.trim().is_empty());
        let statement = standalone && f.enclosing_methods(at).any(|m| !m.field());
        let slot = Slot {
            w: self,
            f,
            prefix,
            start,
            key,
            end,
        };
        if let Some(last) = receiver {
            slot.postfix(items, last, statement);
        } else if statement || standalone && f.template_declaration(at) {
            slot.live(items, at, statement);
        }
        Some(())
    }
}
