//! Generate Java members from the current class outline. Return an ordinary
//! versioned workspace edit so clients can preview, apply and undo atomically.
mod methods;
use super::{
    extract::{EditResult, indent},
    *,
};
use crate::syntax::{Class, java_accessors};

struct Generator<'a> {
    w: &'a World,
    f: &'a File,
    class: &'a Class,
    fields: Vec<&'a Method>,
    bodies: Vec<String>,
    watch: BTreeSet<String>,
}

impl World {
    pub(in crate::analysis) fn declaration_bodies(
        &self,
        f: &File,
        class: &Class,
        at: usize,
        prefix: &str,
        annotated: bool,
    ) -> Vec<String> {
        let mut g = Generator::new(self, f, class);
        if !annotated {
            // The parser can treat an unfinished method as a new field.
            g.fields.retain(|m| !m.span.contains(&at));
            g.accessors("accessors", Some(prefix));
        }
        let _ = g.methods("override", &Value::Null, Some(prefix));
        g.bodies
    }
}

impl<'a> Generator<'a> {
    fn new(w: &'a World, f: &'a File, class: &'a Class) -> Self {
        let fields = f
            .methods
            .iter()
            .filter(|m| {
                m.owner == class.name && m.field() && !m.static_() && m.origin == Origin::Declared
            })
            .collect();
        Self {
            w,
            class,
            f,
            fields,
            bodies: vec![],
            watch: BTreeSet::new(),
        }
    }
}

impl Search<'_> {
    pub(in crate::analysis) fn generation_actions(
        &self,
        f: &File,
        p: &Value,
        actions: &mut Vec<Value>,
    ) {
        let position = &p["range"]["start"];
        if let Some(at) = f.text.offset(position).map(|pos| f.text.index(pos))
            && let Some(field) = f
                .methods
                .iter()
                .find(|m| m.field() && !m.static_() && m.span.contains(&at))
            && let Ok(edit) = self.generate(
                f,
                &json!({"position":position,"kind":"delegate","fields":[field.name]}),
            )
        {
            actions.push(json!({"title":format!("Delegate missing methods to '{}'",field.name),"kind":"source.generate","edit":edit}));
        }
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
        if p.get("version")
            .or_else(|| p["textDocument"].get("version"))
            .is_some_and(|v| !v.is_null() && v != &json!(f.ver))
        {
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
        let mut g = Generator::new(self.w, f, class);
        if let Some(selected) = p.get("fields") {
            let list = selected
                .as_array()
                .ok_or("Expected a list of field names")?;
            g.fields.retain(|m| list.iter().any(|v| v == &m.name));
            if g.fields.len() != list.len() {
                return Err("Unknown, static or duplicate field");
            }
        }
        let kind = p["kind"].as_str().ok_or("Choose what to generate")?;
        let mut constructor = false;
        if matches!(kind, "implement" | "override" | "delegate") {
            g.methods(kind, &p["methods"], None)?;
        } else {
            if g.fields.is_empty() {
                return Err("No instance fields selected");
            }
            match kind {
                "getters" | "setters" | "accessors" => g.accessors(kind, None),
                "toString" => g.display(),
                "equalsHashCode" => g.equality(),
                "constructor" => constructor = g.constructor(),
                "all" => {
                    constructor = g.constructor();
                    g.accessors("accessors", None);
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
        patch.watch.extend(g.watch);
        f.insert_members(class, g.bodies, &mut patch)?;
        patch.finish(self)
    }
}

impl Generator<'_> {
    fn exists(&self, name: &str, args: &[&str], ctor: bool) -> bool {
        let erased = |ty: &str| {
            types::erase(
                &self
                    .w
                    .scoped_ty(self.f, self.class.token, &self.class.name, ty)
                    .replace("...", "[]"),
            )
        };
        self.f.methods.iter().any(|m| {
            m.owner == self.class.name
                && !m.field()
                && m.name == name
                && m.flags.contains(Flags::CTOR) == ctor
                && m.args.len() == args.len()
                && m.args.iter().zip(args).all(|(a, b)| erased(a) == erased(b))
        })
    }
    fn has_overload(&self, name: &str, count: usize) -> bool {
        self.w
            .select_members(
                self.f,
                self.class.token,
                &Site::instance(&self.class.name),
                false,
                false,
                Some(name),
            )
            .iter()
            .any(|v| !v.m.field() && v.m.name == name && v.m.args.len() == count)
    }
    fn constructor(&mut self) -> bool {
        let name = simple(&self.class.name);
        let fields = self
            .fields
            .iter()
            .filter(|m| !m.flags.contains(Flags::FINAL) || m.body.is_empty())
            .collect::<Vec<_>>();
        if fields.is_empty()
            || self.exists(
                name,
                &fields.iter().map(|m| m.result.as_str()).collect::<Vec<_>>(),
                true,
            )
        {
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
    fn accessors(&mut self, kind: &str, prefix: Option<&str>) {
        for m in &self.fields {
            let name = &m.name;
            let ty = &m.result;
            let (get, set) = java_accessors(name, ty);
            // While completing, a method from a parent may be final or
            // have a different result. Offer it as an override instead.
            let eligible = |name: &str, arity: usize| {
                prefix.is_none_or(|s| {
                    completion::quality(name, s).is_some() && !self.has_overload(name, arity)
                })
            };
            let getter = kind != "setters" && eligible(&get, 0) && !self.exists(&get, &[], false);
            let setter = kind != "getters"
                && !m.flags.contains(Flags::FINAL)
                && eligible(&set, 1)
                && !self.exists(&set, &[ty], false);
            if getter {
                self.bodies.push(format!(
                    "public {ty} {get}() {{\n    return this.{name};\n}}"
                ));
            }
            if setter {
                if self.has_overload(&set, 1) {
                    self.watch.insert(set.clone());
                }
                self.bodies.push(format!(
                    "public void {set}({ty} {name}) {{\n    this.{name} = {name};\n}}"
                ));
            }
        }
    }
    fn display(&mut self) {
        if self.exists("toString", &[], false) {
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
        if self.exists("equals", &["java.lang.Object"], false)
            || self.exists("hashCode", &[], false)
        {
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
