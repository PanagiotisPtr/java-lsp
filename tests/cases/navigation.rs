use super::*;

const API: &str = "file:///demo/API.java";
const BASE: &str = "package demo; public interface API<T> { T read(T item); }";
const PERSON: &str = r#"package demo;
public class Person implements API<String> {
 public String read(String s) { return s; }
 public int read(int n) { return n; }
 String other(Person src) {return src.read("x") + read("b");}
}"#;
const KOTLIN: &str = r#"package demo
class U : API<String> {
 override fun read(item: String): String = item
}
fun run(user: Person) = user.read("k")
"#;
const SCALA: &str = r#"package demo
class V extends API[String] {
 override def read(item: String): String = item
 def run(user: Person): String = user.read("s")
}"#;

fn setup() -> Client {
    let mut c = Client::start(Value::Null, Value::Null);
    c.open(API, BASE);
    c.open(J, PERSON);
    c.open(K, KOTLIN);
    c.open(S, SCALA);
    c.open("file:///demo/Child.java","package demo; class Child extends Person { @Override public String read(String x){return super.read(x);} }");
    c
}

#[test]
fn generic_subtypes_implementations_and_overloads() {
    let mut c = setup();
    for (uri, s, name, n) in [
        (API, BASE, "API<", 4),
        (API, BASE, "read", 4),
        (J, PERSON, "read(String", 1),
        (J, PERSON, "read(int", 0),
    ] {
        let implementations = c.call("textDocument/implementation", at(uri, s, name));
        assert_eq!(
            implementations.as_array().unwrap().len(),
            n,
            "{implementations}"
        );
    }
    let item = c.call("textDocument/prepareTypeHierarchy", at(API, BASE, "API<"));
    let subtypes = c.call("typeHierarchy/subtypes", json!({"item":item[0]}));
    assert_eq!(subtypes.as_array().unwrap().len(), 3);
    for child in subtypes.as_array().unwrap() {
        let parents = c.call("typeHierarchy/supertypes", json!({"item":child}));
        assert_eq!(parents[0]["uri"], API);
        assert_eq!(parents[0]["name"], "API");
    }
    c.shutdown()
}

#[test]
fn grouped_calls_and_stale_hierarchy_items() {
    let mut c = setup();
    let item = c.call(
        "textDocument/prepareCallHierarchy",
        at(J, PERSON, "read(String"),
    );
    let incoming = c.call("callHierarchy/incomingCalls", json!({"item":item[0]}));
    let callers = incoming.as_array().unwrap();
    assert_eq!(callers.len(), 4, "{incoming}");
    let other = callers
        .iter()
        .find(|x| x["from"]["name"] == "other")
        .unwrap();
    assert_eq!(other["fromRanges"].as_array().unwrap().len(), 2);
    let outgoing = c.call("callHierarchy/outgoingCalls", json!({"item":other["from"]}));
    assert_eq!(outgoing[0]["fromRanges"], other["fromRanges"]);
    assert_eq!(
        outgoing[0]["to"]["selectionRange"]["start"],
        pos(PERSON, "read(String")
    );
    c.change(
        J,
        2,
        json!([{"text":PERSON.replace("read(String","extract(String")}]),
    );
    assert!(
        c.response("callHierarchy/incomingCalls", json!({"item":item[0]}))
            .error
            .is_some()
    );
    c.shutdown()
}

#[test]
fn references_distinguish_overloads_aliases_and_named_parameters() {
    let mut c = setup();
    c.change(K,2,json!([{"text":"package client\nimport demo.Person as Member\nfun test(p: Member) = p.read(1)\nfun plus(first: Int, delta: Int) = first+delta\nfun next() = plus(first=1, delta=2)"}]));
    let local = "package demo; class App { void one(int x){ x++; use(x); } void two(int x){use(x);} void use(int n){} }";
    let u = "file:///demo/App.java";
    c.open(u, local);
    for (uri, s, name, n) in [
        (J, PERSON, "read(int", 1),
        (J, PERSON, "read(String", 4),
        (J, PERSON, "Person implements", 6),
    ] {
        let mut p = at(uri, s, name);
        p["context"] = json!({"includeDeclaration":false});
        let refs = c.call("textDocument/references", p);
        assert_eq!(refs.as_array().unwrap().len(), n, "{name} {refs}");
    }
    let highlights = c.call("textDocument/documentHighlight", at(u, local, "x++"));
    assert_eq!(highlights.as_array().unwrap().len(), 3);
    for (i, k) in [3, 3, 2].into_iter().enumerate() {
        assert_eq!(highlights[i]["kind"], k)
    }
    let uses=c.call("textDocument/references",json!({"textDocument":{"uri":K},"position":{"line":4,"character":28},"context":{"includeDeclaration":true}}));
    assert_eq!(uses.as_array().unwrap().len(), 3);
    c.shutdown()
}

#[test]
fn rename_a_generic_override_family_once() {
    let mut c = setup();
    for (uri, s, mark) in [
        (K, KOTLIN, "read(item"),
        (J, PERSON, "read(String"),
        (API, BASE, "read(T"),
    ] {
        let mut p = at(uri, s, mark);
        p["newName"] = json!("decode");
        let edit = c.call("textDocument/rename", p);
        let docs = edit["documentChanges"].as_array().unwrap();
        assert_eq!(docs.len(), 5);
        for (u, s, expected) in [
            (J, PERSON, 3),
            (S, SCALA, 2),
            (K, KOTLIN, 2),
            (API, BASE, 1),
        ] {
            let doc = docs.iter().find(|x| x["textDocument"]["uri"] == u).unwrap();
            let text = apply(s, &doc["edits"]);
            assert_eq!(text.matches("decode").count(), expected, "{text}");
            if u == J {
                assert!(text.contains("int read(int n)"))
            }
        }
    }
    c.shutdown()
}

#[test]
fn javadoc_links_disambiguate_by_erasure_and_ignore_example_text() {
    let mut c = Client::start(Value::Null, json!({"release":25,"offline":true}));
    let src = r#"package demo;
/// See 🌱 [Page#read(int)] and [Page].
/// `[Page#read(long)]` and [read](https://example.test).
/// ~~~java
/// {@link #read(byte)}
/// ~~~
class Page {
  String read(int i) {return "";}
  String read(long n) {return "";}
  String read(byte b) {return "";}
  /** {@link #read} and {@link #read(short)}.
   * {@code {@link #read(int x)}} and {@linkplain
   * Page#read(long n) read-label}.
   * @see Page#read(byte b)
   */
  void run() {}
}"#;
    c.open(J, src);
    for (from, to) in [
        ("read(int)]", "read(int i)"),
        ("Page].", "Page {"),
        ("read(long n) read-label", "read(long n) {"),
        ("read(byte b)\n", "read(byte b) {"),
    ] {
        let d = c.call("textDocument/definition", at(J, src, from));
        assert_eq!(d["range"]["start"], pos(src, to), "{from} {d}");
    }
    for from in [
        "read(long)]",
        "read](",
        "read(byte)}",
        "read(int x)",
        "read(short)",
        "read-label",
    ] {
        let d = c.call("textDocument/definition", at(J, src, from));
        assert!(d.is_null(), "{from} {d}");
    }
    let p = at(J, src, "read} and");
    let all = c.call("textDocument/definition", p.clone());
    assert_eq!(all.as_array().unwrap().len(), 3);
    assert!(c.call("textDocument/prepareRename", p).is_null());
    c.shutdown()
}
