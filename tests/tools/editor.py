"""Replay IntelliJ's editor observations in an isolated IDE or over Rust LSP stdio."""
import argparse
import collections
import json
import os
import re
from pathlib import Path
import shutil
import subprocess as sp
import tempfile
import zipfile

from idea import BASE, BUILD, SAMPLE, setup
from lsp import Lsp, at, apply_edits, position

EDITOR = BASE / "editor"
EXPECTED = sorted(line for name in ("expected.tsv", "repairs.tsv", "templates.tsv","functions.tsv")
                  for line in (EDITOR/name).read_text().splitlines())


def run_ide(idea, work, fixture=None, table=None, source=SAMPLE, classpath=()):
    data = json.loads((idea / "product-info.json").read_text())
    assert data["buildNumber"] == BUILD and data["productCode"] == "IC"
    jdk = Path(os.environ["JAVA_HOME"]).resolve()
    root = setup(work, jdk, source, classpath)
    if source != SAMPLE:
        files = sorted(p.relative_to(root).as_posix() for p in (root / "src").rglob("*.java"))
        (root / "import-checks.txt").write_text("\n".join(files))
    elif fixture:
        fixture(root)
    else:
        for name in ("Completion.java", "Repairs.java", "Templates.java", "Functions.java"):
            shutil.copy(EDITOR / name, root / "src/sample")
    output = work / "classes"
    output.mkdir()
    jars = ["lib", "lib/modules", "plugins/java/lib", "plugins/java/lib/modules"]
    cp = os.pathsep.join(str(idea / lib / "*") for lib in jars)
    sp.run([jdk / "bin/javac", "-proc:none", "-cp", cp, "-d", output, EDITOR / "EditorProbe.java"], check=True)
    lib = work / "plugins" / "java-lsp-probe" / "lib"
    lib.mkdir(parents=True)
    with zipfile.ZipFile(lib / "probe.jar", "w") as archive:
        archive.write(EDITOR / "plugin.xml", "META-INF/plugin.xml")
        for path in output.rglob("*.class"):
            archive.write(path, path.relative_to(output))
    env = dict(os.environ, JAVA_TOOL_OPTIONS="-Djava.awt.headless=true", IDEA_PROPERTIES=str(work / "custom.properties"),
               XDG_CONFIG_HOME=str(work / "cfg"), XDG_CACHE_HOME=str(work / "cache"), XDG_DATA_HOME=str(work / "data"))
    launch = [idea / "bin/idea.sh"]
    sp.run([*launch, "warmup", f"--project-dir={root}"], check=True, env=env, cwd=work, timeout=300)
    records = work / "observed.tsv"
    sp.run([*launch, "java-lsp-probe", root, records], check=True, env=env, cwd=work, timeout=180)
    observations = sorted(records.read_text().splitlines())
    plugins = (work / "log/idea.log").read_text().rsplit("Loaded bundled plugins: ", 1)[1].splitlines()[0]
    plugins = plugins.replace("), ", ")\n").splitlines()
    assert sorted(plugins) == sorted((EDITOR / "plugins.txt").read_text().splitlines()), "Bundled plugins changed"
    if source != SAMPLE:
        assert len(observations) == len(files)
        print(f"Recorded {len(files)} IntelliJ import lists with {len(plugins)} bundled plugins in {records}")
        return
    expected = sorted((EDITOR / table).read_text().splitlines()) if table else EXPECTED
    assert observations == expected, {"missing": sorted(set(expected)-set(observations)),
                                      "extra": sorted(set(observations)-set(expected))}
    print(f"Confirmed {len(observations)} observations with {len(plugins)} bundled plugins")


def accept(server, code, name, args="", detail=None):
    uri = "file:///probe/Example.java"
    end = code.index("/*caret*/")
    start = end - len(re.search(r"\w+$", code[:end]).group())
    code = code.replace("/*caret*/", "")
    server.open(uri, code)
    items = server.call("textDocument/completion", at(uri, code, end))["items"]
    server.close(uri)
    [row] = [item for item in items if item["label"] == name and (detail is None or item["detail"] == detail)]
    edit = row.get("textEdit", {"range": {"start": position(code, start), "end": position(code, end)},
                                "newText": row.get("insertText", name)})
    insert = edit["newText"]
    assert ("$1" in insert) == bool(args), (code, row)
    edit["newText"] = insert.replace("$1", args).replace("$0", "")
    return apply_edits(code, [*row.get("additionalTextEdits", []), edit])


