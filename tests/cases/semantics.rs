use super::*;

fn diagnostics(c: &mut Client, uri: &str) -> Vec<Value> {
    c.call(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri}}),
    )["items"]
        .as_array()
        .unwrap()
        .clone()
}
fn ty(c: &mut Client, uri: &str, code: &str, name: &str) -> Value {
    c.call("javaLsp/resolve", at(uri, code, name))["result"].clone()
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_flow() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = r#"fun flow(x:String?, y:Any?, z:String?) {
 val len = x.length
 if (x != null && x.length > 1) { x.trim() } else { x?.trim() }
 if (y is String) y.trim()
 if (x == null) return
 x.trim()
 val n = z?.length
 z!!.trim()
}"#;
    c.open(K, code);
    let errors = diagnostics(&mut c, K);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["range"]["start"]["line"], 1);
    assert_eq!(ty(&mut c, K, code, "trim()\n if (x =="), "java.lang.String");
    assert_eq!(ty(&mut c, K, code, "length\n z!!"), "int?");
    c.shutdown()
}

#[test]
fn java_consumes_inferred_kotlin_and_scala_results() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let k = "class Codec(val user:Person) { fun name() = user.name }";
    let s = "class Util(user:Person) { def name() = user.getName() }";
    let j = "class Person { public String getName() {return \"hi\";} String display(Codec c, Util u){return c.name()+u.name();} }";
    c.open(K, k);
    c.open(S, s);
    c.open(J, j);
    for ident in ["name()+", "name();"] {
        assert_eq!(ty(&mut c, J, j, ident), "java.lang.String")
    }
    assert!(diagnostics(&mut c, J).is_empty());
    c.change(K, 2, json!([{"text":k.replace("user.name","42")}]));
    assert_eq!(ty(&mut c, J, j, "name()+"), "int");
    assert_eq!(ty(&mut c, J, j, "name();"), "java.lang.String");
    c.shutdown()
}

#[test]
fn variance_defaults_and_named_arguments() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = r#"open class Animal
class Cat : Animal()
class Box<out T>(val value:T)
class Invariant<T>(val value:T)
class Sink {
 fun accept(x:Box<Animal>, n:Int = 1):Int = n
 fun fixed(x:Invariant<Animal>): Int = 1
}
fun use(s:Sink,b:Box<Cat>,i:Invariant<Cat>){
 s.accept(n=2, x=b)
 s.accept(b)
 s.fixed(i)
 s.accept(bad=b)
}"#;
    c.open(K, code);
    let ds = diagnostics(&mut c, K);
    let lines = ds
        .iter()
        .map(|d| d["range"]["start"]["line"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines, [11, 12], "{ds:?}");
    c.shutdown()
}

#[test]
fn implicit_scope_and_curried_calls() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let s = r#"trait Key[A]
object Work {
 def run[T](t:T)(implicit k:Key[T]):T = t
 def add(a:Int)(b:Int):Int = a+b
 def text() = run("s")
 def total() = add(1)(2)
}"#;
    c.open(S, s);
    let ds = diagnostics(&mut c, S);
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert!(
        ds[0]["message"]
            .as_str()
            .unwrap()
            .contains("Missing implicit")
    );
    let valid = s.replace(
        " def text",
        " implicit val key:Key[String] = null\n def text",
    );
    c.change(S, 2, json!([{"text":valid}]));
    assert!(diagnostics(&mut c, S).is_empty());
    assert_eq!(ty(&mut c, S, &valid, "run(\""), "java.lang.String");
    assert_eq!(ty(&mut c, S, &valid, "add(1)"), "int");
    let conflict = valid.replace(
        " def text",
        " implicit val duplicate:Key[String] = null\n def text",
    );
    c.change(S, 3, json!([{"text":conflict}]));
    let ds = diagnostics(&mut c, S);
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert!(
        ds[0]["message"]
            .as_str()
            .unwrap()
            .contains("Ambiguous implicit")
    );
    c.shutdown()
}

#[test]
fn language_versions_follow_files_and_client_overrides() {
    let source = "object Math:\n  def make: Int = 1_000\n";
    let uri = "file:///Math.scala";
    let query = json!({"textDocument":{"uri":uri}});
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    c.open(uri, source);
    assert_eq!(
        c.call("javaLsp/projectModel", query.clone())["scalaVersion"],
        "3"
    );
    assert!(diagnostics(&mut c, uri).is_empty());
    c.change(
        uri,
        2,
        json!([{"text": format!("//> using scala \"2.13.18\"\n{source}")}]),
    );
    assert_eq!(
        c.call("javaLsp/projectModel", query.clone())["scalaVersion"],
        "2.13.18"
    );
    assert_eq!(diagnostics(&mut c, uri)[0]["code"], "language-version");
    c.shutdown();
    let mut c = Client::start(
        Value::Null,
        json!({"scalaVersion":"2.12.20","kotlinVersion":"2.1"}),
    );
    c.ready();
    c.open(
        uri,
        "//> using scala \"3.3.6\"\nobject Math { val x = 1_000 }",
    );
    let model = c.call("javaLsp/projectModel", query);
    assert_eq!(model["scalaVersion"], "2.12.20");
    assert_eq!(model["kotlinVersion"], "2.1");
    assert_eq!(diagnostics(&mut c, uri)[0]["code"], "language-version");
    c.change(
        uri,
        2,
        json!([{"text":"class Math {\n  def build(n: Long): Long =\n    n + 1L\n}"}]),
    );
    assert!(diagnostics(&mut c, uri).is_empty());
    c.shutdown();
}

#[test]
fn scala_context_and_opaque_types() {
    let mut c = Client::start(Value::Null, json!({"scalaVersion":"3.3.6"}));
    c.ready();
    let defs = r#"package demo
trait Render[A]
object Extras:
  opaque type Id = Long
  def make(x: Long): Id = x
  def raw(x: Id): Long = x
  given text: Render[String] with {}
  extension (x: String) def twice: String = x + x
  def format(x: String)(using Render[String]): String = x
  def accept(x: Int | String): String = x.toString
"#;
    let use_defs = r#"package demo
import Extras.{given, *}
object Use:
  val a = "ok".twice
  val x = raw(make(4L))
  val y = format("text")
  val z = accept(3)
"#;
    let api = "file:///Extras.scala";
    c.open(api, defs);
    c.open(S, use_defs);
    for uri in [api, S] {
        let d = diagnostics(&mut c, uri);
        assert!(d.is_empty(), "{d:?}");
    }
    assert_eq!(ty(&mut c, S, use_defs, "make("), "demo.Extras.Id");
    assert_eq!(ty(&mut c, S, use_defs, "twice"), "java.lang.String");
    let bad = use_defs
        .replace("{given, *}", "*")
        .replace("make(4L)", "4L")
        .replace("accept(3)", "accept(true)");
    c.change(S, 2, json!([{"text":bad}]));
    let errors = diagnostics(&mut c, S);
    assert_eq!(errors.len(), 3, "{errors:?}");
    for (d, msg) in errors
        .iter()
        .zip(["Id", "Missing implicit", "int | java.lang.String"])
    {
        assert!(d["message"].as_str().unwrap().contains(msg), "{d:?}");
    }
    c.shutdown()
}

#[test]
fn long_inferred_receiver_chains_survive_invalid_edits() {
    for (uri, kw, ctor, block) in [(S, "def", "new ", "="), (K, "fun", "", "")] {
        let mut c = Client::start(Value::Null, json!({}));
        c.ready();
        let mut code = format!(
            "class Node {{ {kw} next(): Node = this\n {kw} answer(): Int = 42 }}\n\
             class Test {{ {kw} run() {block} {{\n val x0 = {ctor}Node()\n"
        );
        for i in 1..=128 {
            code.push_str(&format!("val x{i} = x{}.next()\n", i - 1));
        }
        code.push_str(&format!(
            "x128.answer() // a\nx0{}.answer() // b\n}}}}",
            ".next()".repeat(128)
        ));
        c.open(uri, &code);
        for needle in ["answer() // a", "answer() // b"] {
            let v = c.call("javaLsp/resolve", at(uri, &code, needle));
            assert_eq!(v["result"], "int", "{uri} {v}");
            assert_eq!(v["location"]["range"]["start"]["line"], 1);
        }
        let broken = code.replace("x63.next()", "x65");
        c.change(uri, 2, json!([{"text":broken}]));
        assert_ne!(ty(&mut c, uri, &broken, "answer() // a"), "int");
        assert_eq!(ty(&mut c, uri, &broken, "answer() // b"), "int");
        let fixed = code.replace("Int = 42", "Long = 42L");
        c.change(uri, 3, json!([{"text":fixed}]));
        assert_eq!(ty(&mut c, uri, &fixed, "answer() // a"), "long");
        // Class properties use inferred accessor results, not local bindings.
        let header = format!("{kw} run() {block} {{");
        let fields = code
            .replace(&header, "")
            .replace("x128.answer()", &format!("{header} x128.answer()"));
        c.change(uri, 4, json!([{"text":fields}]));
        assert_eq!(ty(&mut c, uri, &fields, "answer() // a"), "int", "{uri}");
        c.shutdown();
    }
}

