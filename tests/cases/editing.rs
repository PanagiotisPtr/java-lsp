use super::*;

#[test]
fn formatted_document_preserves_unicode_imports_comments_and_crlf() {
    let mut c = Client::start(Value::Null, Value::Null);
    let s = "import java.util.List;\r\n/*😀*/ class Demo{void go(int count,String who) { }\r\nvoid f(){String data=\"😀\";go(1,\"me\");}\r\n}\r\n";
    c.open(J, s);
    let p = json!({"textDocument":{"uri":J},"options":{"tabSize":4,"insertSpaces":true}});
    let edits = c.call("textDocument/formatting", p.clone());
    let out = apply(s, &edits);
    for preserved in [
        "import java.util.List;",
        "/*😀*/",
        "class Demo {",
        "\r\n    void go(",
        "go(1, \"me\");",
        "\"😀\"",
    ] {
        assert!(out.contains(preserved), "{out}")
    }
    assert!(!out.replace("\r\n", "").contains('\n'));
    c.change(
        J,
        2,
        json!([{"range":edits[0]["range"],"text":edits[0]["newText"]}]),
    );
    assert_eq!(c.call("textDocument/formatting", p.clone()), json!([]));
    c.change(J, 3, json!([{"text":"class A { int uh( " }]));
    assert_eq!(c.call("textDocument/formatting", p), json!([]));
    c.shutdown()
}

#[test]
fn semantic_delta_ranges_folds_and_symbols() {
    let mut c = Client::init(
        json!({"capabilities":{"textDocument":{"documentSymbol":{"hierarchicalDocumentSymbolSupport":true}}}}),
    );
    let s = "package p;\n/*😀*/ class Demo {\n    final String name = \"😀\";\n    int count(int n) {return n+1;}\n}\n";
    c.open(J, s);
    let p = json!({"textDocument":{"uri":J}});
    let symbols = c.call("textDocument/documentSymbol", p.clone());
    assert_eq!(symbols[0]["name"], "Demo");
    assert_eq!(symbols[0]["children"][1]["name"], "count");
    let result = c.call("textDocument/semanticTokens/full", p.clone());
    let mut tokens = vec![];
    let (mut row, mut col) = (0, 0);
    for item in result["data"].as_array().unwrap().as_chunks::<5>().0 {
        let diff = item[0].as_u64().unwrap();
        row += diff;
        if diff > 0 {
            col = 0
        }
        col += item[1].as_u64().unwrap();
        let size = item[2].as_u64().unwrap();
        let at = |n| byte(s, &json!({"line":row,"character":n}));
        tokens.push((
            &s[at(col)..at(col + size)],
            item[3].as_u64().unwrap(),
            item[4].as_u64().unwrap(),
        ))
    }
    for expected in [
        ("Demo", 1, 1),
        ("name", 7, 3),
        ("count", 9, 1),
        ("n", 5, 0),
        ("/*😀*/", 12, 0),
        ("\"😀\"", 13, 0),
    ] {
        assert!(tokens.contains(&expected), "{tokens:?}")
    }
    let folds = c.call("textDocument/foldingRange", p.clone());
    assert_eq!(folds[0]["startLine"], 1);
    let mut p = p;
    p["positions"] = json!([pos(s, "count")]);
    let selected = c.call("textDocument/selectionRange", p.clone());
    assert_eq!(selected[0]["range"]["start"], pos(s, "count"));
    assert!(selected[0]["parent"]["range"].is_object());
    p["range"] = json!({"start":pos(s,"count"),"end":pos(s,"(int")});
    let limited = c.call("textDocument/semanticTokens/range", p);
    assert_eq!(limited["data"].as_array().unwrap().len(), 5);
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn hints_pull_diagnostics_and_dependent_results() {
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"diagnostic":{}}}}));
    c.ready();
    let code = "import java.util.List; class Test { void go(int count, String what){} void run(){ var names = List.of(\"x\"); go(2, \"ok\"); } }";
    c.open(J, code);
    let mut p = json!({"textDocument":{"uri":J}});
    let hints = c.call("textDocument/inlayHint", p.clone());
    assert!(
        hints[0]["label"]
            .as_str()
            .is_some_and(|s| s.contains("List<String>")),
        "{hints}"
    );
    assert_eq!(hints[1]["label"], "count:");
    assert_eq!(hints[2]["label"], "what:");
    let diags = c.call("textDocument/diagnostic", p.clone());
    assert_eq!(diags["items"], json!([]));
    p["previousResultId"] = diags["resultId"].clone();
    assert_eq!(
        c.call("textDocument/diagnostic", p.clone())["kind"],
        "unchanged"
    );
    c.change(J, 2, json!([{"text":code.replace("go(2","go(false")}]));
    let next = c.call("textDocument/diagnostic", p);
    assert_eq!(next["kind"], "full");
    assert!(
        !c.notes
            .iter()
            .any(|n| n.method == "textDocument/publishDiagnostics")
    );
    assert_ne!(next["resultId"], diags["resultId"]);
    assert!(!next["items"].as_array().unwrap().is_empty());
    c.notify("textDocument/didClose", json!({"textDocument":{"uri":J}}));
    let retry = json!({"textDocument":{"uri":J}, "previousResultId":next["resultId"]});
    assert_eq!(
        c.call("textDocument/diagnostic", retry),
        json!({"kind":"full","items":[]})
    );
    c.shutdown()
}

fn complete(c: &mut Client, u: &str, src: &str, mark: &str) -> Vec<Value> {
    c.call("textDocument/completion", at(u, src, mark))["items"]
        .as_array()
        .unwrap()
        .clone()
}
fn actions(c: &mut Client, u: &str, src: &str, mark: &str, kind: &str) -> Vec<Value> {
    let p = pos(src, mark);
    c.call(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":u},"range":{"start":p,"end":p},
        "context":{"diagnostics":[],"only":[kind]}}),
    )
    .as_array()
    .unwrap()
    .clone()
}

#[test]
fn completions_respect_scope_visibility_comments_and_crlf() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.open(
        "file:///api/UsefulModel.java",
        "package api; public class UsefulModel {} class UnavailableModel {}",
    );
    c.open(
        "file:///api/Other.java",
        "package api; public class Other {}",
    );
    let s = "package demo; // 😀\r\nclass Use { UM model; void run(int input){ int integer=0; in ; } String s = \"UM here\"; /* UM hidden */ }";
    c.open(J, s);
    let result = complete(&mut c, J, s, " model;");
    assert_eq!(result[0]["label"], "UsefulModel");
    let with_import = apply(s, &result[0]["additionalTextEdits"]);
    assert!(
        with_import.starts_with("package demo; // 😀\r\nimport api.UsefulModel;\r\n\r\nclass"),
        "{with_import}"
    );
    assert!(!result.iter().any(|x| x["label"] == "UnavailableModel"));
    let result = complete(&mut c, J, s, " ;");
    assert_eq!(result[0]["label"], "input");
    assert_eq!(result[1]["label"], "integer");
    assert!(complete(&mut c, J, s, " here").is_empty());
    assert!(complete(&mut c, J, s, " hidden").is_empty());
    for (uri, code) in [
        (K, "package demo\nfun f(value: UsefulMod) = value"),
        (
            S,
            "package demo\nobject Main { def f(value: UsefulMod) = value }",
        ),
    ] {
        c.open(uri, code);
        let choices = complete(&mut c, uri, code, ") =");
        let applied = apply(code, &choices[0]["additionalTextEdits"]);
        assert!(
            applied.starts_with("package demo\nimport api.UsefulModel\n\n"),
            "{applied}"
        );
    }
    c.shutdown()
}

