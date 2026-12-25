//! Language settings are per target. Reading a Scala CLI directive never
//! evaluates the source or enables downloads.
use crate::{analysis::World, syntax::File, text::Lang};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Default, Clone, Debug)]
pub struct Versions {
    scala: Option<String>,
    kotlin: Option<String>,
    module: Option<String>,
    flags: Vec<String>,
}

fn version(s: &str) -> Option<&str> {
    (s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_digit())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c)))
    .then_some(s)
}

impl Versions {
    pub fn options(options: &Value) -> Self {
        let read = |key: &str| version(options[key].as_str()?).map(str::to_owned);
        Self {
            flags: serde_json::from_value(options["kotlinFlags"].clone()).unwrap_or_default(),
            scala: read("scalaVersion"),
            kotlin: read("kotlinVersion"),
            module: options["kotlinModule"].as_str().map(str::to_owned),
        }
    }

    pub fn libraries<'a>(paths: impl Iterator<Item = &'a Path>) -> Self {
        let mut v = Self::default();
        for path in paths {
            let Some(name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".jar"))
            else {
                continue;
            };
            if name.ends_with("-sources") || name.ends_with("-javadoc") {
                continue;
            }
            let library = |prefix| version(name.strip_prefix(prefix)?).map(str::to_owned);
            // scala3-library also brings scala-library 2.13 onto the classpath.
            if v.scala.as_deref().is_none_or(|s| !s.starts_with('3')) {
                v.scala = library("scala3-library_3-")
                    .or(v.scala)
                    .or_else(|| library("scala-library-"));
            }
            if v.kotlin.is_none() {
                v.kotlin = library("kotlin-stdlib-");
            }
        }
        v
    }
}
fn directive(f: &File) -> Option<&str> {
    let source = &f.text.source;
    source
        .lines()
        .take(32)
        .take_while(|line| {
            let line = line.trim();
            line.is_empty() || line.starts_with("//") || line.starts_with("#!")
        })
        .find_map(|line| {
            let mut words = line.trim().strip_prefix("//>")?.split_whitespace();
            if words.next()? != "using" || words.next()? != "scala" {
                return None;
            }
            version(words.next()?.trim_matches('"'))
        })
}

impl World {
    pub(crate) fn kotlin_module(&self, uri: &str) -> &str {
        self.versions
            .module
            .as_deref()
            .or_else(|| self.target(uri)?.set.kotlin_module.as_deref())
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .unwrap_or("main")
    }
    pub(crate) fn languages<'a>(&'a self, uri: &str) -> (&'a str, &'a str) {
        let hints = &self.versions;
        let target = self.target(uri).map(|t| &t.set);
        let jars = &self.libs_at(uri).versions;
        let src = self.files.get(uri).filter(|f| f.text.lang == Lang::Scala);
        let scala = hints
            .scala
            .as_deref()
            .or_else(|| target.and_then(|s| version(s.scala.as_deref()?)))
            .or_else(|| src.and_then(|f| directive(f)))
            .or(jars.scala.as_deref())
            .unwrap_or_else(|| {
                if src.is_some_and(|f| f.scala3.is_some()) {
                    "3"
                } else {
                    "2.13"
                }
            });
        let kotlin = hints
            .kotlin
            .as_deref()
            .or_else(|| target.and_then(|s| version(s.kotlin.as_deref()?)))
            .or(jars.kotlin.as_deref())
            .unwrap_or("2.4");
        (scala, kotlin)
    }
    pub(crate) fn kotlin_errors(&self, f: &File, errors: &mut Vec<Value>) {
        if f.text.kotlin.is_empty() {
            return;
        }
        let (_, v) = self.languages(&f.uri);
        let mut digits = v.split('.').map(|s| s.parse::<u8>());
        let (Some(Ok(major)), Some(Ok(minor))) = (digits.next(), digits.next()) else {
            return;
        };
        let build = self.target(&f.uri).map(|t| &t.set.kotlin_flags);
        for &(feature, span) in &f.text.kotlin {
            let (level, name, flag) = feature.level();
            if (major, minor) >= (2, level)
                || self
                    .versions
                    .flags
                    .iter()
                    .chain(build.into_iter().flatten())
                    .any(|x| x == flag)
            {
                continue;
            }
            let start = span.start();
            let end = span.end().min(
                start
                    + match feature {
                        crate::text::Feature::Context => 7,
                        crate::text::Feature::Field => 5,
                        _ => span.end() - start,
                    },
            );
            errors.push(json!({"range":f.text.span(start..end),"severity":1,"code":"language-version","source":"java-lsp",
                "message":format!("Kotlin {v} does not enable {name} by default. Use Kotlin 2.{level} or a compiler supporting {flag}")}));
            if errors.len() >= 100 {
                break;
            }
        }
    }
    pub(crate) fn language_error(&self, f: &File) -> Option<Value> {
        if f.text.lang != Lang::Scala {
            return None;
        }
        let (v, _) = self.languages(&f.uri);
        if v.starts_with('3')
            && let Some(i) = f
                .bodies
                .iter()
                .find_map(|(&(i, _), b)| matches!(b, crate::syntax::Body::Lambda(..)).then_some(i))
        {
            return Some(json!({"range":f.text.range(i),"code":"language-version",
                "message":"Scala 3 requires parentheses around a typed lambda parameter",
                "source":"java-lsp","severity":1}));
        }
        let (token, required) = if let Some(i) = f.scala3
            && v.starts_with("2.")
        {
            (i, "3")
        } else if v.starts_with("2.12") {
            let i = (0..f.text.tokens.len()).find(|&i| {
                let w = f.text.word(i);
                w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('_')
            })?;
            (i, "2.13")
        } else {
            return None;
        };
        Some(
            json!({"range":f.text.range(token),"code":"language-version",
            "message":format!("This syntax requires Scala {required} or newer (target is Scala {v})"),
            "source":"java-lsp","severity":1}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_versions() {
        for names in [
            ["scala-library-2.13.16.jar", "scala3-library_3-3.3.6.jar"],
            ["scala3-library_3-3.3.6.jar", "scala-library-2.13.16.jar"],
        ] {
            let jars = names
                .into_iter()
                .chain(["kotlin-stdlib-jdk8-1.9.0.jar", "kotlin-stdlib-2.1.21.jar"]);
            let v = Versions::libraries(jars.map(Path::new));
            assert_eq!(v.scala.as_deref(), Some("3.3.6"));
            assert_eq!(v.kotlin.as_deref(), Some("2.1.21"));
        }
    }
}