#[test]
fn forward_method_chains_and_deep_uses_do_not_poison_later_calls() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let support = "file:///example/Support.scala";
    let mut data = "object Support {\n".to_string();
    for i in (1..=128).rev() {
        data.push_str(&format!("def v{i} = v{}\n", i - 1));
    }
    data.push_str("def v0 = 12\n}");
    let code = format!(
        "class Wrap[A] {{ def map[B](f:A=>B):Wrap[B] = ??? }}
         object Test {{
           def use(x: Wrap[Int]): Unit = ()
           def id(x:Any): Any = x
           def run(xs:Wrap[Int]): Unit = {{
             val rows = xs.map(a => Support.v128)
             {}rows{}
             use(rows)
           }}
         }}",
        "id(".repeat(22),
        ")".repeat(22)
    );
    c.open(support, &data);
    c.open(S, &code);
    let check = |c: &mut Client| {
        assert_eq!(ty(c, S, &code, "rows)"), "Wrap<scala.Int>");
        assert!(diagnostics(c, S).is_empty());
        assert!(c.call("javaLsp/resolve", at(S, &code, "use(rows)"))["issue"].is_null());
    };
    check(&mut c);
    for (v, value) in [(2, "v128"), (3, "\"bad\""), (4, "12")] {
        c.change(
            support,
            v,
            json!([{"text":data.replace("= 12\n", &format!("= {value}\n"))}]),
        );
        match v {
            2 => assert_ne!(ty(&mut c, S, &code, "rows)"), "Wrap<scala.Int>"),
            3 => assert_eq!(diagnostics(&mut c, S).len(), 1),
            _ => check(&mut c),
        }
    }
    c.shutdown();
}

#[test]
fn traversal_budget_resets_between_expressions() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    for (ext, head) in [
        (
            "kt",
            "class Data { fun keep(n: Int): Int = n\n fun run(d: Data) {\n",
        ),
        (
            "scala",
            "class Data { def keep(n: Int): Int = n\n def run(d: Data):Unit = {\n",
        ),
    ] {
        let uri = format!("file:///Data.{ext}");
        let mut code = head.to_string() + &"d.keep(1)\n".repeat(404) + "d.keep(\"bad\")\n}}\n";
        // Keep declarations of the same name isolated while both buffers are open.
        if ext == "scala" {
            code = code.replace("Data", "Rows");
        }
        c.open(&uri, &code);
        let ds = diagnostics(&mut c, &uri);
        assert_eq!(ds.len(), 1, "{ext} {ds:?}");
        assert_eq!(ds[0]["range"]["start"]["line"], 406);
        let mut query = at(&uri, &code, "keep(n");
        query["context"] = json!({"includeDeclaration":true});
        let refs = c.call("textDocument/references", query);
        assert_eq!(refs.as_array().unwrap().len(), 406, "{ext}");
    }
    c.shutdown();
}

#[test]
fn scala_type_constructors_preserve_inner_and_outer_arguments() {
    for (version, lambda) in [
        ("2.13.18", "({ type Pair[A,B] = Row[B,A] })#Pair"),
        ("3.7.3", "[A,B] =>> Row[B,A]"),
    ] {
        let mut c = Client::start(Value::Null, json!({"scalaVersion":version}));
        c.ready();
        let code = r#"package demo
case class Row[X,Y](one:X,two:Y)
trait Write[F[_,_]] { def emit[A,B](x:A, y:B):F[A,B] }
trait Swapped[A] extends Write[LAMBDA] { def other:A }
class Read {
  def run(r:Swapped[Boolean]) = {
    val result = r.emit(1,"name")
    (result.one, result.two, r.other)
  }
}"#
        .replace("LAMBDA", lambda);
        c.open(S, &code);
        assert_eq!(ty(&mut c, S, &code, "one,"), "java.lang.String");
        assert_eq!(ty(&mut c, S, &code, "two,"), "int");
        assert_eq!(ty(&mut c, S, &code, "other)"), "boolean");
        let edited = code.replace("Row[B,A]", "Row[A,B]");
        c.change(S, 2, json!([{"text":edited}]));
        assert_eq!(ty(&mut c, S, &edited, "one,"), "int");
        assert_eq!(ty(&mut c, S, &edited, "two,"), "java.lang.String");
        c.shutdown();
    }
}

#[test]
fn scala_multiline_values_end_before_their_uses() {
    let mut c = Client::start(Value::Null, json!({"scalaVersion":"2.12.20"}));
    c.ready();
    let code = r#"class View {
  def pair(input:Array[String]) = {
    val copied = input
    (copied, 1)
  }
  def run(flag:Boolean) = {
    val jump =
    if (flag) { 1 } else { 2 }
    val link = if (flag) { <a>{jump}</a> } else { <b>0</b> }
    val label =
      "name"
    (label, jump, link)
  }
}"#;
    c.open(S, code);
    assert_eq!(ty(&mut c, S, code, "input\n"), "java.lang.String[]");
    assert_eq!(ty(&mut c, S, code, "jump,"), "int");
    assert_eq!(ty(&mut c, S, code, "link)"), "scala.xml.Elem");
    assert_eq!(ty(&mut c, S, code, "label,"), "java.lang.String");
    c.shutdown();
}

#[test]
fn scala_arguments_keep_their_parameter_lists() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"class Events {
  def sum(values: Int*): Int = 0
  def delayed(x: => String): String = x
  def fold[T](xs: T*)(f: T => Int): Int = 0
  def choose(n: Int = 3)(value: String): String = value
  def run(e: Events): Unit = {
    e.sum(4,5,6)
    e.delayed("now")
    e.fold(1,2,3) { n => n + 4 }
    e.choose()("text")
  }
}"#;
    c.open(S, code);
    let ds = diagnostics(&mut c, S);
    assert!(ds.is_empty(), "{ds:?}");
    for name in ["sum(4", "delayed(\"now", "fold(1", "choose()"] {
        let resolved = c.call("javaLsp/resolve", at(S, code, name));
        assert_eq!(resolved["precise"], true, "{resolved:?}");
    }
    let bad = code
        .replace("4,5,6", "4,true")
        .replace("\"now\"", "true")
        .replace("n + 4", "\"s\"")
        .replace("\"text\"", "0");
    c.change(S, 2, json!([{"text":bad}]));
    let errors = diagnostics(&mut c, S);
    assert_eq!(errors.len(), 4, "{errors:?}");
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_extension_receiver_and_lambda_scope() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"package demo
fun String.title(suffix: String = ""): String = trim() + suffix
fun Int.title(suffix: String = ""): String = toString() + suffix
fun String.read(): String = title(this.substring(1))
fun <T,R> List<T>.process(block: (T) -> R): R = block(get(0))
fun test(data: List<String>) {
    val n = data.process { it.length }
    val first = data.process { value -> value.title() }
}"#;
    c.open(K, code);
    let errors = diagnostics(&mut c, K);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ty(&mut c, K, code, "process { it"), "int");
    assert_eq!(ty(&mut c, K, code, "process { value"), "java.lang.String");
    for name in ["title(this", "title()"] {
        let binding = c.call("javaLsp/resolve", at(K, code, name));
        assert_eq!(
            binding["location"]["range"]["start"]["line"], 1,
            "{binding:?}"
        );
    }
    let bad = code.replace("title(this.substring(1))", "title(2)");
    c.change(K, 2, json!([{"text":bad}]));
    let errors = diagnostics(&mut c, K);
    assert_eq!(errors.len(), 1, "{errors:?}");
    c.shutdown();
}

#[test]
fn scala_local_types_have_lexical_identity_and_source_labels() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = r#"package demo
class LocalClasses {
  def first = {
    class inner { def run: Int = 42 }
    val inner = new inner
    inner.run // first
  }
  def second = {
    class inner { def run: String = "value" }
    val task = new inner
    task.run // second
  }
  def outside = new inner // outside
}"#;
    c.open(S, code);
    for (site, line, result) in [
        ("run // first", 3, "int"),
        ("run // second", 8, "java.lang.String"),
    ] {
        let q = at(S, code, site);
        let value = c.call("javaLsp/resolve", q.clone());
        assert_eq!(value["result"], result, "{value}");
        assert_eq!(value["owner"], "demo.LocalClasses.inner");
        assert_eq!(value["location"]["range"]["start"]["line"], line);
        let hover = c.call("textDocument/hover", q);
        assert!(
            hover["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("demo.LocalClasses.inner.run"),
            "{hover}"
        );
    }
    assert_eq!(ty(&mut c, S, code, "task.run"), "demo.LocalClasses.inner");
    assert!(
        c.call("textDocument/definition", at(S, code, "inner // outside"))
            .is_null()
    );
    c.shutdown()
}

#[test]
fn scala_implicit_class_scope_and_signature_edits() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let api = "file:///example/Support.scala";
    let class = r#"package demo
object Support {
  implicit class Label(val s: String) {
    def again(times:Int):String = s*times
  }
  implicit class Counted[A](val items: List[A]) {
    def entry: A = items.head
  }
}"#;
    let code = r#"package demo
