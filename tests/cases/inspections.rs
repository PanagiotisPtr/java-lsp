use super::*;

fn warning_lines(warnings: &[Value]) -> Vec<u64> {
    warnings
        .iter()
        .map(|d| d["range"]["start"]["line"].as_u64().unwrap())
        .collect()
}

fn inspect(options: Value, src: &str) -> Vec<Value> {
    let mut c = Client::init(
        json!({"initializationOptions":options,"capabilities":{"textDocument":{"diagnostic":{}}}}),
    );
    c.open(J, src);
    c.ready();
    let data = c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}));
    c.shutdown();
    data["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == 2)
        .cloned()
        .collect()
}

// Check unused results separately. An expression may have both a flow
// warning and a discarded return value at the same source position.
fn check_discarded(mut items: Vec<Value>, lines: &[u64]) -> Vec<Value> {
    let mut discarded = vec![];
    items.retain(|d| {
        if d["code"] == "IgnoreResultOfCall" {
            discarded.push(d["range"]["start"]["line"].as_u64().unwrap());
            false
        } else {
            true
        }
    });
    assert_eq!(discarded, lines);
    items
}

#[test]
#[ignore = "uses the installed JDK"]
fn pattern_fixes_preserve_bindings_and_evaluation_count() {
    let source = "class App {\r\n    int run(Object o) {\r\n        if (!(o instanceof String)) return 0;\r\n        final String s = (String) o;\r\n        return s.length();\r\n    }\r\n}";
    let code = "PatternVariableCanBeUsed";
    assert!(inspect(json!({"release":15}), source).is_empty());
    assert!(inspect(json!({"release":21,"disabledInspections":[code]}), source).is_empty());
    let mut c = Client::init(
        json!({"initializationOptions":{"release":21},"capabilities":{"textDocument":{"diagnostic":{}}}}),
    );
    c.ready();
    c.open(J, source);
    let params = json!({"textDocument":{"uri":J}});
    let d = c.call("textDocument/diagnostic", params.clone());
    assert_eq!(d["items"][0]["code"], code);
    let fix=c.call("textDocument/codeAction",json!({"textDocument":{"uri":J},"range":d["items"][0]["range"],"context":{"only":["quickfix"],"diagnostics":[]}}));
    let out = apply(source, &fix[0]["edit"]["changes"][J]);
    assert_eq!(
        out,
        source
            .replace("instanceof String", "instanceof final String s")
            .replace("        final String s = (String) o;\r\n", "")
    );
    c.change(J, 2, json!([{"text":out}]));
    assert_eq!(
        c.call("textDocument/diagnostic", params.clone())["items"],
        json!([])
    );
    let loc = c.call("textDocument/definition", at(J, &out, "s.length"));
    assert_eq!(loc["range"]["start"], pos(&out, "s))"));
    for (i, body) in [
        "if (o instanceof String) {class String {} String s=(String)o;return s.hashCode();}",
        "if (o instanceof String) {o=new Object();String s=(String)o;return s.length();}",
        "if (o instanceof String) {CharSequence s=(String)o;return s.length();}",
        "if (o instanceof java.util.List) {java.util.List<String> a=(java.util.List<String>)o;return a.size();}",
        "if (o instanceof String x) {x=x+x;String s=(String)o;return x.length()+s.length();}",
        "if (o instanceof String) {String s=/* keep */ (String)o;return s.length();}",
        "if (o instanceof String) {for(int j=0;j<3;j++){String s=(String)o; s+=j; if(s.isEmpty())return j;}}",
    ].iter().enumerate(){
        let src=format!("class App{{int run(Object o){{ {body} return 0;}}}}");
        c.change(J,i as i32+3,json!([{"text":src}]));
        let d=c.call("textDocument/diagnostic",params.clone());
        for item in d["items"].as_array().unwrap().iter().filter(|x|x["code"]==code){
            assert!(i>=4,"{body} {item}");
            let fixes=c.call("textDocument/codeAction",json!({"textDocument":{"uri":J},"range":item["range"],"context":{"only":["quickfix"],"diagnostics":[]}}));
            assert_eq!(fixes,json!([]),"{body}");
        }
    }
    c.shutdown();
}

#[test]
fn branch_assignment_shadowing_and_suppression() {
    let source = r#"
@interface Nullable {}
class Person {
    @Nullable String value;
    int sample(boolean missing){
        String value="default";
        if(missing) value=null;
        return value.length();
    }
    int guard(@Nullable String value){
        if(value==null) return -1;
        return value.length();
    }
    @SuppressWarnings("DataFlowIssue")
    int ignored(@Nullable String value){return value.length();}
    int ignoredAgain(@Nullable String value){
        //noinspection DataFlowIssue
        return value.length();
    }
    int ok(@Nullable String value){
        String v=value==null?"safe":value;
        return v.length();
    }
    int bad(@Nullable String value){ String other=value;return other.length(); }
}"#;
    let d = inspect(json!({}), source);
    assert_eq!(d.len(), 2, "{d:?}");
    assert!(d.iter().all(|d| d["code"] == "DataFlowIssue"));
    assert_eq!(d[0]["range"]["start"]["line"], 7);
    assert_eq!(d[1]["range"]["start"]["line"], 23);
    assert!(inspect(json!({"disabledInspections":["DataFlowIssue"]}), source).is_empty());
}

