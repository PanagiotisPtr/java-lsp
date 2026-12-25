use super::*;

fn rename(c: &mut Client, u: &str, src: &str, mark: &str, name: &str) -> lsp_server::Response {
    let mut p = at(u, src, mark);
    p["newName"] = json!(name);
    c.response("textDocument/rename", p)
}
fn changed(edit: &Value, uri: &str, s: &str) -> String {
    let docs = edit["documentChanges"].as_array().unwrap();
    let doc = docs
        .iter()
        .find(|x| x["textDocument"]["uri"] == uri)
        .unwrap();
    apply(s, &doc["edits"])
}
fn transactional() -> Value {
    json!({"capabilities":{"workspace":{"workspaceEdit":{"documentChanges":true,"resourceOperations":["rename"],"failureHandling":"transactional"}}}})
}

#[test]
fn shadowing_and_new_overload_capture_fail_without_mutation() {
    let mut c = Client::start(Value::Null, Value::Null);
    let s = "class Person {int x; int look(){int n = 0; return x + n;} void call(String s){} void take(Object o){} }";
    let u = "file:///example/Orders.java";
    let caller = r#"class Orders { void test(Person a){a.call("one");a.take("two");} }"#;
    c.open(J, s);
    c.open(u, caller);
    c.ready();
    for (old, new) in [("n =", "x"), ("call(", "take")] {
        assert!(rename(&mut c, J, s, old, new).error.is_some());
    }
    assert_eq!(
        c.call("textDocument/definition", at(u, caller, "take("))["range"]["start"],
        pos(s, "take(")
    );
    let caller = caller.replace("\"two\"", "42");
    c.change(u, 2, json!([{"text":caller}]));
    let r = rename(&mut c, J, s, "call(", "take").result.unwrap();
    assert!(changed(&r, u, &caller).contains("a.take(\"one\");a.take(42)"));
    let r = rename(&mut c, J, s, "n =", "total").result.unwrap();
    assert!(changed(&r, J, s).contains("int total = 0; return x + total"));
    c.shutdown()
}

#[test]
fn file_operations_need_rollback_and_cannot_overwrite() {
    let java = "package example; public class Person { public Person(){} }";
    let kt = "package demo\nimport example.Person as Subject\nfun fresh() = Subject()";
    for caps in [
        json!({"documentChanges":true}),
        json!({"documentChanges":true,"resourceOperations":["rename"],"failureHandling":"abort"}),
    ] {
        let mut c = Client::init(json!({"capabilities":{"workspace":{"workspaceEdit":caps}}}));
        c.open(J, java);
        assert!(rename(&mut c, J, java, "Person", "Client").error.is_some());
        c.shutdown()
    }
    let mut c = Client::init(transactional());
    c.open(J, java);
    c.open(K, kt);
    let edit = rename(&mut c, J, java, "Person", "Client").result.unwrap();
    assert!(changed(&edit, J, java).contains("public class Client { public Client()"));
    assert_eq!(changed(&edit, K, kt), kt.replace("Person", "Client"));
    let op = &edit["documentChanges"][2];
    assert_eq!(op["kind"], "rename");
    assert_eq!(op["newUri"], "file:///example/Client.java");
    assert_eq!(op["options"]["overwrite"], false);
    c.open(
        "file:///example/Client.java",
        "package example; class Other {}",
    );
    assert!(rename(&mut c, J, java, "Person", "Client").error.is_some());
    let alias = rename(&mut c, K, kt, "Subject", "User").result.unwrap();
    assert_eq!(alias["documentChanges"].as_array().unwrap().len(), 1);
    assert_eq!(changed(&alias, K, kt), kt.replace("Subject", "User"));
    c.shutdown()
}

#[test]
fn kotlin_scala_properties_and_jvm_bridges() {
    for (owner, model, java, expected) in [
        (
            K,
            "data class Model(var name: String)",
            "class A { String use(Model m){ m.setName(\"x\");return m.getName();} }",
            "m.setLabel(\"x\");return m.getLabel()",
        ),
        (
            S,
            "case class Model(var name:String)",
            "class A { String use(Model m){ m.name_$eq(\"x\");return m.name();} }",
            "m.label_$eq(\"x\");return m.label()",
        ),
    ] {
        let mut c = Client::start(Value::Null, Value::Null);
        c.open(owner, model);
        c.open(J, java);
        let r = rename(&mut c, owner, model, "name", "label");
        assert!(r.error.is_none(), "{r:?}");
        let edit = r.result.unwrap();
        assert!(changed(&edit, J, java).contains(expected));
        c.shutdown()
    }
    let mut c = Client::start(Value::Null, Value::Null);
    let model = r#"class Model {
 @JvmName("exposed") fun value(s: String): String = s
 @JvmOverloads fun label(s:String,n:Int=1):String = s
}
fun text(m:Model) = m.value("t") + m.label("v")"#;
    let java =
        r#"class A {String use(Model m){return m.exposed("a")+m.label("a")+m.label("b",2);} }"#;
    c.open(K, model);
    c.open(J, java);
    let name = rename(&mut c, K, model, "value(", "render").result.unwrap();
    assert_eq!(changed(&name, K, model), model.replace("value", "render"));
    assert_eq!(name["documentChanges"].as_array().unwrap().len(), 1);
    let overloads = rename(&mut c, K, model, "label(", "identifier")
        .result
        .unwrap();
    assert_eq!(
        changed(&overloads, J, java),
        java.replace("label", "identifier")
    );
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn respect_binary_overrides_and_method_references() {
    let mut c = Client::start(Value::Null, Value::Null);
    let s = r#"class Person implements Runnable {
 @Override public void run() {}
 String read(String s) { return s; }
 int read(int i) {return i;}
 java.util.function.Function<String,String> bind() {return this::read;}
}"#;
    c.open(J, s);
    c.ready();
    assert!(rename(&mut c, J, s, "run()", "execute").error.is_some());
    let edit = rename(&mut c, J, s, "read(String", "parse").result.unwrap();
    let src = changed(&edit, J, s);
    assert!(
        src.contains("int read(int i)") && src.contains("this::parse"),
        "{src}"
    );
    c.shutdown()
}

