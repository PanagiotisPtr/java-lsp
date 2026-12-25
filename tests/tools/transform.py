"""Compile Java edits independently and compare observable results with the unedited class."""
import argparse
import os
from pathlib import Path
import subprocess as sp
import tempfile

from lsp import Lsp, TRANSACTIONAL, apply_edits, at, position


PROGRAM = """import java.util.*;
import java.io.*;

class Trial {
    private static int calls;
    private static int next() { return ++calls; }
    private static final byte WIDTH = 2 + 3;
    private static final String TITLE = "user" + "Id";
    private static String pick(byte n) { return "byte"; }
    private static int repeat(int value) { return value + value; }
    private static int lastValue(int unused, int kept) { return kept; }
    private static int normalized(int value) { return Math.abs(value); }
    private static int adjust(int value) {
        int base = Math.abs(value);
        base++;
        return base + value;
    }
    private static void recordCall(int value) {
        int count = value * 2;
        calls += count;
    }
    private static int post(int value) { return ((value))++; }
    private static int change(int value) { return ++(value); }
    private static String tag(int id) { return "tag" + id; }
    private static int unbox(int ignored) { return 1; }
    static void verify() {
        calls = 0;
        int n = 3;
        int value = repeat(n++);
        assert value == 6 && n == 4;
        int selected = lastValue(n++, n);
        assert selected == 5 && n == 5;
        int base = adjust(next());
        assert base == 3 && calls == 1;
        value = adjust(3);
        assert value == 7;
        recordCall(calls++);
        recordCall(4);
        assert calls == 12;
        assert normalized(-5) + normalized(7) == 12;
        int previous = post(n);
        assert previous == 5 && n == 5;
        int changed = change(n);
        assert changed == 6 && n == 5;
        String label = tag(5);
        assert label.equals("tag5") && label != "tag5";
        Integer missing = null;
        try {
            int nullable = unbox(missing);
            throw new AssertionError(nullable);
        } catch (NullPointerException expected) {}
        assert pick(WIDTH).equals("byte") && WIDTH + Trial.WIDTH == 10;
        assert TITLE.equals("userId");
    }
    private static int twice(int n) { return n * 2; }
    private static String read(InputStream source) throws IOException {
        return Integer.toString(source.read());
    }
    static int value(int x, int y) {
        int base = x + y;
        int product = twice(base);
        return product - 1;
    }
    static <T> String clean(List<T> values, int index) {
        return values.get(index).toString().trim();
    }
    static boolean test(boolean b, String x){
        return b && x.isEmpty();
    }
    static int compute() {
        int last = next();
        return last + 100;
    }
    static String pick(long n) { return "long"; }
    static String pick(int n) { return "int"; }
    static String overloaded() {
        long widened = 3;
        return pick(widened);
    }
    static int many(int x) {
        final int five = 5;
        return x * five + five;
    }
    static String run() throws Exception {
        calls = 0;
        return value(3, 5) + ":" + clean(Arrays.asList(" hi "), 0) + ":"
            + test(false, null) + ":" + read(new ByteArrayInputStream(new byte[]{64})) + ":"
            + compute() + ":" + calls + ":" + overloaded() + ":" + many(-3);
    }
}
"""

EXTRACTS = [
    ("variable", "x + y", "sum"),
    ("variable", "values.get(index)", "entry"),
    ("variable", "next()", "fresh"),
    ("method", "x + y", "add"),
    ("method", "int base = x + y;\n        int product = twice(base);", "calculate"),
    ("method", "return product - 1;", "reduce"),
    ("method", "values.get(index)", "select"),
    ("method", "values.get(index).toString().trim()", "sanitize"),
    ("method", "x.isEmpty()", "blank"),
    ("method", "source.read()", "first"),
    ("constant", "100", "OFFSET"),
]
INLINES = ["base = x", "product - 1", "last = next", "twice(int", "widened =", "five =",
           "WIDTH =", "TITLE =", "repeat(int", "lastValue(int", "normalized(int", "adjust(int",
           "recordCall(int", "post(int", "change(int", "unbox(int", "tag(int"]