#[test]
#[ignore = "uses the installed JDK"]
fn ownership_and_branch_escapes() {
    let src = r#"
import java.io.*;
class Person {
    void safe(File file) throws IOException {
        InputStream input=new FileInputStream(file);
        InputStream alias=input;
        alias.close();
    }
    void early(File file,boolean flag) throws IOException {
        InputStream input=new FileInputStream(file);
        if(flag) return;
        input.close();
    }
    void closeFinally(File file, boolean skip) throws IOException {
        InputStream input=new FileInputStream(file);
        try { if(skip) return; input.read(); }
        finally { input.close(); }
    }
    void guarded(File file) throws IOException {
        InputStream input=new FileInputStream(file);
        try (input){input.read();}
    }
    void wrapped(File file) throws IOException {
        try(BufferedReader br=new BufferedReader(new FileReader(file))){br.readLine();}
    }
    void memory(){ new ByteArrayInputStream(new byte[0]); }
    void visible(File file) throws IOException {
        FileInputStream in=new FileInputStream(file);
        in.read();
    }
}
"#;
    let d = check_discarded(inspect(json!({}), src), &[15, 20, 28]);
    assert_eq!(
        d.iter()
            .map(|d| d["range"]["start"]["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [9, 27],
        "{d:?}"
    );
}

#[test]
#[ignore = "uses the installed JDK"]
fn resource_edit_rechecks_exceptions_and_assignments() {
    let source = r#"class Person implements AutoCloseable {
    public void close() throws Exception {}
    static void foo() {
        Person a = new Person();
        System.out.println(a);
    }
    static void bar() throws Exception {
        Person a = new Person();
        System.out.println(a);
    }
    static void early(boolean exit) throws Exception {
        Person a = new Person();
        if (exit) return;
        try { System.out.println(a); } finally { a.close(); }
    }
    static void reassign() throws Exception {
        Person a = new Person();
        a = null;
    }
}"#;
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"diagnostic":{}}}}));
    c.open(J, source);
    c.ready();
    let data = c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}));
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "{data}");
    for (d, expected) in items.iter().zip([0, 1, 1, 0]) {
        assert_eq!(d["code"], "AutoCloseableResource");
        let choices = c.call(
            "textDocument/codeAction",
            json!({"textDocument":{"uri":J},
            "range":d["range"],"context":{"only":["quickfix"],"diagnostics":[d]}}),
        );
        assert_eq!(choices.as_array().unwrap().len(), expected, "{d} {choices}");
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn kotlin_inference_is_not_nullable_syntax() {
    let mut c = Client::start(Value::Null, json!({}));
    c.ready();
    c.open(
        "file:///Values.kt",
        "class Values {\n fun ok(s: String) = s.trim()\n fun maybe(s: String): String? = s\n}",
    );
    c.open(J,"class Person { int length(Values v) {\n int x = v.ok(\"ab\").length();\n return x + v.maybe(\"a\").length();\n} }");
    let result = c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}));
    let diagnostics = result["items"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], "DataFlowIssue");
    assert_eq!(diagnostics[0]["range"]["start"]["line"], 2);
    c.shutdown();
}