object Use {
 def go(s:String, xs: List[String]) = {
    import Support._
    val t = xs.entry
    s.again(2)
 }
 def out(s:String) = s.again(3)
}"#;
    c.open(api, class);
    c.open(S, code);
    let p = at(S, code, "again(2)");
    let def = c.call("textDocument/definition", p.clone());
    assert_eq!(def["uri"], api);
    assert_eq!(def["range"]["start"], pos(class, "again"));
    assert_eq!(ty(&mut c, S, code, "entry"), "java.lang.String");
    assert!(
        c.call("textDocument/definition", at(S, code, "again(3)"))
            .is_null()
    );
    let mut q = p.clone();
    q["context"] = json!({"includeDeclaration":true});
    assert_eq!(
        c.call("textDocument/references", q)
            .as_array()
            .unwrap()
            .len(),
        2
    );
    c.change(
        api,
        2,
        json!([{"text":class.replace("times:Int","times:String")}]),
    );
    assert_eq!(c.call("javaLsp/resolve", p.clone())["precise"], false);
    c.change(api, 3, json!([{"text":class}]));
    assert_eq!(c.call("javaLsp/resolve", p)["precise"], true);
    let ambiguous = code.replace("import Support._", "import Support._\n    import Other._");
    c.change(api,4,json!([{"text":format!("{class}\nobject Other {{ implicit class Extra(val s: String) {{ def again(n:Int): String = s }} }}")}]));
    c.change(S, 2, json!([{"text":ambiguous}]));
    let position = at(S, &ambiguous, "again(2)");
    assert!(
        c.call("javaLsp/resolve", position.clone())["issue"]
            .as_str()
            .unwrap()
            .contains("Ambiguous")
    );
    let mut rename = position;
    rename["newName"] = json!("repeat");
    assert!(c.response("textDocument/rename", rename).error.is_some());
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_overridden_size_where_bounds_and_vararg() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"package demo
abstract class Rows : Collection<String> {
    override val size: Int get() = 0
}
fun grouped(vararg ints: Int, block: (Int) -> String): String = block(ints.size)
fun <R> R.checked():Int where R:CharSequence, R:Comparable<R> = 1
fun flags(first:Boolean, second:Boolean):Boolean = first && second
fun <T:AutoCloseable?> T.kind(): Int = 0
fun <T:java.io.Closeable?> T.kind(): String = "value"
fun compare(n:Int, file:java.io.FileInputStream, rows:Rows) {
    val count = rows.size
    val kind = file.kind()
    val value = grouped(1,2,3) { it.toString() }
    val good = "test".checked()
    val valid = flags(n < 2, n > (3))
}"#;
    c.open(K, code);
    let errors = diagnostics(&mut c, K);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ty(&mut c, K, code, "kind()\n"), "java.lang.String");
    assert_eq!(ty(&mut c, K, code, "grouped(1"), "java.lang.String");
    let binding = c.call("javaLsp/resolve", at(K, code, "size\n    val kind"));
    assert_eq!(
        binding["location"]["range"]["start"]["line"], 2,
        "{binding:?}"
    );
    let bad = code
        .replace("\"test\".checked()", "1.checked()")
        .replace("1,2,3", "1,\"bad\",3");
    c.change(K, 2, json!([{"text":bad}]));
    let errors = diagnostics(&mut c, K);
    assert_eq!(errors.len(), 2, "{errors:?}");
    c.shutdown();
}

#[test]
#[ignore = "uses JDK 17+ records"]
fn dependency_record_keeps_members_and_override_owner() {
    let mut c = Client::start(Value::Null, json!({"release":17}));
    c.ready();
    let java = r#"package demo;
public class Person {
    public record Key(int value) implements Comparable<Key> {
        public int compareTo(Key other) { return Integer.compare(value, other.value); }
        public String label() { return "one"; }
    }
}"#;
    let uri = "file:///example/Job.java";
    let caller = r#"package demo;
import demo.Person.Key;
class Job {
    String run(Key a, Key b) {
        return a.compareTo(b) < 0 ? a.label() : b.label();
    }
}"#;
    c.open(J, java);
    c.open(uri, caller);
    assert!(diagnostics(&mut c, uri).is_empty());
    let p = at(uri, caller, "compareTo");
    let binding = c.call("javaLsp/resolve", p.clone());
    assert_eq!(binding["owner"], "demo.Person$Key", "{binding:?}");
    assert_eq!(binding["descriptor"], "(Ldemo/Person$Key;)I");
    assert_eq!(binding["sourceOffset"], java.find("compareTo").unwrap());
    let site = c.call("textDocument/definition", p);
    assert_eq!(site["uri"], J, "{site:?}");
    assert_eq!(site["range"]["start"], pos(java, "compareTo"));
    let bad = java.replace(
        "String label() { return \"one\"; }",
        "int label() { return 1; }",
    );
    c.change(J, 2, json!([{"text":bad}]));
    assert_eq!(ty(&mut c, uri, caller, "label()"), "int");
    assert!(!diagnostics(&mut c, uri).is_empty());
    c.change(J, 3, json!([{"text":java}]));
    assert!(diagnostics(&mut c, uri).is_empty());
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn overloaded_extension_properties_have_distinct_java_getters() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let api = "package demo\nval IntArray.tailIndex:Int get() = size-1\nval String.tailIndex:Int get() = length-1\nval <T> List<T>.headValue:T get() = get(0)";
    let usage = "package demo\nfun f(ints: IntArray, s: String, data: List<String>): String {\n val i=ints.tailIndex\n val j=s.tailIndex\n return data.headValue\n}";
    let caller = "package demo; class Person { int index(int[] a, String b) { return UseKt.getTailIndex(a)+UseKt.getTailIndex(b); } String first(java.util.List<String> values) {return UseKt.getHeadValue(values);} }";
    let u = "file:///example/Calls.kt";
    for (uri, code) in [(K, api), (u, usage), (J, caller)] {
        c.open(uri, code)
    }
    for uri in [K, u, J] {
        let errors = diagnostics(&mut c, uri);
        assert!(errors.is_empty(), "{errors:?}")
    }
    assert_eq!(ty(&mut c, u, usage, "headValue"), "java.lang.String");
    assert_eq!(ty(&mut c, J, caller, "getHeadValue"), "java.lang.String");
    for (needle, line) in [
        ("getTailIndex(a)", 1),
        ("getTailIndex(b)", 2),
        ("getHeadValue", 3),
    ] {
        let definition = c.call("textDocument/definition", at(J, caller, needle));
        let loc = definition.get(0).unwrap_or(&definition);
        assert_eq!(loc["uri"], K, "{definition:?}");
        assert_eq!(loc["range"]["start"]["line"], line);
    }
    let mut params = at(K, api, "tailIndex");
    params["newName"] = json!("endIndex");
    let edit = c.call("textDocument/rename", params);
    let changes = edit["documentChanges"].as_array().unwrap();
    assert_eq!(changes.len(), 3);
    let edits = |uri: &str| {
        changes
            .iter()
            .find(|e| e["textDocument"]["uri"] == uri)
            .unwrap()["edits"]
            .as_array()
            .unwrap()
    };
    for (uri, replacement) in [(K, "endIndex"), (u, "endIndex"), (J, "getEndIndex")] {
        assert_eq!(edits(uri).len(), 1, "{edit:?}");
        assert_eq!(edits(uri)[0]["newText"], replacement);
    }
    assert_eq!(edits(u)[0]["range"]["start"]["line"], 2);
    assert_eq!(
        edits(J)[0]["range"]["start"],
        pos(caller, "getTailIndex(a)")
    );
    c.shutdown()
}

#[test]
fn kotlin_operators_references_and_shadowed_receiver() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let api = r#"package demo
class Rows {
 val size: Int = 3
 operator fun get(i:Int):String = "row"
 operator fun get(i:Int, j:Int):Int = i
 operator fun set(i:Int, v:String) {}
 infix fun skip(i:Int): Rows = this
 fun last(): String {
    val size = size
    return this[size]
 }
}"#;
    let caller = r#"package demo
fun item(r:Rows, i: Int):String {
 r[i] = "change"
 val j = r[1, 2]
 val rest = r skip j
 return rest[i]
}"#;
    let u = "file:///example/Calls.kt";
    c.open(K, api);
    c.open(u, caller);
    for uri in [K, u] {
        let errors = diagnostics(&mut c, uri);
        assert!(errors.is_empty(), "{errors:?}");
    }
    for (word, decl) in [
        ("[i] =", "set(i"),
        ("[1,", "get(i:Int, j"),
        ("[i]\n", "get(i:Int)"),
        ("skip j", "skip("),
    ] {
        let loc = c.call("textDocument/definition", at(u, caller, word));
        assert_eq!(loc["uri"], K, "{word} {loc:?}");
        assert_eq!(loc["range"]["start"], pos(api, decl));
    }
    let loc = c.call("textDocument/definition", at(K, api, "size\n    return"));
    assert_eq!(loc["range"]["start"], pos(api, "size: Int"));
    let mut params = at(K, api, "get(i:Int)");
    params["context"] = json!({"includeDeclaration":false});
    let hits = c.call("textDocument/references", params.clone());
    assert_eq!(hits.as_array().unwrap().len(), 2, "{hits:?}");
    assert!(
        c.call("textDocument/prepareRename", params.clone())
            .is_null()
    );
    params["newName"] = json!("read");
    assert!(c.response("textDocument/rename", params).error.is_some());
    let mut params = at(K, api, "skip(");
    params["newName"] = json!("advance");
    let edit = c.call("textDocument/rename", params);
    assert_eq!(
        edit["documentChanges"].as_array().unwrap().len(),
        2,
        "{edit:?}"
    );
    c.change(
        u,
        2,
        json!([{"text":caller.replace("= \"change\"","= 3").replace("[1, 2]","[true, 2]")}]),
    );
    let errors = diagnostics(&mut c, u);
    assert_eq!(errors.len(), 2, "{errors:?}");
    c.shutdown();
}

