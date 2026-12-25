"""Replay actual IDEA Extract Parameter operations and execute each resulting Java program."""
import argparse
from pathlib import Path
import re
import shutil
import subprocess as sp
import tempfile

from editor import EDITOR, run_ide
from idea import run_variants
from lsp import TRANSACTIONAL, Lsp, apply_edits, position


def selection(uri, source, value, name, start=0, version=1):
    i = source.index(value, start)
    return dict(textDocument={"uri": uri}, version=version, kind="parameter", name=name,
                range={"start": position(source, i), "end": position(source, i + len(value))})


def exercise(work, release, class_name, delegate=False):
    uri = f"file:///sample/{class_name}.java"
    source = (EDITOR / f"{class_name}.java").read_text()
    programs = [source]
    pattern = r"// (\w+)\|(\w+)\|(.+)"
    with Lsp(options={"release": release}, caps=TRANSACTIONAL) as client:
        client.open(uri, source)
        client.ready()
        errors = [d for d in client.diagnostics(uri) if d["severity"] == 1]
        assert not errors, errors[:2]

        def transform(text, spec, version):
            method, name, value = spec.groups()
            params = selection(uri, text, value, name, text.index("{", spec.end()), version)
            params["delegate"] = delegate
            result = client.result(client.send("javaLsp/extract", params, True), errors=True)
            if delegate and method == "names":
                assert "ambiguous" in result["error"]["message"], result
                return None
            assert "result" in result, (method, result)
            [doc] = result["result"]["documentChanges"]
            assert doc["textDocument"] == {"uri": uri, "version": version}
            return apply_edits(text, doc["edits"])

        indices = []
        for i, spec in enumerate(re.finditer(pattern, source)):
            if (edited := transform(source, spec, 1)) is not None:
                programs.append(edited)
                indices.append(i)
        combined = source
        for version, index in enumerate(indices, 1):
            spec = list(re.finditer(pattern, combined))[index]
            combined = transform(combined, spec, version)
            client.change(uri, combined, version + 1)
        programs.append(combined)
        stale = selection(uri, combined, value="return", name="stale")
        result = client.result(client.send("javaLsp/extract", stale, True), errors=True)
        assert "version" in result["error"]["message"], result
        assert not [d for d in client.diagnostics(uri) if d["severity"] == 1], client.diagnostics(uri)
        if class_name == "Parameters":
            table = "parameter-delegates.tsv" if delegate else "parameters.tsv"
            expected = (EDITOR / table).read_text().splitlines()
            if delegate:
                # The IDE's two names overloads make the original call ambiguous.
                demonstrate_ambiguity(work, release, source, expected)
                expected = [line for line in expected if not line.startswith("names\t")]
                assert 'names(String... values) { return "@" + values[0]; }' in combined
            assert len(expected) == len(indices) * (2 if delegate else 1) + 1
            for row in expected:
                method, args, body = row.split("\t")
                assert f"{method}{args} {body}" in re.sub(r"\s+", " ", combined), (row, combined)
        else:
            assert "@see #wide(long, long)" in combined
    run_variants(work, release, class_name, class_name, programs)
    mode = "overloads" if delegate else "direct edits"
    print(f"Java {release} {class_name} passed the original, {len(indices)} individual {mode} and their combination")


def demonstrate_ambiguity(work, release, source, rows):
    returns = {name: ty for ty, name in re.findall(r"static (\w+) (\w+)\(", source)}
    methods = []
    for row in rows:
        key, args, body = row.split("\t")
        methods.append(f"static {returns[key]} {key}{args} {body}")
    path = work / "Parameters.java"
    path.write_text("class Parameters {\n" + "\n".join(methods) + "\n}")
    result = sp.run(["javac", "-XDrawDiagnostics", "-proc:none", "--release", str(release), path],
                    capture_output=True, text=True)
    assert result.returncode and result.stderr.count("compiler.err.") == 1, result.stderr
    assert "compiler.err.ref.ambiguous: names" in result.stderr, result.stderr
    path.unlink()