#[test]
#[ignore = "uses javac, jar and the installed JDK"]
fn binary_contracts_and_type_annotations() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("classes");
    std::fs::create_dir(&pkg).unwrap();
    for (name, src) in [
        (
            "Values.java",
            r#"package lib;
import java.io.*;
import java.util.*;
import org.jetbrains.annotations.Contract;
import javax.annotation.WillClose;
import com.google.errorprone.annotations.MustBeClosed;
import java.lang.annotation.*;
@Target(ElementType.TYPE_USE) @Retention(RetentionPolicy.CLASS) @interface Nullable {}
@Target(ElementType.TYPE_USE) @Retention(RetentionPolicy.RUNTIME) @interface NonNull {}
public final class Values {
    public static @Nullable String field;
    public static @Nullable String text() { return null; }
    public static List<@Nullable String> items() { return Collections.emptyList(); }
    public static void take(long first, @NonNull String text) {}
    public void checkBoth(long first, String a, double second, String b) {
        Objects.requireNonNull(b);
        Objects.requireNonNull(a,"argument");
    }
    public static String valid(String v) { return Objects.requireNonNull(v,"required"); }
    public static void sometimes(String v,boolean test) { if(test) Objects.requireNonNull(v); }
    public static void handled(String v) {
        try { Objects.requireNonNull(v); } catch(NullPointerException ignored) {}
    }
    public static void declared(@Nullable String v) { Objects.requireNonNull(v); }
    @Contract("null -> fail") public static void check(Object value) {
        if(value == null) throw new IllegalStateException();
    }
    @Contract("null -> true") public static boolean absent(String value) { return value == null; }
    @Contract("_ -> param1") public static String pass(String input) {return input;}
    @MustBeClosed public static InputStream open() throws IOException {return new FileInputStream("file");}
    public static void free(@WillClose InputStream input)throws IOException{input.close();}
}"#,
        ),
        (
            "package-info.java",
            "@org.jspecify.annotations.NullMarked package strict;",
        ),
        (
            "NullMarked.java",
            "package org.jspecify.annotations; public @interface NullMarked {}",
        ),
        (
            "NullUnmarked.java",
            "package org.jspecify.annotations; public @interface NullUnmarked {}",
        ),
        (
            "Defaults.java",
            r#"package strict;
public class Defaults {
    public static void take(String s){}
    @org.jspecify.annotations.NullUnmarked public static class Legacy {
        public static class Nested { public static void take(String s){} }
    }
    @org.jspecify.annotations.NullUnmarked public static void old(String s){}
}"#,
        ),
        (
            "WillClose.java",
            "package javax.annotation; public @interface WillClose {}",
        ),
        (
            "MustBeClosed.java",
            "package com.google.errorprone.annotations; public @interface MustBeClosed {}",
        ),
    ] {
        std::fs::write(dir.path().join(name), src).unwrap();
    }
    let contract = std::env::current_dir()
        .unwrap()
        .join("tests/idea/src/org/jetbrains/annotations/Contract.java");
    assert!(
        Command::new("javac")
            .current_dir(dir.path())
            .args([
                "-proc:none",
                "-d",
                "classes",
                "Values.java",
                "NullMarked.java",
                "NullUnmarked.java",
                "package-info.java",
                "Defaults.java",
                "WillClose.java",
                "MustBeClosed.java"
            ])
            .arg(contract)
            .status()
            .unwrap()
            .success()
    );
    let jar = dir.path().join("lib.jar");
    assert!(
        Command::new("jar")
            .arg("cf")
            .arg(&jar)
            .arg("-C")
            .arg(&pkg)
            .arg(".")
            .status()
            .unwrap()
            .success()
    );
    let source = r#"import lib.Values;
@interface Nullable {}
class Person {
    int a() { return Values.text().length(); }
    int b() { return Values.field.length(); }
    int c() { return Values.items().size(); }
    void d(@Nullable String s) { Values.take(1, s); }
    int safe(@Nullable String s) { Values.check(s); return s.length(); }
    int guard(@Nullable String s) { return Values.absent(s) ? 0 : s.length(); }
    int alias(@Nullable String s) { return Values.pass(s).length(); }
    void fail() { Values.check(null); }
    void leak() throws Exception { Values.open(); }
    void release() throws Exception { Values.free(Values.open()); }
    void required() { strict.Defaults.take(null); }
    void legacy() { strict.Defaults.old(null); }
    void nested() { strict.Defaults.Legacy.Nested.take(null); }
    void test(@Nullable String input,Values v){
        v.checkBoth(1L,input,2.0,input);
        Values.valid((String) input);
        Values.handled(input);
        Values.sometimes(input,false);
        Values.declared(input);
    }
}"#;
    let warnings = inspect(json!({"classpath":[jar]}), source);
    assert_eq!(
        warning_lines(&warnings),
        [3, 4, 6, 9, 10, 11, 13, 17, 17, 18],
        "{warnings:?}"
    );
    assert_eq!(warnings[5]["code"], "AutoCloseableResource");
}

#[test]
fn loops_aliases_and_shadowed_fields() {
    let source = r#"@interface Nullable {}
class Person {
    @Nullable String field;
    void read(String[] rows) {
        String last = null;
        outer: for (String row: rows) {
            for (int i=0;i<2;++i) {
                if (row == null) continue outer;
                if (last == null) continue;
                last.trim();
            }
            if (row == null) continue;
            last = row.trim();
        }
    }
    void early(@Nullable String input, boolean done) {
        while (input != null) {
            if (done) break;
            input = null;
        }
        input.length();
    }
    void alias() {
        String copy = this.field;
        boolean present = copy != null;
        if (present) this.field.trim();
        this.field = "new";
        copy.trim();
    }
    class Local {
        String field;
        int length() { return field.length(); }
    }
    void narrow(@Nullable String value) {
        do { if (value==null) value=field; } while (value==null);
        value.trim();
    }
    private static volatile Object shared;
    Object once(){
        if(shared==null) synchronized(Person.class) {
            if(shared==null) shared=new Object();
        }
        return shared;
    }
}"#;
    let warnings = check_discarded(inspect(json!({}), source), &[9, 20, 25, 27, 35]);
    assert_eq!(warning_lines(&warnings), [20, 27], "{warnings:?}");
}