def nested_insertions(server, work):
    code = """package probe;
class Kit { static class Piece {} }
class Child extends Kit { Object make(){ return new Pie/*0*/; } }
class Other { static class Piece {} Object make(){return new Pie/*1*/;} }
class Hidden { static class Kit {} Object make(){return new Pie/*2*/;} }
class Nested {
    static class Piece {}
    static <Kit> Object typed(){return new Pie/*3*/;}
    static void verify() {
        assert new Child().make().getClass() == Kit.Piece.class;
        assert new Other().make().getClass() == Other.Piece.class;
        assert new Hidden().make().getClass() == Kit.Piece.class;
        assert typed().getClass() == Kit.Piece.class;
        assert new Pie/*4*/.getClass() == Kit.Piece.class;
        { class Piece {} assert new Pie/*5*/.getClass() == Piece.class; }
        assert new Pie/*6*/.getClass() == Other.Piece.class;
        assert new Pie/*7*/.getClass() == Nested.Piece.class;
    }
}
"""
    picks = [("Kit", "Piece"), ("Other", "Piece"), ("Kit", "probe.Kit.Piece"),
             ("Kit", "probe.Kit.Piece"), ("Kit", "Kit.Piece"), (None, "Piece"),
             ("Other", "Other.Piece"), ("Nested", "Piece")]
    for i, (owner, spelling) in enumerate(picks):
        mark = f"Pie/*{i}*/"
        inserted = accept(server, code.replace(mark, "Pie/*caret*/"), "Piece",
                          detail=f"probe.{owner}.Piece" if owner else "probe.Nested.Piece (local)")
        assert inserted == code.replace(mark, spelling + "()"), (i, inserted)
        code = inserted
    path = Path(work) / "Nested.java"
    path.write_text(code)
    return path, len(picks)