#[test]
fn quick_fixes_and_imports_are_versioned_and_conservative() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.open(
        "file:///api/Alpha.java",
        "package api; public class Alpha {}",
    );
    c.open(
        "file:///other/Alpha.java",
        "package other; public class Alpha {}",
    );
    c.open(
        "file:///api/UniqueType.java",
        "package api; public class UniqueType {}",
    );
    c.ready();
    let code = "package demo;\nclass App { Alpha a; UniqueType x; }";
    c.open(J, code);
    let choices = actions(&mut c, J, code, "Alpha", "quickfix");
    assert_eq!(choices.len(), 2, "{choices:?}");
    assert!(choices.iter().all(|v| v["isPreferred"] == false));
    let choices = actions(&mut c, J, code, "UniqueType", "quickfix");
    let doc = &choices[0]["edit"]["documentChanges"][0];
    assert_eq!(choices[0]["isPreferred"], true);
    assert_eq!(doc["textDocument"]["version"], 1);
    let out = apply(code, &doc["edits"]);
    assert_eq!(
        out,
        "package demo;\nimport api.UniqueType;\n\nclass App { Alpha a; UniqueType x; }"
    );
    let s = "package demo;\nimport api.UniqueType;\nimport other.Alpha;\nimport api.UniqueType;\nclass App { UniqueType x; }";
    c.change(J, 2, json!([{"text":s}]));
    let organized = actions(&mut c, J, s, "App", "source.organizeImports");
    assert_eq!(
        apply(s, &organized[0]["edit"]["documentChanges"][0]["edits"]),
        "package demo;\nimport api.UniqueType;\nclass App { UniqueType x; }"
    );
    let commented = s.replace("other.Alpha;", "other.Alpha; // keep");
    c.change(J, 3, json!([{"text":commented}]));
    assert!(actions(&mut c, J, &commented, "App", "source.organizeImports").is_empty());
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn optimize_imports_preserves_ambiguous_calls_and_doc_links() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    for name in ["Alpha", "Beta"] {
        c.open(
            &format!("file:///api/{name}.java"),
            &format!("package api; public class {name} {{ public static int pick(String s) {{ return 1; }} }}"),
        );
    }
    let kind = "source.organizeImports";
    let s = "// 😀\r\npackage demo;\r\n\r\nimport java.util.Set;\r\nimport java.util.*;\r\nimport java.io.*;\r\n\r\n/** {@link Map.Entry} and prose List */\r\nclass App {}";
    c.open(J, s);
    let list = actions(&mut c, J, s, "App", kind);
    let edit = &list[0]["edit"]["documentChanges"][0];
    assert_eq!(edit["textDocument"]["version"], 1);
    let next = apply(s, &edit["edits"]);
    assert_eq!(
        next,
        s.replace(
            "java.util.Set;\r\nimport java.util.*;\r\nimport java.io.*;",
            "java.util.Map;"
        )
    );
    c.change(J, 2, json!([{"text":next}]));
    assert!(actions(&mut c, J, &next, "App", kind).is_empty());
    for (version, wildcard) in [(3, "pick"), (4, "*")] {
        let s = format!(
            "import static api.Beta.{wildcard};\nimport static api.Alpha.{wildcard};\nclass App {{ int n = pick(null); }}"
        );
        c.change(J, version, json!([{"text":s}]));
        let choices = actions(&mut c, J, &s, "App", kind);
        if let Some(action) = choices.first() {
            let code = apply(&s, &action["edit"]["documentChanges"][0]["edits"]);
            assert!(
                code.contains("api.Alpha.") && code.contains("api.Beta."),
                "{code}"
            );
        }
    }
    let switches = "import java.time.DayOfWeek;\nimport static java.time.DayOfWeek.*;\nclass App { int f(DayOfWeek d) {return switch(d) {case MONDAY,TUESDAY -> 1; default -> 0;};}}";
    c.change(J, 5, json!([{"text":switches}]));
    let list = actions(&mut c, J, switches, "App", kind);
    assert_eq!(
        apply(switches, &list[0]["edit"]["documentChanges"][0]["edits"]),
        switches.replace("import static java.time.DayOfWeek.*;\n", "")
    );
    let annotation = "import java.lang.annotation.Target; @Target(java.lang.annotation.ElementType.TYPE) @interface App {}";
    c.change(J, 6, json!([{"text":annotation}]));
    let loc = c.call("textDocument/definition", at(J, annotation, "Target("));
    assert!(
        loc["uri"]
            .as_str()
            .is_some_and(|uri| uri.ends_with("Target.java")),
        "{loc}"
    );
    c.shutdown()
}

#[test]
fn compatible_results_lead_completion_without_hiding_other_members() {
    let source = r#"class Choice {
        int getCount(){ return 1; }
        boolean getActive(){ return true; }
        String getName(){ return ""; }
        int read() { return 1; }
        String read(int i) { return ""; }
    }
    class Caller {
        void take(int i, String s) {}
        void take(String s, int i) {}
        int length(Choice c) { return c.ge/*return*/; }
        void run(Choice c) {
            if(c.ge/*if*/) take(1, c.ge/*second*/);
            take("", c.ge/*other*/);
            String n = c./*dot*/;
            String value = c.re/*name*/;
            int index = c.re/*number*/;
        }
    }"#;
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"completion":{
        "completionItem":{"snippetSupport":true}}}}}));
    c.open(J, source);
    c.ready();
    for (mark, wanted) in [
        ("return", "getCount"),
        ("if", "getActive"),
        ("second", "getName"),
        ("other", "getCount"),
        ("dot", "getName"),
    ] {
        let rows = complete(&mut c, J, source, &format!("/*{mark}*/"));
        assert_eq!(rows[0]["label"], wanted, "{mark} {rows:?}");
        for label in ["getCount", "getActive", "getName"] {
            assert!(rows.iter().any(|r| r["label"] == label));
        }
    }
    for (mark, insert) in [("/*name*/", "read($1)$0"), ("/*number*/", "read()$0")] {
        let rows = complete(&mut c, J, source, mark);
        assert_eq!(rows[0]["insertText"], insert, "{rows:?}");
    }
    c.shutdown();
}