URI = "file:///probe/Trial.java"


def selection(src, kind, fragment, name):
    start = src.rindex(fragment)
    return dict(textDocument={"uri": URI}, kind=kind, name=name, version=1,
                range={"start": position(src, start), "end": position(src, start + len(fragment))})


def cases(release):
    yield PROGRAM
    with Lsp(options={"release": release}, caps=TRANSACTIONAL) as server:
        server.open(URI, PROGRAM)
        server.ready()
        errors = [d for d in server.diagnostics(URI) if d["severity"] == 1]
        assert not errors, errors
        for kind, fragment, name in EXTRACTS:
            p = selection(PROGRAM, kind, fragment, name)
            edit = server.call("javaLsp/extract", p)
            [doc] = edit["documentChanges"]
            assert doc["textDocument"] == {"uri": URI, "version": 1}
            result = apply_edits(PROGRAM, doc["edits"])
            assert name in result and result != PROGRAM
            yield result
        for marker in INLINES:
            edit = server.call("javaLsp/inline", at(URI, PROGRAM, marker))
            [doc] = edit["documentChanges"]
            assert doc["textDocument"] == {"uri": URI, "version": 1}
            result = apply_edits(PROGRAM, doc["edits"])
            assert marker not in result, result
            yield result


GENERATE = [
    ("Value", "all", """class Value<T> {
        private final T name;
        private double measure;
        private String[][] values;
        private boolean active;
        private static int ignored;
        public T getName() { return this.name; }
    }"""),
    ("Task", "implement", "class Task implements java.util.function.Function<Integer,String> {}"),
    ("Base", "override", "class Base {}"),
    ("Checked", "override", """class Worker {
        protected String join(String... labels) throws java.io.IOException {
            if (labels.length == 0) throw new java.io.IOException("no labels");
            return String.join("-", labels);
        }
    }
    class Checked extends Worker {}"""),
    ("Defaults", "override", """interface Parent<T> {
        default <V extends T> V echo(V first) { return first; }
    }
    interface Numeric extends Parent<Number> {}
    class Defaults implements Numeric {}"""),
    ("Names", "delegate", """class Names {
        private final java.util.List<String> values = new java.util.ArrayList<>();
        private String unused;
    }"""),
    ("StreamDelegate", "delegate", """class StreamDelegate implements java.io.Closeable {
        private final java.io.InputStream data = new java.io.ByteArrayInputStream(new byte[]{1, 2});
    }"""),
    ("Callback", "delegate", """interface Work<T> {
        T apply(T item);
        void reset();
    }
    class Callback implements Work<String> {
        private Work<String> worker;
        Callback(Work<String> worker) { this.worker = worker; }
    }"""),
    ("Overloaded", "all", """class Overloaded {
        private int total;
        Overloaded(String total) { this.total = Integer.parseInt(total); }
        public void setTotal(String total) { this.total = Integer.parseInt(total); }
        public boolean equals(Overloaded value) { return false; }
    }"""),
    ("FieldBacked", "implement", """interface State<T> {
        T getPayload();
        void setPayload(T value);
        boolean isReady();
        void setReady(boolean value);
        void setLimit(long value);
    }
    class FieldBacked implements State<String> {
        private String payload;
        private boolean ready;
        private final long limit = 1;
    }"""),
    ("Pending", "implement", """interface Contract<T> {
        T save(T value, boolean flush) throws java.io.IOException;
        <R extends Comparable<R>> R max(R a, R b);
    }
    class Pending implements Contract<String> {}"""),
]

GENERATE_OPTIONS = {
    "Base": dict(methods=["toString"]),
    "Checked": dict(methods=["join(String...)"]),
    "Defaults": dict(methods=["echo"]),
    "Names": dict(fields=["values"], methods=["size", "get(int)", "add(String)", "clear"]),
    "StreamDelegate": dict(methods=["close", "read(byte[],int,int)"]),
}