def insertion_probes(server):
    samples = [
        ("", "java.util.Collections.<String>emp", "emptyList", "", "tySet().isEmpty()"),
        ("", "java.util.Collections.<String,java.util.List<Long>>emp", "emptyMap", "", ".isEmpty()"),
        ('String s="test";', 's.<Long>sub', 'substring', '1', '.equals("est")'),
        ("", "new StringBui", "StringBuilder", "", ".length()==0"),
        ("", "new ArrayLi", "ArrayList", "", "ving<>(2).isEmpty()"),
        ('String s="test";', 's.sub', 'substring', '1', 'marine.equals("est")'),
        ('String s="test";', 's.sub', 'substring', '', 'marine /* keep */ (1).equals("est")'),
        ('String s="test";', 's.str', 'strip', '', 'anger.equals(s)'),
        ('int[] values={1,2};', 'values.su', 'sum', '', 'mmary==3'),
        ("", "new ArrayLi", "ArrayList", "", ".isEmpty()"),
        ("", "new java.math.BigDec", "BigDecimal", "", '("1").signum()==1'),
        ("", "String.cl", "class", "", '==String.class'),
        ("", "java.util.Map.En", "Entry", "", ".class.isInterface()"),
        ("long[] xs={2,3};", "xs.su", "sum", "", "==5"),
        ('String[] xs={"a","b"};', "xs.toL", "toList", "", '.get(1).equals("b")'),
        ("var xs=java.util.Set.of(2,3);", "xs.re", "reduce", "0,Integer::sum", "==5"),
        ("java.util.Collection<Integer> xs=java.util.List.of(1,2);", "xs.fil", "filter", "x->x>1", ".count()==1"),
        ('var o=java.util.Optional.of("X");', "o.toL", "toList", "", '.get(0).equals("X")'),
        ("int Arrays=0;", "next().su", "sum", "", "==5 && calls==1"),
        ("class Arrays {}", "next().su", "sum", "", "==5 && calls==1"),
        ("", '"ABC".toLo', "toLowerCase(Locale.ROOT)", "", '.equals("abc")'),
        ("class Locale {}", '"ABC".toLo', "toLowerCase(Locale.ROOT)", "", '.equals("abc")'),
        ("int Locale=0;", '"ABC".toLo', "toLowerCase(Locale.ROOT)", "", '.equals("abc")'),
    ]
    with tempfile.TemporaryDirectory() as work:
        paths = []
        for i, (setup, expr, method, args, check) in enumerate(samples):
            code = ("package probe; class Example { static int calls;"
                    "static int[] next(){ calls++; return new int[]{2,3}; }"
                    f"static void verify(){{ {setup} assert {expr}/*caret*/{check}; }} }}")
            result = accept(server, code, method, args)
            path = Path(work) / f"Example{i}.java"
            path.write_text(result.replace("class Example ", f"class Example{i} "))
            paths.append(path)
        code = """package probe;
class Lift {
    static int calls;
    static String run(boolean enabled) {
        if(enabled){String branchValue = Integer.toString(++calls);}
        return branchV/*caret*/;
    }
    static void verify() {
        assert run(false)==null && calls==0;
        assert run(true).equals("1") && calls==1;
    }
}
"""
        lifted = Path(work) / "Lift.java"
        lifted.write_text(accept(server, code, "branchValue"))
        nested, count = nested_insertions(server, work)
        paths.extend([lifted, nested])
        java = Path(work) / "Verify.java"
        calls = "Lift.verify();Nested.verify();" + "".join(f"Example{i}.verify();" for i in range(len(samples)))
        java.write_text("package probe; class Verify { public static void main(String[] args) {" + calls + "}}")
        sp.run(["javac", "-proc:none", "--release", "21", "-d", work, java, *paths], check=True)
        sp.run(["java", "-ea", "-cp", work, "probe.Verify"], check=True)
        # javac rejects both calls, even if a static method would accept
        # the same arguments through a type qualifier.
        java.write_text("class Verify {void f(String[] names) throws Throwable {names.finalize(); }}")
        r = sp.run(["javac", "--release", "21", "-proc:none", "-XDrawDiagnostics", java], capture_output=True, text=True)
        assert r.returncode == 1 and "compiler.err.report.access: finalize(), protected" in r.stderr, r
        java.write_text("""import java.util.List;
class Verify {
    java.util.function.Function<List<String>,List<String>> f(List<String> value) {
        return value::copyOf;
    }
}""")
        r = sp.run(["javac", "--release", "21", "-proc:none", "-XDrawDiagnostics", java], capture_output=True, text=True)
        assert r.returncode == 1 and "compiler.misc.invalid.mref" in r.stderr and "copyOf" in r.stderr, r
    print(f"Compiled and ran {len(samples)+1+count} accepted completions and verified exclusions for finalize and copyOf")


def equivalent(idea):
    """Match the operation and diagnostic location, not the IDE's display text."""
    for phrase, action in [
        ("Find cause", "Find cause"), ("Assert ", "Assert that"), ("Surround ", "Surround with a non-null"),
        ("requireNonNull", "Check for null"), ("!= null ?:", "Return a default"),
        ("null-safe", "Compare strings"), ("with 'equals()", "Use equals()"),
        ("Arrays.equals()", "Compare array elements"), ("isEmpty()", "Use isEmpty()"),
        ("Ignore '.size()'", "Ignore size()"),
    ]:
        if phrase in idea:
            return action
    raise AssertionError("Untracked behavior " + idea)


