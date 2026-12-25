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
INLINES = ["base = x", "product - 1", "last = next", "twice(int", "widened =", "five ="]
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
]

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
"""


def generate(release):
    with Lsp(options={"release": release}, caps=TRANSACTIONAL) as server:
        server.ready()
        for name, kind, src in GENERATE:
            uri = "file:///probe/" + name + ".java"
            server.open(uri, src)
            args = dict(at(uri, src, name), kind=kind, version=1)
            if kind == "override":
                args["methods"] = ["toString"]
            edit = server.call("javaLsp/generate", args)
            [doc] = edit["documentChanges"]
            changed = apply_edits(src, doc["edits"])
            server.change(uri, changed, 2)
            diagnostics = server.diagnostics(uri)
            assert all(d["severity"] != 1 for d in diagnostics), diagnostics
            assert "setName" not in changed and "getIgnored" not in changed
            yield changed


def compare(release, javac, java):
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        checks, files = [], []
        for i, source in enumerate(cases(release)):
            name = f"Trial{i}"
            path = root / (name + ".java")
            path.write_text(source.replace("class Trial {", f"class {name} {{"), encoding="utf-8")
            files.append(path)
            checks.append(f'System.out.println({name}.run());')
        checks.append(VERIFY)
        helpers = list(generate(release))
        main = root / "Verify.java"
        main.write_text("class Verify {public static void main(String[] args) throws Exception {\n"
                        + "\n".join(checks) + "\n}}\n" + "\n".join(helpers))
        flags = ["--release", str(release)] if release else []
        sp.run([javac, "-proc:none", "-Xlint:-options", *flags, "-d", root, main, *files], check=True)
        results = sp.check_output([java, "-ea", "-cp", root, "Verify"], text=True).splitlines()
        assert len(results) == len(files) and set(results) == {"15:hi:false:64:101:1:long:-10"}, results
        print(f"Java {release or 'native'} passed {len(files) - 1} independent transformations and {len(helpers)} generators")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("release", type=int, nargs="*")
    args = cli.parse_args()
    home = Path(os.environ["JAVA_HOME"]) / "bin" if "JAVA_HOME" in os.environ else None
    for level in args.release or [None]:
        compare(level, home / "javac" if home else "javac", home / "java" if home else "java")