#[test]
fn constructors_follow_live_targets_and_preserve_existing_arguments() {
    let source = r#"interface Work<T> {}
    abstract class Group<T> implements Work<T> {}
    class Available<X> extends Group<X> {}
    class Required implements Work<String> { Required(int n) {} }
    class Wrong implements Work<Integer> {}
    class Numeric<T extends Number> implements Work<T> {}
    class Closed implements Work<String> { private Closed(){} }
    class Demo {
        class Nested implements Work<String> {}
        static Work<String> task = new /*field*/;
        static { Work<String> value = new /*init*/; }
        Work<String> other = new Av/*call*/<>( );
        Work<String> make() { return new /*body*/; }
        void run() { Work<String> value; value = new /*assign*/; }
    }"#;
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"completion":{
        "completionItem":{"snippetSupport":true}}}}}));
    c.open(J, source);
    c.ready();
    for marker in ["/*field*/", "/*init*/", "/*body*/", "/*assign*/"] {
        let list = complete(&mut c, J, source, marker);
        let preferred = list
            .iter()
            .take_while(|r| r["sortText"].as_str().unwrap().starts_with('0'))
            .map(|r| r["insertText"].as_str().unwrap())
            .collect::<Vec<_>>();
        let mut wanted = vec!["Available<>()$0", "Required($1)$0"];
        if !matches!(marker, "/*field*/" | "/*init*/") {
            wanted.insert(1, "Nested()$0");
        }
        assert_eq!(preferred, wanted, "{marker}");
        assert!(!list.iter().any(|r| r["label"] == "Closed"));
    }
    let list = complete(&mut c, J, source, "/*call*/");
    assert_eq!(list[0]["label"], "Available");
    assert!(list[0]["insertText"].is_null());
    let changed = source.replace("Group<X> {}", "Group<Integer> {}");
    c.change(J, 2, json!([{"text":changed}]));
    assert_eq!(
        complete(&mut c, J, &changed, "/*field*/")[0]["label"],
        "Required"
    );
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn targets_survive_incomplete_declarations_returns_and_arguments() {
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"completion":{
        "completionItem":{"snippetSupport":true}}}}}));
    c.ready();
    c.open(J, "");
    for (i, body) in [
        "List<String> field = new ",
        "List<String> list() { return new A",
        "void run() { List<String> local = new ",
        "void run() { take(1, new ",
        "void run() { take(1, new Arr",
    ]
    .into_iter()
    .enumerate()
    {
        let src = format!(
            "import java.util.List; class Test {{ void take(int i, List<String> xs){{}} {body}/*here*/ }}"
        );
        c.change(J, 2 + i as i32, json!([{"text":src}]));
        let list = complete(&mut c, J, &src, "/*here*/");
        assert_eq!(list[0]["insertText"], "ArrayList<>()$0", "{body}");
        assert_eq!(
            list[0]["additionalTextEdits"][0]["newText"],
            "import java.util.ArrayList;\n"
        );
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn method_references_check_receiver_arguments_overloads_and_thrown_types() {
    let source = r#"import java.io.IOException;
import java.nio.file.*;
import java.util.concurrent.Callable;
import java.util.function.*;
class RefTest {
    interface Read { String read(Path p) throws IOException; }
    String findName() { return ""; }
    String findIndex(int i) { return ""; }
    static String findStatic(int i) { return ""; }
    String findField;
    String fetch() throws IOException { return ""; }
    String fetchSafe() throws IllegalArgumentException { return ""; }
    RefTest() throws IOException {}
    Function<Integer,String> a = this::/*bare*/;
    IntFunction<String> b = this::find/*bound*/;
    BiFunction<RefTest,Integer,String> c = RefTest::find/*type*/;
    Function<Path,String> d = Files::readStr/*checked*/;
    Read e = Files::readStr/*declared*/;
    Supplier<String> f = this::fetch/*unchecked*/;
    Callable<String> g = this::fetch/*callable*/;
    String display() { return ""; }
    static int display(RefTest receiver) { return 1; }
    Function<RefTest,String> conflict = RefTest::display/*sameName*/;
    Supplier<RefTest> h = RefTest::ne/*badCtor*/;
    Callable<RefTest> i = RefTest::ne/*ctor*/;
    IntFunction<int[][]> j = int[][]::ne/*array*/;
    LongFunction<int[][]> k = int[][]::ne/*arrayLong*/;
    Function<Integer,String> l = Integer::toString/*ambiguous*/;
    IntFunction<String> m = Integer::toString/*primitive*/;
    void take(Consumer<String> op) {}
    void call() { take(System.out::/*print*/); }
    java.util.List<Integer> names(java.util.stream.Stream<String> input) {
        return input.map(String::/*list*/).toList();
    }
    java.util.List<Integer> rejected(java.util.stream.Stream<String> input) {
        return input.map(String::is/*wrong*/).toList();
    }
    String maybe(java.util.Optional<String> input) {
        return input.map(String::le/*after*/).orElse("");
    }
    int length(java.util.Optional<String> input) {
        return input.map(String::le/*nested*/).orElse(0);
    }
    static class Different implements Comparable<String> {
        public int compareTo(String s){return 1;}
        Different bad() {return this;}
        String best() {return "";}
    }
    java.util.Comparator<Different> order = java.util.Comparator.comparing(Different::b/*comparable*/);
    int choose(boolean flag) { return flag ? 1 :/*single*/ 0; }
}"#;
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"completion":{
        "completionItem":{"snippetSupport":true}}}}}));
    c.ready();
    c.open(J, source);
    for (marker, expected) in [
        ("bare", "findIndex"),
        ("bound", "findIndex"),
        ("type", "findIndex"),
        ("checked", ""),
        ("declared", "readString"),
        ("unchecked", "fetchSafe"),
        ("callable", "fetch fetchSafe"),
        ("badCtor", ""),
        ("ctor", "new"),
        ("array", "new"),
        ("arrayLong", ""),
        ("ambiguous", ""),
        ("sameName", ""),
        ("primitive", "toString"),
        ("print", "print printf println"),
        ("list", "hashCode length"),
        ("wrong", ""),
        ("after", ""),
        ("nested", "length"),
        ("comparable", "best"),
        ("single", ""),
    ] {
        let mut query = at(J, source, &format!("/*{marker}*/"));
        if matches!(marker, "bare" | "print" | "single") {
            query["context"] = json!({"triggerKind":2,"triggerCharacter":":"});
        }
        let result = c.call("textDocument/completion", query);
        let rows = result["items"].as_array().unwrap();
        if marker == "single" {
            assert!(rows.is_empty());
        }
        if marker == "bound" {
            assert!(
                rows.iter()
                    .all(|r| r["label"] != "findField" && r["label"] != "findStatic")
            );
        }
        let mut names = vec![];
        for row in rows {
            assert!(row["insertTextFormat"].is_null(), "{marker} {row}");
            let label = row["label"].as_str().unwrap();
            if row["sortText"].as_str().unwrap().starts_with('0')
                && (marker != "print" || label.starts_with("print"))
                && (!matches!(marker, "ambiguous" | "primitive") || label == "toString")
            {
                names.push(label);
            }
        }
        assert_eq!(names.join(" "), expected, "{marker}");
    }
    let partial = "import java.util.function.*; class RefTest { Function<String, String> run() { return String::/*end*/ } }";
    c.change(J, 2, json!([{"text":partial}]));
    assert!(
        complete(&mut c, J, partial, "/*end*/")
            .iter()
            .any(|r| r["label"] == "trim" && r["sortText"].as_str().unwrap().starts_with('0'))
    );
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn class_body_completion_respects_java_declarations_and_expressions() {
    let mut c = Client::start(Value::Null, json!({"release":21}));
    c.ready();
    c.open(J, "class Task {}");
    let cases = [
        (
            "class Task implements Runnable {\r\n\t@java.lang.Override\r\n\tpublic void ru|\r\n}",
            "run() {\r\n\t\tthrow new UnsupportedOperationException(\"run\");\r\n\t}",
        ),
        (
            "class Task { Runnable r = new Runnable() { ru| }; }",
            "@Override\npublic void run() {",
        ),
        (
            "class Task { java.util.Comparator<String> r = new java.util.Comparator<>() { compa| }; }",
            "public int compare(String ",
        ),
        (
            "enum Task implements Runnable { ITEM; ru| }",
            "public void run() {",
        ),
        (
            "record Task(String s) implements Runnable { ru| }",
            "public void run() {",
        ),
        ("class Task {int x; getX| }", "public int getX() {"),
        (
            "class Override {} class UnsupportedOperationException {} class Task implements Runnable { ru| }",
            "@java.lang.Override\npublic void run() {\n    throw new java.lang.UnsupportedOperationException",
        ),
        ("class Task {int x; public String getX| }", ""),
        ("class Task implements Runnable { protected ru| }", ""),
        ("class Task implements Runnable { void f(){ ru|; } }", ""),
        ("class Task implements Runnable { { ru|; } }", ""),
        (
            "class Task implements Runnable { Runnable r = () -> { ru|; }; }",
            "",
        ),
        ("class Task implements Runnable { Object x = ru|; }", ""),
        (
            "class Base { public final long getId(){ return 1; } } class Task extends Base { int id; getI| }",
            "",
        ),
    ];
    for (n, (code, part)) in cases.into_iter().enumerate() {
        let code = code.replace('|', "/*here*/");
        c.change(J, n as i32 + 2, json!([{"text":code}]));
        let items = complete(&mut c, J, &code, "/*here*/");
        let bodies: Vec<_> = items.iter().filter(|m| m["kind"] == 15).collect();
        if part.is_empty() {
            assert!(bodies.is_empty(), "{code} {bodies:?}");
        } else {
            assert_eq!(bodies.len(), 1, "{code} {bodies:?}");
            let item = bodies[0];
            assert!(item["insertTextFormat"].is_null());
            assert!(
                item["insertText"].as_str().unwrap().contains(part),
                "{code} {item}"
            );
        }
    }
    c.shutdown()
}

#[test]
fn completion_replaces_only_the_identifier_at_a_utf16_cursor() {
    for snippets in [false, true] {
        let mut c = Client::init(json!({"capabilities":{"textDocument":{"completion":{
            "completionItem":{"snippetSupport":snippets}}}}}));
        let s =
            "class A {\r\n  int value(){return 1;}\r\n  int run(){/* 😀 */ return valυes;}\r\n}";
        c.open(J, s);
        c.ready();
        let items = complete(&mut c, J, s, "υes");
        let row = items.iter().find(|r| r["label"] == "value").unwrap();
        let expected = if snippets { "value()$0" } else { "value" };
        assert_eq!(
            apply(s, &json!([row["textEdit"]])),
            s.replace("valυes", expected)
        );
        assert_eq!(row["data"], json!({"javaLsp":[J,1,s.find('υ').unwrap()]}));
        let s = s.replace("valυes", "valυes /* keep */ ()");
        c.change(J, 2, json!([{"text":s}]));
        let items = complete(&mut c, J, &s, "υes");
        let row = items.iter().find(|r| r["label"] == "value").unwrap();
        assert_eq!(
            apply(&s, &json!([row["textEdit"]])),
            s.replace("valυes", "value")
        );
        assert_ne!(row["insertTextFormat"], 2);
        c.shutdown();
    }
}

#[test]
#[ignore = "uses the installed JDK"]
fn classpath_completions_quickfix_and_snippet_negotiation() {
    let mut c = Client::init(
        json!({"capabilities":{"textDocument":{"completion":{"completionItem":{"snippetSupport":true}}}}}),
    );
    c.ready();
    let s = "package demo; class A{ List<String> s = new ArrayList<>(); }";
    c.open(J, s);
    let ls = complete(&mut c, J, s, "<String>");
    assert_eq!(ls[0]["detail"], "java.util.List");
    let choices = actions(&mut c, J, s, "List", "source.addMissingImports");
    let fixed = apply(s, &choices[0]["edit"]["changes"][J]);
    assert!(
        fixed.contains("import java.util.ArrayList;") && !fixed.contains("import java.util.List;"),
        "{fixed}"
    );
    let s = "import static java.util.Collections.emp/*cursor*/";
    c.change(J, 2, json!([{"text":s}]));
    let ls = complete(&mut c, J, s, "/*cursor*/");
    assert!(
        ls.iter()
            .any(|v| v["label"] == "emptyList" && v["insertTextFormat"].is_null())
    );
    for (i, suffix) in [" ;", "();"].iter().enumerate() {
        let code = format!("class X {{void f() {{String.valueO{suffix}}}}}");
        c.change(J, 3 + i as i32, json!([{"text":code}]));
        let ls = complete(&mut c, J, &code, suffix);
        assert_eq!(ls[0]["label"], "valueOf");
        if i == 0 {
            assert_eq!(ls[0]["insertText"], "valueOf($1)$0")
        } else {
            assert!(ls[0]["insertText"].is_null())
        }
    }
    let s = "class Demo { int x = 1 }";
    c.change(J, 5, json!([{"text":s}]));
    let fixed = actions(&mut c, J, s, " }", "quickfix");
    assert_eq!(
        apply(s, &fixed[0]["edit"]["changes"][J]),
        "class Demo { int x = 1; }"
    );
    c.shutdown()
}