VERIFY = """
    Value<String> a = new Value<>("one", Double.NaN, new String[][]{{"x"}},true);
    Value<String> b = new Value<>("one", Double.NaN, new String[][]{{"x"}},true);
    assert a.equals(b) && b.equals(a) && a.hashCode() == b.hashCode();
    assert a.getName().equals("one") && a.isActive() && a.toString().contains("[[x]]");
    b.setActive(false);
    assert !a.equals(b);
    b.setActive(true);
    b.setValues(new String[][]{{"y"}});
    assert !a.equals(b);
    try { new Task().apply(1); throw new AssertionError(); }
    catch (UnsupportedOperationException expected) { assert "apply".equals(expected.getMessage()); }
    assert new Base().toString().startsWith("Base@");
    assert new Checked().join("A", "B").equals("A-B");
    try { new Checked().join(); throw new AssertionError(); }
    catch (java.io.IOException expected) { assert expected.getMessage().equals("no labels"); }
    Integer answer = new Defaults().echo(42);
    assert answer == 42;
    Names names = new Names();
    assert names.add("item") && names.get(0).equals("item") && names.size() == 1;
    names.clear();
    assert names.size() == 0;
    try (StreamDelegate stream = new StreamDelegate()) {
        byte[] buffer = new byte[3];
        assert stream.read(buffer, 1, 2) == 2 && buffer[1] == 1 && buffer[2] == 2;
    }
    Callback callback = new Callback(new Work<String>() {
        int count;
        public String apply(String item) { return item + ++count; }
        public void reset() { count = 0; }
    });
    assert callback.apply("n").equals("n1");
    assert callback.apply("n").equals("n2");
    callback.reset();
    assert callback.apply("n").equals("n1");
    Overloaded overload = new Overloaded(1);
    overload.setTotal(4);
    assert overload.getTotal() == 4 && overload.equals((Object) new Overloaded("4"));
    overload.setTotal("12");
    assert overload.getTotal() == 12 && !overload.equals(overload);
    State<String> state = new FieldBacked();
    state.setPayload("ok");
    state.setReady(true);
    assert state.getPayload().equals("ok") && state.isReady();
    try {state.setLimit(2); throw new AssertionError();}
    catch (UnsupportedOperationException expected) {assert expected.getMessage().equals("setLimit");}
    try { new Pending().save("item", true); throw new AssertionError(); }
    catch (UnsupportedOperationException expected) { assert expected.getMessage().equals("save"); }
"""


def generate(release):
    with Lsp(options={"release": release}, caps=TRANSACTIONAL) as server:
        server.ready()
        for name, kind, src in GENERATE:
            uri = "file:///probe/" + name + ".java"
            server.open(uri, src)
            args = dict(at(uri, src, name), kind=kind, version=1)
            args.update(GENERATE_OPTIONS.get(name, {}))
            edit = server.call("javaLsp/generate", args)
            [doc] = edit["documentChanges"]
            changed = apply_edits(src, doc["edits"])
            server.change(uri, changed, 2)
            diagnostics = server.diagnostics(uri)
            assert all(d["severity"] != 1 for d in diagnostics), diagnostics
            assert "setName" not in changed and "getIgnored" not in changed
            if name == "Checked":
                assert "protected String join(String... labels) throws java.io.IOException" in changed, changed
            if name == "Defaults":
                assert "<V extends Number> V echo(V first)" in changed and "Numeric.super.echo(first)" in changed
            if name == "Names":
                assert changed.count("this.values.add(") == 1 and "void add(" not in changed, changed
            if name == "Pending":
                assert "save(String value, boolean flush) throws java.io.IOException" in changed, changed
            yield changed


