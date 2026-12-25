//! End-to-end tests use framed stdio messages against the shipping binary.
use lsp_server::{Message, Notification, Request};
use serde_json::{Value, json};
use std::{
    io::BufReader,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
struct Client {
    child: Child,
    rx: Receiver<Message>,
    seq: i32,
    notes: Vec<Notification>,
}
impl Client {
    fn start(root: Value, options: Value) -> Self {
        Self::init(
            json!({"rootUri":root,"initializationOptions":options,"capabilities":{"workspace":{"workspaceEdit":{"documentChanges":true}}}}),
        )
    }
    fn init(params: Value) -> Self {
        let server =
            std::env::var_os("JAVA_LSP").unwrap_or_else(|| env!("CARGO_BIN_EXE_java-lsp").into());
        let mut child = Command::new(server)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(message)) = Message::read(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        let mut c = Self {
            child,
            rx,
            seq: 0,
            notes: vec![],
        };
        c.call("initialize", params);
        c.notify("initialized", json!({}));
        c
    }
    fn send(&mut self, m: Message) {
        m.write(self.child.stdin.as_mut().unwrap()).unwrap()
    }
    fn notify(&mut self, m: &str, p: Value) {
        self.send(Notification::new(m.into(), p).into())
    }
    fn response(&mut self, m: &str, p: Value) -> lsp_server::Response {
        self.seq += 1;
        self.send(Request::new(self.seq.into(), m.into(), p).into());
        loop {
            match self.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                Message::Response(r) => {
                    assert_eq!(r.id, self.seq.into());
                    return r;
                }
                Message::Notification(n) => self.notes.push(n),
                _ => panic!("unexpected server request"),
            }
        }
    }
    fn call(&mut self, m: &str, p: Value) -> Value {
        let r = self.response(m, p);
        assert!(r.error.is_none(), "{r:?}");
        r.result.unwrap_or(Value::Null)
    }
    fn open(&mut self, uri: &str, s: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":1,"text":s}}),
        );
    }
    fn change(&mut self, uri: &str, v: i32, edits: Value) {
        self.notify(
            "textDocument/didChange",
            json!({"textDocument":{"uri":uri,"version":v},"contentChanges":edits}),
        );
    }
    fn diag(&mut self, uri: &str) -> &[Value] {
        // Hover can finish before the background publisher. Request a fresh
        // report on the diagnostic worker and check both delivery paths.
        let report = self.call(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri}}),
        );
        let note = self
            .notes
            .iter()
            .rev()
            .find(|n| n.method == "textDocument/publishDiagnostics" && n.params["uri"] == uri)
            .expect("missing push diagnostics");
        assert_eq!(note.params["diagnostics"], report["items"]);
        note.params["diagnostics"].as_array().unwrap()
    }
    fn wait_log(&mut self, prefix: &str) {
        while !self.notes.iter().any(|n| {
            n.method == "window/logMessage"
                && n.params["message"]
                    .as_str()
                    .is_some_and(|s| s.starts_with(prefix))
        }) {
            if let Message::Notification(n) = self.rx.recv_timeout(Duration::from_secs(30)).unwrap()
            {
                self.notes.push(n)
            }
        }
    }
    fn ready(&mut self) {
        self.wait_log("Indexed ")
    }
    fn shutdown(&mut self) {
        self.call("shutdown", Value::Null);
        self.notify("exit", json!({}));
        assert!(self.child.wait().unwrap().success());
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn pos(s: &str, needle: &str) -> Value {
    position(&s[..s.find(needle).unwrap()])
}
fn position(head: &str) -> Value {
    json!({"line":head.matches('\n').count(),"character":head.rsplit('\n').next().unwrap().encode_utf16().count()})
}
fn at(uri: &str, s: &str, needle: &str) -> Value {
    json!({"textDocument":{"uri":uri},"position":pos(s,needle)})
}
const J: &str = "file:///example/Person.java";
const K: &str = "file:///example/Use.kt";
const S: &str = "file:///example/Use.scala";

#[test]
fn live_three_language_rename() {
    let mut c = Client::start(Value::Null, Value::Null);
    let java = "package demo; class Person { public String getName() {return \"getName\";} public int getId(){return 1;} }";
    let kt = "package demo\nfun use(person: Person) = /*😀*/ person.name // person.name";
    let scala = "package demo\nobject Use { def text(person: Person) = person.getName() }";
    c.open(J, java);
    c.open(K, kt);
    c.open(S, scala);
    c.open("file:///example/Other.java","package demo; class Other { String getName(){return null;} void foo(Other other){other.getName();} }");
    let mut p = at(K, kt, "name");
    let def = c.call("textDocument/definition", p.clone());
    assert_eq!(def["uri"], J);
    assert_eq!(def["range"]["start"], pos(java, "getName"));
    p["context"] = json!({"includeDeclaration":true});
    assert_eq!(
        c.call("textDocument/references", p.clone())
            .as_array()
            .unwrap()
            .len(),
        3
    );
    p["newName"] = json!("getDisplayName");
    let result = c.call("textDocument/rename", p.clone());
    let changes = result["documentChanges"].as_array().unwrap();
    assert_eq!(changes.len(), 3);
    for (uri, source, needle, replacement) in [
        (J, java, "getName", "getDisplayName"),
        (K, kt, "name", "displayName"),
        (S, scala, "getName", "getDisplayName"),
    ] {
        let d = changes
            .iter()
            .find(|e| e["textDocument"]["uri"] == uri)
            .unwrap();
        assert_eq!(d["textDocument"]["version"], 1);
        assert_eq!(d["edits"].as_array().unwrap().len(), 1);
        assert_eq!(d["edits"][0]["range"]["start"], pos(source, needle));
        assert_eq!(d["edits"][0]["newText"], replacement);
    }
    for invalid in ["getId", "class", "bad.name", "ordinary"] {
        p["newName"] = json!(invalid);
        assert!(c.response("textDocument/rename", p.clone()).error.is_some());
    }
    let mut complete = at(K, kt, "name");
    complete["position"]["character"] = json!(pos(kt, "name")["character"].as_u64().unwrap() + 1);
    let results = c.call("textDocument/completion", complete);
    assert_eq!(results["items"][0]["label"], "name");
    c.shutdown();
}
#[test]
fn unsaved_signatures_and_undo() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let java = "class Job { void run(Helper h, Codec c){ h.load(2); c.read(2); } int size(int n){return n;} }";
    let scala = "class Helper { def load(n: Int): Int = n }";
    let kt = "class Codec { fun read(n: Int): Int = n }\nfun use(job: Job) = job.size(2)";
    c.open(J, java);
    c.open(K, kt);
    c.open(S, scala);
    for (uri, source, needle) in [(S, scala, "load"), (K, kt, "read")] {
        let p = at(J, java, needle);
        assert_eq!(c.call("textDocument/definition", p.clone())["uri"], uri);
        assert!(c.diag(J).is_empty());
        c.change(uri,2,json!([{"range":{"start":pos(source,"Int"),"end":pos(source,"): Int")},"text":"String"}]));
        c.change(uri, 1, json!([{"text":source}]));
        let result = c.call("textDocument/hover", p.clone());
        assert!(
            result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String")
        );
        assert_eq!(c.diag(J).len(), 1);
        c.change(uri, 3, json!([{"text":source}]));
        c.call("textDocument/definition", p);
        assert!(c.diag(J).is_empty());
    }
    c.change(
        J,
        2,
        json!([{"text":java.replace("size(int","size(String")}]),
    );
    c.call("textDocument/hover", at(K, kt, "size"));
    assert_eq!(c.diag(K).len(), 1);
    c.shutdown();
}
#[test]
fn disk_index_and_open_overlay() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("Helper.java");
    std::fs::write(&path, "class Helper { int run(){return 1;} }").unwrap();
    let helper = url::Url::from_file_path(&path).unwrap().to_string();
    let mut c = Client::start(
        json!(url::Url::from_directory_path(root.path()).unwrap().as_str()),
        Value::Null,
    );
    c.ready();
    let java = "class Job { void run(Helper h){ h.run(); } }";
    c.open(J, java);
    let pos = at(J, java, "run();");
    assert_eq!(
        c.call("textDocument/definition", pos.clone())["uri"],
        helper
    );
    c.open(&helper, "class Helper { int renamed(){return 1;} }");
    assert!(c.call("textDocument/definition", pos.clone()).is_null());
    c.notify(
        "textDocument/didClose",
        json!({"textDocument":{"uri":helper}}),
    );
    assert_eq!(c.call("textDocument/definition", pos)["uri"], helper);
    c.shutdown();
}
fn fixture_cp(label: &str) -> String {
    std::fs::read_to_string(format!("target/matrix/{label}/classpath"))
        .expect("Run python3 tests/tools/fixtures.py")
        .trim()
        .to_owned()
}