#[test]
#[ignore = "uses the installed JDK"]
fn borrowed_streams_and_exclusive_resources() {
    let source = r#"import java.io.*;
import java.util.*;
import java.nio.file.*;
class Person {
    void borrowed() throws IOException {
        InputStream input=System.in;
        new Scanner(input).next();
        StringWriter memory=new StringWriter();
        new PrintWriter(memory).print("ok");
        new ObjectOutputStream(new ByteArrayOutputStream()).writeInt(1);
    }
    int choose(boolean first,Path a,Path b) throws IOException {
        try(InputStream v = first ? Files.newInputStream(a) : Files.newInputStream(b)) {
            return v.read();
        }
    }
    int independent(boolean first,Path a,Path b) throws IOException {
        InputStream left = Files.newInputStream(a);
        InputStream right = Files.newInputStream(b);
        try(InputStream v = first ? left : right) {
            return v.read();
        }
    }
    long read(Path p) throws IOException {
        try(var stream = Files.lines(p).filter(v->!v.isEmpty())) {return stream.count();}
    }
    long count(Path p) throws IOException {
        return Files.lines(p).filter(v->!v.isEmpty()).count();
    }
}"#;
    let warnings = inspect(json!({}), source);
    assert_eq!(warning_lines(&warnings), [17, 18, 27], "{warnings:?}");
}

#[test]
#[ignore = "uses the installed JDK"]
fn correlated_loop_carried_flags() {
    let source = r##"class Person {
    void safe(String s) {
        StringBuilder builder=null;
        boolean quoted=false;
        for(int i=0; i<s.length(); i++) {
            char c=s.charAt(i);
            if(quoted && c!='#') { builder.append(c); continue; }
            switch(c) {
                case '#':
                    if (quoted) { quoted=false; builder=null; }
                    else { builder=new StringBuilder(); quoted=true; }
                    break;
                case '!': builder=null; break;
            }
        }
    }
    void unsafe(boolean retry,boolean reset) {
        String s=null;
        boolean active=false;
        while(retry) {
            if(active) s.trim();
            if(reset) s=null; else s="ok";
            active=true;
        }
    }
    boolean first(String input, boolean retry) {
        final int len=input.length();
        if(len==0) return false;
        int i=0;
        boolean seen=false;
        while (i<len || retry && seen) {
            i++;
            seen=true;
        }
        return seen;
    }
    void later(boolean retry) {
        boolean next=false;
        while (retry || next) {
            next=true;
            retry=false;
        }
    }
    boolean negative(Person x,boolean enabled) {
        final int len=x.length();
        if (len==0) return false;
        int i=0;
        boolean seen=false;
        while(i<len) { i++; seen=true; }
        return enabled && seen;
    }
    int length() {
        return -1;
    }
}"##;
    let warnings = check_discarded(inspect(json!({}), source), &[20]);
    assert_eq!(warning_lines(&warnings), [20, 30], "{warnings:?}");
    assert_eq!(warnings[0]["code"], "DataFlowIssue");
    assert_eq!(warnings[1]["code"], "ConstantValue");
}

#[test]
#[ignore = "uses the installed JDK"]
fn contracts_order_and_release_dependent_emptiness() {
    let source = r#"package org.springframework.lang;
import java.lang.annotation.*;
@Target({ElementType.METHOD, ElementType.PARAMETER}) @interface Nullable {}
@interface Contract { String value(); }
class Person {
    @Contract("false,_ -> fail")
    static void state(boolean test, String message) {
        if(!test) throw new IllegalStateException(message);
    }
    @Contract("null -> false")
    static boolean hasText(@Nullable String s) { return s!=null && !s.isEmpty(); }
    int plain(@Nullable String s) {
        state(s!=null, "required");
        return s.length();
    }
    int saved(@Nullable String s) {
        boolean ok=hasText(s);
        if(ok) return s.length();
        return 0;
    }
    int changed(@Nullable String s) {
        boolean ok=hasText(s);
        s=null;
        if(ok) return s.length();
        return 0;
    }
    @Nullable int primitive() {return 1;}
    boolean empty(CharSequence s) {return s.length()==0;}
    boolean ordered(int x,int y,int z) {
        if(x>y || y>=z) return false;
        return x<z;
    }
}"#;
    let warnings = inspect(json!({"release":17}), source);
    assert_eq!(warning_lines(&warnings), [23, 26, 27, 30], "{warnings:?}");
    assert_eq!(warnings[1]["code"], "NullableProblems");
    assert_eq!(warnings[2]["code"], "SizeReplaceableByIsEmpty");
    assert_eq!(warnings[3]["code"], "ConstantValue");
    let warnings = inspect(json!({"release":8}), source);
    assert_eq!(warning_lines(&warnings), [23, 26, 30], "{warnings:?}");
}