CONTRACT = """package demo;

import java.io.IOException;
import java.util.Collections;
import java.util.List;

public final class Store<T extends CharSequence & Comparable<T>> implements Runnable {
    // 🔎 Preserve explicit type bounds, defaults and overloads.
    @Override public void run() {}
    public synchronized <S extends T> List<S> items(final S item,
                                                   int... keys) throws IOException {
        if (keys.length == 0) throw new IOException("missing");
        return Collections.singletonList(item);
    }
    public String label(int i) { return "int"; }
    public String label(long i) { return "long"; }
    private void reset() {}
    public static void flush() {}
}
""".replace("\n", "\r\n")

CONTRACT_CHECKS = """
    demo.QueryApi<String> api = new demo.Store<String>();
    assert api.label(1).equals("int") && api.label(1L).equals("long");
    assert api.items("value", 1, 2).get(0).equals("value");
    assert demo.QueryApi.class.getDeclaredMethods().length == 3;
    try { api.items("none"); throw new AssertionError(); }
    catch (java.io.IOException ex) { assert ex.getMessage().equals("missing"); }
"""


def extract_interface(release, root):
    package = root / "demo"
    package.mkdir()
    impl, interface = package / "Store.java", package / "QueryApi.java"
    uri = impl.resolve().as_uri()
    caps = {"workspace":{"workspaceEdit":dict(TRANSACTIONAL["workspace"]["workspaceEdit"],
                                             resourceOperations=["create"])}}
    with Lsp(root=root, options={"release":release, "watchFiles":False}, caps=caps) as client:
        client.ready()
        client.open(uri, CONTRACT)
        req = dict(at(uri, CONTRACT, "Store<"), kind="interface", version=1, name="QueryApi")
        def refuse(**diff):
            result = client.result(client.send("javaLsp/extract", dict(req, **diff), True), errors=True)
            assert "error" in result and "result" not in result, result
        for invalid in ("Store", "List", "record", "../Escape", "class"):
            refuse(name=invalid)
        for methods in ([], ["reset"], ["flush"], ["label", "label"], ["unknown"]):
            refuse(methods=methods)
        refuse(version=2)
        interface.write_text("// belongs to somebody else")
        refuse()
        assert interface.read_text() == "// belongs to somebody else"
        interface.unlink()

        single = dict(req, position=position(CONTRACT, CONTRACT.index("label(int")))
        edit = client.call("javaLsp/extract", single)
        one = apply_edits("", edit["documentChanges"][1]["edits"])
        assert "String label(int i);" in one and "long i" not in one
        assert "import " not in one and "items" not in one

        edit = client.call("javaLsp/extract", dict(req, methods=["items","label"]))
        create, api, existing = edit["documentChanges"]
        assert create == {"kind":"create", "uri":interface.resolve().as_uri(),
                          "options":{"overwrite":False,"ignoreIfExists":False}}
        assert api["textDocument"] == {"uri":create["uri"],"version":None}
        assert existing["textDocument"] == {"uri":uri,"version":1}
        assert not interface.exists() and not impl.exists()
        new = apply_edits("", api["edits"])
        changed = apply_edits(CONTRACT, existing["edits"])
        assert "implements Runnable, QueryApi<T>" in changed
        assert changed.count("@Override") == 4 and "🔎" in changed
        assert "@Override" not in new and "synchronized" not in new and "Collections" not in new
        assert "throws IOException;" in new and "int... keys" in new and "<S extends T>" in new
        assert all("\n" not in s.replace("\r\n","") for s in (new, changed))
        client.open(create["uri"], new)
        client.change(uri, changed, 2)
        for path, text in [(interface,new), (impl,changed)]:
            errors=[d for d in client.diagnostics(path.resolve().as_uri()) if d["severity"] == 1]
            assert not errors, errors
            path.write_bytes(text.encode())
        location = client.call("textDocument/definition", at(uri, changed, "QueryApi"))
        assert (location[0] if isinstance(location, list) else location)["uri"] == create["uri"]
    return [impl, interface]