#[test]
fn scala_patterns_and_placeholders_select_java_overloads() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let java = "package demo;\npublic class Person {\n public String show(String s) {return s;}\n public int show(int n) {return n;}\n}";
    let scala = r#"package demo
case class Box[A](name:String, data:A)
class Test {
 def use(f:Int=>Int, g:String=>String):String = g("value")
 def test(box:Box[Int],p:Person):String = {
    val result = use(p.show(_), p.show(_))
    box match {
      case Box(name, data) => p.show(data)
    }
    box match {
      case Box(other, data) => p.show(other)
    }
 }
}"#;
    c.open(J, java);
    c.open(S, scala);
    let errors = diagnostics(&mut c, S);
    assert!(errors.is_empty(), "{errors:?}");
    for (needle, line) in [
        ("show(_),", 3),
        ("show(_))", 2),
        ("show(data)", 3),
        ("show(other)", 2),
    ] {
        let d = c.call("textDocument/definition", at(S, scala, needle));
        assert_eq!(d["uri"], J, "{needle} {d:?}");
        assert_eq!(d["range"]["start"]["line"], line, "{needle} {d:?}");
    }
    let mut p = at(J, java, "show(int");
    p["newName"] = json!("number");
    let edit = c.call("textDocument/rename", p);
    let changes = edit["documentChanges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["textDocument"]["uri"] == S)
        .unwrap()["edits"]
        .as_array()
        .unwrap();
    assert_eq!(changes.len(), 2, "{changes:?}");
    for site in ["show(_),", "show(data)"] {
        assert!(
            changes
                .iter()
                .any(|e| e["range"]["start"] == pos(scala, site) && e["newText"] == "number")
        )
    }
    let mut p = at(S, scala, "data) => p.show(data)");
    p["newName"] = json!("number");
    let edit = c.call("textDocument/rename", p);
    let changes = edit["documentChanges"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let edits = changes[0]["edits"].as_array().unwrap();
    assert_eq!(edits.len(), 2, "{changes:?}");
    assert!(edits.iter().all(|e| e["range"]["start"]["line"] == 7));
    c.change(S,2,json!([{"text":scala.replace("Box(other, data)","Box(other)").replace("p.show(_),","p.show(_:String),")}]));
    let errors = diagnostics(&mut c, S);
    assert_eq!(errors.len(), 2, "{errors:?}");
    c.shutdown();
}

#[test]
fn scala_package_alias_changes_across_languages() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let a = "file:///example/package.scala";
    let api = "package demo\npackage object model { type Key = Int }\n";
    let scala = "package demo\nimport demo.model.Key\nclass Use {def value(k:Key):Key = k}\n";
    let caller = "package demo;\nclass App {int number(Use u) {return u.value(1);} }";
    let client = "file:///example/Client.kt";
    let kotlin = "package demo\nfun key(u:Use):Int = u.value(1)";
    c.open(a, api);
    c.open(S, scala);
    c.open(J, caller);
    c.open(client, kotlin);
    for (version, word, expected) in [
        (1, "Int", "int"),
        (2, "String", "java.lang.String"),
        (3, "Int", "int"),
    ] {
        if version > 1 {
            c.change(a, version, json!([{"text":api.replace("Int",word)}]));
        }
        assert_eq!(ty(&mut c, S, scala, "value(k"), expected);
        for (uri, code) in [(J, caller), (client, kotlin)] {
            let errors = diagnostics(&mut c, uri);
            assert_eq!(
                errors.is_empty(),
                word == "Int",
                "version {version} {uri} {errors:?}"
            );
            if word == "Int" {
                assert_eq!(ty(&mut c, uri, code, "value("), expected);
                let d = c.call("textDocument/definition", at(uri, code, "value("));
                assert_eq!(d["uri"], S, "{d:?}");
            }
        }
    }
    c.shutdown();
}

#[test]
fn scala_access_and_inherited_overloads_follow_live_edits() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let lib = "package test.sql.core\nclass Query { private[sql] def name: String = \"one\"; private[sql] val count:Int = 2; private def hidden:Int = 0 }\nclass Arrow extends Left\nclass Left\nclass Right";
    let inside = "package test.sql.plans\nimport test.sql.core._\nclass Plan {\n def pick(a: Left):String = \"\"\n def pick(a: Right):Int = 2\n def build(a: Arrow)=pick(a)\n def label(q:Query)=q.name\n def total(q:Query)=q.count\n def denied(q:Query)=q.hidden\n}";
    let query = "file:///example/Plan.scala";
    let out = "file:///example/Elsewhere.scala";
    let external = inside
        .replace("test.sql.plans", "test.sql2.plans")
        .replace("class Plan", "class Foo");
    let java = "package other;\nimport test.sql.core.Query;\nclass App {String label(Query q){ return q.name()+q.count(); }}";
    c.open(S, lib);
    c.open(query, inside);
    c.open(out, &external);
    c.open(J, java);
    assert_eq!(ty(&mut c, query, inside, "name\n"), "java.lang.String");
    assert_eq!(ty(&mut c, query, inside, "count\n"), "int");
    assert!(ty(&mut c, query, inside, "hidden").is_null());
    for name in ["name\n", "count\n", "hidden"] {
        assert!(ty(&mut c, out, &external, name).is_null());
    }
    let errors = diagnostics(&mut c, J);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ty(&mut c, query, inside, "pick(a)\n"), "java.lang.String");
    c.change(S,2,json!([{"text":lib.replace("extends Left","extends Right").replace("private[sql]","private[core]")}]));
    assert!(ty(&mut c, query, inside, "name\n").is_null());
    assert_eq!(ty(&mut c, query, inside, "pick(a)\n"), "int");
    c.shutdown()
}

#[test]
fn same_named_local_functions_keep_their_lexical_scopes() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    for (uri, code) in [
        (
            S,
            "class Test {\n def number = {def label(x:Int):Int = x; label(1)}\n def text = {def label(s:String):String = s; label(\"ok\")}\n def other = label(2)\n}",
        ),
        (
            K,
            "class Test {\n fun number():Int {fun label(x:Int):Int = x\n return label(1)}\n fun text():String {fun label(s:String):String = s\n return label(\"ok\")}\n fun other() = label(2)\n}",
        ),
    ] {
        c.open(uri, code);
        assert_eq!(ty(&mut c, uri, code, "label(1)"), "int");
        assert_eq!(ty(&mut c, uri, code, "label(\"ok\")"), "java.lang.String");
        assert!(ty(&mut c, uri, code, "label(2)").is_null());
        let target = c.call("textDocument/definition", at(uri, code, "label(1)"));
        assert_eq!(target["range"]["start"], pos(code, "label(x:Int)"));
        let mut p = at(uri, code, "label(1)");
        p["context"] = json!({"includeDeclaration":true});
        let refs = c.call("textDocument/references", p);
        assert_eq!(refs.as_array().unwrap().len(), 2, "{refs:?}");
        let mut p = at(uri, code, "label(1)");
        p["position"]["character"] = json!(p["position"]["character"].as_u64().unwrap() + 3);
        let completions = c.call("textDocument/completion", p);
        assert!(
            completions["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["label"] == "label")
        );
    }
    c.shutdown()
}

#[test]
fn scala_alias_qualifiers_use_block_imports() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = r#"package demo
object First {object Inner {type Name=String}}
object Second {object Inner {type Name=Int}}
class Use {
  def one = {import First._; val x:Inner.Name = "a"; x }
  def two = {import Second._; val x:Inner.Name = 1; x }
}"#;
    c.open(S, code);
    assert_eq!(ty(&mut c, S, code, "x }\n  def two"), "java.lang.String");
    assert_eq!(ty(&mut c, S, code, "x }\n}"), "int");
    c.shutdown();
}

#[test]
fn scala_nested_types_follow_parent_and_import_changes() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    // An alias in scope enables caching expanded types in the child.
    let a = "package demo.one\ntrait Base { class Entry { def title: String = \"one\" } }";
    let b = "package demo.two\ntrait Base { class Entry { def title: Int = 2 } }";
    let middle = "package demo\nimport demo.one.Base\ntrait Child extends Base";
    let leaf = r#"package demo
import other._
class Leaf extends Child { type Key = Int; def row: Entry = null; def name = row.title }
trait Sink { self: Child => def name(row: Entry) = row.title }
class Unrelated { def value(row: Entry) = row.number }
"#;
    c.open(
        "file:///example/other/Entry.scala",
        "package other\nclass Entry { def number: Long = 2L }",
    );
    c.open("file:///example/one/Base.scala", a);
    c.open("file:///example/two/Base.scala", b);
    let mid = "file:///example/Child.scala";
    c.open(mid, middle);
    c.open(S, leaf);
    for (v, t, kind) in [
        (1, "one", "java.lang.String"),
        (2, "two", "int"),
        (3, "one", "java.lang.String"),
    ] {
        if v > 1 {
            c.change(mid, v, json!([{"text":middle.replace("one",t)}]))
        }
        assert_eq!(ty(&mut c, S, leaf, "title"), kind);
        assert_eq!(ty(&mut c, S, leaf, "title }\nclass"), kind);
        assert_eq!(ty(&mut c, S, leaf, "number"), "long");
        let target = c.call("textDocument/definition", at(S, leaf, "title"));
        assert_eq!(target["uri"], format!("file:///example/{t}/Base.scala"));
    }
    c.shutdown();
}

