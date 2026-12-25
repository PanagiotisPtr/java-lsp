//! Use one file identity for the disk index and every client spelling.
//! In particular Neovim uses lower-case escapes even for non-ASCII bytes.
use crate::workspace::Root;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_encode};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use url::Url;

const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

pub fn file_path(uri: &str) -> Option<PathBuf> {
    Url::parse(uri).ok()?.to_file_path().ok()
}
pub fn file_uri(path: &Path) -> Option<String> {
    path.is_absolute().then(|| {
        format!(
            "file://{}",
            percent_encode(path.as_os_str().as_encoded_bytes(), PATH)
        )
    })
}
pub fn dir_uri(path: &Path) -> Option<String> {
    let mut uri = file_uri(path)?;
    if !uri.ends_with('/') {
        uri.push('/');
    }
    Some(uri)
}

fn visit(params: &mut Value, mut map: impl FnMut(&mut String, bool)) {
    for field in ["textDocument", "item"] {
        if let Some(Value::String(uri)) = params.get_mut(field).and_then(|d| d.get_mut("uri")) {
            map(uri, false);
        }
    }
    if let Some(files) = params.get_mut("files").and_then(Value::as_array_mut) {
        for file in files {
            for field in ["oldUri", "newUri"] {
                if let Some(Value::String(uri)) = file.get_mut(field) {
                    map(uri, true);
                }
            }
        }
    }
}

pub fn normalize(params: &mut Value) {
    visit(params, |uri, _| {
        if let Some(s) = uri.strip_prefix("file:")
            && (!s.starts_with("///")
                || s.bytes()
                    .any(|b| !b.is_ascii_alphanumeric() && !b"/.-_~".contains(&b)))
            && let Some(canonical) = file_path(uri).and_then(|path| file_uri(&path))
        {
            *uri = canonical;
        }
    });
}

// Editors can open the same directory through a different path than the
// workspace root (for example /var and /private/var on macOS). Keep the
// index's path for scope checks, and return the open buffer's URI to the
// client. Resolve the parent once per open, never on a keystroke.
#[derive(Default)]
pub struct Documents {
    aliases: HashMap<String, String>,
    conflicts: HashSet<String>,
}

fn indexed(roots: &[Root], uri: &str) -> Option<String> {
    if roots.is_empty() || crate::text::Lang::from_uri(uri).is_none() {
        return None;
    }
    let path = file_path(uri)?;
    let parent = path.parent()?.canonicalize().ok()?;
    let root = roots
        .iter()
        .filter(|r| parent.starts_with(&r.physical))
        .max_by_key(|r| r.physical.as_os_str().len())?;
    // A symlink within one workspace must not transfer its files to another.
    if let Some(owner) = roots
        .iter()
        .filter(|r| path.starts_with(&r.path))
        .max_by_key(|r| r.path.as_os_str().len())
        && owner.path != root.path
    {
        return None;
    }
    let dir = root.path.join(parent.strip_prefix(&root.physical).ok()?);
    file_uri(&dir.join(path.file_name()?))
}

impl Documents {
    pub fn open(&mut self, roots: &[Root], uri: &str, active: impl Fn(&str) -> bool) -> bool {
        let Some(key) = indexed(roots, uri) else {
            return true;
        };
        if active(&key) && self.aliases.get(&key).unwrap_or(&key) != uri {
            self.conflicts.insert(uri.to_owned());
            return false;
        }
        if key != uri {
            self.aliases.insert(key, uri.to_owned());
        }
        true
    }

    pub fn conflicting(&self, uri: &str) -> bool {
        self.conflicts.contains(uri)
    }

    pub fn close(&mut self, uri: &str) {
        if !self.conflicts.remove(uri) {
            self.aliases.retain(|_, v| v != uri);
        }
    }

    pub fn key(&self, uri: &str) -> Option<&str> {
        self.aliases
            .iter()
            .find(|(_, s)| *s == uri)
            .map(|(key, _)| key.as_str())
    }

    pub fn request(&self, params: &mut Value, refactor: bool, roots: &[Root]) -> bool {
        let mut valid = !refactor
            || self.conflicts.is_empty()
                && self
                    .aliases
                    .iter()
                    .all(|(key, client)| indexed(roots, client).as_ref() == Some(key));
        if valid && (!self.aliases.is_empty() || !self.conflicts.is_empty() || refactor) {
            visit(params, |uri, file| {
                valid &= !self.conflicting(uri);
                if file && let Some(key) = indexed(roots, uri) {
                    *uri = key;
                } else if let Some(key) = self.key(uri) {
                    *uri = key.to_owned();
                }
                if refactor
                    && roots
                        .iter()
                        .any(|r| uri.starts_with(&r.uri) && !r.current())
                {
                    valid = false;
                }
            });
        }
        valid
    }

    pub fn output(&self, value: &mut Value) {
        if self.aliases.is_empty() {
            return;
        }
        match value {
            Value::Array(values) => values.iter_mut().for_each(|v| self.output(v)),
            Value::Object(object) => {
                if let Some(Value::Object(changes)) = object.get_mut("changes") {
                    for (index, client) in &self.aliases {
                        if let Some(edits) = changes.remove(index) {
                            changes.insert(client.clone(), edits);
                        }
                    }
                }
                // Renaming a public class should keep the buffer's directory.
                if let Some(old) = object.get("oldUri").and_then(Value::as_str)
                    && let Some(alias) = self.aliases.get(old)
                    && let Some(new) = object.get("newUri").and_then(Value::as_str)
                    && let Some((parent, _)) = alias.rsplit_once('/')
                    && let Some((dir, name)) = new.rsplit_once('/')
                    && old.rsplit_once('/').is_some_and(|(path, _)| path == dir)
                {
                    object.insert("newUri".into(), Value::String(format!("{parent}/{name}")));
                }
                for (field, v) in object.iter_mut() {
                    match field.as_str() {
                        "uri" | "targetUri" | "oldUri" => {
                            if let Some(uri) = v.as_str().and_then(|u| self.aliases.get(u)) {
                                *v = Value::String(uri.clone());
                            }
                        }
                        "data" | "edits" | "changes" => (),
                        _ if v.is_object() || v.is_array() => self.output(v),
                        _ => (),
                    }
                }
            }
            _ => (),
        }
    }
}

#[test]
fn one_key_for_unicode_and_reserved_path_characters() {
    let path = Path::new("/work/a[2]!é%20/@Foo.java");
    let expected = "file:///work/a%5B2%5D%21%C3%A9%2520/%40Foo.java";
    assert_eq!(file_uri(path).as_deref(), Some(expected));
    assert_eq!(file_path(expected).as_deref(), Some(path));
    let mut p = serde_json::json!({"textDocument":{"uri":"file:///work/a%5b2%5d!%c3%a9%2520/@Foo.java"},
      "item":{"uri":"untitled:123"},"files":[{"oldUri":"file:///work/a[2]!é%2520/@Foo.java"}]});
    normalize(&mut p);
    assert_eq!(p["textDocument"]["uri"], expected);
    assert_eq!(p["files"][0]["oldUri"], expected);
    assert_eq!(p["item"]["uri"], "untitled:123");
}