#[test]
fn completion_documentation_follows_overrides_and_live_edits() {
    let contract = "file:///Base.java";
    let api = r#"package demo; interface Base<T> {
  /** Fetch {@code T} using {@link #find(int) a key}.
   * @param key intended key
   * @return value
   */ String find(T key);
  /// Integer lookup.
  int find(int index);
}"#;
    let code = r#"package demo;
 /** Documented object. */
 class Choice implements Base<String> {
    /** Name of item. */ public String name;
    /** Local override. {@inheritDoc} */ public String find(String key) {return "";}
    public int find(int index) {return index;}
    /** <b>Try</b> [click](file:///tmp/other) <img src='no'> */
    public void escape(){}
 }
 interface Picker { int pick(int id); }
 class Use { void run(Choice c){
    String a = c.fi/*pick*/;
    int b = c.fi/*integer*/;
    String n = c.na/*field*/;
    Choi/*class*/ thing;
    c.es/*escape*/;
    c.find("hello");
    Picker f = c::fi/*ref*/;
 } }"#;
    let resolve = "completionItem/resolve";
    for format in ["markdown", "plaintext"] {
        let mut c = Client::init(json!({
            "capabilities":{"textDocument":{"completion":{"completionItem":{"documentationFormat":[format]}}}},
            "initializationOptions":{"offline":true}
        }));
        if format == "plaintext" {
            c.ready();
        }
        c.open(contract, api);
        c.open(J, code);
        let item = complete(&mut c, J, code, "/*pick*/").remove(0);
        assert_eq!(item["label"], "find");
        assert!(item["documentation"].is_null());
        let mut result = c.call(resolve, item.clone());
        let doc = result
            .as_object_mut()
            .unwrap()
            .remove("documentation")
            .unwrap();
        assert_eq!(doc["kind"], format);
        let value = doc["value"].as_str().unwrap();
        assert!(
            value.starts_with("Local override. Fetch T using a key."),
            "{value}"
        );
        assert!(value.contains("key intended key") && value.contains("Returns"));
        assert_eq!(result, item);
        for (marker, label, part) in [
            ("/*integer*/", "find", "Integer lookup."),
            ("/*class*/", "Choice", "Documented object."),
            ("/*field*/", "name", "Name of item."),
            (
                "/*escape*/",
                "escape",
                if format == "markdown" {
                    r"Try \[click\](file:///tmp/other)"
                } else {
                    "Try [click](file:///tmp/other)"
                },
            ),
            ("/*ref*/", "find", "Integer lookup."),
        ] {
            let item = complete(&mut c, J, code, marker)
                .into_iter()
                .find(|r| r["label"] == label)
                .unwrap();
            assert_eq!(
                c.call(resolve, item)["documentation"]["value"],
                part,
                "{marker}"
            );
        }
        c.change(
            contract,
            2,
            json!([{"text":api.replace("Fetch", "Update")}]),
        );
        let refreshed = c.call(resolve, item.clone());
        assert!(
            refreshed["documentation"]["value"]
                .as_str()
                .unwrap()
                .contains("Update T")
        );
        for method in ["textDocument/hover", "textDocument/signatureHelp"] {
            let query = at(
                J,
                code,
                if method.ends_with("hover") {
                    "find(\"hello"
                } else {
                    "\"hello\""
                },
            );
            let response = c.call(method, query);
            assert!(response.to_string().contains("Update T"), "{response}");
        }
        c.change(J, 2, json!([{"text":code.replace("c.fi/*","c.find/*")}]));
        assert_eq!(c.call(resolve, item.clone()), item);
        c.shutdown()
    }
}