#[test]
fn scala_package_object_body_and_siblings_keep_distinct_bindings() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let pkg = "package demo\npackage object api { type Table = Rows[Item] }\nclass Reader { def read: api.Table = null }";
    let jobs = "package demo.api\nclass Rows[A] { def head: A = null.asInstanceOf[A] }\nclass Item {def column: Int = 0}";
    let caller = "package demo\nclass App {\n def name(r: Reader) = r.read.head.column\n def a = { type T = String; val a:T = \"a\"; a }\n def b = { type T = Int; val b:T = 2; b }\n}";
    let defs = "file:///example/Rows.scala";
    let api = "file:///example/Reader.scala";
    c.open(defs, jobs);
    c.open(api, pkg);
    c.open(S, caller);
    assert_eq!(ty(&mut c, S, caller, "a }"), "java.lang.String");
    assert_eq!(ty(&mut c, S, caller, "b }"), "int");
    assert_eq!(
        ty(&mut c, S, caller, "read."),
        "demo.api.Rows<demo.api.Item>"
    );
    assert_eq!(ty(&mut c, S, caller, "column"), "int");
    assert_eq!(
        c.call("textDocument/definition", at(S, caller, "column"))["uri"],
        defs
    );
    c.change(
        defs,
        2,
        json!([{"text": jobs.replace("Int = 0","String = \"title\"")}]),
    );
    assert_eq!(ty(&mut c, S, caller, "column"), "java.lang.String");
    c.shutdown()
}

#[test]
fn scala_self_types_are_lexical_and_track_generic_arguments() {
    let mut c = Client::start(Value::Null, json!({"scalaVersion":"3.7.3"}));
    c.ready();
    let defs = "file:///example/Traits.scala";
    let header =
        "package demo\ntrait Reader[+A] { def read: A }\ntrait Ready { def valid(): Boolean }";
    let code = r#"package demo
trait Access[A] { this: Reader[A] =>
  def elem: A = this.read
}
trait Extend { self: Ready with Reader[String] =>
  def ok = self.valid()
  def name = read
  def prop = self.read
  def outside(other: Extend) = other.read
}
trait Combined:
  outer: Ready & Reader[String] =>
  def yes = outer.valid()
  def word = outer.read
"#;
    c.open(defs, header);
    c.open(S, code);
    let at_member = |text: &str, name: &str| {
        let start = code.find(text).unwrap() + text.rfind(name).unwrap();
        json!({"textDocument":{"uri":S},"position":position(&code[..start])})
    };
    for (where_, member, result) in [
        ("this.read", "read", "A"),
        ("name = read", "read", "java.lang.String"),
        ("self.read", "read", "java.lang.String"),
        ("self.valid", "valid", "boolean"),
        ("outer.read", "read", "java.lang.String"),
        ("outer.valid", "valid", "boolean"),
    ] {
        let p = at_member(where_, member);
        let got = c.call("javaLsp/resolve", p.clone());
        assert_eq!(got["result"], result, "{where_} {got}");
        assert_eq!(got["location"]["uri"], defs);
        let items = c.call("textDocument/completion", p);
        assert!(
            items["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["label"] == member),
            "{where_} {items}"
        );
    }
    let outside = at_member("other.read", "read");
    assert!(c.call("textDocument/definition", outside.clone()).is_null());
    assert!(
        c.call("textDocument/completion", outside)["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["label"] != "read")
    );
    c.shutdown()
}

#[test]
#[ignore = "uses the installed JDK"]
fn scala_package_blocks_project_each_package_and_preserve_locations() {
    let mut c = Client::start(Value::Null, json!({"release":17}));
    c.ready();
    let defs = "file:///example/Shared.scala";
    c.open(
        defs,
        "package company\nclass Parent[A] { def get: A = null.asInstanceOf[A] }",
    );
    let header = "package company\npackage object lib { type Read[+V] = Source[V] }\npackage lib { trait Source[+A] { def value: A } }";
    c.open("file:///example/Library.scala", header);
    let code = r#"package company
package services
package left {
  class Item { def key: Int = 0 }
  class Client { def own(x:Item) = x.key }
}
package right {
  class Item { def key: String = "" }
  class Client { def own(x:Item) = x.key }
}
class Use { def a(x: Parent[String]) = x.get
            def b(x: lib.Read[String]) = x.value }"#;
    let java = "class Job { int a(company.services.left.Item x){ return x.key(); } String b(company.services.right.Item other){return other.key();} }";
    c.open(S, code);
    c.open(J, java);
    assert_eq!(ty(&mut c, S, code, "get\n"), "java.lang.String");
    assert_eq!(ty(&mut c, S, code, "value }"), "java.lang.String");
    for (s, needle, result, line) in [
        (S, "x.key", "int", 3),
        (S, "x.key }\n}\nclass Use", "java.lang.String", 7),
        (J, "x.key", "int", 3),
        (J, "other.key", "java.lang.String", 7),
    ] {
        let text = if s == S { code } else { java };
        let off = text.find(needle).unwrap() + needle.find("key").unwrap();
        let p = json!({"textDocument":{"uri":s},"position":position(&text[..off])});
        let got = c.call("javaLsp/resolve", p.clone());
        assert_eq!(got["result"], result, "{s} {needle} {got}");
        let d = c.call("textDocument/definition", p);
        assert_eq!(d["uri"], S, "{d}");
        assert_eq!(d["range"]["start"]["line"], line);
    }
    assert!(
        diagnostics(&mut c, J).is_empty(),
        "{:?}",
        diagnostics(&mut c, J)
    );
    c.change(S, 2, json!([{"text":code.replace("right","renamed")}]));
    assert!(!diagnostics(&mut c, J).is_empty());
    c.change(S, 3, json!([{"text":code}]));
    assert!(diagnostics(&mut c, J).is_empty());
    c.shutdown();
}

#[test]
fn scala_relative_imports_and_protected_access_follow_enclosing_class() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let defs = "file:///example/Api.scala";
    let header = r#"package api
object Nested {
 trait Handle { def size:Int }
}
trait Controller {
 import Nested._
 protected def handle:Handle
 protected def running:Boolean
}"#;
    let code = r#"package client
import api._
trait Worker { def work: Int }
abstract class Service extends Controller {
 import Nested._
 def check(h:Handle): Int = h.size
 def build = new Worker {
   def work = if (running) handle.size else 0
 }
}"#;
    c.open(defs, header);
    c.open(S, code);
    for (needle, ty_, line) in [
        ("Handle", "api.Nested.Handle", 2),
        ("running", "boolean", 7),
        ("handle.", "api.Nested.Handle", 6),
        ("size else", "int", 2),
    ] {
        let p = at(S, code, needle);
        let got = c.call("javaLsp/resolve", p);
        assert_eq!(got["result"], ty_, "{needle} {got}");
        assert_eq!(got["location"]["uri"], defs);
        assert_eq!(got["location"]["range"]["start"]["line"], line);
    }
    let other = "package api\nclass Unrelated { def active(c:Controller) = c.running }";
    c.change(S, 2, json!([{"text":other}]));
    let p = at(S, other, "running");
    assert!(c.call("textDocument/definition", p.clone()).is_null());
    let found = c.call("textDocument/completion", p);
    assert!(
        found["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["label"] != "running")
    );
    c.shutdown();
}

#[test]
fn scala_intersections_higher_kinded_bounds_and_java_erasure() {
    let mut c = Client::start(Value::Null, json!({"scalaVersion":"2.13.18"}));
    c.ready();
    let code = r#"package demo
trait Key[A] { def key: A; def repeat: this.type = this }
trait Size { def size:Int }
class Values[C[X] <: Key[X]](entry: C[String]) {
  def text: String = entry.key.trim
  def check[T <: Key[String] with Size](x:T) = x.repeat.size
}
class Named {
  def mixed: Key[String] with Size = null
}"#;
    let java = "package demo; class Person { String get(Named v) { return v.mixed().key(); } }";
    c.open(S, code);
    c.open(J, java);
    assert_eq!(ty(&mut c, S, code, "key.trim"), "java.lang.String");
    assert_eq!(ty(&mut c, S, code, "size\n"), "int");
    assert_eq!(ty(&mut c, J, java, "mixed"), "demo.Key<java.lang.String>");
    assert!(diagnostics(&mut c, J).is_empty());
    let keys = code.replace("C[String]", "C[Int]");
    c.change(S, 2, json!([{"text":keys}]));
    assert_eq!(ty(&mut c, S, &keys, "key.trim"), "int");
    let wrong = java
        .replace("String get", "int get")
        .replace("key()", "size()");
    c.change(J, 2, json!([{"text":wrong}]));
    assert!(!diagnostics(&mut c, J).is_empty());
    c.shutdown();
}

#[test]
fn scala3_untupled_bindings_and_single_tuple_receivers() {
    let mut c = Client::start(Value::Null, json!({"scalaVersion":"3.7.3"}));
    c.ready();
    let code = r#"package demo
case class User(name:String)
object Demo {
 def read[A](f:((User,Int)) => A): A = throw new Exception
 def run = read((a,n) => a.name.trim)
 def add = read((a,n) => n.toLong)
 val fn:((User,Int))=>String = (a,n) => a.name
 def ok = read(pair => pair._1.name)
 def branch = read{(a,n)=>a.name}
}"#;
    c.open(S, code);
    for name in ["name.trim", "name\n", "name)", "name}"] {
        let p = at(S, code, name);
        let d = c.call("textDocument/definition", p);
        assert_eq!(d["uri"], S, "{d}");
        assert_eq!(d["range"]["start"], pos(code, "name:String"));
    }
    let h = c.call("textDocument/hover", at(S, code, "a.name"));
    assert!(
        h["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("demo.User"),
        "{h}"
    );
    let items = c.call("textDocument/completion", at(S, code, "name.trim"));
    assert!(
        items["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["label"] == "name")
    );
    let changed = code.replace("name:String", "name:Long");
    c.change(S, 2, json!([{"text":changed}]));
    assert_eq!(ty(&mut c, S, &changed, "name.trim"), "long");
    c.shutdown();
}

#[test]
fn actual_alias_in_kotlin_extension_signature() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    c.open(
        "file:///example/Common.kt",
        "package demo\nexpect interface Order<T>",
    );
    c.open(
        "file:///example/Jvm.kt",
        "package demo\nactual typealias Order<T> = Sorter<T>\ninterface Sorter<T>",
    );
    let code = r#"package demo
fun <T> List<T>.sortUsing(order: Order<in T>): Order<in T> = order
fun use(names: List<String>, order: Sorter<String>) = names.sortUsing(order)"#;
    c.open(K, code);
    let errors = diagnostics(&mut c, K);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        ty(&mut c, K, code, "sortUsing(order)"),
        "demo.Sorter<? super java.lang.String>"
    );
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_control_flow_bindings_and_default_receiver() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = r#"class State {
 var size:Int = 0
     set(value) { field = value }
 fun String.positions(to:Int = length) = to
 fun run(xs:List<String>, data:Map<out String,Int>) {
  for (item in xs)
      println(item)
  for ((key, count) in data) println(key.length + count)
  val (_, v) = data.entries.iterator().next()
  when (val idx = v) { 0 -> println(idx) }
  try { println(v) } catch (e:Exception) { println(e) }
  do { val next = v } while (next < 0)
  println(size)
 }
}"#;
    c.open(K, code);
    let errors = diagnostics(&mut c, K);
    assert!(errors.is_empty(), "{errors:?}");
    for (site, typ, line) in [
        ("value }", "int", 2),
        ("item)", "java.lang.String", 5),
        ("key.length", "java.lang.String", 7),
        ("count)\n", "int", 7),
        ("v) {", "int", 8),
        ("idx)", "int", 9),
        ("e) }", "java.lang.Exception", 10),
        ("next <", "int", 11),
    ] {
        let v = c.call("javaLsp/resolve", at(K, code, site));
        assert_eq!(v["result"], typ, "{site} {v}");
        assert_eq!(v["location"]["range"]["start"]["line"], line, "{site} {v}");
    }
    assert_eq!(ty(&mut c, K, code, "length)"), "int");
    assert_eq!(
        ty(&mut c, K, code, "entries.iterator"),
        "java.util.Set<java.util.Map$Entry<java.lang.String, java.lang.Integer>>"
    );
    c.shutdown();
}

#[test]
fn kotlin_common_and_platform_navigation() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let common = "file:///example/commonMain/Decl.kt";
    let jvm = "file:///example/jvmMain/DeclJvm.kt";
    c.open(
        common,
        r#"package api
expect class Store {
 companion object {
    val limit:Int
 }
 fun read(): String
}
expect fun fetch(): String
private typealias Status = Int"#,
    );
    c.open(
        jvm,
        r#"package api
actual class Store {
 actual companion object {
    actual val limit:Int=42
 }
 actual fun read(): String = "value"
}
actual fun fetch(): String = "main""#,
    );
    for (uri, source, decl) in [
        (
            "file:///example/commonMain/Caller.kt",
            r#"package api
private object Status { const val START = "start" }
fun use(store:Store) = store.read() + fetch() + Store.limit + Status.START"#,
            common,
        ),
        (
            "file:///example/jvmMain/CallerJvm.kt",
            r#"package api
fun useJvm(store:Store) = store.read() + fetch() + Store.limit"#,
            jvm,
        ),
    ] {
        c.open(uri, source);
        for site in ["Store)", "read()", "limit", "fetch()"] {
            let d = c.call("textDocument/definition", at(uri, source, site));
            assert_eq!(
                d.as_array().map_or(&d, |xs| &xs[0])["uri"],
                decl,
                "{site} {d}"
            );
        }
        if decl == common {
            assert_eq!(ty(&mut c, uri, source, "Status.START"), "api.Status");
        }
        assert!(diagnostics(&mut c, uri).is_empty());
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_lambda_adapts_to_java_abstract_method() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    c.open(
        "file:///example/Action.java",
        r#"package api;
public interface Action<T> {
  int measure(T item);
  default int offset() { return 1; }
}"#,
    );
    c.open("file:///example/Hooks.java",r#"package api;
public class Hooks { public static int run(Action<String> block){ return block.measure("one"); } }"#);
    let code = r#"package api
class Use {
 fun String.countOr(value:String?):Int {
    val subject = value ?: return this@countOr.length
    return Hooks.run { v -> v.length + subject.length }
 }
 fun build() = Action<String> { word -> word.length }
 fun wrong() = Hooks.run { p -> p }
}"#;
    c.open(K, code);
    let errors = diagnostics(&mut c, K);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["range"]["start"]["line"], 7);
    for name in [
        "countOr.length",
        "v.length",
        "word.length",
        "subject.length",
    ] {
        assert_eq!(ty(&mut c, K, code, name), "java.lang.String", "{name}");
    }
    assert_eq!(
        ty(&mut c, K, code, "Action<String>"),
        "api.Action<java.lang.String>"
    );
    c.shutdown();
}

#[test]
fn kotlin_branch_and_delegate_results() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let cases = (0..80)
        .map(|i| {
            format!(
                r#"{i} -> "{i}"
"#
            )
        })
        .collect::<String>();
    let code = r#"package api
class LazyBox<T>(val x:T) {
 operator fun getValue(receiver:Any?, property:kotlin.reflect.KProperty<*>):T = x
}
fun select(b:Boolean) = when {
 b -> { text:String -> text }
 else -> { text:String -> "!" + text }
}
fun name(i:Int) = when(i) {
 CASES
 else -> null
}
fun sample(b:Boolean) {
 val result by LazyBox(15L)
 val label = name(1)
 val mapper = select(b)
 val width = if (b) result else 0
 val end = try { result } catch(e:Exception) { 0L }
}"#
    .replace("CASES", &cases);
    c.open(K, &code);
    for (needle, ty_name) in [
        (
            "select(b)",
            "kotlin.jvm.functions.Function1<java.lang.String, java.lang.String>",
        ),
        ("name(1)", "java.lang.String?"),
        ("result else", "long"),
        ("width =", "long"),
        ("end =", "long"),
    ] {
        assert_eq!(ty(&mut c, K, &code, needle), ty_name, "{needle}");
    }
    let errors = diagnostics(&mut c, K);
    assert!(errors.is_empty(), "{errors:?}");
    c.shutdown();
}