#[test]
fn mixed_signature_reordering_and_literal_argument() {
    let mut c = Client::init(transactional());
    let src = "class Person {String format(String name, int num){return name+num;} String go(){return format(\"x\",3);} }";
    let k = "fun test(p:Person) = p.format(\"x\",3)";
    let s = "object Use { def text(p:Person) = p.format(\"x\",3) }";
    c.open(J, src);
    c.open(K, k);
    c.open(S, s);
    let mut p = at(K, k, "format");
    let info = c.call("javaLsp/prepareChangeSignature", p.clone());
    assert_eq!(info["parameters"][0]["name"], "name");
    assert_eq!(info["parameters"][1]["type"], "int");
    p["parameters"] = json!([1,{"index":0,"name":"text"},{"name":"suffix","type":"String","defaultValue":"\"!\""}]);
    p["newName"] = json!("render");
    let edit = c.call("javaLsp/changeSignature", p.clone());
    for (uri, code) in [(J, src), (K, k), (S, s)] {
        let result = changed(&edit, uri, code);
        assert!(result.contains("render(3, \"x\", \"!\")"), "{result}");
        if uri == J {
            assert!(result.contains("render(int num, String text, String suffix){return text+num;"))
        }
    }
    for ps in [
        json!([0]),
        json!([0, 0]),
        json!([0,{"index":1,"type":"String"}]),
        json!([0,1,{"name":"newArg","type":"int","defaultValue":"danger()"}]),
    ] {
        p["parameters"] = ps;
        assert!(
            c.response("javaLsp/changeSignature", p.clone())
                .error
                .is_some()
        );
    }
    c.shutdown()
}

#[test]
fn edits_preserve_field_bindings_and_override_families() {
    let mut c = Client::init(transactional());
    let src = "class Base { int load(int value) {return 1;} }
class Person extends Base {
    int offset=10;
    static int limit=99;
    int calc(int input, int ignored){ return input+offset+limit; }
    int apply(int value){return value;}
    int use(){return calc(3,4);}
}
class Child extends Person { int render(int value){return 0;} }";
    c.open(J, src);
    c.ready();
    let mut p = at(J, src, "calc(int");
    p["parameters"] =
        json!([{"index":0,"name":"offset"},{"name":"limit","type":"int","defaultValue":"0"}]);
    let edit = c.call("javaLsp/changeSignature", p.clone());
    let out = changed(&edit, J, src);
    assert!(
        out.contains("return offset+this.offset+Person.limit;"),
        "{out}"
    );
    for name in ["load", "render"] {
        p["parameters"] = json!([0]);
        p["newName"] = json!(name);
        for result in [
            c.response("javaLsp/changeSignature", p.clone()),
            rename(&mut c, J, src, "apply(int", name),
        ] {
            let error = result.error.unwrap();
            assert!(error.message.contains("override"), "{error:?}");
        }
    }
    let body = "class Person { int a(int skip,int value){return value;} int f(boolean use, Integer x){return use ? a(x,2) : 1;} }";
    c.change(J, 2, json!([{"text":body}]));
    let mut p = at(J, body, "a(int");
    p["parameters"] = json!([1]);
    // Removing the conversion would also remove the possible exception.
    // Moving it outside the conditional would evaluate it too often.
    assert!(c.response("javaLsp/changeSignature", p).error.is_some());
    c.shutdown()
}

#[test]
fn signature_preserves_side_effects_and_body_bindings() {
    let mut c = Client::init(transactional());
    let s = "class Person { int read(int x){return 1;} int read(long x){return 2;} int calc(int i,int j){return read(i);} int f(){return calc(read(2),3);} }";
    c.open(J, s);
    c.ready();
    let mut p = at(J, s, "calc(int");
    p["parameters"] = json!([1, 0]);
    let edit = c.call("javaLsp/changeSignature", p.clone());
    let out = changed(&edit, J, s);
    assert_eq!(out.matches("read(2)").count(), 1);
    assert!(
        out.contains("int i2 = read(2);") && out.contains("calc(3, i2)"),
        "{out}"
    );
    p["parameters"] = json!([{"index":0,"type":"long"},1]);
    let error = c
        .response("javaLsp/changeSignature", p.clone())
        .error
        .unwrap();
    assert!(error.message.contains("binding"), "{error:?}");
    p["parameters"] = json!([0]);
    let edit = c.call("javaLsp/changeSignature", p);
    let out = changed(&edit, J, s);
    assert!(out.contains("int calc(int i)"));
    assert!(out.contains("calc(read(2))"));
    for (i, body) in [
        "return read(1) + calc(read(2),3);",
        "if(read(1)>0) return calc(read(2),3); return 0;",
        "return read(1)>0 ? calc(read(2),3) : 0;",
        "while (calc(read(2),3)>0) break; return 0;",
        "java.util.function.IntSupplier r = () -> calc(read(2),3); return r.getAsInt();",
        "return calc(/*keep*/ read(2),3);",
        "java.util.function.IntBinaryOperator r = read(1)>0 ? new Person()::calc : this::calc; return 0;",
    ]
    .iter()
    .enumerate()
    {
        let src = s.replace("return calc(read(2),3);", body);
        c.change(J, i as i32 + 2, json!([{"text":src}]));
        let mut p = at(J, &src, "calc(int");
        p["parameters"] = json!([1, 0]);
        assert!(
            c.response("javaLsp/changeSignature", p).error.is_some(),
            "{body}"
        );
    }
    c.shutdown()
}

