//! Generate Java members from the current class outline. Return an ordinary
//! versioned workspace edit so clients can preview, apply and undo atomically.
use super::{
    extract::{EditResult, indent},
    *,
};
use crate::syntax::{Class, java_accessors};

struct Generator<'a> {
    f: &'a File,
    class: &'a Class,
    fields: Vec<&'a Method>,
    bodies: Vec<String>,
}

impl Search<'_> {
    pub(in crate::analysis) fn generation_actions(
        &self,
        f: &File,
        p: &Value,
        actions: &mut Vec<Value>,
    ) {
        for (kind, title) in [
            ("accessors", "Generate getters and setters"),
            ("constructor", "Generate constructor"),
            ("equalsHashCode", "Generate equals() and hashCode()"),
            ("toString", "Generate toString()"),
            ("implement", "Implement missing methods"),
        ] {
            if let Ok(edit) = self.generate(f, &json!({"position":p["range"]["start"],"kind":kind}))
            {
                actions.push(json!({"title":title,"kind":"source.generate","edit":edit}));
            }
        }
    }

    pub(in crate::analysis) fn generate(&self, f: &File, p: &Value) -> EditResult<Value> {
        self.ready(f)?;
        let t = &f.text;
        if t.lang != Lang::Java || !t.errors.is_empty() || f.ver.is_none() {
            return Err("Open a Java class without syntax errors");
        }
        if p.get("version").is_some_and(|v| v != &json!(f.ver)) {
            return Err("Document version changed");
        }
        let at = t.offset(&p["position"]).ok_or("Missing class position")?;
        let i = t.index(at);
        let class = f
            .owner(i)
            .filter(|c| {
                !c.flags
                    .intersects(Flags::INTERFACE | Flags::RECORD | Flags::ENUM | Flags::ANNOTATION)
                    && !c.body.is_empty()
                    && c.body.end <= t.tokens.len()
                    && t.word(c.body.end - 1) == "}"
                    && t.word(c.token) == simple(&c.name)
            })
            .ok_or("Choose a Java class")?;
        let mut fields = f
            .methods
            .iter()
            .filter(|m| {
                m.owner == class.name && m.field() && !m.static_() && m.origin == Origin::Declared
            })
            .collect::<Vec<_>>();
        if let Some(selected) = p.get("fields") {
            let list = selected
                .as_array()
                .ok_or("Expected a list of field names")?;
            fields.retain(|m| list.iter().any(|v| v == &m.name));
            if fields.len() != list.len() {
                return Err("Unknown, static or duplicate field");
            }
        }
        let mut g = Generator {
            class,
            f,
            fields,
            bodies: vec![],
        };
        let kind = p["kind"].as_str().ok_or("Choose what to generate")?;
        let mut constructor = false;
        if matches!(kind, "implement" | "override") {
            let methods = self
                .w
                .members(f, i, &Site::instance(&class.name), false, false);
            g.overrides(methods, kind == "implement", &p["methods"])?;
        } else {
            if g.fields.is_empty() {
                return Err("No instance fields selected");
            }
            match kind {
                "getters" | "setters" | "accessors" => g.accessors(kind),
                "toString" => g.display(),
                "equalsHashCode" => g.equality(),
                "constructor" => constructor = g.constructor(),
                "all" => {
                    constructor = g.constructor();
                    g.accessors("accessors");
                    g.equality();
                    g.display()
                }
                _ => return Err("Unknown generation kind"),
            }
        }
        let mut patch = Patch::default();
        if constructor {
            patch.signature(f, class.token);
        }
        f.insert_members(class, g.bodies, &mut patch)?;
        patch.finish(self)
    }
}