#[test]
fn kotlin_annotation_after_bodyless_class() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let api = r#"package sample
internal expect class Reading

/** π 🕒 */
@SinceKotlin("1.9")
@OptIn(ExperimentalTime::class)
public interface Mark {
    fun elapsed(): Long
}
"#;
    let a = "file:///example/Mark.kt";
    let code = r#"package sample
annotation class Names(val keys: Array<String>)
@Names(keys = ["primary", "other"])
fun read(mark:Mark) = mark.elapsed()"#;
    c.open(a, api);
    c.open(K, code);
    for (needle, def) in [("Mark)", "Mark {"), ("elapsed()", "elapsed()")] {
        let d = c.call("textDocument/definition", at(K, code, needle));
        let target = d.as_array().map_or(&d, |xs| &xs[0]);
        assert_eq!(target["uri"], a, "{needle} {d}");
        assert_eq!(target["range"]["start"], pos(api, def));
    }
    assert_eq!(ty(&mut c, K, code, "elapsed()"), "long");
    let v = c.call("javaLsp/resolve", at(K, code, "Names(keys"));
    assert_eq!(v["precise"], true, "{v:?}");
    c.shutdown();
}

#[test]
fn kotlin_default_lambda_and_labeled_call() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"package demo
fun <T> run(block: () -> T): T = block()
class Task {
 fun execute(n: Int): Long = 1L
}
fun take(callback: Task.(String, Int) -> Long = { _, count ->
 execute(count)
}) {
 val label = run done@{ return@done "ok" }
 val identity: (String) -> String = { input -> input }
}
fun invokeOther(b: Boolean, f: Function1<String, Long>, any: Any) =
 if (b) f.invoke("hi") else (any as Function1<String, Long>).invoke("lo")
"#;
    c.open(K, code);
    for (needle, result) in [
        ("execute(count)", "long"),
        ("count)", "int"),
        ("label =", "java.lang.String"),
        ("input }", "java.lang.String"),
        ("invoke(\"hi", "long"),
        ("invoke(\"lo", "long"),
    ] {
        assert_eq!(ty(&mut c, K, code, needle), result, "{needle}");
    }
    let errors = diagnostics(&mut c, K);
    assert!(errors.is_empty(), "{errors:?}");
    c.shutdown();
}

#[test]
fn kotlin_inherited_java_properties_and_visibility() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let java = r#"package api;
public abstract class Parent {
 protected int count;
 public abstract String getKey();
 public boolean isReady(){return true;}
 public void setReady(boolean ready){}
}"#;
    let code = r#"package demo