#[test]
fn changing_fixed_parameters_preserves_varargs_and_refuses_unsafe_tail_changes() {
    let mut c = Client::init(transactional());
    let src = "class Person {int count(int drop,int... items){return items.length;} int f(){return count(1, 2, /* tail */ 3) + count(4);}}";
    c.open(J, src);
    c.ready();
    let mut p = at(J, src, "count(int");
    for params in [
        json!([1, 0]),
        json!([0]),
        json!([0, {"index":1,"type":"long[]"}]),
    ] {
        p["parameters"] = params;
        let e = c
            .response("javaLsp/changeSignature", p.clone())
            .error
            .unwrap();
        assert!(e.message.contains("varargs"), "{e:?}");
    }
    p["parameters"] = json!([1]);
    let out = changed(&c.call("javaLsp/changeSignature", p), J, src);
    assert!(out.contains("count(2, /* tail */ 3) + count()"), "{out}");
    c.change(J, 2, json!([{"text":out}]));
    let mut p = at(J, &out, "count(int");
    p["parameters"] = json!([{"name":"fixed","type":"int","defaultValue":"9"},0]);
    let after = changed(&c.call("javaLsp/changeSignature", p), J, &out);
    assert!(
        after.contains("count(9, 2, /* tail */ 3) + count(9)"),
        "{after}"
    );
    c.shutdown();
}

#[test]
fn changed_signatures_adapt_only_the_selected_reference_and_prevent_overload_capture() {
    let mut c = Client::init(transactional());
    let src = "class Person { static int sum(int x,int y){return x*10+y;} static int sum(String x,int y){return y;} }";
    let user = "interface Ints {int apply(int a,int b);} interface Mixed {int apply(String a,int b);} class C { Ints a=Person::sum; Mixed b=Person::sum; }";
    let caller = "file:///example/C.java";
    c.open(J, src);
    c.open(caller, user);
    c.ready();
    let mut p = at(J, src, "sum(int");
    p["parameters"] = json!([1, 0]);
    p["newName"] = json!("join");
    let edit = c.call("javaLsp/changeSignature", p);
    assert_eq!(
        changed(&edit, caller, user),
        user.replacen("Person::sum", "(x, y) -> Person.join(y, x)", 1)
    );
    let src = "class Person {Person(int i,String s){} Person(Object s,long i){} }";
    let user = "interface Mixed {Person apply(String a,int b);} class C { Mixed b=Person::new; }";
    c.change(J, 2, json!([{"text":src}]));
    c.change(caller, 2, json!([{"text":user}]));
    let mut p = at(J, src, "Person(int");
    p["parameters"] = json!([1, 0]);
    let e = c.response("javaLsp/changeSignature", p).error.unwrap();
    assert!(e.message.contains("binding"), "{e:?}");
    c.shutdown();
}

#[test]
fn moving_packages_handles_siblings_static_grouped_aliases_and_fully_qualified_uses() {
    let mut c = Client::init(transactional());
    let person = "package example; public class Person { public Helper value; public static int read(){return 1;} }";
    let helper = "package example; public class Helper { Person p; }";
    let h = "file:///example/Helper.java";
    let app = "file:///app/Main.java";
    let s = "package app; import example.*; import static example.Person.read; class Main { Person p; example.Person q; int n=read(); }";
    let sc =
        "package app\nimport example.{Person => User, Helper}\nclass C { def run(user: User) = 1 }";
    for (uri, src) in [(J, person), (h, helper), (app, s), (S, sc)] {
        c.open(uri, src)
    }
    c.ready();
    let params = json!({"textDocument":{"uri":J},"newPackage":"api.models"});
    let edit = c.call("javaLsp/move", params.clone());
    assert!(changed(&edit, J, person).contains("package api.models;\nimport example.Helper;"));
    assert!(changed(&edit, h, helper).contains("import api.models.Person;"));
    let text = changed(&edit, app, s);
    assert!(text.contains("import static api.models.Person.read;"));
    assert!(text.contains("import api.models.Person;"));
    assert!(text.contains("api.models.Person q;"));
    let text = changed(&edit, S, sc);
    assert!(
        text.contains("import example.{Helper}\nimport api.models.{Person => User}"),
        "{text}"
    );
    let target = "file:///api/models/Person.java";
    let mut expected = edit.clone();
    let rename = expected["documentChanges"]
        .as_array_mut()
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(rename["newUri"], target);
    let will = c.call(
        "workspace/willRenameFiles",
        json!({"files":[{"oldUri":J,"newUri":target}]}),
    );
    assert_eq!(will, expected);
    c.change(
        h,
        2,
        json!([{"text":helper.replace("public class","class")}]),
    );
    assert!(c.response("javaLsp/move", params).error.is_some());
    c.shutdown()
}

#[test]
fn last_type_in_package_and_external_file_rename() {
    let mut c = Client::init(transactional());
    let person = "package example; public class Person {}";
    let k = "package user\nimport example.*\nfun test(p:Person) = 1";
    c.open(J, person);
    c.open(K, k);
    let edit = c.call(
        "javaLsp/move",
        json!({"textDocument":{"uri":J},"newPackage":"newplace"}),
    );
    assert_eq!(changed(&edit, K, k), k.replace("example.*", "newplace.*"));
    let will = c.call(
        "workspace/willRenameFiles",
        json!({"files":[{"oldUri":J,"newUri":"file:///example/Client.java"}]}),
    );
    assert_eq!(changed(&will, K, k), k.replace("Person", "Client"));
    assert_eq!(
        changed(&will, J, person),
        person.replace("Person", "Client")
    );
    assert_eq!(will["documentChanges"].as_array().unwrap().len(), 2);
    c.shutdown()
}