PUBLIC_API = """package sample;
public final class Api {
    private int value;
    public Api(int n) { value = n * 2; }
    /** @see #cost(int) */
    public int cost(int units) {
        return value + units * 7;
    }
    public static <T> String title(T key) { return "id=" + key; }
    public void add(int amount) { value += amount + 1; }
}
"""
CONSUMER = """package sample;
import java.util.function.*;
public class Client {
    public static void main(String[] args) {
        IntFunction<Api> create = Api::new;
        Api api = create.apply(2);
        IntUnaryOperator quote = api::cost;
        Function<Integer, String> label = Api::title;
        IntConsumer add = api::add;
        int n = 2;
        assert quote.applyAsInt(n++) == 18 && n == 3;
        assert label.apply(n).equals("id=3");
        add.accept(n++);
        assert api.cost(n) == 36 && n == 4;
    }
}
"""


def binary_compatibility(work, release):
    src = work.resolve() / "src" / "sample"
    src.mkdir(parents=True)
    api, caller = src / "Api.java", src / "Client.java"
    api.write_text(PUBLIC_API)
    caller.write_text(CONSUMER)
    classes = work / "classes"
    javac = ["javac", "-proc:none", "--release", str(release), "-d", classes]
    run = ["java", "-ea", "-cp", classes, "sample.Client"]
    sp.run([*javac, api, caller], check=True)
    sp.run(run, check=True)
    binary = classes / "sample/Client.class"
    original = binary.read_bytes()
    text, uri = PUBLIC_API, api.as_uri()
    with Lsp(src.parent, {"release": release}, TRANSACTIONAL) as client:
        client.open(uri, text)
        client.ready()
        cases = [("n * 2", "initial"), ("units * 7", "subtotal"), ('"id="', "label"), ("amount + 1", "increment")]
        for version, (value, name) in enumerate(cases, 1):
            params = selection(uri, text, value, name, version=version)
            result = client.call("javaLsp/extract", dict(params, delegate=True))
            [doc] = result["documentChanges"]
            assert doc["textDocument"] == {"uri": uri, "version": version}, doc
            text = apply_edits(text, doc["edits"])
            client.change(uri, text, version + 1)
        assert not [d for d in client.diagnostics(uri) if d["severity"] == 1], text
    assert "@see #cost(int)" in text and "this(n, n * 2);" in text, text
    api.write_text(text)
    sp.run([*javac, api], check=True)
    assert binary.read_bytes() == original and caller.read_text() == CONSUMER
    sp.run(run, check=True)
    sp.run([*javac, api, caller], check=True)
    sp.run(run, check=True)
    print(f"Java {release} ran original, precompiled and recompiled clients across four overloads")


GUARDS = [
    ("x*x", "int f(int x) {return x*x;} char f(long i,int n){return 'A';} int g(){return f(2)+f(2,3);}"),
    ("1/x", "int f(int x) {return x==0 ? 0 : 1/x;} int g(){return f(0);}"),
    ("x*x", "int f(int x) {x++; return x*x;} int g(){return f(2);}"),
    ("x*x", "int x; int f() {return x*x;} int g(){return f();}"),
    ("x*y", "int f(int x) {int y=2;return x*y;} int g(){return f(2);}"),
    ("\"foo\"", "String f() {return \"foo\" + \"bar\";} String g(){return f();}"),
    ("3+2", "String f() {return \"foo\" + (3+2);} String g(){return f();}"),
    ("2", "byte f(){return 2;} byte g(){return f();}"),
    ("x*2", "int f(int x) {return x*2;} int g(int n){return f(f(n));}"),
    ("1", "int f(int x){return 1;} long f(int x,int y){return 0L;} int g(int n){return f(n);}"),
    ("\"x\" + n", "int x; String f(int n){ return \"x\" + n; } String g(){return f(2);}"),
    ("x*2", "int f(int x){return x*2;} boolean g(int x){return false && f(x++)>0;}"),
    ("3", "String tag(byte b){return \"byte\";} String tag(int x){return \"int\";} String f(boolean what,byte b){return tag(what?b:3);} String g(){return f(false,(byte)10);}"),
    ("3", "Object f(boolean what,byte b){return what?b:3;} Object g(){return f(false,(byte)10);}"),
    ("x*2", "int f(int x){return x*2;} int g(int n){return f(/* ok */ n);}"),
    ("\"a\"", "String f(){ final String x = \"a\"; return x + \"b\";} String g(){return f();}"),
    ("2", "int f(int x){switch(x){case 2: return 5; default: return 1;}} int g(){return f(0);}"),
    ("x % y", "int f(int x,int y){return y == 0 ? 1 : x % y;} int g(){return f(0,0);}"),
    ("x + x", "int f(Integer x){return x==null ? 0 : x + x;} int g(){return f(null);}"),
]