#[test]
#[ignore = "requires JDK and the Kotlin and Scala fixtures"]
fn compile_renamed_sources() {
    let mut c = Client::start(Value::Null, Value::Null);
    let sources = [
        (
            J,
            "package demo; public class Person { public String getName() {return \"Grace\";} }",
        ),
        (K, "package demo; fun name(p: Person) = p.name"),
        (
            S,
            "package demo; object Use { def name(p: Person) = p.getName() }",
        ),
    ];
    for (uri, s) in sources {
        c.open(uri, s);
    }
    let mut p = at(J, sources[0].1, "getName");
    p["newName"] = json!("getDisplayName");
    let edit = c.call("textDocument/rename", p);
    c.shutdown();
    let dir = tempfile::tempdir().unwrap();
    for doc in edit["documentChanges"].as_array().unwrap() {
        let (uri, s) = sources
            .iter()
            .find(|(uri, _)| doc["textDocument"]["uri"] == *uri)
            .unwrap();
        let mut text = s.to_string();
        for change in doc["edits"].as_array().unwrap().iter().rev() {
            let col = |key: &str| change["range"][key]["character"].as_u64().unwrap() as usize;
            text.replace_range(
                col("start")..col("end"),
                change["newText"].as_str().unwrap(),
            );
        }
        std::fs::write(dir.path().join(uri.rsplit('/').next().unwrap()), text).unwrap();
    }
    let run = |cmd: &mut Command| assert!(cmd.current_dir(dir.path()).status().unwrap().success());
    run(Command::new("javac").args(["-proc:none", "-d", ".", "Person.java"]));
    let kotlin = std::env::var("KOTLIN_COMPILER_CP").unwrap_or_else(|_| fixture_cp("kotlin-2.4.0"));
    let stdlib = std::env::var("KOTLIN_STDLIB").unwrap_or_else(|_| {
        kotlin
            .split(':')
            .find(|s| s.contains("/kotlin-stdlib-") && s.ends_with(".jar"))
            .unwrap()
            .to_owned()
    });
    let scala = std::env::var("SCALA_COMPILER_CP").unwrap_or_else(|_| fixture_cp("scala-2.13.18"));
    run(Command::new("java").args([
        "-cp",
        &kotlin,
        "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
        "-no-reflect",
        "-no-stdlib",
        "-classpath",
        &format!(".:{stdlib}"),
        "-d",
        ".",
        "Use.kt",
    ]));
    run(Command::new("java").args([
        "-cp",
        &scala,
        "scala.tools.nsc.Main",
        "-usejavacp",
        "-classpath",
        ".",
        "-d",
        ".",
        "Use.scala",
    ]));
    for name in ["Person", "UseKt", "Use$"] {
        assert!(dir.path().join(format!("demo/{name}.class")).is_file())
    }
}

