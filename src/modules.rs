//! JPMS readability and qualified exports. A module descriptor in an open
//! buffer overrides the one on disk in the same revision as its callers.
use crate::{analysis::World, binary::Libraries, syntax::File};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
};

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct Module {
    pub name: String,
    pub requires: Vec<(String, bool)>,
    pub exports: BTreeMap<String, Vec<String>>,
    pub automatic: bool,
    pub platform: bool,
    pub null_scope: crate::syntax::Flags,
}
impl Module {
    pub fn declaration(file: &File) -> Option<Range<usize>> {
        let t = &file.text;
        let after = file.imports.last().map_or(0, |imp| imp.span.end);
        let start = (after..t.tokens.len())
            .find(|&i| t.word(i) == "module" && crate::syntax::id(t.word(i + 1)))?
            + 1;
        let open = (start..t.tokens.len()).find(|&i| t.word(i) == "{")?;
        Some(start..open)
    }
    pub fn from_source(file: &File) -> Option<Self> {
        Self::parse(file, |_, _| {})
    }
    pub fn parse(file: &File, mut visit: impl FnMut(Range<usize>, bool)) -> Option<Self> {
        let t = &file.text;
        let n = t.tokens.len();
        let Range { start, end: open } = Self::declaration(file)?;
        visit(start..open, true);
        let text = |r: Range<usize>| r.map(|i| t.word(i)).collect::<String>();
        let mut m = Self {
            name: text(start..open),
            null_scope: file.null_scope(0..start),
            ..Self::default()
        };
        let mut i = open + 1;
        while i < n {
            let end = (i..n).find(|&j| t.word(j) == ";").unwrap_or(n);
            match t.word(i) {
                "requires" => {
                    let mut transitive = false;
                    let mut j = i + 1;
                    while j + 1 < end
                        && matches!(t.word(j), "static" | "transitive")
                        && t.word(j + 1) != "."
                    {
                        transitive |= t.word(j) == "transitive";
                        j += 1
                    }
                    if j < end {
                        visit(j..end, false);
                        m.requires.push((text(j..end), transitive))
                    }
                }
                "exports" | "opens" => {
                    let to = (i + 2..end)
                        .find(|&j| t.word(j) == "to" && t.word(j - 1) != ".")
                        .unwrap_or(end);
                    let mut targets = vec![];
                    let mut start = to + 1;
                    for stop in (start..end).filter(|&j| t.word(j) == ",").chain([end]) {
                        if start < stop {
                            visit(start..stop, false);
                            targets.push(text(start..stop));
                        }
                        start = stop + 1;
                    }
                    if t.word(i) == "exports" {
                        m.exports.insert(text(i + 1..to), targets);
                    }
                }
                _ => (),
            }
            i = end + 1
        }
        Some(m)
    }
    pub fn permits(&self, pkg: &str, consumer: Option<&str>) -> bool {
        self.automatic
            || self.exports.get(pkg).is_some_and(|targets| {
                targets.is_empty() || targets.iter().any(|name| Some(name.as_str()) == consumer)
            })
    }
}

impl World {
    pub fn module(&self, uri: &str) -> Option<&Module> {
        self.modules
            .iter()
            .filter(|(root, _)| uri.starts_with(root.as_str()))
            .max_by_key(|(root, _)| root.len())
            .map(|(_, m)| m.as_ref())
    }

    pub(crate) fn reads(&self, libs: &Libraries, uri: &str, from: &Module, name: &str) -> bool {
        if from.name == name || name == "java.base" || from.automatic {
            return true;
        }
        let mut seen = HashSet::new();
        let mut stack = vec![from];
        while let Some(module) = stack.pop() {
            if !seen.insert(module.name.as_str()) {
                continue;
            }
            for (dep, transitive) in &module.requires {
                if module.name != from.name && !transitive {
                    continue;
                }
                if dep == name {
                    return true;
                }
                let source = if let Some(caller) = self.files.get(uri) {
                    self.source_modules(caller)
                        .map(|(_, m)| m)
                        .find(|m| &m.name == dep)
                } else {
                    self.modules
                        .values()
                        .map(|m| m.as_ref())
                        .find(|m| &m.name == dep)
                };
                if let Some(next) = source.or_else(|| libs.modules().find(|m| &m.name == dep)) {
                    stack.push(next)
                }
            }
        }
        false
    }

    pub fn can_read(&self, libs: &Libraries, uri: &str, module: &Module, pkg: &str) -> bool {
        if libs.release > 0 && libs.release < 9 {
            return true;
        }
        let Some(from) = self.module(uri) else {
            return !module.platform || module.permits(pkg, None);
        };
        from.name == module.name
            || module.permits(pkg, Some(&from.name)) && self.reads(libs, uri, from, &module.name)
    }
}

#[test]
fn qualified_exports_and_transitive_edges() {
    use crate::text::{Lang, Text};
    use std::sync::Arc;
    let mut w = World::default();
    for (name, src) in [
        ("one", "module one {exports api to two, three;}"),
        ("two", "module two {requires transitive one;}"),
        ("three", "module three {requires two;}"),
        ("four", "module four {requires one;}"),
    ] {
        let file = File::parse(
            &format!("file:///{name}/module-info.java"),
            Text::new(src.into(), Lang::Java),
            None,
        );
        w.insert(Arc::new(file))
    }
    let one = w.module("file:///one/Foo.java").unwrap();
    assert!(w.can_read(&w.libs, "file:///three/App.java", one, "api"));
    assert!(!w.can_read(&w.libs, "file:///three/App.java", one, "internal"));
    assert!(!w.can_read(&w.libs, "file:///four/App.java", one, "api"));
}

#[test]
fn compact_outline_and_contextual_identifiers() {
    use crate::{
        syntax::Flags,
        text::{Lang, Text},
    };
    let parse = |s: &str| {
        File::parse(
            "file:///example/Starter.java",
            Text::new(s.into(), Lang::Java),
            None,
        )
    };
    let file = parse(
        "import module.lib.Type; import module /* gap */ java.sql;\nrecord Line(int x) {} int n=2; void main(){ IO.println(n); }",
    );
    assert!(file.compact());
    assert!(file.text.errors.is_empty(), "{:?}", file.text.errors);
    assert_eq!(file.imports[0].path, "module.lib.Type");
    assert_eq!(
        file.module_imports().collect::<Vec<_>>(),
        ["java.base", "java.sql"]
    );
    assert_eq!(file.classes[1].name, "Starter.Line");
    for key in ["n", "main"] {
        let member = file.methods.iter().find(|m| m.name == key).unwrap();
        assert_eq!(member.owner, "Starter");
        assert!(!member.flags.contains(Flags::STATIC));
    }
    let file = parse(
        "import module java.base; module shop {requires transitive.lib; exports api.to.users to a.b, c; opens internal to reflect;}",
    );
    let m = Module::from_source(&file).unwrap();
    assert_eq!(m.name, "shop");
    assert_eq!(m.requires, [("transitive.lib".into(), false)]);
    assert_eq!(m.exports["api.to.users"], ["a.b", "c"]);
    assert!(!m.exports.contains_key("internal"));
    assert!(!parse("class Example{ void main(){} }").compact());
    assert!(
        parse("import module java.; class Example {}")
            .module_imports()
            .next()
            .is_none()
    );
}