#[test]
fn overload_documentation_and_type_definition_across_languages() {
    let mut c = Client::init(
        json!({"capabilities":{"textDocument":{"hover":{"contentFormat":["markdown"]}}}}),
    );
    let api = r#"package demo; /** Holds items. */ public class Person {
 /** Integer overload. */ public Person get(int index, String s){return this;}
 /** String overload.
  * @param key ID
  */ public Person get(String key, String s){return this;}
}"#;
    c.open(J, api);
    for (u, s) in [
        (
            "file:///Use.java",
            r#"package demo; class Use { Person read(Person item) { return item.get("x","ok"); } }"#,
        ),
        (
            K,
            "package demo\nfun use(item: Person) = item.get(\"x\",\"ok\")",
        ),
        (
            S,
            "package demo\nobject Run { def use(item: Person) = item.get(\"x\",\"ok\") }",
        ),
    ] {
        c.open(u, s);
        let info = c.call("textDocument/hover", at(u, s, "get"));
        assert_eq!(info["contents"]["kind"], "markdown");
        assert!(
            info["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String overload."),
            "{info}"
        );
        let ty = c.call("textDocument/typeDefinition", at(u, s, "get"));
        assert_eq!(ty["range"]["start"], pos(api, "Person"));
        let help = c.call("textDocument/signatureHelp", at(u, s, "\"ok\""));
        assert_eq!(help["activeSignature"], 1);
        assert_eq!(help["activeParameter"], 1);
        assert_eq!(
            help["signatures"][1]["parameters"][0]["documentation"],
            "key — ID"
        );
        assert_eq!(help["signatures"][1]["parameters"][1]["documentation"], "s");
        assert_eq!(
            help["signatures"][0]["parameters"][0]["documentation"],
            "index"
        );
    }
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn completion_follows_bounds_and_inserts_only_valid_stream_calls() {
    let mut c = Client::init(json!({
        "capabilities":{"textDocument":{"completion":{"completionItem":{"snippetSupport":true}}}},
        "initializationOptions":{"release":21}
    }));
    c.ready();
    let src = r#"import java.util.Set;
class Parent { private Object privateItem; public static void staticCall() {} public void start() {} }
class Demo extends Parent {
  <T extends Comparable<T> & CharSequence> void run(T value, String[] xs, Set<String> names) {
    value.ch/*a*/; value.comp/*b*/; super.priv/*c*/; this.st/*d*/; Parent.st/*e*/;
    xs.le/*f*/; xs.cl/*g*/; names.re/*h*/; names.an/*i*/; names./*j*/;
    xs.toL/*k*/; String s = "hello".toLo(); }
}"#;
    c.open(J, src);
    for (mark, label) in [
        ("/*a*/", "charAt"),
        ("/*b*/", "compareTo"),
        ("/*d*/", "start"),
        ("/*e*/", "staticCall"),
        ("/*f*/", "length"),
        ("/*g*/", "clone"),
        ("/*h*/", "remove"),
        ("/*i*/", "anyMatch"),
        ("/*k*/", "toList"),
    ] {
        let found = complete(&mut c, J, src, mark);
        assert!(
            found.iter().any(|r| r["label"] == label),
            "{label} {found:?}"
        );
        if mark == "/*h*/" {
            assert_eq!(found[0]["label"], "remove")
        }
        if mark == "/*i*/" {
            assert_eq!(found[0]["insertText"], "stream().anyMatch($1)$0")
        }
        if mark == "/*d*/" {
            assert!(found.iter().all(|r| r["label"] != "staticCall"))
        }
    }
    assert!(complete(&mut c, J, src, "/*c*/").is_empty());
    assert_eq!(
        c.call("textDocument/completion", at(J, src, "/*j*/"))["isIncomplete"],
        true
    );
    assert!(
        complete(&mut c, J, src, "(); }")
            .iter()
            .all(|r| r["insertText"].is_null())
    );
    c.change(
        J,
        2,
        json!([{"range":{"start":pos(src,"String[] xs"),"end":pos(src,"[] xs")},"text":"boolean"}]),
    );
    let edited = src.replace("String[] xs", "boolean[] xs");
    assert!(
        complete(&mut c, J, &edited, "/*k*/")
            .iter()
            .all(|r| r["label"] != "toList")
    );
    c.shutdown();

    let mut old = Client::init(json!({"initializationOptions":{"release":8}}));
    old.ready();
    let code = "class Job { void run(long[] xs, String[] names) { xs.su/*a*/; names.toL/*b*/; } }";
    old.open(J, code);
    let list = complete(&mut old, J, code, "/*a*/");
    assert_eq!(list[0]["insertText"], "sum");
    assert!(list[0]["insertTextFormat"].is_null());
    assert!(
        complete(&mut old, J, code, "/*b*/")
            .iter()
            .all(|r| r["label"] != "toList")
    );
    old.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn local_classes_do_not_escape_or_capture_members() {
    let source = r#"package demo;
class Demo {
    static class User {}
    void first() {
        User before = new User();
        class User { User(int x) {} }
        User local = new User(1);
    }
    void second() { class User {} User second = new User(); }
    User after = new User();
}"#;
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    c.open(J, source);
    for (mark, lines) in [
        ("User before", &[2, 4, 9][..]),
        ("User local", &[5, 6]),
        ("User second", &[8]),
    ] {
        let mut p = at(J, source, mark);
        p["newName"] = json!("Renamed");
        let rename = c.call("textDocument/rename", p);
        let actual = apply(source, &rename["documentChanges"][0]["edits"]);
        let expected = source
            .lines()
            .enumerate()
            .map(|(i, l)| {
                if lines.contains(&i) {
                    l.replace("User", "Renamed")
                } else {
                    l.into()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(actual, expected);
    }
    let items = complete(&mut c, J, source, "r(1)");
    let names = items
        .iter()
        .filter(|v| v["label"] == "User")
        .collect::<Vec<_>>();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[0]["textEdit"]["newText"], "User");
    assert_eq!(names[1]["textEdit"]["newText"], "Demo.User");
    assert!(!format!("{items:?}").contains("$local"));
    for (i, code) in [
        "class Demo { void x() { class User {} } Demo.User wrong; }",
        "class Top { private class User {} } class Demo { Top.User wrong; }",
        "class Top { static class User {} } class Demo<Top> { Top.User wrong; }",
    ]
    .iter()
    .enumerate()
    {
        c.change(J, i as i32 + 2, json!([{"text":code}]));
        assert!(c.diag(J).iter().any(|d| d["severity"] == 1));
        assert!(
            c.call("textDocument/definition", at(J, code, "User wrong"))
                .is_null(),
            "{code}"
        );
    }
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn nested_types_recheck_the_callers_scope_and_imports() {
    let source = r#"package demo;
class Outer {
    static class User {}
    User member;
}
class Child extends Outer { User inherited; }
class TypeParameter<User> { User parameter; }
class Demo {
    void run() { class User {} User local = new User(); }
    User missing;
}"#;
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    c.open(J, source);
    let definition = |c: &mut Client, code: &str, mark: &str| {
        c.call("textDocument/definition", at(J, code, mark))
    };
    for label in [
        "User inherited",
        "User member",
        "User parameter",
        "User local",
        "User()",
    ] {
        assert!(
            actions(&mut c, J, source, label, "quickfix").is_empty(),
            "{label}"
        );
        let d = definition(&mut c, source, label);
        let line = match label {
            "User parameter" => 6,
            "User local" | "User()" => 8,
            _ => 2,
        };
        assert_eq!(d["range"]["start"]["line"], line, "{label}: {d}");
    }
    assert!(definition(&mut c, source, "User missing").is_null());
    let fixes = actions(&mut c, J, source, "User missing", "quickfix");
    assert_eq!(fixes.len(), 1, "{fixes:?}");
    assert_eq!(fixes[0]["title"], "Import demo.Outer.User");
    let edit = &fixes[0]["edit"]["documentChanges"][0];
    let updated = apply(source, &edit["edits"]);
    let all = actions(&mut c, J, source, "Demo", "source.addMissingImports");
    assert_eq!(&all[0]["edit"]["documentChanges"][0], edit);
    c.change(J, 2, json!([{"text":updated}]));
    assert!(c.diag(J).iter().all(|d| d["severity"] != 1));
    let target = definition(&mut c, &updated, "User missing");
    assert_eq!(target["range"]["start"], pos(&updated, "User {}"));
    assert_eq!(target, definition(&mut c, &updated, "User inherited"));
    assert_ne!(target, definition(&mut c, &updated, "User local"));

    for (v, input, path) in [
        (
            3,
            "class Outside { static class User {} } class App { User value; }",
            "Outside.User",
        ),
        (
            4,
            "package p; class App { class Nest {private class User {}} User value; }",
            "App.Nest.User",
        ),
    ] {
        c.change(J, v, json!([{"text":input}]));
        let choices = actions(&mut c, J, input, "User value", "quickfix");
        assert_eq!(choices.len(), 1, "{choices:?}");
        assert_eq!(choices[0]["title"], format!("Qualify as {path}"));
        let doc = &choices[0]["edit"]["documentChanges"][0];
        assert_eq!(doc["textDocument"]["version"], v);
        assert_eq!(
            apply(input, &doc["edits"]),
            input.replace("User value", &format!("{path} value"))
        );
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn nested_types_follow_nests_inheritance_and_enclosing_instances() {
    let source = r#"package demo;
class Outside {
    static class SampleNested { SampleNested(int value) {} }
    class SampleMember {}
    private static class SamplePrivate {}
    Object make(){return new SampleM/*inside*/;}
    static Object factory(){return new SampleM/*static*/;}
}
class Child extends Outside {
    Object member(){return Child.Sample/*inherited*/;}
}
class Demo {
    Object test(){return Outside.Sample/*owner*/;}
    Object build(){return new SampleN/*ctor*/;}
    java.util.Map.En/*entry*/<String,String> entry;
    Object inner() { return new SampleM/*outside*/; }
    Object value() { return java.util.Map.cl/*class*/; }
}
"#;
    let mut c = Client::init(json!({
        "capabilities":{"textDocument":{"completion":{"completionItem":{"snippetSupport":true}}}}
    }));
    c.ready();
    c.open(J, source);
    for marker in ["/*inherited*/", "/*owner*/"] {
        let list = complete(&mut c, J, source, marker);
        for name in ["SampleMember", "SampleNested"] {
            assert!(list.iter().any(|r| r["label"] == name), "{marker} {list:?}");
        }
        assert!(
            list.iter().all(|r| r["label"] != "SamplePrivate"),
            "{marker} {list:?}"
        );
    }
    for marker in ["/*outside*/", "/*static*/", "/*inside*/"] {
        let list = complete(&mut c, J, source, marker);
        assert_eq!(
            list.iter().any(|r| r["label"] == "SampleMember"),
            marker == "/*inside*/",
            "{marker} {list:?}"
        );
    }
    let item = &complete(&mut c, J, source, "/*ctor*/")[0];
    assert_eq!(item["insertText"], "Outside.SampleNested($1)$0");
    assert_eq!(
        complete(&mut c, J, source, "/*class*/")[0]["label"],
        "class"
    );
    assert_eq!(
        complete(&mut c, J, source, "/*entry*/")[0]["detail"],
        "java.util.Map.Entry"
    );
    c.shutdown();
}

#[test]
#[ignore = "uses JDK 21 APIs"]
fn preview_api_access_follows_project_options_and_lexical_shadowing() {
    for preview in [false, true] {
        let mut c = Client::init(json!({"initializationOptions":{"release":21,"preview":preview}}));
        c.ready();
        let code = r#"class Shadow<StringTemplate> {
    StringTemplate inner;
    void f() { class ScopedValue {} ScopedValue x = null; }
}
class Use {
    StringTemplate template;
    boolean enabled(Module m) {return m.isNativeAccessEnabled();}
    java.util.function.Predicate<Module> enabled = Module::isNativeAccessEnabled;
    Object stable(java.nio.channels.FileChannel c) throws Exception {return c.map(null,0,1);}
    Object restricted(java.nio.channels.FileChannel c) throws Exception {return c.map(null,0,1,null);}
}"#;
        c.open(J, code);
        let d = c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}));
        let errors = d["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["severity"] == 1)
            .collect::<Vec<_>>();
        let mut lines = errors
            .iter()
            .map(|d| d["range"]["start"]["line"].as_u64().unwrap())
            .collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(
            lines,
            if preview { vec![] } else { vec![5, 6, 7, 9] },
            "{d}"
        );
        assert!(errors.iter().all(|d| d["code"] == "java.preview"), "{d}");
        let names = complete(&mut c, J, code, "AccessEnabled()");
        assert_eq!(
            names.iter().any(|r| r["label"] == "isNativeAccessEnabled"),
            preview,
            "{names:?}"
        );
        c.shutdown()
    }
}

#[test]
#[ignore = "uses the installed JDK"]
fn widen_local_scope_keeps_effects_and_rejects_captures() {
    let source = r#"class Demo { int run(boolean x){if (x) { int branchCount=1; Runnable t=()->System.out.println(branchCount); } return branchC/*lambda*/; }
int ok(boolean x){if (x) {int branchCount=1;} return branchC/*basic*/;}
int conflict(boolean x){if (x) {int branchCount=1;} else { int branchCount=2; } return branchC/*conflict*/;}
Runnable fail(boolean x){if (x) {int branchCount=1;} return ()-> System.out.println(branchC/*capture*/);}
}"#;
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    c.open(J, source);
    for marker in ["/*conflict*/", "/*lambda*/", "/*capture*/", "/*basic*/"] {
        let rows = complete(&mut c, J, source, marker);
        assert_eq!(
            rows.iter().any(|r| r["label"] == "branchCount"),
            marker == "/*basic*/",
            "{marker} {rows:?}"
        );
    }
    let code = "class Demo {int f(boolean x){if(x){int branchCount=1;} return branchCount;}}";
    c.change(J, 2, json!([{"text":code}]));
    let fixes = actions(&mut c, J, code, "branchCount;", "quickfix");
    let fix = fixes
        .iter()
        .find(|action| action["title"] == "Bring 'branchCount' into scope")
        .unwrap();
    let doc = &fix["edit"]["documentChanges"][0];
    assert_eq!(doc["textDocument"]["version"], 2);
    let changed = apply(code, &doc["edits"]);
    assert!(
        changed.contains("int branchCount = 0;\nif(x){branchCount=1;}"),
        "{changed}"
    );
    c.change(J, 3, json!([{"text":changed}]));
    assert_eq!(
        c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}))["items"],
        json!([])
    );
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn compiler_fixes_rebind_unsaved_targets_and_preserve_existing_construction() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let dst = "file:///example/items/Item.java";
    let class = "package items;\r\npublic class Item {}\r\n";
    c.open(dst, class);
    let code = r#"package user; import items.Item;