#[test]
#[ignore = "requires SPARK_PROJECT or the pinned Spark fixtures"]
fn spark_completion() {
    let mut c = match std::env::var("SPARK_PROJECT") {
        Ok(root) => Client::start(
            json!(url::Url::from_directory_path(root).unwrap().as_str()),
            Value::Null,
        ),
        Err(_) => spark_client("spark-4.0.0-2.13"),
    };
    c.ready();
    let code = "import org.apache.spark.sql.SparkSession; class Job { void run(){ SparkSession.builder().appN/*cursor*/; } }";
    c.open(J, code);
    let p = at(J, code, "/*cursor*/");
    let result = c.call("textDocument/completion", p.clone());
    assert!(
        result["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["label"] == "appName"),
        "{result}"
    );
    let mut times = vec![];
    for _ in 0..1000 {
        let now = std::time::Instant::now();
        let r = c.call("textDocument/completion", p.clone());
        times.push(now.elapsed());
        assert_eq!(r, result);
    }
    times.sort();
    eprintln!(
        "Spark method completion over stdio p50 {:?}, p95 {:?}, p99 {:?}",
        times[499], times[949], times[989]
    );
    c.shutdown();
}
#[test]
fn package_and_auto_import() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.open(
        "file:///example/Widget.java",
        "package com.example; public class Widget {}",
    );
    let java = "package app;\nclass A { Widg x; }";
    c.open(J, java);
    let response = c.call("textDocument/completion", at(J, java, " x;"));
    let item = &response["items"][0];
    assert_eq!(item["label"], "Widget");
    assert_eq!(
        item["additionalTextEdits"][0]["newText"],
        "\nimport com.example.Widget;\n"
    );
    let changed = "import com.ex/*cursor*/";
    c.change(J, 2, json!([{"text":changed}]));
    let response = c.call("textDocument/completion", at(J, changed, "/*cursor*/"));
    assert_eq!(response["items"][0]["label"], "example");
    c.shutdown();
}
#[test]
fn build_execution_needs_trust() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let wrapper = path.join("gradlew");
    fs::write(path.join("settings.gradle"), "").unwrap();
    fs::write(&wrapper, "#!/bin/sh\ntouch executed\nexit 1\n").unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let url = json!(url::Url::from_directory_path(path).unwrap().as_str());
    for trust in [false, true] {
        let mut c = Client::start(url.clone(), json!({"trusted":trust}));
        c.ready();
        if trust {
            while !c.notes.iter().any(|n| {
                n.params["message"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Build import failed"))
            }) {
                if let Message::Notification(n) = c.rx.recv_timeout(Duration::from_secs(3)).unwrap()
                {
                    c.notes.push(n)
                }
            }
        } else {
            for arg in [json!("untitled:other"), json!("bad"), Value::Null] {
                let r = c.response(
                    "workspace/executeCommand",
                    json!({
                        "command":"javaLsp.trust","arguments":[arg]
                    }),
                );
                assert_eq!(r.error.unwrap().code, -32602);
            }
        }
        assert_eq!(path.join("executed").exists(), trust);
        c.shutdown();
    }
}