impl Generator<'_> {
    fn exists(&self, name: &str, arity: usize) -> bool {
        self.f.methods.iter().any(|m| {
            m.owner == self.class.name && !m.field() && m.name == name && m.args.len() == arity
        })
    }
    fn constructor(&mut self) -> bool {
        let name = simple(&self.class.name);
        let fields = self
            .fields
            .iter()
            .filter(|m| !m.flags.contains(Flags::FINAL) || m.body.is_empty())
            .collect::<Vec<_>>();
        if fields.is_empty() || self.exists(name, fields.len()) {
            return false;
        }
        let params = fields
            .iter()
            .map(|m| format!("{} {}", m.result, m.name))
            .collect::<Vec<_>>()
            .join(", ");
        let mut code = format!("public {name}({params}) {{");
        for m in fields {
            code.push_str(&format!("\n    this.{0} = {0};", m.name))
        }
        self.bodies.push(code + "\n}");
        true
    }
    fn accessors(&mut self, kind: &str) {
        for m in &self.fields {
            let name = &m.name;
            let ty = &m.result;
            let (get, set) = java_accessors(name, ty);
            if kind != "setters" && !self.exists(&get, 0) {
                self.bodies.push(format!(
                    "public {ty} {get}() {{\n    return this.{name};\n}}"
                ));
            }
            if kind != "getters" && !m.flags.contains(Flags::FINAL) && !self.exists(&set, 1) {
                self.bodies.push(format!(
                    "public void {set}({ty} {name}) {{\n    this.{name} = {name};\n}}"
                ));
            }
        }
    }
    fn display(&mut self) {
        if self.exists("toString", 0) {
            return;
        }
        let items = self
            .fields
            .iter()
            .map(|m| {
                let value = array_op(m, "toString").unwrap_or_else(|| format!("this.{}", m.name));
                format!("{}=\" + {value}", m.name)
            })
            .collect::<Vec<_>>()
            .join(" + \", ");
        let name = simple(&self.class.name);
        self.bodies.push(format!(
            "@Override\npublic String toString() {{\n    return \"{name}{{{items} + \"}}\";\n}}"
        ));
    }
    fn equality(&mut self) {
        if self.exists("equals", 1) || self.exists("hashCode", 0) {
            return;
        }
        let mut name = simple(&self.class.name).to_owned();
        if !self.class.types.is_empty() {
            name.push_str(&format!(
                "<{}>",
                vec!["?"; self.class.types.len()].join(", ")
            ));
        }
        let mut tests = vec![];
        let mut hashes = vec![];
        for m in &self.fields {
            let n = &m.name;
            let args = format!("this.{n}, other.{n}");
            tests.push(match m.result.as_str() {
                "boolean" | "int" | "long" | "byte" | "short" | "char" => {
                    format!("this.{n} == other.{n}")
                }
                "float" => format!("Float.compare({args}) == 0"),
                "double" => format!("Double.compare({args}) == 0"),
                ty if ty.ends_with("[]") => format!("java.util.Objects.deepEquals({args})"),
                _ => format!("java.util.Objects.equals({args})"),
            });
            hashes.push(array_op(m, "hashCode").unwrap_or_else(|| format!("this.{n}")));
        }
        self.bodies.push(format!("@Override\npublic boolean equals(Object obj) {{\n    if (this == obj) return true;\n    if (obj == null || getClass() != obj.getClass()) return false;\n    {name} other = ({name}) obj;\n    return {};\n}}",tests.join("\n        && ")));
        self.bodies.push(format!(
            "@Override\npublic int hashCode() {{\n    return java.util.Objects.hash({});\n}}",
            hashes.join(", ")
        ));
    }
    fn overrides(
        &mut self,
        methods: Vec<Member<'_>>,
        implement: bool,
        selected: &Value,
    ) -> EditResult<()> {
        if !implement && !selected.is_array() {
            return Err("Choose methods to override");
        }
        for item in methods {
            let m = &item.m;
            if m.owner == self.class.name
                || m.field()
                || m.flags
                    .intersects(Flags::FINAL | Flags::STATIC | Flags::PRIVATE | Flags::CTOR)
                || implement && !m.flags.contains(Flags::ABSTRACT)
                || !selected.is_null()
                    && selected
                        .as_array()
                        .is_none_or(|a| !a.iter().any(|s| s == &m.name))
            {
                continue;
            }
            let (args, result) = m.signature();
            let names = (0..args.len())
                .map(|i| {
                    item.param_name(i)
                        .filter(|n| identifier(n, Lang::Java))
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("arg{i}"))
                })
                .collect::<Vec<_>>();
            let params = args
                .iter()
                .zip(&names)
                .map(|(ty, name)| format!("{} {name}", ty.replace('$', ".")))
                .collect::<Vec<_>>()
                .join(", ");
            let type_vars = if m.types.is_empty() {
                String::new()
            } else {
                let list = m
                    .types
                    .iter()
                    .map(|v| {
                        if v.bounds.is_empty() {
                            v.name.clone()
                        } else {
                            format!("{} extends {}", v.name, v.bounds.join(" & "))
                        }
                    })
                    .collect::<Vec<_>>();
                format!("<{}> ", list.join(", "))
            };
            let name = &m.name;
            let result = result.replace('$', ".");
            if !identifier(name, Lang::Java) {
                continue;
            }
            let body = if m.flags.contains(Flags::ABSTRACT) {
                format!("throw new UnsupportedOperationException(\"{name}\");")
            } else {
                let ret = if result == "void" { "" } else { "return " };
                format!("{ret}super.{name}({});", names.join(", "))
            };
            self.bodies.push(format!(
                "@Override\npublic {type_vars}{result} {name}({params}) {{\n    {body}\n}}"
            ));
        }
        Ok(())
    }
}

impl File {
    pub(super) fn insert_members(
        &self,
        class: &Class,
        bodies: Vec<String>,
        patch: &mut Patch,
    ) -> EditResult<()> {
        if bodies.is_empty() {
            return Err("No missing members to generate");
        }
        let t = &self.text;
        let pos = t.tokens[class.body.end - 1].start();
        let outer = indent(t, t.tokens[class.token].start());
        let unit = if outer.contains('\t') { "\t" } else { "    " };
        let inner = format!("{outer}{unit}");
        let nl = t.line_ending();
        let start = pos - indent(t, pos).len();
        let start = if t.line_start(t.row(pos)) == start {
            start
        } else {
            pos
        };
        let mut code = String::new();
        if start == pos && t.line_start(t.row(pos)) != pos {
            code.push_str(nl)
        }
        for member in bodies {
            if !code.is_empty() || class.body.len() > 2 {
                code.push_str(nl)
            }
            for line in member.lines() {
                code.push_str(&inner);
                code.push_str(&line.replace("    ", unit));
                code.push_str(nl);
            }
        }
        if start == pos && t.line_start(t.row(pos)) != pos {
            code.push_str(outer)
        }
        patch.edit(self, start..start, code)
    }
}

fn array_op(m: &Method, op: &str) -> Option<String> {
    m.result.strip_suffix("[]").map(|ty| {
        let op = if ty.ends_with("[]") {
            if op == "hashCode" {
                "deepHashCode"
            } else {
                "deepToString"
            }
        } else {
            op
        };
        format!("java.util.Arrays.{op}(this.{})", m.name)
    })
}