#[test]
fn guards_follow_fields_and_only_stable_getters() {
    let source = r#"@interface Nullable {}
class Base {
    @Nullable String title;
    @Nullable volatile String shared;
    @Nullable String getTitle() {return this.title;}
    @Nullable String getShared() {return shared;}
    @Nullable String readNext() {String copy=title;title=null;return copy;}
    void setTitle(String s){this.title=s;}
    void reset(){ title=null; }
    void useTwin(Base a,Base b){
        if (a.title!=null) {
            a.getTitle().trim();
            b.title.trim();
            Base alias=a;
            alias.title=null;
            a.title.trim();
        }
    }
}
class Person extends Base {
    int length() {
        if(this.title==null) return 0;
        return title.length();
    }
    void read(Base a,Base b){
        if (a.getTitle()!=null) {
            a.getTitle().trim();
            a=b;
            a.getTitle().trim();
        }
        if (getTitle()!=null) {
            setTitle(null);
            getTitle().trim();
        }
        if (getTitle()!=null) {
            reset();
            getTitle().trim();
        }
        if (getShared()!=null) getShared().trim();
        if (readNext()!=null) readNext().trim();
        if (shared!=null) shared.trim();
        if (this.shared!=null) this.shared.trim();
    }
}"#;
    let warnings = check_discarded(
        inspect(json!({}), source),
        &[11, 12, 15, 26, 28, 32, 36, 38, 39, 40, 41],
    );
    assert_eq!(
        warning_lines(&warnings),
        [12, 15, 28, 32, 36, 38, 39, 40, 41],
        "{warnings:?}"
    );
}

#[test]
#[ignore = "uses the installed JDK"]
fn ownership_across_helpers_and_wrappers() {
    let source = r#"import java.io.*;
import java.nio.file.*;
class Person {
    void copy(InputStream input, OutputStream output) throws IOException {
        try(input;output){input.transferTo(output);}
    }
    void close(InputStream input) {
        try { input.close(); } catch(IOException ex){}
    }
    void read(InputStream input) throws IOException {
        try { input.read(); } finally { close(input); }
    }
    void pass(InputStream input) throws IOException {
        if(input == null) { return; }
        read(input);
    }
    void maybe(InputStream input, boolean release)throws IOException {
        if(release) { try(input){input.read();} }
    }
    void debug(InputStream input)throws IOException{
        new InputStreamReader(input).read();
    }
    void test(Path path) throws IOException {
        copy(Files.newInputStream(path),Files.newOutputStream(path));
        pass(Files.newInputStream(path));
        maybe(Files.newInputStream(path),false);
        debug(Files.newInputStream(path));
    }
    int leak(String key) throws IOException {
        InputStream input=getClass().getResourceAsStream(key);
        if(input==null) return -1;
        return input.read();
    }
    int use(String key)throws IOException{
        try (InputStream input=getClass().getResourceAsStream(key)){
            return input==null?-1:input.read();
        }
    }
}"#;
    let warnings = check_discarded(inspect(json!({}), source), &[10, 17]);
    assert_eq!(warning_lines(&warnings), [25, 26, 29], "{warnings:?}");
    assert!(
        warnings
            .iter()
            .all(|d| d["code"] == "AutoCloseableResource")
    );
}

#[test]
#[ignore = "uses the installed JDK"]
fn conditional_resource_obligations_and_flag_writes() {
    let source = r#"import java.io.*;
import java.nio.file.*;
class Person {
    void safe(Path p,InputStream in, boolean borrow)throws Exception {
        InputStream chosen;
        boolean opened;
        if(borrow){chosen=in;opened=false;}
        else {chosen=Files.newInputStream(p);opened=true;}
        try { chosen.read(); } finally { if(opened) chosen.close(); }
    }
    void wrong(Path p, InputStream in, boolean borrow)throws Exception {
        InputStream chosen;
        boolean opened;
        if(borrow){chosen=in;opened=false;}
        else {chosen=Files.newInputStream(p);opened=true;}
        try { chosen.read(); } finally { if(!opened) chosen.close(); }
    }
    void late(Path p, InputStream in, boolean borrow)throws Exception {
        InputStream chosen;
        boolean opened;
        if(borrow){chosen=in;opened=false;}
        else {chosen=Files.newInputStream(p);opened=true;}
        opened=borrow;
        if(opened) chosen.close();
    }
    void selected(Path p, InputStream in, boolean borrow)throws Exception {
        InputStream chosen;
        if(borrow){chosen=in;}
        else {chosen=Files.newInputStream(p);}
        try {chosen.read();} finally {if(!borrow) chosen.close();}
    }
    int read(InputStream input, boolean release)throws IOException {
        if(input == null) {throw new IOException();}
        try {return input.read();} finally { if(release){ input.close(); } }
    }
    void use(Path p)throws IOException{
        read(Files.newInputStream(p),true);
        read(Files.newInputStream(p),false);
        OutputStream output=Files.newOutputStream(p);
        try {
            PrintWriter writer=new PrintWriter(new OutputStreamWriter(output));
            writer.flush();
        }finally{output.close();}
    }
}"#;
    let warnings = check_discarded(inspect(json!({}), source), &[8, 15, 29]);
    assert_eq!(warning_lines(&warnings), [14, 21, 37], "{warnings:?}");
    assert!(
        warnings
            .iter()
            .all(|d| d["code"] == "AutoCloseableResource")
    );
}