#[test]
fn unsafe_renames_are_declined() {
    let mut c = Client::start(Value::Null, Value::Null);
    let java = "class Person { public String getName() {return null;} }";
    c.open(J, java);
    c.open(K, "fun f(p: Missing) = p.name");
    let mut p = at(J, java, "getName");
    p["newName"] = json!("getDisplayName");
    assert!(c.response("textDocument/rename", p.clone()).error.is_some());
    c.change(K, 2, json!([{"text":"fun f(p: Person) = p.name"}]));
    c.change(J,2,json!([{"text":"class Person { String getName(){return null;} String getName(int n){return null;} }"}]));
    assert!(c.response("textDocument/rename", p).error.is_some());
}
#[test]
fn invalid_edit_blocks_rename_until_resync() {
    let mut c = Client::start(Value::Null, Value::Null);
    let source = "class Person { String getName() {return null;} }";
    c.open(J, source);
    let mut p = at(J, source, "getName");
    p["newName"] = json!("getDisplayName");
    c.change(J,2,json!([{"range":{"start":{"line":10,"character":0},"end":{"line":10,"character":2}},"text":""}]));
    assert_eq!(
        c.response("textDocument/rename", p.clone())
            .error
            .unwrap()
            .code,
        -32801
    );
    c.change(J, 3, json!([{"text":source}]));
    assert_eq!(
        c.call("textDocument/rename", p)["documentChanges"][0]["textDocument"]["version"],
        3
    );
    c.shutdown();
}
#[test]
fn changed_disk_file_blocks_rename() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("Helper.java");
    std::fs::write(&path, "class Helper { int run(){return 1;} }").unwrap();
    let mut c = Client::start(
        json!(url::Url::from_directory_path(root.path()).unwrap().as_str()),
        Value::Null,
    );
    c.ready();
    let java = "class Job { void run(Helper h){ h.run(); } }";
    c.open(J, java);
    let mut p = at(J, java, "run();");
    p["newName"] = json!("start");
    assert_eq!(
        c.call("textDocument/rename", p.clone())["documentChanges"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    std::fs::write(&path, "// old position no longer valid").unwrap();
    assert!(c.response("textDocument/rename", p).error.is_some());
    c.shutdown();
}
#[test]
fn signature_help_and_symbols() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.open(
        S,
        "class Codec { def encode(a: String, n: Int): String = a }",
    );
    let source = "class Job { void run(Codec codec) { codec.encode(value(1,2), 5); } }";
    c.open(J, source);
    let response = c.call("textDocument/signatureHelp", at(J, source, "5)"));
    assert_eq!(response["activeParameter"], 1);
    assert_eq!(response["signatures"][0]["parameters"][1]["label"], "Int");
    c.ready();
    assert_eq!(
        c.call("textDocument/signatureHelp", at(J, source, "5)")),
        response
    );
    let search = c.call("workspace/symbol", json!({"query":"encod"}));
    assert_eq!(search[0]["location"]["uri"], S);
    c.shutdown();
}
#[test]
fn overload_resolution_for_literals() {
    let mut c = Client::start(Value::Null, Value::Null);
    let java = "class Person { int get(int i){return i;} String get(String s){return s;} }";
    let kotlin = "fun use(p: Person) = p.get(\"x\")";
    c.open(J, java);
    c.open(K, kotlin);
    let result = c.call("textDocument/definition", at(K, kotlin, "get("));
    assert_eq!(result["range"]["start"], pos(java, "get(String"));
    c.shutdown();
}
#[test]
fn refresh_keeps_unsaved_overlays() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("Helper.java");
    let helper = url::Url::from_file_path(&path).unwrap().to_string();
    let mut c = Client::start(
        json!(url::Url::from_directory_path(root.path()).unwrap().as_str()),
        Value::Null,
    );
    c.ready();
    let java = "class Job { void run(Helper h){ h.run(); } }";
    c.open(J, java);
    let at_call = at(J, java, "run();");
    assert!(c.call("textDocument/definition", at_call.clone()).is_null());
    for iteration in 0..2 {
        if iteration == 1 {
            c.open(&helper, "class Helper { int changed(){return 2;} }")
        }
        std::fs::write(&path, "class Helper { int run(){return 1;} }").unwrap();
        c.notes.clear();
        c.notify(
            "workspace/didChangeWatchedFiles",
            json!({"changes":[{"uri":helper,"type":1}]}),
        );
        c.ready();
        let reply = c.call("textDocument/definition", at_call.clone());
        assert_eq!(reply.is_null(), iteration == 1);
    }
    c.shutdown();
}
#[test]
fn cancelled_search_returns_only_one_response() {
    let mut c = Client::start(Value::Null, Value::Null);
    let source = format!(
        "class Person {{ {} }}",
        (0..20000)
            .map(|i| format!("int method{i}(){{return {i};}}"))
            .collect::<String>()
    );
    c.open(J, &source);
    c.seq += 1;
    c.send(
        Request::new(
            c.seq.into(),
            "workspace/symbol".into(),
            json!({"query":"absent"}),
        )
        .into(),
    );
    c.notify("$/cancelRequest", json!({"id":c.seq}));
    loop {
        if let Message::Response(r) = c.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            assert_eq!(r.id, c.seq.into());
            if let Some(e) = r.error {
                assert_eq!(e.code, -32800)
            } else {
                assert_eq!(r.result.unwrap(), json!([]))
            }
            break;
        }
    }
    c.call("workspace/symbol", json!({"query":"method1"}));
    c.shutdown();
}
#[test]
#[ignore = "uses the installed JDK"]
fn jdk_member_chains() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    for (i, (start, want)) in [
        ("System.out.pri", "println"),
        ("new java.util.ArrayList().str", "stream"),
        ("String.val", "valueOf"),
    ]
    .iter()
    .enumerate()
    {
        let code = format!(
            "import java.util.ArrayList; class Demo {{ void test() {{ {}/*here*/; }} }}",
            start
        );
        if i == 0 {
            c.open(J, &code)
        } else {
            c.change(J, i as i32 + 1, json!([{"text":code}]))
        }
        let result = c.call("textDocument/completion", at(J, &code, "/*here*/"));
        assert!(
            result["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["label"] == *want),
            "{result}"
        );
    }
    c.shutdown();
}
#[test]
#[ignore = "uses the installed JDK with src.zip"]
fn jdk_definition() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let java = "class Demo { void run() { String.valueOf(1); System.nanoTime(); } }";
    c.open(J, java);
    let loc = c.call("textDocument/definition", at(J, java, "nanoTime"));
    let first = &loc[0];
    let path = url::Url::parse(first["uri"].as_str().unwrap())
        .unwrap()
        .to_file_path()
        .unwrap();
    let content = std::fs::read_to_string(path).unwrap();
    let line = first["range"]["start"]["line"].as_u64().unwrap() as usize;
    assert!(content.lines().nth(line).unwrap().contains("nanoTime("));
    c.shutdown();
}
#[test]
fn duplicate_sources_are_navigable_but_unsafe_to_refactor() {
    let mut c = Client::start(Value::Null, json!({"offline":true}));
    let app = "file:///app/Use.java";
    let a = "file:///first/dep/Tool.java";
    let b = "file:///second/dep/Tool.java";
    let code = "package app; class Use { dep.Tool field; }";
    let source = "package dep; public class Tool { public int value(){ return 1; } }";
    c.open(app, code);
    c.open(b, source);
    c.open(a, source);
    c.ready();
    let params = at(app, code, "Tool");
    let info = c.call("javaLsp/projectModel", params.clone());
    assert_eq!(info["className"], "dep.Tool", "{info}");
    assert!(info["ambiguous"] == true && info["origin"].is_null());
    let candidates = &info["sourceCandidates"];
    assert_eq!(candidates[0]["uri"], a);
    assert_eq!(candidates[1]["uri"], b);
    for method in ["textDocument/definition", "textDocument/typeDefinition"] {
        assert_eq!(&c.call(method, params.clone()), candidates);
    }
    for uri in [a, b] {
        let d = c.call(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri}}),
        );
        assert!(
            d["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "duplicate-class"),
            "{d}"
        );
        for word in ["Tool", "value"] {
            let mut r = at(uri, source, word);
            assert!(c.call("textDocument/prepareRename", r.clone()).is_null());
            r["newName"] = json!("Renamed");
            assert!(
                c.response("textDocument/rename", r)
                    .error
                    .unwrap()
                    .message
                    .contains("duplicate")
            );
        }
    }
    c.change(b, 2, json!([{"text":source.replace("dep;","other;")}]));
    let info = c.call("javaLsp/projectModel", params.clone());
    assert_eq!(info["source"]["uri"], a);
    assert_eq!(info["ambiguous"], false);
    assert_eq!(c.call("textDocument/definition", params)["uri"], a);
    assert!(
        !c.call("textDocument/prepareRename", at(a, source, "value"))
            .is_null()
    );
    c.shutdown();
}
#[test]
fn test_helpers_are_hidden_from_production() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.open(
        "file:///p/src/test/java/Fixture.java",
        "class Fixture { void check() {} }",
    );
    let source = "class Demo { void run(Fixture f){ f.check(); } }";
    for (path, visible) in [
        ("p/src/main", false),
        ("q/src/test", false),
        ("p/src/test", true),
    ] {
        let uri = format!("file:///{path}/java/Demo.java");
        c.open(&uri, source);
        assert_eq!(
            !c.call("textDocument/definition", at(&uri, source, "check"))
                .is_null(),
            visible
        );
    }
    c.shutdown();
}

fn location_line(loc: &Value, ext: &str) -> String {
    let loc = loc.as_array().map_or(loc, |arr| &arr[0]);
    let uri = loc["uri"].as_str().expect("expected a source location");
    let path = url::Url::parse(uri).unwrap().to_file_path().unwrap();
    assert_eq!(path.extension().unwrap(), ext);
    assert!(path.metadata().unwrap().permissions().readonly());
    let line = loc["range"]["start"]["line"].as_u64().unwrap() as usize;
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .nth(line)
        .unwrap()
        .to_owned()
}