import api.Parent
class Task: Parent() {
 override fun getKey(): String = "value"
 fun read() = key
 class Nested {
    fun test(t: Task) {
       t.isReady = true
       val total = t.count
    }
 }
 protected val privateToSubclass = 1
}
fun other(t:Task) {
 val a = t.privateToSubclass
 val b = t.count
}
enum class State { ON, OFF;
 companion object { fun all() = entries }
}
"#;
    c.open("file:///example/Parent.java", java);
    c.open(K, code);
    assert_eq!(ty(&mut c, K, code, "key\n"), "java.lang.String");
    assert_eq!(ty(&mut c, K, code, "total ="), "int");
    assert_eq!(
        ty(&mut c, K, code, "entries"),
        "kotlin.enums.EnumEntries<demo.State>"
    );
    assert_eq!(ty(&mut c, K, code, "isReady ="), "boolean");
    let setter = c.call("textDocument/definition", at(K, code, "isReady ="));
    assert_eq!(setter["range"]["start"], pos(java, "setReady"));
    for needle in ["privateToSubclass\n", "count\n}"] {
        assert!(ty(&mut c, K, code, needle).is_null(), "{needle}");
    }
    c.shutdown();
}

#[test]
fn kotlin_callable_reference_type_and_target() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"package demo
class Box<T>(val value: T) {
 fun get(): T = value
}
class Task(val label:String) {
 fun apply(n:Int) = label
}
fun probe(b:Box<String>, t:Task) {
 val make = ::Task
 val task = make("label")
 val bound = t::apply
 val unbound = Box<String>::get
 val property = t::label
 val text = unbound(b)
}"#;
    c.open(K, code);
    for (needle, result, decl) in [
        (
            "Task\n",
            "kotlin.reflect.KFunction1<java.lang.String, demo.Task>",
            "Task(val",
        ),
        (
            "apply\n",
            "kotlin.reflect.KFunction1<java.lang.Integer, java.lang.String>",
            "apply(n",
        ),
        (
            "get\n",
            "kotlin.reflect.KFunction1<demo.Box<java.lang.String>, java.lang.String>",
            "get()",
        ),
        (
            "label\n val text",
            "kotlin.reflect.KProperty0<java.lang.String>",
            "label:String",
        ),
    ] {
        let v = c.call("javaLsp/resolve", at(K, code, needle));
        assert_eq!(v["result"], result, "{needle} {v}");
        assert_eq!(v["location"]["range"]["start"], pos(code, decl));
    }
    assert_eq!(ty(&mut c, K, code, "unbound(b)"), "java.lang.String");
    assert_eq!(ty(&mut c, K, code, "make(\""), "demo.Task");
    let errors = diagnostics(&mut c, K);
    assert!(errors.is_empty(), "{errors:?}");
    c.shutdown();
}

#[test]
fn kotlin_safe_cast_and_private_resolution() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    c.open(
        "file:///example/Private.kt",
        "package demo\nprivate fun detail(n:Int) = n\n",
    );
    let code = r#"package demo
private class Store<T>
class Item(val title: String)
fun read(x:Any): String {
 val title = (x as? Item)?.title
 return when {
   title == null -> "none"
   else -> x.title
 }
}
fun run() {
 val store = Store<Item>()
 @Suppress("INVISIBLE_MEMBER", "INVISIBLE_REFERENCE")
 detail(3)
 detail(4)
}"#;
    c.open(K, code);
    assert_eq!(ty(&mut c, K, code, "x.title"), "demo.Item");
    assert_eq!(ty(&mut c, K, code, "Store<Item>"), "demo.Store<demo.Item>");
    assert_eq!(ty(&mut c, K, code, "detail(3)"), "int");
    assert!(ty(&mut c, K, code, "detail(4)").is_null());
    c.shutdown();
}

#[test]
fn kotlin_narrowing_preserves_bounds_and_imports() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    c.open(
        "file:///example/Options.kt",
        "package one\nenum class Options { READY }\n",
    );
    let explicit = "file:///example/Ready.kt";
    c.open(explicit, "package two\nval READY: Boolean = true\n");
    let code = r#"package sample
import one.Options.*
import two.READY
interface Sized { fun size(): Int }
interface Named { fun title(): String }
fun <T: Sized> say(v: T) {
 if (v is Named) {
   val label = v.title()
   val count = v.size()
 }
 val ready = READY
}
class Table {
 private fun index(n: Int): Long = 1L
 fun read() {
    val index = index(0)
    val later = index(1)
 }
}
"#;
    c.open(K, code);
    for (needle, result) in [
        ("v.title", "sample.Named & T"),
        ("title()\n   val count", "java.lang.String"),
        ("size()\n }", "int"),
        ("READY\n}", "boolean"),
        ("index(1)", "long"),
    ] {
        assert_eq!(ty(&mut c, K, code, needle), result, "{needle}");
    }
    for (needle, decl) in [("size()\n }", "size():"), ("index(1)", "index(n:")] {
        let v = c.call("textDocument/definition", at(K, code, needle));
        assert_eq!(v["range"]["start"], pos(code, decl));
    }
    let v = c.call("textDocument/definition", at(K, code, "READY\n}"));
    assert_eq!(v["uri"], explicit);
    c.shutdown();
}

#[test]
fn kotlin_anonymous_objects_keep_local_members() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"package demo
open class Shape { fun area(): Long = 1L }
private val child = object : Shape() {
 fun draw(): String = "value"
}
fun publicShape() = object: Shape() {
 fun hidden() = 0
}
fun read() {
 val obj = object { fun answer() = 42 }
 val n = obj.answer()
 val s = child.draw()
 val a = child.area()
 val published = publicShape()
}"#;
    c.open(K, code);
    c.open(
        "file:///example/Other.kt",
        &code
            .replace("fun read()", "fun next()")
            .replace("answer", "second")
            .replace("Shape", "Other")
            .replace("child", "other"),
    );
    for (needle, result) in [
        ("obj.answer", "demo.<anonymous>"),
        ("answer()\n", "int"),
        ("child.draw", "demo.<anonymous>"),
        ("draw()\n", "java.lang.String"),
        ("area()\n", "long"),
        ("publicShape()\n", "demo.Shape"),
    ] {
        assert_eq!(ty(&mut c, K, code, needle), result, "{needle}");
    }
    let v = c.call("textDocument/definition", at(K, code, "answer()\n"));
    assert_eq!(v["uri"], K);
    assert_eq!(v["range"]["start"], pos(code, "answer() ="));
    c.shutdown();
}

#[test]
fn kotlin_stable_property_guards() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"package demo
open class Record(val id: String?) {
  val custom: String? get() = id
  open val next: String? = null
  var mutable: String? = null
}
fun read(a: Record, b: Record) {
  var item = a
  if (item.id != null) {
    val first = item.id
    val other = b.id
    item = b
    val last = item.id
  }
  if (null != b.id) { val reversed = b.id }
  if (a.custom != null) { val derived = a.custom }
  if (a.next != null) { val openValue = a.next }
  if (a.mutable != null) { val field = a.mutable }
}
fun guarded(x: Any, s: String?, skipped: Any, p: (String) -> Boolean) {
  if (p(x as String)) { val known = x }
  s!!
  val nonNull = s
  if (p(s)) { skipped as String }
  val maybe = skipped
}"#;
    c.open(K, code);
    for (needle, nullable) in [
        ("id\n    val other", false),
        ("id\n    item =", true),
        ("id\n  }", true),
        ("id }", false),
        ("custom }", true),
        ("next }", true),
        ("mutable }", true),
        ("x }", false),
        ("s\n  if", false),
    ] {
        let expected = if nullable {
            "java.lang.String?"
        } else {
            "java.lang.String"
        };
        assert_eq!(ty(&mut c, K, code, needle), expected, "{needle}");
    }
    assert_eq!(ty(&mut c, K, code, "skipped\n}"), "java.lang.Object");
    c.shutdown();
}

#[test]
fn enclosing_scopes_in_large_files() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let s = format!(
        "trait Key[A]\nclass Store[A: Key] {{\n def fetch(t:A)(implicit k:Key[A]):A = t\n {} def test(a:A) = fetch(a)\n}}",
        (0..100)
            .map(|i| format!("def n{i} = {i}\n"))
            .collect::<String>()
    );
    c.open(S, &s);
    let errors = diagnostics(&mut c, S);
    assert!(errors.is_empty(), "{errors:?}");
    let k = format!(
        "fun map(f: (Long) -> Long): Long = f(1L)\nfun test() = map {{\n{}it }}",
        (0..150)
            .map(|i| format!("val n{i} = {i}\n"))
            .collect::<String>()
    );
    c.open(K, &k);
    assert_eq!(ty(&mut c, K, &k, "it }"), "long");
    c.shutdown();
}