class Use {
    Item empty = new Item();
    Item get(){return new Item(getName());}
    String getName() {return "ok";}
}"#;
    c.open(J, code);
    let fixes = actions(&mut c, J, code, "Item(getName", "quickfix");
    assert!(
        !fixes
            .iter()
            .any(|a| a["title"] == "Remove redundant arguments"),
        "would discard getName()"
    );
    let fix = fixes
        .iter()
        .find(|a| a["title"] == "Create constructor")
        .unwrap();
    let docs = fix["edit"]["documentChanges"].as_array().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["textDocument"], json!({"uri":dst,"version":1}));
    let new_class = apply(class, &docs[0]["edits"]);
    assert!(
        new_class.contains("public Item() {}") && new_class.contains("public Item(String value)"),
        "{new_class}"
    );
    assert!(!new_class.replace("\r\n", "").contains('\n'));
    c.change(dst, 2, json!([{"text":new_class}]));
    assert!(actions(&mut c, J, code, "Item(getName", "quickfix").is_empty());
    assert_eq!(
        c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}))["items"],
        json!([])
    );
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn compiler_fixes_only_offer_accessible_static_overloads_with_compatible_results() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    for (name, body) in [
        (
            "Maths",
            "public class Maths { public static int twice(int n){return n*2;} }",
        ),
        (
            "DoubleMaths",
            "public class DoubleMaths { public static double twice(int n){return n*2;} }",
        ),
        (
            "Local",
            "class Local { public static int twice(int n){ return n*2; } }",
        ),
        (
            "Hidden",
            "public class Hidden { private static int twice(int n){ return n*2; } }",
        ),
    ] {
        c.open(
            &format!("file:///example/items/{name}.java"),
            &format!("package items; {body}"),
        );
    }
    let code =
        "package user; class Use { int value(int a){return twice(a);} double pi(){return PI;} }";
    c.open(J, code);
    let fixes = actions(&mut c, J, code, "twice", "quickfix");
    let alternatives = fixes
        .iter()
        .filter_map(|a| a["title"].as_str().filter(|s| s.contains("static ")))
        .collect::<Vec<_>>();
    assert_eq!(
        alternatives,
        [
            "Import static method 'items.Maths.twice()'",
            "Qualify static call 'items.Maths.twice()'"
        ]
    );
    let fixes = actions(&mut c, J, code, "PI;", "quickfix");
    assert!(
        fixes
            .iter()
            .any(|a| a["title"] == "Import static field 'java.lang.Math.PI'"),
        "{fixes:?}"
    );
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn compiler_fixes_skip_signature_changes_that_break_a_caller() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = "import java.nio.file.*; class Reader { String read(Path p) { return Files.readString(p); } }";
    let caller = "class Caller { String load(Reader r, java.nio.file.Path p) {return r.read(p);} }";
    let target = "file:///example/Caller.java";
    c.open(J, code);
    c.open(target, caller);
    for handled in [false, true] {
        if handled {
            c.change(
                target,
                2,
                json!([{"text":caller.replace("p) {","p) throws java.io.IOException {")}]),
            );
        }
        let fixes = actions(&mut c, J, code, "readString", "quickfix");
        assert!(
            fixes
                .iter()
                .any(|a| a["title"] == "Surround with try/catch"),
            "{fixes:?}"
        );
        assert_eq!(
            fixes
                .iter()
                .any(|a| a["title"] == "Add exception to method signature"),
            handled,
            "{fixes:?}"
        );
    }
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn compiler_fixes_create_types_only_with_rollback_and_without_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let src = uri(&dir.path().join("Use.java"));
    let dest = dir.path().join("Box.java");
    let source = "package demo;\r\nclass Use { Box<String> b = new Box<>(\"hi\"); }\r\n";
    for handling in ["abort", "undo", "transactional"] {
        let mut c = Client::init(json!({"initializationOptions":{"release":17},
           "capabilities":{"workspace":{"workspaceEdit":{"documentChanges":true,
           "resourceOperations":["create"],"failureHandling":handling}}}}));
        c.ready();
        c.open(&src, source);
        let create = |a: &Value| a["title"] == "Create record 'Box'";
        let fixes = actions(&mut c, &src, source, "Box<String>", "quickfix");
        // javax.swing.Box is not generic.
        assert!(!fixes.iter().any(|a| a["title"] == "Import javax.swing.Box"));
        assert!(
            fixes
                .iter()
                .any(|a| a["title"] == "Create inner class 'Box'")
        );
        let action = fixes.iter().find(|a| create(a));
        assert_eq!(action.is_some(), handling != "abort", "{fixes:?}");
        if let Some(action) = action {
            let docs = &action["edit"]["documentChanges"];
            assert_eq!(
                docs[0],
                json!({"kind":"create","uri":uri(&dest),"options":{"overwrite":false,"ignoreIfExists":false}})
            );
            assert_eq!(
                docs[1]["textDocument"],
                json!({"uri":uri(&dest),"version":null})
            );
            assert_eq!(
                apply("", &docs[1]["edits"]),
                "package demo;\r\n\r\npublic record Box<T>(T value) {}\r\n"
            );
            assert!(!dest.exists());
            std::fs::write(&dest, "// unsaved changes elsewhere\n").unwrap();
            assert!(
                !actions(&mut c, &src, source, "Box<String>", "quickfix")
                    .iter()
                    .any(create)
            );
            assert_eq!(
                std::fs::read_to_string(&dest).unwrap(),
                "// unsaved changes elsewhere\n"
            );
            std::fs::remove_file(&dest).unwrap();
            c.open(&uri(&dest), "// open target");
            assert!(
                !actions(&mut c, &src, source, "Box<String>", "quickfix")
                    .iter()
                    .any(create)
            );
        }
        c.shutdown()
    }
}

#[test]
#[ignore = "uses the installed JDK"]
fn compiler_fixes_add_parameters_and_refuse_callable_references() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let src = "class Add { int sum(int left) { return left + extra; } }";
    let caller = "file:///example/Caller.java";
    let use_it = "class Caller { int test(Add a) { return a.sum(3); } }";
    c.open(J, src);
    c.open(caller, use_it);
    let identify = |a: &Value| a["title"] == "Create parameter 'extra'";
    let fixes = actions(&mut c, J, src, "extra;", "quickfix");
    let patch = &fixes.iter().find(|a| identify(a)).unwrap()["edit"];
    for (u, s, new) in [
        (J, src, "sum(int left, int extra)"),
        (caller, use_it, "a.sum(3, 0)"),
    ] {
        let d = patch["documentChanges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["textDocument"]["uri"] == u)
            .unwrap();
        assert_eq!(d["textDocument"]["version"], 1);
        assert!(apply(s, &d["edits"]).contains(new));
    }
    let method_ref =
        "class Caller { java.util.function.IntUnaryOperator test(Add a) { return a::sum; } }";
    c.change(caller, 2, json!([{"text":method_ref}]));
    let fixes = actions(&mut c, J, src, "extra;", "quickfix");
    assert!(!fixes.iter().any(identify));
    assert!(
        fixes
            .iter()
            .any(|a| a["title"] == "Create local variable 'extra'")
    );
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn compiler_fixes_preserve_callers_and_argument_evaluation() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let src = "import java.io.*; class Job implements Runnable {
        public void run() throws IOException {}
        int read(int key) { return key; }
        int next() { return 42; }
        int value() { return read(1,next()); }
        void show(String name, int num) {}
        void call() { show(next(),\"test\"); }
    }
    class Task implements Runnable { final int id; }";
    let caller = "file:///example/Caller.java";
    let uses = "import java.io.*; class Caller { Task task = new Task();
        void execute(Job j) { try { j.run(); } catch(IOException e) {} } }";
    c.open(J, src);
    c.open(caller, uses);
    for (mark, unsafe_prefix) in [
        ("read(1", "Remove redundant"),
        ("show(next", "Permute"),
        ("run() throws", "Remove 'IOException'"),
        ("Task implements", "Make 'Task' abstract"),
        ("id;", "Generate constructor"),
    ] {
        let fixes = actions(&mut c, J, src, mark, "quickfix");
        assert!(
            !fixes
                .iter()
                .any(|a| a["title"].as_str().unwrap().starts_with(unsafe_prefix)),
            "{mark}: {fixes:?}"
        );
        if mark != "run() throws" {
            assert!(!fixes.is_empty(), "{mark}");
        }
    }
    c.change(caller, 2, json!([{"text":"class Caller {}"}]));
    for (mark, expected) in [
        ("run() throws", "Remove 'IOException'"),
        ("Task implements", "Make 'Task' abstract"),
        ("id;", "Generate constructor"),
    ] {
        let fixes = actions(&mut c, J, src, mark, "quickfix");
        assert!(
            fixes
                .iter()
                .any(|a| a["title"].as_str().unwrap().starts_with(expected)),
            "{mark}: {fixes:?}"
        );
    }
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn compiler_fixes_select_overloads_and_keep_static_entry_points() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let src = "class Use {
        int read(Api api) { return api.lookup(2); }
        static int wrap() { return count(); }
        int count() { return 42; }
    }";
    let api = "file:///example/Api.java";
    let decl = "class Api { private int lookup(String a) { return 0; } private int lookup(int b) { return 1; } }";
    c.open(J, src);
    c.open(api, decl);
    c.open(
        "file:///example/Other.java",
        "class Other { int value() { return Use.wrap(); } }",
    );
    let fixes = actions(&mut c, J, src, "lookup", "quickfix");
    assert_eq!(fixes.len(), 3, "{fixes:?}");
    for a in fixes {
        let doc = &a["edit"]["documentChanges"][0];
        assert_eq!(doc["textDocument"], json!({"uri":api,"version":1}));
        let changed = apply(decl, &doc["edits"]);
        assert!(
            changed.contains("private int lookup(String")
                && !changed.contains("private int lookup(int")
        );
    }
    let fixes = actions(&mut c, J, src, "count();", "quickfix");
    assert_eq!(fixes.len(), 1, "{fixes:?}");
    assert_eq!(fixes[0]["title"], "Make 'Use.count()' static");
    c.shutdown()
}