#[test]
#[ignore = "uses the installed JDK"]
fn package_and_nested_defaults_follow_live_edits() {
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"diagnostic":{}}}}));
    c.ready();
    for (name, src) in [
        (
            "file:///sample/p/package-info.java",
            r#"@org.springframework.lang.NonNullApi
@org.springframework.lang.NonNullFields
package p;"#,
        ),
        (
            "file:///sample/p/Service.java",
            r#"package p;
@interface Nullable {}
public class Service {
    String field;
    public static void take(String value) {}
    public static void allow(@Nullable String value) {}
    String missing() {return null;}
    @Nullable String optional() {return null;}
    void present(@Nullable String value) {take(value);}
    void unset() {this.field=null;}
    @Nullable String title;
    void clear() {title=null;}
}"#,
        ),
        (
            "file:///sample/q/Use.java",
            r#"package q; import p.Service;
@org.jspecify.annotations.NullMarked
class Use {
    void usage() {
        Service.take(null);
        Service.allow(null);
    }
    String missing(){return null;}
    @org.jspecify.annotations.NullUnmarked String ok(){return null;}
    @org.jspecify.annotations.NullUnmarked class Inner {
        String ok(){return null;}
        @org.jspecify.annotations.NullMarked String bad(){return null;}
    }
}"#,
        ),
        (
            "file:///sample/q/K.kt",
            r#"package q
import p.Service
class K {
  fun run() {
    Service.take(null)
    Service.allow(null)
  }
}"#,
        ),
        (
            "file:///sample/p/sub/Sub.java",
            r#"package p.sub;
class Sub { String ok() {return null;} }"#,
        ),
        (
            "file:///sample/org/springframework/lang/NonNullApi.java",
            r#"package org.springframework.lang; public @interface NonNullApi {}"#,
        ),
        (
            "file:///sample/org/springframework/lang/NonNullFields.java",
            r#"package org.springframework.lang; public @interface NonNullFields {}"#,
        ),
        (
            "file:///sample/org/jspecify/annotations/NullMarked.java",
            r#"package org.jspecify.annotations; public @interface NullMarked {}"#,
        ),
        (
            "file:///sample/org/jspecify/annotations/NullUnmarked.java",
            r#"package org.jspecify.annotations; public @interface NullUnmarked {}"#,
        ),
    ] {
        c.open(name, src);
    }
    for (changed, service, caller, kotlin) in [
        (false, vec![6, 8, 9], vec![4, 7, 11], vec![4]),
        (true, vec![], vec![7, 11], vec![]),
    ] {
        if changed {
            c.change(
                "file:///sample/p/package-info.java",
                2,
                json!([{"text":"package p;"}]),
            );
        }
        for (name, expected) in [
            ("p/Service.java", service),
            ("q/Use.java", caller),
            ("q/K.kt", kotlin),
            ("p/sub/Sub.java", vec![]),
        ] {
            let report = c.call(
                "textDocument/diagnostic",
                json!({"textDocument":{"uri":format!("file:///sample/{name}")}}),
            );
            assert_eq!(
                warning_lines(report["items"].as_array().unwrap()),
                expected,
                "{name} {report}"
            );
        }
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn overrides_preserve_nullable_inputs_and_nonnull_outputs() {
    let source = r#"@interface NotNull{}
@interface Nullable{}
class Parent {
    @NotNull public String name(){return "ok";}
    public void take(@Nullable String s){}
    public void take(Number n){}
}
class Person extends Parent {
    @Override public String name(){return "still";}
    @Override public void take(@NotNull String v){}
    @Override public void take(@NotNull Number v){}
    int infinite(@Nullable String s){
        for (;;) {
            if (s!=null) break;
            s="now";
        }
        return s.length();
    }
}"#;
    let warnings = inspect(json!({}), source);
    assert_eq!(warning_lines(&warnings), [8, 9], "{warnings:?}");
    assert!(warnings.iter().all(|w| w["code"] == "NullableProblems"));
}

#[test]
fn explicit_null_tests_capture_aliases_and_separate_results() {
    let source = r#"class Person {
    Object first, second;
    void missing() {
        if(first!=null && second==null) second=first;
        if(second!=null) first.hashCode();
    }
    void alias(boolean ready){
        Object other=this.first;
        if(other==null && ready) return;
        first.hashCode();
    }
    void guarded(boolean ready){
        if(!ready || first==null) return;
        first.hashCode();
    }
    void captured(boolean ready, int count) {
        Runnable action = new Runnable(){
            public void run(){
                if (ready && count == 0) {
                    if (ready) System.out.println(count);
                }
            }
        };
    }
    void snapshot(boolean ready) {
        if (!ready) return;
        ready=first!=null;
        if (ready) first.hashCode();
    }
    class Local {
        Object copy() {
            String name=first.toString();
            if (name==null) return "";
            return first.toString();
        }
    }

    void cleanup() {
        boolean release=true;
        try {
            first.hashCode();
            release=false;
        } catch (RuntimeException ex) { throw ex; }
        finally { if(release) second.hashCode(); }
    }
}"#;
    let warnings = check_discarded(inspect(json!({}), source), &[4, 9, 13, 27, 40, 43]);
    assert_eq!(warning_lines(&warnings), [4, 9, 19], "{warnings:?}");
    assert_eq!(warnings[2]["code"], "ConstantValue");
}