OVERLOAD_GUARDS = [
    "class Test { int f(int n){return n*2;} }",
    "class Test { synchronized final int f(int n){return n*2;} }",
    "class Test { @Deprecated static int f(int n){return n*2;} }",
    "class Test { static int f(int n){return n*2;} int f(int a, int b){return 0;} }",
    "class Test { static int f(int n){return n*2;} int f(long a, int b){return 0;} int g(){return f(1,2);} }",
    "class Test { /** @see #f */ static int f(int n){return n*2;} }",
    "class A {static int f(int a,int b){return 0;}} class Test extends A {static int f(int n){return n*2;}}",
    "class A {int f(int a,int b){return 0;}} class Test extends A {final int f(int n){return n*2;}}",
    "class Test { static int f(int n){return n*2;} }",
]


def guards(release):
    uri = "file:///Test.java"
    with Lsp(options={"release": release}, caps=TRANSACTIONAL) as client:
        client.ready()
        for version, (value, body) in enumerate(GUARDS, 1):
            source = f"class Test {{ {body} }}"
            if version == 1:
                client.open(uri, source)
            else:
                client.change(uri, source, version)
            assert not [d for d in client.diagnostics(uri) if d["severity"] == 1], body
            params = selection(uri, source, value, "extra", version=version)
            result = client.result(client.send("javaLsp/extract", params, True), errors=True)
            assert "error" in result, (body, result)
        child = "file:///Child.java"
        for index, source in enumerate(OVERLOAD_GUARDS, 1):
            version = len(GUARDS) + index
            client.change(uri, source, version)
            if index == len(OVERLOAD_GUARDS):
                client.open(child, "class Child extends Test { int f(int a,int b){return 0;} }")
                assert not [d for d in client.diagnostics(child) if d["severity"] == 1]
            assert not [d for d in client.diagnostics(uri) if d["severity"] == 1], source
            params = selection(uri, source, "n*2", "extra", version=version)
            result = client.result(client.send("javaLsp/extract", dict(params, delegate=True), True), errors=True)
            assert "error" in result, (source, result)
    print(f"Java {release} refused {len(GUARDS)} direct and {len(OVERLOAD_GUARDS)} unsafe overload cases")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--idea", type=Path)
    parser.add_argument("--delegate", action="store_true", help="Run the IDE with Generate delegate enabled")
    parser.add_argument("--work", type=Path)
    parser.add_argument("releases", type=int, nargs="*", default=[8, 11, 17, 21])
    args = parser.parse_args()
    if args.idea:
        with tempfile.TemporaryDirectory() as tmp:
            def create(root):
                shutil.copy(EDITOR / "Parameters.java", root / "src/sample")
                (root / "parameter-checks.txt").write_text("delegate" if args.delegate else "direct")
            table = "parameter-delegates.tsv" if args.delegate else "parameters.tsv"
            run_ide(args.idea.resolve(), (args.work or Path(tmp)).resolve(), create, table)
    else:
        for version in args.releases:
            guards(version)
            for name, delegate in [("Parameters", False), ("ParameterEffects", False), ("Parameters", True)]:
                with tempfile.TemporaryDirectory() as directory:
                    exercise(Path(directory), version, name, delegate)
            with tempfile.TemporaryDirectory() as directory:
                binary_compatibility(Path(directory), version)
