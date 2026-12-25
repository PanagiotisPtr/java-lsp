//! JPMS readability and qualified exports. A module descriptor in an open
//! buffer overrides the one on disk in the same revision as its callers.
use crate::{analysis::World, binary::Libraries, syntax::File};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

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
    pub fn from_source(file: &File) -> Option<Self> {
        let t = &file.text;
        let n = t.tokens.len();
        let start = (0..n).find(|&i| t.word(i) == "module")? + 1;
        let open = (start..n).find(|&i| t.word(i) == "{")?;
        let text = |r: std::ops::Range<usize>| r.map(|i| t.word(i)).collect::<String>();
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
                    while matches!(t.word(j), "static" | "transitive") {
                        transitive |= t.word(j) == "transitive";
                        j += 1
                    }
                    if j < end {
                        m.requires.push((text(j..end), transitive))
                    }
                }
                "exports" => {
                    let to = (i + 1..end).find(|&j| t.word(j) == "to").unwrap_or(end);
                    let targets = if to == end {
                        vec![]
                    } else {
                        text(to + 1..end).split(',').map(str::to_owned).collect()
                    };
                    m.exports.insert(text(i + 1..to), targets);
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

    fn reads(&self, libs: &Libraries, from: &Module, name: &str) -> bool {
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
                if let Some(next) = self
                    .modules
                    .values()
                    .map(|m| m.as_ref())
                    .chain(libs.modules())
                    .find(|m| &m.name == dep)
                {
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
            || module.permits(pkg, Some(&from.name)) && self.reads(libs, from, &module.name)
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