#[test]
#[ignore = "uses the installed JDK"]
fn bound_edits_preserve_control_flow_and_types() {
    let source = r#"class Person {
        static final int OCTAL = 010;
        void expressions(int n) {
            Math.min(n,Integer.MAX_VALUE);
            Runnable r=() -> Math.max(n,Integer.MIN_VALUE);
            while(!Object.class.isAssignableFrom(String.class)) break;
        }
        int unbox(Integer number) { return Math.min(number,Integer.MAX_VALUE); }
        int plain(int n) { return Math.min(n,Integer.MAX_VALUE); }
        long widen(int n) { return Math.min(n,Long.MAX_VALUE); }
        boolean test(int n) {
            if(n>=OCTAL)return n>=9;
            return false;
        }
    }"#;
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"diagnostic":{}}}}));
    c.open(J, source);
    c.ready();
    let d = c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}));
    let items = d["items"].as_array().unwrap();
    assert_eq!(warning_lines(items), [3, 3, 4, 4, 5, 7, 8, 9], "{d}");
    for warning in items {
        let actions = c.call(
            "textDocument/codeAction",
            json!({"textDocument":{"uri":J},
            "range":warning["range"],"context":{"only":["quickfix"],"diagnostics":[warning]}}),
        );
        let rewrite = warning["range"]["start"]["line"] == 8;
        assert_eq!(
            actions.as_array().unwrap().len(),
            usize::from(rewrite),
            "{actions}"
        );
    }
    c.shutdown();
}

#[test]
fn traversal_proves_the_head_only_during_iteration() {
    let source = r#"class Person {
    Person head,next;
    void read() {
        Person p=head;
        while(p!=null) {
            head.hashCode();
            p=p.next;
        }
        head.hashCode();
    }
    void replaced(){
        Person p=head;
        while(p!=null) {
            head=null;
            head.hashCode();
            p=p.next;
        }
    }
}"#;
    let warnings = check_discarded(inspect(json!({}), source), &[5, 8, 14]);
    assert_eq!(warning_lines(&warnings), [8, 14], "{warnings:?}");
}

#[test]
#[ignore = "uses the installed JDK"]
fn membership_excludes_an_immutable_empty_branch() {
    let source = r#"import java.util.*;
class Person {
    void test(String input) {
        Set<String> names= input==null ? Collections.emptySet() : Set.of(input);
        boolean needed = input!=null;
        if(!names.contains("one")) needed=true;
        if(!names.contains("two")) needed=true;
        if(needed) System.out.println("yes");
    }
    void mutable(String input) {
        Set<String> names= input==null ? new HashSet<>() : Set.of(input);
        boolean needed = input!=null;
        if(!names.contains("one")) needed=true;
        if(!names.contains("two")) needed=true;
        if(needed) System.out.println("yes");
    }
}"#;
    let warnings = inspect(json!({}), source);
    assert_eq!(warning_lines(&warnings), [6, 7], "{warnings:?}");
    assert_eq!(warnings[0]["code"], "DataFlowIssue");
    assert_eq!(warnings[1]["code"], "ConstantValue");
}