#[test]
fn kotlin_inner_class_captures_receiver() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    let code = r#"package demo
class Envelope<T>(val data: T) {
    inner class Message<U>(val tag: U) {
        fun read(): T = data
    }
    fun make() = Message(10)
}
fun consume(e: Envelope<String>) {
    val result = e.Message<Int>(20)
    val a = result.read()
    val b = result.tag
    val c = e.make().read()
}"#;
    let java = "package demo; class Person { String read(Envelope<String> e) { return e.make().read(); } }";
    c.open(K, code);
    c.open(J, java);
    for (needle, result) in [
        ("read()\n", "java.lang.String"),
        ("tag\n", "int"),
        ("read()\n}", "java.lang.String"),
    ] {
        assert_eq!(ty(&mut c, K, code, needle), result, "{needle}");
    }
    assert_eq!(ty(&mut c, J, java, "read();"), "java.lang.String");
    for (uri, s, key) in [(K, code, "read()\n}"), (J, java, "read();")] {
        let errors = diagnostics(&mut c, uri);
        assert!(errors.is_empty(), "{errors:?}");
        let v = c.call("textDocument/definition", at(uri, s, key));
        assert_eq!(v["uri"], K, "{v:?}");
        assert_eq!(v["range"]["start"], pos(code, "read(): T"));
    }
    let explicit = code.replace("make() =", "make(): Message<Int> =")
        + "\nfun extract(m: Envelope<String>.Message<Int>): String = m.read()";
    c.change(K, 2, json!([{"text":explicit}]));
    assert_eq!(ty(&mut c, K, &explicit, "read()\n}"), "java.lang.String");
    assert_eq!(ty(&mut c, J, java, "read();"), "java.lang.String");
    let other = "package demo; class Person { String read(Envelope<String> e) { return UseKt.extract(e.new Message<Integer>(2)); } }";
    c.change(J, 2, json!([{"text":other}]));
    for uri in [J, K] {
        let errors = diagnostics(&mut c, uri);
        assert!(errors.is_empty(), "{errors:?}");
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_reads_raw_java_return_bounds() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    c.open(
        J,
        r#"package demo;
class Linked<K,V extends K> {}
class Person {
    static native Duo pair();
    static native java.util.List names();
    static native Linked linked();
    static native java.lang.Enum enumeration();
    static native Class kind();
    static native Box box();
    static native Box<String> precise();
}"#,
    );
    let code = r#"package demo
class Box<T:CharSequence>
class Duo<A, B: Any>
fun test() {
    val both = Person.pair()
    val names = Person.names()
    val linked = Person.linked()
    val enumeration = Person.enumeration()
    val kind = Person.kind()
    val box = Person.box()
    val precise = Person.precise()
}"#;
    c.open(K, code);
    for (needle, expected) in [
        ("pair()", "demo.Duo<java.lang.Object?, java.lang.Object>"),
        ("names()", "java.util.List<java.lang.Object?>"),
        (
            "linked()",
            "demo.Linked<java.lang.Object, java.lang.Object>",
        ),
        ("enumeration()", "java.lang.Enum<java.lang.Enum<?>>"),
        ("kind()", "java.lang.Class<java.lang.Object>"),
        ("box()", "demo.Box<java.lang.CharSequence>"),
        ("precise()", "demo.Box<java.lang.String>"),
    ] {
        assert_eq!(ty(&mut c, K, code, needle), expected, "{needle}");
    }
    assert!(diagnostics(&mut c, K).is_empty());
    c.shutdown();
}

#[test]
fn kotlin_secondary_constructor_targets() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = r#"package test
open class Parent<K> {
    constructor(item: K)
}
class Child<T>: Parent<T> {
    constructor(arg: T, count: Int) : super(arg)
    constructor(arg: T) : this(arg, 42)
}
class Invalid: Parent<String> {
    constructor() : super(42)
    constructor(b: Boolean) : this(42)
}"#;
    c.open(K, code);
    for (site, result, line) in [
        ("super(arg)", "test.Parent<T>", 2),
        ("this(arg", "test.Child<T>", 5),
        ("super(42)", "test.Parent<java.lang.String>", 2),
    ] {
        let v = c.call("javaLsp/resolve", at(K, code, site));
        assert_eq!(v["result"], result, "{site}: {v}");
        assert_eq!(v["location"]["range"]["start"]["line"], line, "{site}");
    }
    let errors = diagnostics(&mut c, K);
    assert_eq!(errors.len(), 2, "{errors:?}");
    for (d, line) in errors.iter().zip([9, 10]) {
        assert_eq!(d["range"]["start"]["line"], line);
    }
    c.shutdown();
}

#[test]
fn scala_package_alias_and_value_share_a_name() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let pkg = "file:///example/package.scala";
    let helpers = "file:///example/Helpers.scala";
    let code = r#"package outer
package util
object Use {
    def test(box: Cell[String]) = (Cell.make, Index.count, box.item, lower.count)
}
object Nearby {
    object Cell { def make: Boolean = false }
    def within = Cell.make
}"#;
    let defs = r#"package other
class Box[T](val item:T)
object Boxes { def make: String = "value" }
object Numbers { def count: Int = 1 }
"#;
    c.open(
        pkg,
        r#"package outer
package object util {
  type Cell[T] = other.Box[T]
  val Cell = other.Boxes
  val Index = other.Numbers
  val lower = other.Numbers
}"#,
    );
    c.open(helpers, defs);
    c.open(S, code);
    for (needle, result, line) in [
        ("Cell[String]", "other.Box<java.lang.String>", 2),
        ("Cell.make,", "other.Boxes", 3),
        ("Index.count", "other.Numbers", 4),
        ("lower.count", "other.Numbers", 5),
    ] {
        let v = c.call("javaLsp/resolve", at(S, code, needle));
        assert_eq!(v["result"], result, "{needle}: {v}");
        assert_eq!(v["location"]["uri"], pkg, "{needle}");
        assert_eq!(v["location"]["range"]["start"]["line"], line, "{needle}");
    }
    assert_eq!(ty(&mut c, S, code, "make,"), "java.lang.String");
    assert_eq!(ty(&mut c, S, code, "make\n}"), "boolean");
    assert_eq!(ty(&mut c, S, code, "item,"), "java.lang.String");
    c.change(
        helpers,
        2,
        json!([{"text":defs.replace("String = \"value\"","Int = 42")}]),
    );
    assert_eq!(ty(&mut c, S, code, "make,"), "int");
    assert_eq!(ty(&mut c, S, code, "make\n}"), "boolean");
    c.shutdown();
}

#[test]
fn scala_diamond_inheritance_and_companion_members() {
    let mut c = Client::start(Value::Null, Value::Null);
    c.ready();
    let code = r#"package demo
trait Root { def name: Any = "root" }
trait Specific extends Root { override def name: String = "better" }
trait Other extends Root
trait Left extends Root { override def name: String = "left" }
trait Right extends Root { override def name: String = "right" }
class Plain extends Specific with Other
class Both extends Left with Right
trait P { def tag: Int = 0 }
trait Q { def value: Long = 1 }
class Dual extends P
object Dual extends Q
object Demo {
    def read(x: Plain, y: Both, z: Dual) = (x.name, y.name, z.tag, z.value, Dual.value, Dual.tag)
}"#;
    c.open(S, code);
    for (site, owner) in [
        ("name, y", "demo.Specific"),
        ("name, z", "demo.Right"),
        ("tag, z", "demo.P"),
        ("value, Dual.tag", "demo.Q"),
    ] {
        assert_eq!(
            c.call("javaLsp/resolve", at(S, code, site))["owner"],
            owner,
            "{site}"
        );
    }
    for site in ["value, Dual.value", "tag)"] {
        assert!(ty(&mut c, S, code, site).is_null(), "{site}");
    }
    c.shutdown();
}

#[test]
#[ignore = "requires Scala 2.13 library fixture"]
fn scala_grouped_variables_and_stable_extractors() {
    let path = fixture_cp("scala-2.13.18");
    let libs: Vec<_> = path
        .split(':')
        .filter(|p| p.contains("/scala-library-"))
        .collect();
    assert!(!libs.is_empty());
    let mut c = Client::start(
        Value::Null,
        json!({"scalaVersion":"2.13.18","classpath":libs}),
    );
    c.ready();
    let code = r#"package demo
class Parser[A](item:A) {
    def unapply(text:String): Option[A] = Some(item)
}
class Local {
    var first, second = 0
    def update(n:Int) = second = n
    def read(raw:String, parse:Parser[String]) = raw match {
        case parse(key) => s"value $key"
        case _ => ""
    }
    def run(x:Int) = {
        var count, hits = x
        val base, offset: Long = 2L
        first = count match {
            case value => value + 1
        }
        second = hits
    }
    def scan(s:String) = {
        val pattern = "(.*)".r
        s match { case pattern(key) => key.trim }
    }
    def caller = (update(1), run(2))
}"#;
    c.open(S, code);
    let errors = diagnostics(&mut c, S);
    assert!(errors.is_empty(), "{errors:?}");
    for (needle, result, line) in [
        ("key\"", "java.lang.String", 8),
        ("parse(key)", "demo.Parser<java.lang.String>", 7),
        ("second = hits", "int", 5),
        ("hits\n", "int", 12),
        ("value + 1", "int", 15),
        ("pattern(key)", "scala.util.matching.Regex", 20),
        ("key.trim", "java.lang.String", 21),
        ("update(1)", "void", 6),
        ("run(2)", "void", 11),
    ] {
        let v = c.call("javaLsp/resolve", at(S, code, needle));
        assert_eq!(v["result"], result, "{needle}: {v}");
        assert_eq!(
            v["location"]["range"]["start"]["line"], line,
            "{needle}: {v}"
        );
    }
    let edited = code.replace("parse:Parser[String]", "parse:Parser[Long]");
    c.change(S, 2, json!([{"text":edited}]));
    assert_eq!(ty(&mut c, S, &edited, "key\""), "long");
    c.shutdown();
}