def signatures(release):
    # Recompile both versions. Trace digits encode receiver and argument order.
    src = """class Calls {
    int trace;
    Calls() {}
    Calls(int tens, int ones) { trace = tens * 10 + ones; }
    int offset = 5;
    volatile int count;
    Calls receiver(boolean fail) { trace = trace * 10 + 1; return fail ? null : this; }
    int step(int n) { trace = trace * 10 + n; return n; }
    int pair(int left, int right) { return left * 10 + right; }
    int keep(int unused, int value) { return value; }
    int increment(int amount) { return amount + offset; }
    int renamed(int x) { return x * 2; }
    static <T> T pick(T first, T second) {return first;}
    int run(boolean fail) { return receiver(fail).pair(step(2), step(3)); }
    int unbox(Integer nullable) { return keep(nullable, step(4)); }
    int after(int x) {
        int left2=7;
        int previous = pair(x++, x);
        pair(step(5), step(6));
        previous = pair(previous, ++x);
        receiver(false).pair(step(7),step(8));
        return previous + left2;
    }
    int drop() { return keep(step(1), step(2)); }
    int read() { return keep(count, 7); }
    int change(Calls caller) { return caller.pair(step(1), (caller=null)==null ? 2 : 3); }
    String generic(String text) { return pick(text.trim(), text.toUpperCase()); }
    java.util.function.IntUnaryOperator reference() { return this::renamed; }
    interface Unbound { int calculate(Calls obj, int left, int right); }
    Unbound unbound() { return Calls::pair; }
    static class Child extends Calls {
        java.util.function.IntBinaryOperator parent() { return super::pair; }
    }
    java.util.function.IntBinaryOperator bound(boolean fail) { return receiver(fail)::pair; }
    java.util.function.IntBinaryOperator capture(Calls arg) {
        java.util.function.IntBinaryOperator saved = arg::pair;
        arg = null;
        return saved;
    }
    java.util.function.BiFunction<Integer, Integer, Integer> boxed() { return this::keep; }
    static java.util.function.BiFunction<Integer, Integer, Calls> create() { return Calls::new; }
    static java.util.function.BiFunction<String, String, String> choose() { return Calls::<String>pick; }
    int digits(int a, int b, int... rest) {
        int value = a*10 + b;
        for (int digit: rest) value = value*10 + digit;
        return value;
    }
    int sequence() { return digits(step(1), step(2), /* untouched */ step(3), step(4)); }
    interface Expanded { int get(Calls target, int a, int b, int c, int d); }
    interface ArrayInput { int get(int a, int b, int[] array); }
    static Expanded expanded() { return Calls::digits; }
    ArrayInput array() { return this::digits; }
    java.util.function.IntBinaryOperator empty() { return this::digits; }
    static int twice(int n) { return n * 2; }
    static java.util.function.IntUnaryOperator extra() { return Calls::twice; }
    static void verify() {
        Calls a = new Calls();
        assert a.run(false)==23 && a.trace==123;
        a.trace=0;
        try {a.run(true); throw new AssertionError();}
        catch(NullPointerException expected){ assert a.trace==123; }
        a.trace=0;
        try {a.unbox(null); throw new AssertionError();}
        catch(NullPointerException expected){ assert a.trace==0; }
        assert a.unbox(1)==4 && a.trace==4;
        a.trace=0;
        assert a.after(2)==241 && a.trace==56178;
        a.trace=0;
        assert a.drop()==2 && a.trace==12 && a.read()==7;
        assert a.change(a)==12 && a.trace==121;
        assert a.increment(3)==8 && a.reference().applyAsInt(4)==8;
        assert a.generic(" hi ").equals("hi");
        a.trace=0;
        try {a.bound(true); throw new AssertionError();}
        catch(NullPointerException expected){ assert a.trace==1; }
        java.util.function.IntBinaryOperator fn = a.bound(false);
        assert a.trace==11 && fn.applyAsInt(2,3)==23 && fn.applyAsInt(4,5)==45 && a.trace==11;
        assert a.capture(a).applyAsInt(2,3)==23;
        assert a.unbound().calculate(a,3,4)==34 && new Child().parent().applyAsInt(4,5)==45;
        assert a.boxed().apply(1,2)==2;
        try {a.boxed().apply(null,2); throw new AssertionError();}
        catch(NullPointerException expected){}
        assert create().apply(5,6).trace==56;
        assert choose().apply("first","second").equals("first");
        assert extra().applyAsInt(5)==10;
        a.trace=0;
        assert a.sequence()==1234 && a.trace==1234;
        assert a.digits(7,8)==78 && a.empty().applyAsInt(7,8)==78;
        assert a.digits(1,2,new int[]{3,4})==1234;
        assert a.array().get(1,2,new int[]{3,4})==1234;
        assert expanded().get(a,1,2,3,4)==1234;
    }
}
"""
    yield src.replace("Calls", "OriginalCalls")
    uri = "file:///probe/Calls.java"
    with Lsp(options={"release": release}, caps=TRANSACTIONAL) as client:
        client.ready()
        client.open(uri, src)
        for version, (method, params, rename) in enumerate([
            ("pair(int", [1, 0], "combine"),
            ("keep(int", [1], None),
            ("increment(int", [{"index": 0, "name": "offset"}], None),
            ("renamed(int", [{"index": 0, "name": "n"}], "doubleIt"),
            ("pick(T", [1, 0], None),
            ("Calls(int", [1, 0], None),
            ("digits(int", [1, 0, {"index":2, "name":"extras"}], None),
            ("twice(int", [0, {"name":"bias", "type":"int","defaultValue":"0"}], None),
        ], 2):
            request = dict(at(uri, src, method), parameters=params, newName=rename, version=version-1)
            edit = client.call("javaLsp/changeSignature", request)
            [doc] = edit["documentChanges"]
            assert doc["textDocument"]["version"] == version-1
            src = apply_edits(src, doc["edits"])
            client.change(uri, src, version)
            assert not [d for d in client.diagnostics(uri) if d["severity"] == 1], src
        assert "offset + this.offset" in src and "this::doubleIt" in src
        assert "= count;" in src and "int unused" in src
        assert "Objects.requireNonNull(receiver(fail))" in src
        assert "int... extras" in src and "/* untouched */ step(3), step(4)" in src
        assert "super.combine(" in src and "Calls.<String>pick(" in src and "Calls::new" not in src
        yield src