fn selection(s: &str, text: &str) -> Value {
    let a = s.find(text).unwrap();
    let b = &s[..a + text.len()];
    let end = json!({"line":b.matches('\n').count(),"character":b.rsplit('\n').next().unwrap().encode_utf16().count()});
    json!({"start":pos(s,text),"end":end})
}

#[test]
#[ignore = "uses the installed JDK"]
fn actions_extract_and_inline_have_checked_ranges() {
    let src = "class Person {\r\n    int calc(int a, int b) {\r\n        /* 😀 */ int val = a * b;\r\n        return val + 2;\r\n    }\r\n}";
    let mut c = Client::init(transactional());
    c.open(J, src);
    c.ready();
    let range = selection(src, "a * b");
    let actions = c.call(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":J},"range":range,"context":{"only":["refactor.extract"]}}),
    );
    assert_eq!(actions.as_array().unwrap().len(), 3, "{actions}");
    let parameter = actions
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Extract parameter")
        .unwrap();
    let result = changed(&parameter["edit"], J, src);
    assert!(
        result.contains("int calc(int a, int b, int value)")
            && result.contains("/* 😀 */ int val = value;"),
        "{result}"
    );
    let out = changed(&actions[1]["edit"], J, src);
    assert!(out.contains("private int extracted(int a, int b)"), "{out}");
    assert!(!out.replace("\r\n", "").contains('\n'));
    let p = pos(src, "val =");
    let actions=c.call("textDocument/codeAction",json!({"textDocument":{"uri":J},"range":{"start":p,"end":p},"context":{"only":["refactor.inline"]}}));
    assert_eq!(actions.as_array().unwrap().len(), 1, "{actions}");
    let out = changed(&actions[0]["edit"], J, src);
    assert!(
        out.contains("return (a * b) + 2;") && out.contains("😀"),
        "{out}"
    );
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn unsafe_extraction_and_inline_are_rejected() {
    let src = r#"class Person {
        private int inc(int x){return x+x;}
        private static final int NON_CONSTANT=Integer.parseInt("1");
        private static final int K=3;
        private int dangerous(int x){return 1/x;}
        private int shadowed(int k){return k+amount;}
        private int amount;
        private int branch(int n){if(n==0)return 5; return n+1;}
        private int nested(int n){return n+n;}
        private void record(int k){amount+=k;}
        private int recursive(int k){return recursive(k);}
        Person self(){return this;}
        int more(int amount,boolean b){
            if (b) record(1);
            return shadowed(2)+branch(0)+recursive(0)+NON_CONSTANT+self().K+(b?nested(amount++):0);
        }
        private int safe(int x){return x;}
        int test(boolean b, int x){
            int a=x + inc(x++);
            int n=x;
            n++;
            int repeated=dangerous(x);
            int moved=safe(x);
            if (b) return a;
            return n + repeated + repeated + moved;
        }
        int change(int k){return k+k++;}
        boolean condition(boolean b,String value){return b && value.isEmpty();}
        int many(){int start=1; int end=2; return start+end;}
    }"#;
    let mut c = Client::init(transactional());
    c.open(J, src);
    c.ready();
    for (text, kind, name, version) in [
        ("k++", "variable", "m", 1),
        ("k++", "method", "m", 1),
        ("value.isEmpty()", "variable", "m", 1),
        ("int start=1; int end=2;", "method", "m", 1),
        ("return k+k++;", "method", "m", 1),
        ("n++;", "method", "m", 1),
        ("if (b) return a;", "method", "m", 1),
        ("inc(x++)", "constant", "M", 1),
        ("x+x", "variable", "x", 1),
        ("x+x", "method", "class", 1),
        ("x+x", "method", "ok", 0),
    ] {
        let r=c.response("javaLsp/extract",json!({"textDocument":{"uri":J},"range":selection(src,text),"kind":kind,"name":name,"version":version}));
        assert!(r.error.is_some(), "{text} {r:?}");
    }
    for text in [
        "n=x",
        "inc(int",
        "repeated=",
        "moved=",
        "test(",
        "shadowed(int",
        "branch(int",
        "nested(int",
        "record(int",
        "recursive(int",
        "NON_CONSTANT=",
        "K=3",
    ] {
        let r = c.response("javaLsp/inline", at(J, src, text));
        assert!(r.error.is_some(), "{text} {r:?}");
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn generation_selects_overloads_and_refuses_to_retarget_live_callers() {
    let src = r#"class Person implements Runnable {
        String value;
        Runnable worker;
        java.util.List<String> values;
        Person(Object init){}
        void setValue(Object value){}
        void add(Object value){}
    }"#;
    let user = "file:///example/Caller.java";
    let mut c = Client::init(transactional());
    c.open(J, src);
    c.open(
        user,
        r#"class Caller{void test(){Person p=new Person("a");p.setValue("b");p.add("c");}}"#,
    );
    c.ready();
    let mut p = at(J, src, "Person");
    for extra in [
        json!({"kind":"constructor","fields":["value"]}),
        json!({"kind":"setters","fields":["value"]}),
        json!({"kind":"delegate","fields":["values"],"methods":["add(String)"]}),
        json!({"kind":"delegate","fields":["values"],"methods":["size","missing"]}),
        json!({"kind":"delegate","fields":["values","worker"],"methods":["run"]}),
        json!({"kind":"override","methods":["getClass"]}),
        json!({"kind":"override","methods":["toString","toString"]}),
        json!({"kind":"implement","version":0}),
    ] {
        let mut args = p.clone();
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let reply = c.response("javaLsp/generate", args);
        assert!(reply.error.is_some(), "{extra} {reply:?}");
    }
    let actions=c.call("textDocument/codeAction",json!({"textDocument":{"uri":J},"range":selection(src,"worker"),"context":{"only":["source.generate"]}}));
    let delegate = actions
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["title"] == "Delegate missing methods to 'worker'")
        .unwrap();
    let proposed = changed(&delegate["edit"], J, src);
    assert!(
        proposed.contains("this.worker.run();") && proposed.contains("@Override"),
        "{proposed}"
    );
    p["kind"] = json!("delegate");
    p["fields"] = json!(["values"]);
    p["methods"] = json!(["add(int,String)"]);
    let selected = changed(&c.call("javaLsp/generate", p), J, src);
    assert_eq!(
        selected.matches("this.values.add(").count(),
        1,
        "{selected}"
    );
    c.shutdown();
}
#[test]
#[ignore = "uses the installed JDK"]
fn generate_checks_duplicates_and_offers_fixes() {
    let src = "class Person implements Runnable {\n    private final String id;\n    int count;\n    String getId(){return id;}\n}";
    let mut c = Client::init(transactional());
    c.open(J, src);
    c.ready();
    for (needle, edits) in [
        (
            "Person",
            &["public void run()", "abstract class Person"][..],
        ),
        (
            "id;",
            &[
                "public Person(String id, int count)",
                "String id = null",
                "private String id;",
                "this.id = null;",
            ][..],
        ),
    ] {
        let actions=c.call("textDocument/codeAction",json!({"textDocument":{"uri":J},"range":selection(src,needle),"context":{"only":["quickfix"]}}));
        let variants: Vec<_> = actions
            .as_array()
            .unwrap()
            .iter()
            .map(|a| changed(&a["edit"], J, src))
            .collect();
        assert_eq!(variants.len(), edits.len(), "{actions}");
        for expected in edits {
            assert!(
                variants.iter().any(|text| text.contains(expected)),
                "{expected}: {variants:?}"
            );
        }
    }
    let mut request = at(J, src, "Person");
    request["kind"] = json!("accessors");
    let edit = c.call("javaLsp/generate", request.clone());
    let after = changed(&edit, J, src);
    assert_eq!(after.matches("getId(").count(), 1);
    assert!(after.contains("setCount(") && !after.contains("setId("));
    request["fields"] = json!(["missing"]);
    assert!(c.response("javaLsp/generate", request).error.is_some());
    c.shutdown();
}