def variants():
    path = BASE / "src/sample/Checks.java"
    uri = path.as_uri()
    source = path.read_text()
    expected = [line.split("\t")[1:] for line in EXPECTED if line.startswith("fix\t")]
    seen = []
    alternatives = collections.defaultdict(list)
    with Lsp(BASE / "src", {"release": 21}, {"window": {"showDocument": {"support": True}}}) as client:
        client.ready()
        client.open(uri, source)
        warnings = client.diagnostics(uri)
        for code, line, operation in expected:
            warning = next(d for d in warnings if d["range"]["start"]["line"] + 1 == int(line) and d["code"] == code)
            items = client.call("textDocument/codeAction", {"textDocument": {"uri": uri}, "range": warning["range"],
                                                          "context": {"only": ["quickfix"], "diagnostics": [warning]}})
            [choice] = [i for i in items if i["title"].startswith(equivalent(operation)) and warning in i["diagnostics"]]
            if "command" in choice:
                command = choice["command"]
                if command["command"] == "javaLsp.showCause":
                    location = warning["relatedInformation"][0]["location"]
                    assert location["uri"] == uri
                    start = location["range"]["start"]
                    assert start["line"] + 1 == {"10": 9, "21": 20, "29": 24, "41": 40, "54": 53}[line]
                    req = client.send("workspace/executeCommand", command, True)
                    opened = client.read()
                    while opened.get("method") != "window/showDocument":
                        assert "id" not in opened, opened
                        opened = client.read()
                    assert opened["params"]["selection"] == location["range"]
                    assert opened["params"]["uri"] == uri
                    client.result(req)
                else:
                    client.call("workspace/executeCommand", command)
                    assert not any(d["code"] == code for d in client.diagnostics(uri))
                    command["arguments"].append(False)
                    client.call("workspace/executeCommand", command)
                    assert any(d["code"] == code for d in client.diagnostics(uri))
            elif not choice.get("isPreferred"):
                alternatives[equivalent(operation)].extend(choice["edit"]["changes"][uri])
            seen.append(choice["title"])
    assert len(seen) == len(expected) and len(alternatives) == 4, seen
    with tempfile.TemporaryDirectory() as work:
        paths = []
        checks = ["package sample; class Verify { public static void main(String[] args) {"]
        for i, (action, edits) in enumerate(alternatives.items()):
            name, instance = "Checks" + str(i), "c" + str(i)
            result = apply_edits(source, edits).replace("class Checks {", "class " + name + " { int calls;")
            result = result.replace('return empty ?', 'calls++; return empty ?')
            java = Path(work) / (name + ".java")
            java.write_text(result)
            paths.append(java)
            checks.append(f"{name} {instance} = new {name}();")
            if action == "Use equals()":
                checks.append(f'assert {instance}.equal(new String("go"), new String("go"));')
                continue
            c = instance
            checks.append(f'assert {c}.nullable("abc")==3 && {c}.caller("abc")==3 && {c}.chained(false)==9 && {c}.calls==1;')
            for call in ("nullable(null)", "caller(null)", "chained(true)"):
                if action == "Assert that":
                    checks.append(f'try {{{c}.{call}; throw new IllegalStateException();}} catch(AssertionError expected) {{}}')
                else:
                    checks.append(f"assert {c}.{call}==0;")
            checks.append(f"assert {c}.calls==2;")
        main = Path(work) / "Verify.java"
        main.write_text("\n".join(checks) + "\n}}")
        sp.run(["javac", "-proc:none", "-d", work, main, *paths, *(BASE / "src/org").rglob("*.java")], check=True)
        sp.run(["java", "-ea", "-cp", work, "sample.Verify"], check=True)
    print(f"Matched {len(seen)} quick-fix observations and verified guard behavior and navigation")


def type_candidates():
    """Check every fully qualified IDE candidate under javac's Java 21 release rules."""
    candidates = collections.defaultdict(set)
    for line in EXPECTED:
        if line.startswith("type\t"):
            _, key, name = line.split("\t")
            candidates[key].add(name)
    names = sorted({n for group in candidates.values() for n in group if not n.startswith("sample.")})
    with tempfile.TemporaryDirectory() as work:
        path = Path(work) / "Probe.java"
        path.write_text("class Probe {\n" + "".join(f"  {name} field{i};\n" for i, name in enumerate(names)) + "}\n")
        r = sp.run(["javac", "--release", "21", "-proc:none", "-XDrawDiagnostics", path], capture_output=True, text=True)
        invalid = set()
        for line, error in re.findall(r"Probe.java:(\d+):\d+: compiler.err.([\w.]+)", r.stderr):
            assert error in ("package.not.visible", "doesnt.exist", "is.preview", "report.access", "cant.resolve.location"), error
            invalid.add(names[int(line)-2])
        assert r.returncode == bool(invalid) and "java.lang.StringTemplate" in invalid, r
    return candidates, invalid