#[test]
#[ignore = "uses the installed JDK"]
fn library_inspections_recheck_assignments_and_static_imports() {
    let source = r#"import java.util.*;
import static java.util.Optional.ofNullable;
class Person {
    void immutable(final String name) { name.trim(); }
    Runnable captured(String label) { label.trim(); return () -> System.out.println(label); }
    Optional<String> option(){return ofNullable(null);}
    void test(String[] names){Arrays.fill(names, /*keep*/ 5);}
    String summary(int[] values){ return "items: " + values + "!"; }
    void mixed(List<String> labels, Object key) {
        if (key instanceof String) {
            labels.contains(key);
            key = 123;
            labels.contains(key);
        }
    }
    @SuppressWarnings("IgnoreResultOfCall")
    void suppressed(String ignored) { ignored.strip(); }
}"#;
    let mut c = Client::init(json!({"capabilities":{"textDocument":{"diagnostic":{}}}}));
    c.open(J, source);
    c.ready();
    let ds = c.call("textDocument/diagnostic", json!({"textDocument":{"uri":J}}));
    let items = ds["items"].as_array().unwrap();
    let lines = |code: &str| {
        items
            .iter()
            .filter(|d| d["code"] == code)
            .map(|d| d["range"]["start"]["line"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(lines("IgnoreResultOfCall"), [3, 4, 10, 12], "{ds}");
    assert_eq!(lines("SuspiciousMethodCalls"), [12], "{ds}");
    for (mark, expected) in [
        ("trim();", None),
        ("trim(); return", None),
        ("null);", Some("return java.util.Optional.empty();")),
        ("5);", Some("/*keep*/ java.lang.String.valueOf(5)")),
        ("values +", Some("java.util.Arrays.toString(values)")),
    ] {
        let d = c.call(
            "textDocument/codeAction",
            json!({
            "textDocument":{"uri":J},"range":{"start":pos(source,mark),"end":pos(source,mark)},
            "context":{"only":["quickfix"],"diagnostics":[]}}),
        );
        let edits = d.as_array().unwrap();
        assert_eq!(edits.len(), usize::from(expected.is_some()), "{mark}: {d}");
        if let Some(expected) = expected {
            assert!(
                apply(source, &edits[0]["edit"]["changes"][J]).contains(expected),
                "{d}"
            );
        }
    }
    c.shutdown();
}

#[test]
#[ignore = "uses the installed JDK"]
fn serial_annotation_respects_release_scope_and_comments() {
    let source = "package demo;\nclass Person implements java.io.Serializable {\n    private static final long serialVersionUID = 1L;\n}";
    for release in [8, 11, 14, 17, 21] {
        let mut c = Client::start(Value::Null, json!({"release":release}));
        c.open(J, source);
        c.ready();
        let items = c.diag(J).to_vec();
        if release < 14 {
            assert!(items.is_empty(), "{release}: {items:?}");
            c.shutdown();
            continue;
        }
        let actions = |c: &mut Client, items: &[Value]| {
            assert_eq!(items.len(), 1, "{release}: {items:?}");
            assert_eq!(items[0]["code"], "MissingSerialAnnotation");
            c.call(
                "textDocument/codeAction",
                json!({
                    "textDocument":{"uri":J},"range":items[0]["range"],
                    "context":{"only":["quickfix"],"diagnostics":items}
                }),
            )
        };
        let proposals = actions(&mut c, &items);
        let doc = &proposals[0]["edit"]["documentChanges"][0];
        assert_eq!(doc["textDocument"]["version"], 1, "{proposals}");
        let changed = apply(source, &doc["edits"]);
        assert!(changed.contains("import java.io.Serial;"), "{changed}");
        assert!(
            changed.contains("\n    @Serial\n    private static"),
            "{changed}"
        );
        c.change(J, 2, json!([{"text":changed}]));
        assert!(c.diag(J).is_empty());
        let muted = source.replace(
            "private",
            "@SuppressWarnings(\"MissingSerialAnnotation\") private",
        );
        c.change(J, 3, json!([{"text":muted}]));
        assert!(c.diag(J).is_empty());
        let commented = source.replace("long ", "long OTHER = 0, /* keep */ ");
        c.change(J, 4, json!([{"text":commented}]));
        let issues = c.diag(J).to_vec();
        assert_eq!(actions(&mut c, &issues), json!([]));
        c.shutdown();
    }
}

#[test]
#[ignore = "uses the installed JDK"]
fn enhanced_for_preserves_the_loop_body_and_avoids_moving_an_iterator_read() {
    let source = r#"package demo;
import java.util.Iterator;
class Person {
    int length(String[] words) {
        int n = 0;
        for (int i = 0; i < words.length; i++) {
            final String word = words[i];
            n += word.length();
        }
        return n;
    }
    void assign(int[] slots) {
        for (int i=0; i<slots.length; ++i) (slots[i])++;
    }
    void process(Iterable<String> values, boolean skip) {
        for (Iterator<String> it = values.iterator(); it.hasNext();) {
            if (skip) break;
            System.out.println(it.next());
        }
    }
}"#
    .replace('\n', "\r\n");
    let mut c = Client::start(Value::Null, json!({"release": 11}));
    c.open(J, &source);
    c.ready();
    let mut items = c
        .diag(J)
        .iter()
        .filter(|d| d["code"] == "ForCanBeForeach")
        .cloned()
        .collect::<Vec<_>>();
    items.sort_by_key(|d| d["range"]["start"]["line"].as_u64());
    assert_eq!(warning_lines(&items), [5, 15]);
    let fix = |c: &mut Client, d: &Value| {
        let actions = c.call(
            "textDocument/codeAction",
            json!({
                "textDocument":{"uri":J},"range":d["range"],
                "context":{"only":["quickfix"],"diagnostics":[d]}
            }),
        );
        actions
            .as_array()
            .unwrap()
            .iter()
            .find(|action| action["isPreferred"] == true)
            .cloned()
    };
    assert!(fix(&mut c, &items[1]).is_none());
    let action = fix(&mut c, &items[0]).unwrap();
    let edited = apply(&source, &action["edit"]["documentChanges"][0]["edits"]);
    assert_eq!(
        edited,
        source
            .replace(
                "int i = 0; i < words.length; i++",
                "final String word : words"
            )
            .replace("            final String word = words[i];\r\n", "")
    );
    c.change(J, 2, json!([{"text":edited}]));
    assert_eq!(
        c.call("textDocument/definition", at(J, &edited, "word.length"))["range"]["start"]["line"],
        5
    );
    c.shutdown();
}