fn spark_client(label: &str) -> Client {
    let cp = fixture_cp(label);
    Client::start(
        Value::Null,
        json!({"classpath":std::env::split_paths(&cp).collect::<Vec<_>>()}),
    )
}
#[test]
#[ignore = "uses the pinned Spark artifacts and sources from tests/tools/fixtures.py"]
fn spark_matrix_navigation() {
    for target in ["spark-3.5.6-2.12", "spark-3.5.6-2.13", "spark-4.0.0-2.13"] {
        let mut c = spark_client(target);
        let code = r#"import org.apache.spark.sql.SparkSession;
class Job { SparkSession run(){return SparkSession.builder().appName("demo").getOrCreate();} }"#;
        c.open(J, code);
        c.ready();
        let mut p = at(J, code, "appName");
        let labels = c.call("textDocument/completion", p.clone());
        assert!(
            labels["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["label"] == "appName"),
            "{target} {labels}"
        );
        for name in ["builder", "appName", "getOrCreate"] {
            p["position"] = pos(code, name);
            let def = c.call("textDocument/definition", p.clone());
            assert!(!def.is_null(), "{target} {name}");
            let line = location_line(&def, "scala");
            assert!(line.contains(&format!("def {name}")), "{target} {line}");
        }
        c.shutdown()
    }
}

#[test]
#[ignore = "uses compiler fixture outputs from tests/tools/mixed.py build"]
fn mixed_binary_navigation() {
    for (target, ext, calls) in [
        (
            "kotlin-2.4.0",
            "kt",
            vec![
                ("readJava", "fun read("),
                ("label", "fun label("),
                ("getItem", "val item"),
            ],
        ),
        (
            "scala-2.12.20",
            "scala",
            vec![("item", "val item"), ("read", "def read(text:Int)")],
        ),
        (
            "scala-2.13.18",
            "scala",
            vec![("item", "val item"), ("read", "def read(text:Int)")],
        ),
        (
            "scala-3.7.3",
            "scala",
            vec![("item", "val item"), ("read", "def read(text:Int)")],
        ),
    ] {
        let jar = std::env::current_dir()
            .unwrap()
            .join(format!("target/matrix/{target}/example.jar"));
        let mut c = Client::start(Value::Null, json!({"classpath":[jar]}));
        let code = if ext == "kt" {
            r#"import demo.Codec; class Use { void f(Codec c){c.readJava("x");c.label("ok");c.getItem();} }"#
        } else {
            "import demo.Codec; class Use { void f(Codec c){c.item();c.read(1);} }"
        };
        c.open(J, code);
        c.ready();
        for (name, expected) in calls {
            let def = c.call("textDocument/definition", at(J, code, name));
            assert!(!def.is_null(), "{target} {name}");
            let line = location_line(&def, ext);
            assert!(line.contains(expected), "{line}");
        }
        c.shutdown();
    }
}

fn uri(path: &std::path::Path) -> String {
    url::Url::from_file_path(path).unwrap().to_string()
}
#[test]
fn folders_isolate_identical_source_names() {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    for (i, d) in dirs.iter().enumerate() {
        std::fs::write(
            d.path().join("Api.java"),
            format!("package p; class Api {{ int value{i}(){{return {i};}} }}"),
        )
        .unwrap();
    }
    let folders = dirs
        .iter()
        .map(|d| json!({"uri":uri(d.path()),"name":"module"}))
        .collect::<Vec<_>>();
    let mut c = Client::init(json!({"workspaceFolders":folders,"capabilities":{}}));
    c.ready();
    for (i, d) in dirs.iter().enumerate() {
        let u = uri(&d.path().join("Use.java"));
        let code = "package p; class Use { void f(Api api){ api./*cursor*/; } }";
        c.open(&u, code);
        let items = c.call("textDocument/completion", at(&u, code, "/*cursor*/"));
        let labels = items["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["label"].as_str())
            .collect::<Vec<_>>();
        assert!(labels.contains(&format!("value{i}").as_str()));
        assert!(!labels.contains(&format!("value{}", 1 - i).as_str()));
        assert_eq!(
            c.call("textDocument/definition", at(&u, code, "Api"))["uri"],
            uri(&d.path().join("Api.java"))
        )
    }
    c.notes.clear();
    c.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event":{"removed":[folders[1]],"added":[]}}),
    );
    c.ready();
    let symbols = c.call("workspace/symbol", json!({"query":"value1"}));
    assert_eq!(symbols, json!([]));
    c.shutdown()
}

#[test]
fn file_watching_without_client_support() {
    let root = tempfile::tempdir().unwrap();
    let code = "class Main { Api api; }";
    let main = uri(&root.path().join("Main.java"));
    let api = root.path().join("Api.java");
    let mut c = Client::start(json!(uri(root.path())), Value::Null);
    c.ready();
    c.open(&main, code);
    let p = at(&main, code, "Api");
    assert!(c.call("textDocument/definition", p.clone()).is_null());
    c.notes.clear();
    std::fs::write(&api, "class Api {}").unwrap();
    c.ready();
    assert_eq!(c.call("textDocument/definition", p)["uri"], uri(&api));
    c.shutdown()
}

#[test]
fn first_definition_is_cancellable_while_build_trust_is_pending() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("settings.gradle"), "").unwrap();
    fs::write(root.join("gradlew"), "#!/bin/sh\necho imported > count\n").unwrap();
    let code = "class Use { Missing missing; Use self; }";
    let main = uri(&root.join("Use.java"));
    let mut c = Client::start(json!(uri(root)), json!({"watchFiles":false}));
    let prompt = loop {
        match c.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            Message::Request(r) => break r,
            Message::Notification(n) => c.notes.push(n),
            _ => panic!(),
        }
    };
    c.ready();
    c.open(&main, code);
    let response = |c: &mut Client, id: i32| loop {
        match c.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            Message::Response(r) => {
                assert_eq!(r.id, id.into());
                break r;
            }
            Message::Notification(n) => c.notes.push(n),
            _ => panic!(),
        }
    };
    for id in [90, 91, 92] {
        c.send(
            Request::new(
                id.into(),
                "textDocument/definition".into(),
                at(&main, code, "Missing"),
            )
            .into(),
        );
        // A local result can still be delivered before the trust decision.
        let local = c.call("textDocument/definition", at(&main, code, "Use self"));
        assert_eq!(local["uri"], main);
        // An unrelated live overlay arriving while the trust dialog is open
        // must not cancel the original jump. Its own cursor can still go stale.
        c.open(K, "class Visible");
        c.change(K, 2, json!([{"text":"class Updated"}]));
        c.notify("textDocument/didClose", json!({"textDocument":{"uri":K}}));
        if id == 90 {
            c.change(&main, 2, json!([{"text":code.to_owned()+"\n"}]));
            assert_eq!(response(&mut c, id).error.unwrap().code, -32801);
        } else if id == 91 {
            c.notify("$/cancelRequest", json!({"id":id}));
            assert_eq!(response(&mut c, id).error.unwrap().code, -32800);
        } else {
            c.send(
                lsp_server::Response::new_ok(
                    prompt.id.clone(),
                    json!({"title":"Local analysis only"}),
                )
                .into(),
            );
            let declined = response(&mut c, id);
            assert!(declined.error.is_none() && declined.result.is_none_or(|v| v.is_null()));
        }
    }
    assert!(!root.join("count").exists());
    c.shutdown();
}