#[test]
fn overloaded_method_passed_as_a_scala_function() {
    let mut c = Client::start(Value::Null, Value::Null);
    let s = r#"class Data {
 def convert(x:String): Int = 0
 def convert(x:Int): String = ""
 def consume(f: String => Int): Int = 1
 def use(d:Data):Int = d.consume(d.convert)
}"#;
    c.open(S, s);
    c.ready();
    let mut p = at(S, s, "convert)");
    let def = c.call("textDocument/definition", p.clone());
    assert_eq!(def["range"]["start"], pos(s, "convert(x:String)"));
    p["context"] = json!({"includeDeclaration":true});
    assert_eq!(
        c.call("textDocument/references", p)
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let res = rename(&mut c, S, s, "convert)", "parse");
    assert!(res.error.is_none(), "{res:?}");
    assert_eq!(
        changed(&res.result.unwrap(), S, s),
        s.replace("convert(x:String)", "parse(x:String)")
            .replace("d.convert", "d.parse")
    );
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_annotation_named_and_positional_java_arguments() {
    let kotlin = "package api\nenum class Key { A, B }\nannotation class Tag(val value: String, val k: Key = Key.A)";
    let java = r#"import api.*;
@Tag("main") class Person {
   @Tag(value = "other", k = Key.B) int id;
   String show(Tag t) { return t.value(); }
}"#;
    let mut c = Client::init(transactional());
    c.open(K, kotlin);
    c.open(J, java);
    c.ready();
    let errors = |c: &mut Client| {
        c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}))["items"].clone()
    };
    assert_eq!(errors(&mut c), json!([]));
    let def = c.call("textDocument/definition", at(J, java, "k ="));
    assert_eq!(def["range"]["start"], pos(kotlin, "k: Key"));
    let edit = rename(&mut c, J, java, "value =", "label").result.unwrap();
    assert_eq!(changed(&edit, K, kotlin), kotlin.replace("value", "label"));
    assert_eq!(
        changed(&edit, J, java),
        java.replace("value", "label")
            .replace("(\"main", "(label = \"main")
    );
    for (v, invalid) in [(2, "@Tag"), (3, "@Tag(12)")] {
        c.change(
            J,
            v,
            json!([{"text":java.replace("@Tag(\"main\")",invalid)}]),
        );
        assert_eq!(errors(&mut c)[0]["code"], "J0200");
    }
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_multifile_facade_tracks_all_parts_and_common_sources() {
    let second = "file:///example/Second.kt";
    let common = "file:///example/Common.kt";
    let pre =
        "@file:kotlin.jvm.JvmMultifileClass\n@file:kotlin.jvm.JvmName(\"Tools\")\npackage api\n";
    let a = format!("{pre}fun twice(n:Int) = n * 2\n");
    let b = format!(
        "{}fun triple(n:Int):Int = n * 3\nactual fun title(n:Int): String = \"value\"",
        pre.replace("kotlin.jvm.", "")
    );
    let expect = "package api\nexpect fun title(n:Int): String";
    let java = "import api.Tools; class Person { String show() { return Tools.title(Tools.twice(3) + Tools.triple(2)); } }";
    let mut c = Client::init(transactional());
    for (uri, code) in [
        (second, b.as_str()),
        (K, a.as_str()),
        (common, expect),
        (J, java),
    ] {
        c.open(uri, code)
    }
    c.ready();
    let errors = |c: &mut Client| {
        c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}))["items"].clone()
    };
    assert_eq!(errors(&mut c), json!([]));
    let def = c.call("textDocument/definition", at(J, java, "triple("));
    assert_eq!(def["uri"], second);
    assert_eq!(def["range"]["start"], pos(&b, "triple("));
    for (name, target) in [("triple", second), ("twice", K), ("title", common)] {
        let edit = rename(&mut c, J, java, name, "other").result.unwrap();
        assert_eq!(changed(&edit, J, java), java.replace(name, "other"));
        assert!(
            edit["documentChanges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["textDocument"]["uri"] == target)
        );
    }
    assert!(rename(&mut c, J, java, "twice", "triple").error.is_some());
    assert!(rename(&mut c, J, java, "Tools", "Rename").error.is_some());
    c.change(
        second,
        2,
        json!([{"text":b.replace("triple(n:Int)","triple(n:String)")}]),
    );
    assert_eq!(errors(&mut c)[0]["code"], "J0201");
    c.change(second, 3, json!([{"text":b}]));
    assert_eq!(errors(&mut c), json!([]));
    c.shutdown()
}