def smart_completion(server, uri, code):
    """Compare the promoted group with IDEA SMART, then type-check every insertion."""
    expected = {}
    types = collections.defaultdict(set)
    for line in EXPECTED:
        kind, key, value, *_ = line.split("\t")
        if kind == "smart":
            expected[key] = set() if value == "-" else set(value.split(","))
        if kind == "smartType":
            types[key].add(value)
    # javac rejects these IDE candidates, checked separately below. The IDE
    # returns no candidates in a cast operand where two String values fit.
    differences = {
        "smartConstructor": {"ArrayList"},
        "castOperand": {"pickName", "pickOther"},
        "refArray": {"new"},
        "refImplicit": {"new"},
        "ternaryTest": {"pickValid"},
        "typedCall": {"pickName", "pickOther"},
        "equalInt": {"pickCount", "pickLength"},
        "explicitOwn": {"takeOther", "takeString", "takeValue"},
        "explicitSupplier": {"takeString", "takeValue"},
        "bareArray": {"new"},
        "bareComparable": expected["bareComparable"] - {
            "chars", "codePoints", "describeConstable", "getBytes", "getClass", "lines", "toCharArray"},
        "bareChain": expected["bareMapString"],
    }
    marker = re.compile(r"(\w*)/\*~(\w+)\*/")
    choices = {}
    for mark in marker.finditer(code):
        prefix, key = mark.groups()
        rows = server.call("textDocument/completion", at(uri, code, mark.end(1)))["items"]
        assert rows == sorted(rows, key=lambda x: x["sortText"])
        selected = [r for r in rows if r["label"].startswith(prefix) and r["sortText"].startswith("0")]
        labels = {r["label"] for r in selected}
        assert labels == differences.get(key, expected[key]), (key, labels, expected[key])
        assert (key in differences) == (expected[key] != labels)
        if key in types:
            assert {r["detail"] for r in selected} == types[key] - {"com.sun.jmx.remote.internal.ArrayQueue"}
        choices[key] = selected
    assert set(choices) == set(expected)

    with tempfile.TemporaryDirectory() as work:
        paths = []
        # Compile independent versions of the fixture. The column index visits
        # every promoted choice without a Cartesian product of unrelated sites.
        for col in range(max(map(len, choices.values()))):
            imports = {"import java.util.List;"}

            def insert(mark):
                rows = choices[mark[2]]
                row = rows[col % len(rows)]
                for edit in row.get("additionalTextEdits", []):
                    imports.update(line.strip() for line in edit["newText"].splitlines() if line.strip())
                snippet = row.get("insertText", row["label"])
                arg = '""' if mark[2] == "explicitOwn" else "0"
                return snippet.replace("$1", arg).replace("$0", "")

            template = code[code.index("final class SmartValues"):code.index("interface Loader<T>")]
            # The two negative cases deliberately have no applicable method.
            template = template.replace("String::/*~bareFlat*/", "s -> java.util.stream.Stream.empty()")
            template = template.replace("String::/*~bareSplit*/", 's -> s.split(",")')
            body = marker.sub(insert, template).replace("class SmartValues", f"class SmartValues{col}")
            path = Path(work) / f"SmartValues{col}.java"
            path.write_text("package sample;\n" + "\n".join(sorted(imports)) + "\n" + body)
            paths.append(path)
        cmd = ["javac", "-proc:none", "--release", "21", "-d", work]
        sp.run([*cmd, *paths], check=True)
        invalid = Path(work) / "Invalid.java"
        invalid.write_text("""import java.util.List;
class Invalid {
    int count;
    Integer size;
    boolean valid;
    List<String> list = new com.sun.jmx.remote.internal.ArrayQueue<String>(1);
    int left = count ? 1 : 0;
    int right = size ? 1 : 0;
    boolean result = valid == 3;
    void append(List<String> xs) {
        xs.add(count);
        xs.add(size);
    }
}""")
        r = sp.run([*cmd, "-XDrawDiagnostics", invalid], text=True, capture_output=True)
        errors = re.findall(r"Invalid.java:(\d+):\d+: compiler.err.([\w.]+)", r.stderr)
        assert r.returncode and errors == [
            ("6", "package.not.visible"), ("7", "prob.found.req"), ("8", "prob.found.req"),
            ("9", "incomparable.types"), ("11", "cant.apply.symbols"), ("12", "cant.apply.symbols")], r.stderr
        rejected = []
        for key in ["bareChain", "bareComparable"]:
            line = next(line for line in code.splitlines() if f"/*~{key}*/" in line)
            for name in sorted(expected[key] - differences[key]):
                method = line.replace("String::/*~" + key + "*/", "String::" + name)
                rejected.append(f"class Bad{len(rejected)} {{ {method} }}")
        invalid.write_text("import java.util.List;\n" + "\n".join(rejected))
        r = sp.run([*cmd, "-XDrawDiagnostics", invalid], text=True, capture_output=True)
        errors = re.findall(r"Invalid.java:(\d+):\d+: compiler.err.", r.stderr)
        assert r.returncode and list(map(int,errors)) == list(range(2,len(rejected)+2)), r.stderr
    print(f"Matched {len(choices)-len(differences)}/{len(choices)} IDEA SMART sets, "
          f"compiled {sum(map(len, choices.values()))} promoted candidates and verified {6+len(rejected)} rejected alternatives")