#[test]
fn live_and_postfix_templates_respect_the_cursor_and_client() {
    for snippets in [false, true] {
        let mut c = Client::init(json!({"capabilities":{"textDocument":{"completion":{
            "completionItem":{"snippetSupport":snippets}}}}}));
        let s = "class Demo {\r\n\tpsvTail\r\n\tvoid run(boolean ok) {\r\n\t\t/* 🌱 */ ok.ifTail;\r\n\t}\r\n}";
        c.open(J, s);
        c.ready();
        let at_class = complete(&mut c, J, s, "Tail\r");
        let at_body = complete(&mut c, J, s, "Tail;");
        let main = at_class.iter().find(|row| row["label"] == "psvm");
        let branch = at_body
            .iter()
            .find(|row| row["label"] == "if" && row["kind"] == 15);
        assert_eq!(main.is_some(), snippets, "{at_class:?}");
        assert_eq!(branch.is_some(), snippets, "{at_body:?}");
        if let Some(row) = branch {
            assert_eq!(row["insertTextFormat"], 2);
            let mut edits = row["additionalTextEdits"].as_array().unwrap().clone();
            edits.push(row["textEdit"].clone());
            assert_eq!(
                apply(s, &json!(edits)),
                s.replace("ok.ifTail;", "if (ok) {\r\n\t\t\t$0\r\n\t\t}")
            );
        }
        let other = "class Demo { public static void main(String[] args) {} psv }";
        c.change(J, 2, json!([{"text":other}]));
        assert!(
            !complete(&mut c, J, other, " }")
                .iter()
                .any(|r| r["label"] == "psvm")
        );
        c.shutdown()
    }
}