def compare(release, javac, java):
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        checks, files = [], []
        for i, source in enumerate(cases(release)):
            name = f"Trial{i}"
            path = root / (name + ".java")
            path.write_text(source.replace("class Trial {", f"class {name} {{").replace("Trial.WIDTH", f"{name}.WIDTH"), encoding="utf-8")
            files.append(path)
            checks.append(f'{name}.verify(); System.out.println({name}.run());')
        checks.append(VERIFY + CONTRACT_CHECKS + 'OriginalCalls.verify(); Calls.verify();')
        contract_files = extract_interface(release, root)
        helpers = list(generate(release))
        main = root / "Verify.java"
        main.write_text("class Verify {public static void main(String[] args) throws Exception {\n"
                        + "\n".join(checks) + "\n}}\n" + "\n".join([*helpers, *signatures(release)]))
        flags = ["--release", str(release)] if release else []
        sp.run([javac, "-proc:none", "-Xlint:-options", *flags, "-d", root, main, *contract_files, *files], check=True)
        results = sp.check_output([java, "-ea", "-cp", root, "Verify"], text=True).splitlines()
        assert len(results) == len(files) and set(results) == {"15:hi:false:64:101:1:long:-10"}, results
        print(f"Java {release or 'native'} passed {len(files) - 1} independent transformations, eight signature changes, interface extraction and {len(helpers)} generators")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("release", type=int, nargs="*")
    args = cli.parse_args()
    home = Path(os.environ["JAVA_HOME"]) / "bin" if "JAVA_HOME" in os.environ else None
    for level in args.release or [None]:
        compare(level, home / "javac" if home else "javac", home / "java" if home else "java")