def declarations(server, uri, code):
    """Compare declaration presentations and actually compile the inserted bodies."""
    expected = {key: result for kind, key, result, *_ in (line.split("\t") for line in EXPECTED)
                if kind == "declaration"}
    start = code.index("interface Loader<T>")
    source = "package sample;\n" + code[start:code.index("enum Priority")]
    edits = []
    count = matched = 0
    for m in re.finditer(r"(\w+)/\*%(\w+)\*/", source):
        prefix, key = m.groups()
        end = start + m.end(1) - len("package sample;\n")
        rows = server.call("textDocument/completion", at(uri, code, end))["items"]
        assert not any(i["kind"] == 2 for i in rows), (key, rows)
        items = [i for i in rows if i["kind"] == 15 and i["label"].startswith(prefix)]
        actual = "|".join(sorted(i["detail"].split(" throws ")[0] for i in items)) or "-"
        want = expected.pop(key)
        if actual == want:
            matched += 1
        else:
            # One additional implementation after @Override. The IDE display
            # omits a generic bound and a vararg type and picks a different
            # name for Comparable's parameter. Check each difference exactly.
            assert (want, actual) == {
                "annotatedGeneric": ("-", "public Long readValue(String key)"),
                "implementBound": ("U convertValue(U value)", "<U extends Number> U convertValue(U value)"),
                "overrideVarargs": ("protected void printFiles( names)", "protected void printFiles(String... names)"),
                "implementComparison": ("public int compareTo(Compare t)", "public int compareTo(Compare compare)"),
            }[key], (key, want, actual)
        bodies = []
        for item in items:
            text = item["insertText"]
            assert item["insertTextFormat"] == 2 and text.count("$0") == 1
            if key.endswith("Generic"):
                assert "throws java.io.IOException" in text
            bodies.append(text.replace("$0", ""))
        count += len(bodies)
        edits.append({"range": {"start": position(source, m.start()), "end": position(source, m.end())},
                      "newText": "\n    ".join(bodies)})
    assert not expected, expected
    program = apply_edits(source, edits) + """
class Verify {
    public static void main(String[] args) throws Exception {
        assert new Extend() { public int computeTotal(int a, int b) {return a+b;} }.storeValue("value").equals("value");
        new OverrideDefault() { public Long readValue(String s) {return 1L;} }.resetCache();
        assert new Getters().getSize() == 0;
        assert !new Flag().isStarted();
        new Setters().setTitle("test");
        Connection c = new Connection();
        c.send(1); c.send("two");
        new Batch().printFiles("a", "b");
        try { new RunnableTask() {}.run(); throw new AssertionError(); }
        catch (UnsupportedOperationException ok) { assert ok.getMessage().equals("run"); }
    }
}
"""
    with tempfile.TemporaryDirectory() as work:
        path = Path(work) / "Verify.java"
        path.write_text(program)
        sp.run(["javac", "-proc:none", "--release", "21", "-d", work, path], check=True)
        sp.run(["java", "-ea", "-cp", work, "sample.Verify"], check=True)
    print(f"Matched {matched} of {len(edits)} declaration presentations, compiled {count} completions and ran checks")


# IntelliJ also offers members that cannot follow the supplied type
# arguments. Check every exclusion against javac, including the SMART cases.
WITNESS_FILTERS = {
    "explicitEmpty": {"emptyMap", "emptyNavigableMap", "emptySortedMap"},
    "explicitPair": {"emptyEnumeration", "emptyIterator", "emptyList", "emptyListIterator",
                     "emptyNavigableSet", "emptySet", "emptySortedSet"},
    "explicitSelf": {"matchCount", "matchName"},
    "explicitRef": {"singletonMap"},
    "explicitSelfRef": {"matchCount", "matchAny"},
}