#[test]
fn trust_and_model_cache_with_failed_refresh() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let module = path.join("nested");
    let source = module.join("src/main/java");
    let generated = module.join("build/generated");
    fs::create_dir_all(&generated).unwrap();
    fs::create_dir_all(&source).unwrap();
    fs::write(generated.join("Auto.java"), "class Auto {}").unwrap();
    let settings = module.join("settings.gradle");
    fs::write(&settings, "// v1").unwrap();
    let wrapper = module.join("gradlew");
    let rows = json!([{"scope":"main","dir":module,"roots":[source],"generated":[generated],"release":17}]);
    fs::write(
        &wrapper,
        format!(
            r#"#!/bin/sh
echo imported >> count
if [ -f fail ]; then exit 1; fi
for arg in "$@"; do case "$arg" in
 -DjavaLsp.model=*) echo '{}' > "${{arg#*=}}";;
esac; done
"#,
            rows
        ),
    )
    .unwrap();
    // A wrapper extracted from a source ZIP can lack execute permission.
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o600)).unwrap();
    let main = uri(&source.join("Example.java"));
    let code = "class Example { Auto value; }";
    let info = json!({"textDocument":{"uri":main}});
    let mut c = Client::start(json!(uri(path)), json!({"watchFiles":false}));
    let prompt = loop {
        match c.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            Message::Request(r) => break r,
            Message::Notification(n) => c.notes.push(n),
            _ => panic!(),
        }
    };
    assert_eq!(prompt.method, "window/showMessageRequest");
    assert!(!module.join("count").exists());
    c.send(lsp_server::Response::new_ok(prompt.id, json!({"title":"Trust and import"})).into());
    c.wait_log("Imported ");
    assert_eq!(
        wrapper.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    c.open(&main, code);
    assert_eq!(c.call("javaLsp/projectModel", info.clone())["release"], 17);
    assert_eq!(
        c.call("textDocument/definition", at(&main, code, "Auto"))["uri"],
        uri(&generated.join("Auto.java"))
    );
    c.shutdown();
    let mut c = Client::start(
        json!(uri(path)),
        json!({"trusted":true,"offline":true,"watchFiles":false}),
    );
    c.ready();
    assert_eq!(c.call("javaLsp/projectModel", info.clone())["release"], 17);
    assert_eq!(
        fs::read_to_string(module.join("count")).unwrap(),
        "imported\n"
    );
    c.shutdown();
    fs::write(module.join("fail"), "").unwrap();
    fs::write(settings, "// v2").unwrap();
    let mut c = Client::start(json!(uri(path)), json!({"trusted":true,"watchFiles":false}));
    c.wait_log("Build import failed");
    let status = c.call("javaLsp/projectModel", info);
    assert_eq!(status["release"], 17);
    assert_eq!(status["stale"], true);
    assert_eq!(
        fs::read_to_string(module.join("count")).unwrap(),
        "imported\nimported\n"
    );
    c.shutdown()
}

#[test]
fn immediate_rename_waits_for_closed_callers() {
    let root = tempfile::tempdir().unwrap();
    let code = "package p; class A { void run(){} }";
    let main = uri(&root.path().join("A.java"));
    std::fs::write(
        root.path().join("B.java"),
        "package p; class B { void go(A a){ a.run(); } }",
    )
    .unwrap();
    let mut c = Client::start(json!(uri(root.path())), Value::Null);
    c.open(&main, code);
    let mut p = at(&main, code, "run");
    p["newName"] = json!("execute");
    let edit = c.call("textDocument/rename", p);
    assert_eq!(edit["documentChanges"].as_array().unwrap().len(), 2);
    c.shutdown()
}

