//! Use one file identity for the disk index and every client spelling.
//! In particular Neovim uses lower-case escapes even for non-ASCII bytes.
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_encode};
use serde_json::Value;
use std::path::{Path, PathBuf};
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

pub fn normalize(params: &mut Value) {
    fn key(value: Option<&mut Value>) {
        if let Some(Value::String(uri)) = value
            && let Some(s) = uri.strip_prefix("file:")
            && (!s.starts_with("///")
                || s.bytes()
                    .any(|b| !b.is_ascii_alphanumeric() && !b"/.-_~".contains(&b)))
            && let Some(canonical) = file_path(uri).and_then(|path| file_uri(&path))
        {
            *uri = canonical;
        }
    }
    for field in ["textDocument", "item"] {
        key(params.get_mut(field).and_then(|d| d.get_mut("uri")));
    }
    if let Some(files) = params.get_mut("files").and_then(Value::as_array_mut) {
        for file in files {
            key(file.get_mut("oldUri"));
            key(file.get_mut("newUri"));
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