#[test]
#[ignore = "uses the installed JDK"]
fn explicit_java_types_drive_completion_and_signature_help() {
    let mut c = Client::init(json!({
        "capabilities":{"textDocument":{"completion":{"completionItem":{"snippetSupport":true}}}},
        "initializationOptions":{"offline":true}
    }));
    c.ready();
    let s = r#"import java.util.*;
class Demo {
    static class Source {
        /** Chooses first. */
        <X> X pick(X x, X other) {return x;}
        <X extends Number> X pick(X x, boolean other) {return x;}
        <X> X pickOnly(X x){return x;}
    }
    String use(Source src) {return src.<String>pick("x", "y");}
    List<String> list() {return Collections./* keep */ <String>emptySet();}
    Map<String,List<Long>> map() {return Collections.<String,List<Long>>emp/*pair*/;}
    java.util.function.Function<String,String> ref(Source src){return src::<String>pic/*ref*/;}
    long compare(long a, long b){return a > b ? a : b;}
}"#;
    c.open(J, s);
    let list = complete(&mut c, J, s, "tySet()");
    assert_eq!(list[0]["label"], "emptyList", "{list:?}");
    assert!(list[0]["sortText"].as_str().unwrap().starts_with('0'));
    assert_eq!(list[0]["textEdit"]["newText"], "emptyList");
    let pair = complete(&mut c, J, s, "/*pair*/");
    assert_eq!(pair.len(), 3, "{pair:?}");
    assert!(
        pair.iter()
            .all(|i| i["label"].as_str().unwrap().ends_with("Map"))
    );
    let refs = complete(&mut c, J, s, "/*ref*/");
    assert_eq!(refs[0]["label"], "pickOnly", "{refs:?}");
    assert!(refs[0]["insertText"].is_null());
    let first = complete(&mut c, J, s, "ck(\"x\"");
    let pick = first.iter().find(|r| r["label"] == "pick").unwrap();
    let doc = c.call("completionItem/resolve", pick.clone());
    assert_eq!(doc["documentation"]["value"], "Chooses first.", "{doc}");
    let info = c.call("textDocument/signatureHelp", at(J, s, "\"y\""));
    assert_eq!(info["activeParameter"], 1);
    assert_eq!(info["signatures"].as_array().unwrap().len(), 1, "{info}");
    assert_eq!(
        info["signatures"][0]["label"],
        "java.lang.String Demo.Source.pick(java.lang.String, java.lang.String)"
    );
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn functional_rewrites_preserve_captures_and_dispatch() {
    let src = r#"import java.util.function.*;
class Demo {
    String name;
    static String show(Demo d){return "static";}
    String show(){return name;}
    static String echo(String x){return x;}
    Demo next(){return this;}
    String tag(String key){return key + name;}
    Function<Integer,String> both(){return x -> Integer.toString(x);}
    Function<Demo,String> ambiguous(){return x -> x.show();}
    Function<Demo,String> other(){return x -> show(x);}
    Function<String,String> delayed(){return x -> next().tag(x);}
    Function<String,String> throughInstance(){return x -> next().echo(x);}
    Function<String,String> nullable(Demo d){return x -> d.tag(x);}
    IntFunction<int[][]> dimensions(){return n -> new int[n][n];}
    Function<String,String> keep(){return s -> tag(/* keep */ s);}
    Function<String,String> now(){return x -> tag(x);}
    Function<String,String> bound(int receiver){return next()::tag;}
    Function<String,String> notes(){return this::/* keep */tag;}
}"#;
    for preview in [false, true] {
        let mut c = Client::init(
            json!({"capabilities":{"workspace":{"workspaceEdit":{"documentChanges":true}},
                 "experimental":{"javaLsp":{"previewWorkspaceEdits":preview}}}}),
        );
        c.ready();
        c.open(J, src);
        for at in [
            "-> Integer",
            "-> x.show",
            "-> show",
            "-> next().tag",
            "-> next().echo",
            "-> d.tag",
            "-> new int",
            "-> tag(/*",
        ] {
            let items = actions(&mut c, J, src, at, "refactor.rewrite");
            assert!(items.is_empty(), "{at} {items:?}");
        }
        for (marker, expected) in [
            ("-> tag(x)", "return this::tag;"),
            (
                "::tag;",
                "Demo receiver2 = java.util.Objects.requireNonNull(next()); return key -> receiver2.tag(key);",
            ),
            ("::/*", "return key -> this./* keep */tag(key);"),
        ] {
            let items = actions(&mut c, J, src, marker, "refactor.rewrite");
            assert_eq!(items.len(), 1, "{marker}");
            let item = &items[0];
            let patch = if preview {
                assert!(item["edit"].is_null());
                assert_eq!(item["command"]["command"], "javaLsp.previewWorkspaceEdit");
                &item["command"]["arguments"][0]
            } else {
                &item["edit"]
            };
            let doc = &patch["documentChanges"][0];
            assert_eq!(doc["textDocument"]["version"], 1);
            let changed = apply(src, &doc["edits"]);
            assert!(changed.contains(expected), "{changed}");
        }
        c.shutdown();
    }
}

#[test]
#[ignore = "uses the installed JDK platform modules"]
fn requires_fix_preserves_qualified_exports_and_refuses_cycles() {
    let mut c = Client::init(json!({"initializationOptions":{"release":17}}));
    c.ready();
    let module = "file:///example/module-info.java";
    let library = "file:///lib/module-info.java";
    let app = "module demo { }";
    let src = "package demo; class App { Account value; }";
    c.open(module, app);
    c.open(library, "module accounting { exports api to demo; }");
    c.open(
        "file:///lib/api/Account.java",
        "package api; public class Account {}",
    );
    c.open(J, src);
    let suggestions = |c: &mut Client| {
        actions(c, J, src, "Account", "quickfix")
            .into_iter()
            .filter(|a| a["title"].as_str().unwrap().starts_with("Add 'requires"))
            .collect::<Vec<_>>()
    };
    let fixes = suggestions(&mut c);
    assert_eq!(fixes.len(), 1, "{fixes:?}");
    let edits = &fixes[0]["edit"]["changes"];
    assert_eq!(
        apply(app, &edits[module]),
        "module demo { requires accounting; }"
    );
    assert!(apply(src, &edits[J]).contains("import api.Account;"));
    for (n, decl) in [
        "module accounting { exports api to other; }",
        "module accounting { requires demo; exports api; }",
        "module accounting { opens api to demo; }",
    ]
    .iter()
    .enumerate()
    {
        c.change(library, n as i32 + 2, json!([{"text":decl}]));
        assert!(suggestions(&mut c).is_empty(), "{decl}");
    }
    c.change(
        library,
        5,
        json!([{"text":"module accounting { exports api; }"}]),
    );
    assert_eq!(suggestions(&mut c).len(), 1);
    c.shutdown()
}

#[test]
fn java_enum_completion_tracks_unsaved_kotlin_and_scala_selectors() {
    let mut c = Client::start(Value::Null, json!({"trusted":false}));
    let k = "package demo\nenum class Mode { START, STOP, PAUSE }\nannotation class Params(val mode: Mode)\nclass FromKt { fun next(): Mode = Mode.START }";
    c.open(K, k);
    c.open(
        S,
        "package demo\nclass FromScala { def next(): Mode = Mode.PAUSE }",
    );
    let s = r#"package demo;
@Params(m/*attribute*/) class Demo {
    @Params(mode=S/*param*/) int n;
    int use(FromKt k) { return switch(k.next()){case START, S/*kt*/ -> 0; default -> 1;}; }
    int use(FromScala s) { return switch(s.next()){case S/*scala*/ -> 0; case START -> 1; default -> 2;}; }
}"#;
    c.open(J, s);
    c.ready();
    assert_eq!(
        complete(&mut c, J, s, "/*attribute*/")[0]["insertText"],
        "mode = "
    );
    for (ver, name) in [(1, "STOP"), (2, "SUSPEND")] {
        let changed = k.replace("STOP", name);
        if ver == 2 {
            c.change(K, ver, json!([{"text":changed}]))
        }
        let params = complete(&mut c, J, s, "/*param*/");
        assert_eq!(params.len(), 2, "{params:?}");
        assert_eq!(params[1]["insertText"], format!("Mode.{name}"));
        for at in ["/*kt*/", "/*scala*/"] {
            let items = complete(&mut c, J, s, at);
            assert_eq!(items.len(), 1, "{at} {items:?}");
            assert_eq!(items[0]["label"], name);
            assert!(items[0]["insertText"].is_null());
        }
    }
    let accepted = s.replace("S/*scala*/", "SUSPEND");
    c.change(J, 2, json!([{"text":accepted}]));
    let dest = c.call("textDocument/definition", at(J, &accepted, "SUSPEND"));
    assert_eq!(dest["uri"], K);
    assert_eq!(
        dest["range"]["start"],
        pos(&k.replace("STOP", "SUSPEND"), "SUSPEND")
    );
    c.shutdown()
}

#[test]
fn enum_values_honor_shadowing_static_imports_and_annotation_keys() {
    let mut c = Client::start(Value::Null, json!({"trusted":false}));
    let s = r#"import java.time.DayOfWeek;
import static java.time.DayOfWeek.TUESDAY;
class Demo {
    enum Direction { /** Upward. */ UP, DOWN }
    DayOfWeek day() {return TU/*imported*/;}
    DayOfWeek hidden(int DayOfWeek, int TUESDAY) {return TU/*hidden*/;}
    Direction nested(int Direction) {return U/*nested*/;}
    int run(Direction Direction) {switch(Direction) { case U/*case*/: return 1; default: return 0; }}
    @Deprecated(s/*key*/ince="1", forRemoval = t/*true*/) int number;
}"#;
    c.open(J, s);
    c.ready();
    let item = &complete(&mut c, J, s, "/*imported*/")[0];
    assert_eq!(item["label"], "TUESDAY");
    assert!(item["insertText"].is_null() && item["additionalTextEdits"].is_null());
    let item = &complete(&mut c, J, s, "/*hidden*/")[0];
    assert_eq!(item["insertText"], "java.time.DayOfWeek.TUESDAY");
    assert!(item["additionalTextEdits"].is_null());
    let nested = &complete(&mut c, J, s, "/*nested*/")[0];
    assert_eq!(nested["insertText"], "Demo.Direction.UP");
    let item = &complete(&mut c, J, s, "/*case*/")[0];
    assert_eq!(item["kind"], 20);
    assert_eq!(
        c.call("completionItem/resolve", item.clone())["documentation"]["value"],
        "Upward."
    );
    assert_eq!(complete(&mut c, J, s, "/*true*/")[0]["label"], "true");
    let clean = s.replace("/*key*/", "");
    c.change(J, 2, json!([{"text":clean}]));
    assert_eq!(
        complete(&mut c, J, &clean, "ince=")[0]["textEdit"]["newText"],
        "since"
    );
    c.shutdown()
}

#[test]
fn unfinished_java_completion_keeps_live_text_positions_and_docs() {
    let mut c = Client::start(Value::Null, json!({"release":21,"trusted":false}));
    c.open(J, "");
    c.ready();
    let mut version = 1;
    let doc = json!({"textDocument":{"uri":J}});
    for (sample, label) in [
        (
            "enum Mode { READ, WRITE } class Demo { void f(Mode m) { switch(m) { case R|",
            "READ",
        ),
        (
            "class Demo { void f(java.time.DayOfWeek d){ switch(d){ case |",
            "TUESDAY",
        ),
        (
            "class Demo { java.time.DayOfWeek f(){return T| // work in progress",
            "TUESDAY",
        ),
        ("@Deprecated(fo|", "forRemoval = true"),
        ("class Demo { @Deprecated(fo|\r\n}", "forRemoval = true"),
        ("class Demo { @Deprecated(forRemoval = t|", "true"),
        ("@java.lang.annotation.Retention(RU|", "RUNTIME"),
        (
            "class Demo { void f(String text){ String local = te|",
            "text",
        ),
        (
            "class Demo { void f(){ java.util.stream.Stream.of(\"\").map(s -> s.tr|;\n}}",
            "trim",
        ),
        (
            "class Demo { /* 😀 */ static class Inner {/** Label. */ String label;} void f(Inner r){r.la|xyz",
            "label",
        ),
    ] {
        let (head, rest) = sample.split_once('|').unwrap();
        let code = format!("{head}{rest}");
        version += 1;
        c.change(J, version, json!([{"text":code}]));
        let diagnostics = c.call("textDocument/diagnostic", doc.clone());
        let symbols = c.call("textDocument/documentSymbol", doc.clone());
        let list = c.call(
            "textDocument/completion",
            json!({"textDocument":{"uri":J},"position":position(head)}),
        );
        let item = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["label"] == label)
            .unwrap_or_else(|| panic!("{sample} missing {label}"));
        let selected = c.call("completionItem/resolve", item.clone());
        if label == "label" {
            assert_eq!(selected["documentation"]["value"], "Label.");
            assert_eq!(selected["textEdit"]["range"]["end"], position(&code));
            let changed = apply(&code, &json!([selected["textEdit"]]));
            assert!(changed.ends_with("r.label"), "{changed}");
        }
        assert_eq!(c.call("textDocument/diagnostic", doc.clone()), diagnostics);
        assert_eq!(c.call("textDocument/documentSymbol", doc.clone()), symbols);
    }
    let code = "class Demo { void f(String text){ String local = te";
    version += 1;
    c.change(J, version, json!([{"text":code}]));
    let params = json!({"textDocument":{"uri":J},"position":position(code)});
    let rows = c.call("textDocument/completion", params);
    assert!(
        rows["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["label"] == "text")
    );
    let end = position(code);
    c.change(
        J,
        version + 1,
        json!([{"range":{"start":end,"end":end},"text":"xt; } }"}]),
    );
    assert_eq!(c.call("textDocument/diagnostic", doc)["items"], json!([]));
}

#[test]
fn unfinished_literals_and_comments_suppress_code_completion() {
    let mut c = Client::start(Value::Null, json!({"trusted":false}));
    c.open(J, "");
    c.ready();
    for (i, suffix) in [
        "// Arr",
        "/* Arr",
        "/**\n * Arr",
        "\"Arr",
        "\"a\\\"Arr",
        "'a",
        "\"\"\"\nArr",
        r"\u0022Arr",
        r"\u002f\u002a Arr",
        r"\u002f\u002f Arr",
        "/* comment */ s.tr",
        "\"Arr\".tr",
        "\"\"\"\nABC\n\"\"\".tr",
        "s./* comment */tr",
    ]
    .iter()
    .enumerate()
    {
        let head = format!("class Demo {{ void f(String s) {{ {suffix}");
        c.change(J, i as i32 + 2, json!([{"text":format!("{head}\r\n")}]));
        let list = c.call(
            "textDocument/completion",
            json!({"textDocument":{"uri":J},"position":position(&head)}),
        );
        if head.ends_with("tr") {
            assert!(
                list["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["label"] == "trim"),
                "{suffix}"
            );
        } else {
            assert_eq!(list["items"], json!([]), "{suffix}");
        }
    }
}