#[test]
#[ignore = "uses Maven Central from an empty isolated repository"]
fn automatic_maven_source_download_and_versions() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let path = temp.path().join("workspace");
    fs::create_dir(&path).unwrap();
    let wrapper = path.join("mvnw");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexec mvn '-Dmaven.repo.local={}' \"$@\"\n",
            repo.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(path.join("pom.xml"),r#"<project><modelVersion>4.0.0</modelVersion><groupId>ex</groupId><artifactId>parent</artifactId><version>1</version><packaging>pom</packaging>
     <modules><module>one</module><module>two</module></modules></project>"#).unwrap();
    let modules = [("one", "3.12.0", 11), ("two", "3.14.0", 17)];
    for (module, version, release) in modules {
        fs::create_dir_all(path.join(module).join("src/main/java")).unwrap();
        fs::write(path.join(module).join("pom.xml"),format!(r#"<project><modelVersion>4.0.0</modelVersion><groupId>ex</groupId><artifactId>{module}</artifactId><version>1</version>
        <properties><maven.compiler.release>{release}</maven.compiler.release></properties>
        <dependencies><dependency><groupId>org.apache.commons</groupId><artifactId>commons-lang3</artifactId><version>{version}</version></dependency></dependencies></project>"#)).unwrap()
    }
    let code = r#"import org.apache.commons.lang3.StringUtils;
class Demo { boolean check(){return StringUtils.isBlank(" ");} }"#;
    for offline in [false, true] {
        let mut c = Client::start(
            json!(uri(&path)),
            json!({"trusted":true,"offline":offline,"watchFiles":false}),
        );
        if offline {
            c.ready()
        } else {
            c.wait_log("Imported ")
        }
        for (module, version, release) in modules {
            let u = uri(&path.join(module).join("src/main/java/Demo.java"));
            c.open(&u, code);
            let info=c.call("javaLsp/projectModel",json!({"textDocument":{"uri":u},"className":"org.apache.commons.lang3.StringUtils"}));
            assert_eq!(info["release"], release, "{info}");
            assert_eq!(
                info["coordinates"],
                format!("org.apache.commons:commons-lang3:{version}")
            );
            let source = repo.join(format!(
                "org/apache/commons/commons-lang3/{version}/commons-lang3-{version}-sources.jar"
            ));
            assert_eq!(source.exists(), offline);
            let result = c.call("textDocument/definition", at(&u, code, "isBlank"));
            assert!(source.exists(), "{source:?}");
            let line = location_line(&result, "java");
            assert!(
                line.contains("boolean isBlank(final CharSequence"),
                "{line}"
            );
        }
        c.shutdown()
    }
}

#[test]
#[ignore = "uses the installed JDK platform modules"]
fn jdk_module_readability_live() {
    for release in [11, 17, 21] {
        let mut c = Client::start(Value::Null, json!({"release":release}));
        c.ready();
        let module = "file:///example/module-info.java";
        let code = "package demo; import java.sql.Connection; class Job { Connection conn; }";
        c.open(module, "module demo { }");
        c.open(J, code);
        let info = c.call(
            "javaLsp/projectModel",
            json!({"textDocument":{"uri":J},"className":"java.sql.Connection"}),
        );
        assert_eq!(info["dependencyModule"], "java.sql", "{info}");
        assert!(
            c.diag(J)
                .iter()
                .any(|d| d["severity"] == 1 && d["message"].as_str().unwrap().contains("java.sql"))
        );
        let mut p = at(J, code, "Connection conn");
        assert!(
            c.call("textDocument/hover", p.clone()).is_null(),
            "{release}"
        );
        c.change(
            module,
            2,
            json!([{"text":"module demo { requires java.sql; }"}]),
        );
        assert!(
            c.call("textDocument/hover", p.clone())["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("java.sql.Connection")
        );
        assert!(c.diag(J).iter().all(|d| d["severity"] != 1));
        c.change(module, 3, json!([{"text":"module demo { }"}]));
        p["position"] = pos(code, "Connection conn");
        assert!(c.call("textDocument/hover", p).is_null());
        c.shutdown()
    }
}

#[path = "cases/editing.rs"]
mod editing;
#[path = "cases/semantics.rs"]
mod semantics;

fn byte(src: &str, position: &Value) -> usize {
    let n = position["line"].as_u64().unwrap() as usize;
    let base = src
        .split_inclusive('\n')
        .take(n)
        .map(str::len)
        .sum::<usize>();
    let mut col = position["character"].as_u64().unwrap() as usize;
    for (offset, ch) in src[base..].char_indices() {
        if col == 0 {
            return base + offset;
        }
        assert_ne!(ch, '\n');
        col -= ch.len_utf16()
    }
    assert_eq!(col, 0);
    src.len()
}

fn apply(src: &str, edits: &Value) -> String {
    let mut rows = edits
        .as_array()
        .unwrap()
        .iter()
        .map(|edit| {
            let r = &edit["range"];
            (
                byte(src, &r["start"]),
                byte(src, &r["end"]),
                edit["newText"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    rows.sort();
    let mut out = src.to_owned();
    let mut limit = src.len();
    for (a, b, change) in rows.into_iter().rev() {
        assert!(b <= limit && a <= b, "Overlapping edits {edits}");
        out.replace_range(a..b, change);
        limit = a
    }
    out
}

#[path = "cases/navigation.rs"]
mod navigation;

#[path = "cases/refactor.rs"]
mod refactor;

#[test]
fn diagnostic_refresh_leaves_room_for_user_actions() {
    let mut c = Client::init(json!({"capabilities":{
        "textDocument":{"diagnostic":{}},
        "workspace":{"diagnostics":{"refreshSupport":true}}
    }}));
    c.ready();
    // Simulate a client pulling every buffer, then asking for an edit
    // before waiting for any diagnostic responses.
    let docs: Vec<_> = (0..120).map(|i| format!("file:///p/C{i}.java")).collect();
    for (i, u) in docs.iter().enumerate() {
        c.open(u, &format!("package p; class C{i} {{}}"));
    }
    let code = "package p;\nimport p.C1;\nimport p.C1;\nclass App { C0 helper; }";
    c.open(J, code);
    for uri in &docs {
        c.seq += 1;
        c.send(
            Request::new(
                c.seq.into(),
                "textDocument/diagnostic".into(),
                json!({"textDocument":{"uri":uri}}),
            )
            .into(),
        );
    }
    c.seq += 1;
    let pos = pos(code, "App");
    c.send(
        Request::new(
            c.seq.into(),
            "textDocument/codeAction".into(),
            json!({"textDocument":{"uri":J},"range":{"start":pos,"end":pos},
            "context":{"only":["source.organizeImports"],"diagnostics":[]}}),
        )
        .into(),
    );
    // Loading and closing a second document during this burst must not
    // discard requests for any of the original documents.
    c.open(K, "class Extra");
    c.notify("textDocument/didClose", json!({"textDocument":{"uri":K}}));
    let mut left = docs.len() + 1;
    let mut refresh = 0;
    while left > 0 || refresh == 0 {
        match c.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            Message::Response(r) => {
                assert!(r.error.is_none(), "{r:?}");
                let result = r.result.unwrap();
                if r.id == c.seq.into() {
                    assert_eq!(result[0]["kind"], "source.organizeImports", "{result}");
                } else {
                    assert_eq!(result["kind"], "full");
                }
                left -= 1;
            }
            Message::Request(r) => {
                assert_eq!(r.method, "workspace/diagnostic/refresh");
                c.send(lsp_server::Response::new_ok(r.id, ()).into());
                refresh += 1;
            }
            Message::Notification(n) => c.notes.push(n),
        }
    }
    assert!(refresh < docs.len());
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn closing_an_overlay_refreshes_the_remaining_dependent() {
    let mut c = Client::init(json!({"capabilities":{
        "textDocument":{"diagnostic":{}},
        "workspace":{"diagnostics":{"refreshSupport":true}}
    }}));
    c.ready();
    let helper = "file:///example/Helper.java";
    let p = json!({"textDocument":{"uri":J}});
    c.open(J, "class App { Helper h; }");
    c.open(helper, "class Helper {}");
    for open in [true, false] {
        let request = loop {
            if let Message::Request(r) = c.rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                break r;
            }
        };
        assert_eq!(request.method, "workspace/diagnostic/refresh");
        c.send(lsp_server::Response::new_ok(request.id, ()).into());
        let d = c.call("textDocument/diagnostic", p.clone());
        assert_eq!(d["items"].as_array().unwrap().is_empty(), open, "{d}");
        if open {
            c.notify(
                "textDocument/didClose",
                json!({"textDocument":{"uri":helper}}),
            );
        }
    }
    c.shutdown()
}

#[test]
fn shutdown_drains_racing_client_messages() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    c.call("shutdown", Value::Null);
    c.notify("$/cancelRequest", json!({"id":0}));
    let r = c.response("textDocument/diagnostic", json!({"textDocument":{"uri":J}}));
    assert_eq!(r.error.unwrap().code, -32600);
    c.notify("exit", Value::Null);
    assert!(c.child.wait().unwrap().success());
}

#[test]
fn progress_waits_for_a_slow_client_ack() {
    let mut c = Client::init(json!({"capabilities":{"window":{"workDoneProgress":true}}}));
    let Message::Request(r) = c.rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!()
    };
    assert_eq!(r.method, "window/workDoneProgress/create");
    c.ready();
    assert!(c.notes.iter().all(|n| n.method != "$/progress"));
    c.send(lsp_server::Response::new_ok(r.id, ()).into());
    for kind in ["begin", "end"] {
        let Message::Notification(n) = c.rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!()
        };
        assert_eq!(n.method, "$/progress");
        assert_eq!(n.params["token"], r.params["token"]);
        assert_eq!(n.params["value"]["kind"], kind);
    }
    c.shutdown();
}

#[path = "cases/inspections.rs"]
mod inspections;

#[path = "cases/frameworks.rs"]
mod frameworks;

#[test]
#[ignore = "uses the installed JDK 21 or newer"]
fn version_manager_release_changes_preserve_unsaved_java() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pin = root.join(".java-version");
    let doc = uri(&root.join("App.java"));
    let req = json!({"textDocument":{"uri":doc},"className":"java.lang.String"});
    let code = "class App { String first(java.util.List<String> a) { return a.getFirst(); } }";
    std::fs::write(&pin, "openjdk64-17.0.11").unwrap();
    let mut c = Client::start(
        json!(uri(root)),
        json!({"trusted":false,"watchFiles":false}),
    );
    c.ready();
    c.open(&doc, code);
    for release in [17, 21, 11] {
        if release != 17 {
            c.notes.clear();
            std::fs::write(&pin, release.to_string()).unwrap();
            c.notify(
                "workspace/didChangeWatchedFiles",
                json!({"changes":[{"uri":uri(&pin),"type":2}]}),
            );
            c.ready();
        }
        let m = c.call("javaLsp/projectModel", req.clone());
        assert_eq!(m["release"], release);
        assert_eq!(m["origin"], "jdk");
        let d = c.call("textDocument/diagnostic", req.clone());
        assert_eq!(
            d["items"].to_string().contains("getFirst"),
            release < 21,
            "{d}"
        );
    }
    c.shutdown();
    let mut c = Client::start(json!(uri(root)), json!({"release":17}));
    c.ready();
    assert_eq!(c.call("javaLsp/projectModel", req)["release"], 17);
    c.shutdown();
}

#[test]
fn nested_workspace_folder_has_its_own_trust_and_model() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let outer = dir.path();
    let nested = outer.join("other");
    for (root, name) in [(outer, "Outer"), (nested.as_path(), "Other")] {
        let source = root.join("src/main/java");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join(format!("{name}.java")),
            format!("class {name} {{}}"),
        )
        .unwrap();
        fs::write(root.join("settings.gradle"), "").unwrap();
        let data = json!([{"scope":"main","dir":root,"roots":[source],"release":17}]);
        fs::write(
            root.join("gradlew"),
            format!(
                r#"#!/bin/sh
echo imported >> count
for arg in "$@"; do case "$arg" in
 -DjavaLsp.model=*) echo '{data}' > "${{arg#*=}}";;
esac; done
"#
            ),
        )
        .unwrap();
    }
    let child = json!({"uri":uri(&nested),"name":"child"});
    let info = json!({"textDocument":{"uri":uri(&nested.join("src/main/java/Other.java"))}});
    let mut c = Client::init(json!({
        "workspaceFolders":[{"uri":uri(outer),"name":"root"},child,child],"capabilities":{},
        "initializationOptions":{"trustedRoots":[uri(outer)],"watchFiles":false}
    }));
    c.wait_log("Imported ");
    assert_eq!(
        fs::read_to_string(outer.join("count")).unwrap(),
        "imported\n"
    );
    let runs = nested.join("count");
    assert!(!runs.exists(), "nested wrapper ran without its own trust");
    assert!(c.call("javaLsp/projectModel", info.clone())["stale"] == true);
    c.notes.clear();
    c.call(
        "workspace/executeCommand",
        json!({"command":"javaLsp.trust","arguments":[uri(&nested)]}),
    );
    c.wait_log("Imported ");
    assert_eq!(fs::read_to_string(&runs).unwrap(), "imported\n");
    assert_eq!(c.call("javaLsp/projectModel", info)["release"], 17);
    c.notes.clear();
    c.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event":{"removed":[child],"added":[]}}),
    );
    c.wait_log("Imported ");
    assert_eq!(fs::read_to_string(runs).unwrap(), "imported\n");
    assert_eq!(
        c.call("workspace/symbol", json!({"query":"Other"})),
        json!([])
    );
    c.shutdown()
}
