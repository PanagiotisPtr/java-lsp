"""Replay actual IDEA Extract Parameter operations and execute each resulting Java program."""
import argparse
from pathlib import Path
import re
import shutil
import tempfile

from editor import EDITOR, run_ide
from idea import run_variants
from lsp import TRANSACTIONAL, Lsp, apply_edits, position


def selection(uri, source, value, name, start=0, version=1):
    i = source.index(value, start)
    return dict(textDocument={"uri": uri}, version=version, kind="parameter", name=name,
                range={"start": position(source, i), "end": position(source, i + len(value))})


def exercise(work, release, class_name):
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
            result = client.result(client.send("javaLsp/extract", params, True), errors=True)
            assert "result" in result, (method, result)
            [doc] = result["result"]["documentChanges"]
            assert doc["textDocument"] == {"uri": uri, "version": version}
            return apply_edits(text, doc["edits"])

        programs.extend(transform(source, spec, 1) for spec in re.finditer(pattern, source))
        combined = source
        for index in range(len(programs) - 1):
            spec = list(re.finditer(pattern, combined))[index]
            combined = transform(combined, spec, index + 1)
            client.change(uri, combined, index + 2)
        programs.append(combined)
        stale = selection(uri, combined, value="return", name="stale")
        result = client.result(client.send("javaLsp/extract", stale, True), errors=True)
        assert "version" in result["error"]["message"], result
        assert not [d for d in client.diagnostics(uri) if d["severity"] == 1], client.diagnostics(uri)
        if class_name == "Parameters":
            expected = (EDITOR / "parameters.tsv").read_text().splitlines()
            assert len(expected) == len(programs) - 1
            for row in expected:
                method, args, body = row.split("\t")
                assert f"{method}{args} {body}" in re.sub(r"\s+", " ", combined), (row, combined)
        else:
            assert "@see #wide(long, long)" in combined
    run_variants(work, release, class_name, class_name, programs)
    print(f"Java {release} {class_name} passed the original, {len(programs)-2} individual edits and their combination")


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
    print(f"Java {release} refused {len(GUARDS)} unsafe or unsupported extractions")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--idea", type=Path)
    parser.add_argument("--work", type=Path)
    parser.add_argument("releases", type=int, nargs="*", default=[8, 11, 17, 21])
    args = parser.parse_args()
    if args.idea:
        with tempfile.TemporaryDirectory() as tmp:
            def create(root):
                shutil.copy(EDITOR / "Parameters.java", root / "src/sample")
                (root / "parameter-checks.txt").touch()
            run_ide(args.idea.resolve(), (args.work or Path(tmp)).resolve(), create, "parameters.tsv")
    else:
        for version in args.releases:
            guards(version)
            for name in ("Parameters", "ParameterEffects"):
                with tempfile.TemporaryDirectory() as directory:
                    exercise(Path(directory), version, name)