def witness_checks():
    preamble = """import java.util.*;
import java.util.function.*;
class Invalid {
    String matchName, takeField;
    static <T> T matchAny(T t) {return t;}
    <T extends Number> T matchCount(T t) {return t;}
    <T extends Number> T takeNumeric() {return null;}
"""
    cases = [f"Object e{i} = Collections.<String>{n}();" for i,n in enumerate(sorted(WITNESS_FILTERS["explicitEmpty"]))]
    cases += [f"Object p{i} = Collections.<String,List<Integer>>{n}();" for i,n in enumerate(sorted(WITNESS_FILTERS["explicitPair"]))]
    cases += ['Object x = this.<String>matchCount("");',
              'BiFunction<String,Integer,Map<String,Integer>> y = Collections::<String>singletonMap;',
              'Function<String,String> a = this::<String>matchAny;',
              'Function<String,String> b = this::<String>matchCount;',
              'Supplier<String> c = this::<String>takeNumeric;']
    with tempfile.TemporaryDirectory() as work:
        path = Path(work) / "Invalid.java"
        for lines in (cases, ["String x = this.<String>matchName;", "String y = this.<String>takeField;"]):
            path.write_text(preamble + "\n".join(lines) + "\n}\n")
            r = sp.run(["javac", "--release", "21", "-proc:none", "-XDrawDiagnostics", path],
                       capture_output=True, text=True)
            errors = re.findall(r"Invalid.java:(\d+):\d+: compiler.err.", r.stderr)
            start = preamble.count("\n") + 1
            assert r.returncode and list(map(int, errors)) == list(range(start, start+len(lines))), r.stderr
    print(f"Verified {len(cases)+2} rejected witness candidates")


def compare():
    types, illegal = type_candidates()
    counts = collections.Counter()
    code = (EDITOR / "Completion.java").read_text()
    marks = {m[2]: (m[1], m.end(1)) for m in re.finditer(r"(\w+)/\*\?(\w+)\*/", code)}
    assert sorted(marks) == sorted(row.split("\t")[1] for row in EXPECTED if row.startswith("completion\t"))
    uri = "file:///sample/Completion.java"
    with Lsp(options={"release": 21, "trusted": False},
             caps={"textDocument": {"completion": {"completionItem": {"snippetSupport": True}}}}) as server:
        server.ready()
        server.open(uri, code)
        for row in EXPECTED:
            kind, key, result, *_ = row.split("\t")
            if kind == "completion":
                prefix, end = marks[key]
                items = server.call("textDocument/completion", at(uri, code, end))["items"]
                # Live and postfix templates have their own applicability oracle.
                actual = sorted({item["label"] for item in items
                                 if item["kind"] != 15 and item["label"].startswith(prefix)})
                want = result.split(",") if result else []
                if key in types:
                    details = {i["detail"] for i in items if i["kind"] in (7, 8, 13) and i["label"].startswith(prefix)}
                    available = types[key] - illegal
                    assert details == available, (key, details ^ available)
                    counts["visible types"] += len(details)
                    counts["excluded types"] += len(types[key] & illegal)
                if key in WITNESS_FILTERS:
                    for label in WITNESS_FILTERS[key]:
                        want.remove(label)
                if key == "arrayFind":
                    want.remove("finalize")
                elif key == "collectionRef":
                    want.remove("copyOf")
                elif key == "patternType":
                    want = sorted({name.split(".")[-1] for name in available})
                assert actual == want, (key, actual, want)
                if key in WITNESS_FILTERS or key in ("patternType", "arrayFind", "collectionRef"):
                    counts["javac-filtered completion"] += 1
                    continue
            elif kind == "conflict":
                p = dict(at(uri, code, "renameTarget"), newName=key)
                message = server.result(server.send("textDocument/rename", p, True), errors=True)
                assert ("error" in message) == (result == "true"), (key, message)
            else:
                continue
            counts[kind] += 1
        declarations(server,uri,code)
        smart_completion(server,uri,code)
        insertion_probes(server)
        witness_checks()
    print("IntelliJ comparison", dict(counts))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--idea", type=Path)
    cli.add_argument("--work", type=Path)
    args = cli.parse_args()
    if args.idea:
        with tempfile.TemporaryDirectory() as tmp:
            if args.work:
                args.work.mkdir()
            run_ide(args.idea.resolve(), (args.work or Path(tmp)).resolve())
    else:
        import repairs
        compare()
        variants()
        repairs.verify()