#[test]
fn type_parameters_have_scoped_navigation_and_rename() {
    let mut c = Client::start(Value::Null, Value::Null);
    let s = "class Person<T extends Number & Comparable<T>, U> {
      int T; T primary;
      class Inner { T outer() { return primary; } }
      <T> T id(T t) { return t; }
      void test() { T++; }
    }";
    let k = "class Box<T : Any>(val x: T) {\n fun <T> echo(y: T): T = y\n fun get(): T = x\n}";
    let a = "class Cell[+T](val x: T) { def get: T = x; def echo[T](y: T): T = y }";
    for (u, s) in [(J, s), (K, k), (S, a)] {
        c.open(u, s);
    }
    c.ready();
    for (u, s, decl, usage, expected) in [
        (
            J,
            s,
            "T extends",
            "T primary",
            s.replace("T extends", "Elem extends")
                .replace("Comparable<T>", "Comparable<Elem>")
                .replace("T primary", "Elem primary")
                .replace("T outer", "Elem outer"),
        ),
        (
            K,
            k,
            "T : Any",
            "T = x",
            k.replace("T : Any", "Elem : Any")
                .replace("x: T", "x: Elem")
                .replace("T = x", "Elem = x"),
        ),
        (
            S,
            a,
            "T](",
            "T = x",
            a.replace("+T]", "+Elem]")
                .replace("x: T", "x: Elem")
                .replace("T = x", "Elem = x"),
        ),
    ] {
        let loc = c.call("textDocument/definition", at(u, s, usage));
        assert_eq!(loc["range"]["start"], pos(s, decl), "{u}: {loc}");
        let resp = rename(&mut c, u, s, usage, "Elem");
        assert_eq!(
            changed(
                resp.result
                    .as_ref()
                    .unwrap_or_else(|| panic!("{u}: {resp:?}")),
                u,
                s
            ),
            expected
        );
    }
    for conflict in ["Number", "U"] {
        assert!(rename(&mut c, J, s, "T outer", conflict).error.is_some());
    }
    let hover = c.call("textDocument/hover", at(J, s, "T outer"));
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("T extends Number & Comparable<T>"),
        "{hover}"
    );
    let res = c.call("textDocument/completion", at(J, s, " primary"));
    assert!(
        res["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == 25 && i["label"] == "T")
    );
    c.shutdown();
}

#[test]
fn javadoc_parameters_track_declarations_and_exclude_examples() {
    let mut c = Client::init(transactional());
    let src = "/** @param value content */ record Person(String value) {
        /**
         * {@code
         * @param first example
         * }
         * @param first the initial {@code first}
         *     on two lines 🌱
         * @param ignored obsolete
         *     remove this
         * @param last final
         * @return text
         */
        String join(String first,int ignored,String last){return first+last;}
        /** @param first alternative */
        String join(String first){return first;}
        String use(){return join(value,0,value);}
    }";
    c.open(J, src);
    c.ready();
    assert!(
        c.call("textDocument/definition", at(J, src, "first example"))
            .is_null()
    );
    let param = at(J, src, "first the initial");
    let d = c.call("textDocument/definition", param.clone());
    assert_eq!(d["range"]["start"], pos(src, "first,int"));
    let h = c.call("textDocument/hover", param.clone());
    assert_eq!(h["range"]["start"], param["position"]);
    assert!(
        h["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("on two lines 🌱")
    );
    let out = changed(
        &rename(&mut c, J, src, "value content", "label")
            .result
            .unwrap(),
        J,
        src,
    );
    assert!(out.contains("@param label content") && out.contains("Person(String label)"));
    let mut p = at(J, src, "join(String");
    p["parameters"] = json!([2,{"index":0,"name":"start"}]);
    let out = changed(&c.call("javaLsp/changeSignature", p), J, src);
    assert!(out.contains("@param last final\n         * @param start the initial {@code first}\n         *     on two lines 🌱"),"{out}");
    assert!(!out.contains("obsolete") && !out.contains("remove this"));
    assert!(out.contains("@param first example") && out.contains("@param first alternative"));
    c.change(J, 2, json!([{"text":out}]));
    let sig = c.call("textDocument/signatureHelp", at(J, &out, ", value)"));
    let active = sig["activeSignature"].as_u64().unwrap() as usize;
    assert_eq!(
        sig["signatures"][active]["parameters"][1]["documentation"],
        "start — the initial first\non two lines 🌱"
    );
    c.shutdown();
}

#[test]
fn signature_changes_include_closed_callers_with_cold_and_cached_outlines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let src = "class Person {Person(int tens,int ones){} static int pair(int left,int right){return left*10+right;} }";
    let caller = "class Caller {
        interface Factory {Person make(int a,int b);}
        interface Pair {int apply(int a,int b);}
        Factory f = Person::new;
        Pair p = Person::pair;
        int n(){return 2;}
        int test(){return Person.pair(n(),n());}
    }";
    let class = root.join("Person.java");
    let user = root.join("Caller.java");
    std::fs::write(&class, src).unwrap();
    std::fs::write(&user, caller).unwrap();
    for _ in 0..2 {
        let mut c = Client::start(json!(uri(&root)), Value::Null);
        c.ready();
        c.open(&uri(&class), src);
        for (marker, expected) in [
            ("Person(int", "new Person(ones, tens)"),
            ("pair(int", "Person.pair(right, left)"),
        ] {
            let mut p = at(&uri(&class), src, marker);
            p["parameters"] = json!([1, 0]);
            let edit = c.call("javaLsp/changeSignature", p);
            let out = changed(&edit, &uri(&user), caller);
            assert!(out.contains(expected), "{out}");
            if marker == "pair(int" {
                assert!(
                    out.contains("int left2 = n(); int right2 = n();")
                        && out.contains("Person.pair(right2, left2)"),
                    "{out}"
                );
            }
            assert_eq!(std::fs::read_to_string(&user).unwrap(), caller);
        }
        c.shutdown()
    }
}

#[test]
fn constructor_signature_edits_follow_only_the_selected_overload() {
    let mut c = Client::start(Value::Null, Value::Null);
    let s = r#"class Person {
        Person(String name, int n) {}
        Person() {this("box", 5);}
        Person(int n){this("other", n);}
    }"#;
    let u = "file:///example/Child.java";
    let child = r#"class Child extends Person {
        Child(){super("yes", 42);}
        Person make(){return new Person("start", 2);}
        Person other(){return new Person(7);}
    }"#;
    c.open(J, s);
    c.open(u, child);
    c.ready();
    for (uri, code, mark) in [(J, s, "this("), (u, child, "super(")] {
        let d = c.call("textDocument/definition", at(uri, code, mark));
        assert_eq!(d["range"]["start"], pos(s, "Person(String"));
    }
    let sig = c.call("textDocument/signatureHelp", at(u, child, "42"));
    let idx = sig["activeSignature"].as_u64().unwrap() as usize;
    assert_eq!(
        sig["signatures"][idx]["parameters"][1]["documentation"],
        "n"
    );
    let mut change = at(u, child, "super(");
    change["parameters"] = json!([1, 0]);
    let edit = c.call("javaLsp/changeSignature", change.clone());
    assert_eq!(
        changed(&edit, J, s),
        s.replace("String name, int n", "int n, String name")
            .replace("\"box\", 5", "5, \"box\"")
            .replace("\"other\", n", "n, \"other\"")
    );
    assert_eq!(
        changed(&edit, u, child),
        child
            .replace("\"yes\", 42", "42, \"yes\"")
            .replace("\"start\", 2", "2, \"start\"")
    );
    let reference = "interface Factory { Person create(String text,int count); } class C { Factory f=Person::new; }";
    let factory = "file:///example/C.java";
    c.open(factory, reference);
    let edit = c.call("javaLsp/changeSignature", change.clone());
    let out = changed(&edit, factory, reference);
    assert!(out.contains("(name, n) -> new Person(n, name)"), "{out}");
    let commented = reference.replace("::new", ":: /* keep */ new");
    c.change(factory, 2, json!([{"text":commented}]));
    assert!(
        c.response("javaLsp/changeSignature", change)
            .error
            .is_some()
    );
    c.open(
        "file:///example/Implicit.java",
        "class Implicit extends Person {}",
    );
    let mut implicit = at(J, s, "Person()");
    implicit["parameters"] = json!([{"name":"flag","type":"boolean","defaultValue":"false"}]);
    assert!(
        c.response("javaLsp/changeSignature", implicit)
            .error
            .is_some()
    );
    c.shutdown();
}

#[test]
fn escaped_kotlin_identifiers_preserve_jvm_names() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let java = "public class Person { public String when() { return new Use().is(); } }";
    let kotlin = r#"class Use {
 fun `is`(): String = "value"
 fun test(p: Person) = p.`when`()
}"#;
    c.open(J, java);
    c.open(K, kotlin);
    for (uri, code, name, target) in [(K, kotlin, "`when`()", J), (J, java, "is()", K)] {
        let v = c.call("textDocument/definition", at(uri, code, name));
        assert_eq!(v["uri"], target, "{v:?}");
        let e = rename(&mut c, uri, code, name, "ready");
        assert!(e.error.is_none(), "{e:?}");
        for (u, s) in [(J, java), (K, kotlin)] {
            assert!(changed(e.result.as_ref().unwrap(), u, s).contains("ready()"));
        }
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn extracted_interface_joins_live_java_kotlin_scala_rename() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| uri(&dir.path().join(name));
    let imp = path("Display.java");
    let api = path("Printer.java");
    let kt = path("Button.kt");
    let sc = path("Panel.scala");
    let mut params = transactional();
    params["capabilities"]["workspace"]["workspaceEdit"]["resourceOperations"] =
        json!(["create", "rename"]);
    let mut c = Client::init(params);
    let src = "package app; public class Display { public String format(int count){return \"x\";} public String format(String value){return value;} }";
    c.open(&imp, src);
    c.ready();
    let mut p = at(&imp, src, "format(int");
    p["kind"] = json!("interface");
    p["name"] = json!("Printer");
    let edit = c.call("javaLsp/extract", p);
    let new_class = changed(&edit, &imp, src);
    let interface = changed(&edit, &api, "");
    assert_eq!(
        interface,
        "package app;\n\npublic interface Printer {\n    String format(int count);\n}\n"
    );
    assert!(
        new_class.contains("implements Printer") && new_class.matches("@Override").count() == 1
    );
    c.open(&api, &interface);
    c.change(&imp, 2, json!([{"text":new_class}]));
    let k = "package app\nclass Button { fun label(p: Printer): String = p.format(4) }";
    let s = "package app\nclass Panel { def label(p: Display): String = p.format(1) }";
    c.open(&kt, k);
    c.open(&sc, s);
    for (u, code, mark, dest) in [(&kt, k, "format(4", &api), (&sc, s, "format(1", &imp)] {
        let loc = c.call("textDocument/definition", at(u, code, mark));
        assert_eq!(loc["uri"], *dest, "{loc}");
    }
    let edit = c.call(
        "textDocument/rename",
        json!({"textDocument":{"uri":api},"position":pos(&interface,"format("),"newName":"show"}),
    );
    assert_eq!(
        edit["documentChanges"].as_array().unwrap().len(),
        4,
        "{edit}"
    );
    for (u, code, mark) in [
        (&kt, k, "show(4"),
        (&sc, s, "show(1"),
        (&api, &interface, "show(int"),
        (&imp, &new_class, "show(int"),
    ] {
        assert!(changed(&edit, u, code).contains(mark), "{edit}");
    }
    assert!(changed(&edit, &imp, &new_class).contains("format(String value)"));
    assert!(!dir.path().join("Printer.java").exists());
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn extract_interface_validates_visibility_and_name_collisions() {
    let dir = tempfile::tempdir().unwrap();
    let source = uri(&dir.path().join("Catalog.java"));
    let target = uri(&dir.path().join("Reader.java"));
    let mut params = transactional();
    params["capabilities"]["workspace"]["workspaceEdit"]["resourceOperations"] = json!(["create"]);
    let mut c = Client::init(params);
    let code = "package app; class Catalog {
        private static class Secret {}
        public Secret token() {return null;}
        private void internal() {}
        public static void util() {}
        public int lookup(int id) {return id;}
    }";
    c.open(&source, code);
    c.ready();
    for (i, sel) in ["token()", "internal()", "util()", "lookup(int"]
        .iter()
        .enumerate()
    {
        let request = json!({"textDocument":{"uri":source},"version":1,"kind":"interface","range":selection(code,sel),"name":"Reader"});
        let response = c.response("javaLsp/extract", request.clone());
        assert_eq!(response.error.is_none(), i == 3, "{sel} {response:?}");
        if i == 3 {
            c.open(&target, "package app; interface Reader {}");
            assert!(c.response("javaLsp/extract", request).error.is_some());
        }
    }
    assert!(!dir.path().join("Reader.java").exists());
    c.shutdown()
}

#[test]
fn javadoc_rename_preserves_labels_examples_and_other_overloads() {
    let mut c = Client::init(transactional());
    let src = r#"package demo;
/**
 * 🌱 {@link demo.Book#Book(String)} and {@link Book#read(Book, int) read a Book}.
 * {@link Book#read(int)} or {@link Book#read} with {@value Book#MAX}.
 * {@link Book.Inner} {@code {@link Book#read(int x)}}.
 * @param <T> see {@link T}
 * @see Book#read(Book, int)
 */
class Book<T> {
  static class Inner {}
  static final int MAX=3;
  Book(String label) {}
  String read(Book b, int n) {return "";}
  String read(int n) {return "";}
  /** See {@link #read(Book b, int n)}. */
  String call(){ return read(this, 1); }
}"#;
    c.open(J, src);
    c.ready();
    for (from, new, expected) in [
        ("Book#Book(", "Manual", "demo.Manual#Manual(String)"),
        (
            "Book(String)}",
            "Manual",
            "Manual#read(Manual, int) read a Book",
        ),
        ("T}", "Entry", "@param <Entry> see {@link Entry}"),
        ("Inner}", "Page", "Book.Page}"),
        ("MAX}", "LIMIT", "{@value Book#LIMIT}"),
        ("read(Book, int) read", "lookup", "#lookup(Book b, int n)"),
    ] {
        let out = changed(&rename(&mut c, J, src, from, new).result.unwrap(), J, src);
        assert!(out.contains(expected), "{out}");
        assert!(out.contains("{@code {@link Book#read(int x)}}"));
        assert!(out.contains("String read(int n)") && out.contains(" read a Book}"));
    }
    let from = at(J, src, "read(Book, int) read");
    let results = c.call("textDocument/documentHighlight", from);
    assert_eq!(results.as_array().unwrap().len(), 5, "{results}");
    assert_eq!(
        results
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["kind"] == 1)
            .count(),
        3
    );
    let collision = "/** {@link #take} and {@link #read(int)} */
       class Example { void take(String s){} void read(int n){} }";
    c.change(J, 2, json!([{"text":collision}]));
    let error = rename(&mut c, J, collision, "read(int n)", "take")
        .error
        .unwrap();
    assert!(error.message.contains("Javadoc"), "{error:?}");
    let explicit = collision.replace("#take}", "#take(String)}");
    c.change(J, 3, json!([{"text":explicit}]));
    let out = changed(
        &rename(&mut c, J, &explicit, "read(int n)", "take")
            .result
            .unwrap(),
        J,
        &explicit,
    );
    assert!(out.contains("#take(String)} and {@link #take(int)}"));
    c.shutdown()
}
