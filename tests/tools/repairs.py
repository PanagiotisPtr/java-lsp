"""Verify IDE quick fixes by compiling the resulting unsaved buffers together."""
from collections import defaultdict
from copy import deepcopy
from pathlib import Path
import re
import subprocess as sp
import tempfile

from lsp import TRANSACTIONAL, Lsp, apply_edits

EDITOR = Path(__file__).resolve().parents[1] / "idea/editor"


def scenario(line):
    """Keep the original line numbers, the error, and any declarations it needs."""
    src = (EDITOR / "Repairs.java").read_text().splitlines()
    extra = {26: {25, 27}, 29: {28}, 36: {35}, 37: {38}, 61: {62}, 73: {72, 74}}.get(line, set())
    if 116 <= line <= 119:
        extra.add(121)
    return "\n".join(s if i <= 8 or s == "}" or i == line or i in extra else ""
                     for i, s in enumerate(src, 1)) + "\n"


def observed():
    result = defaultdict(list)
    for row in (EDITOR / "repairs.tsv").read_text().splitlines():
        _, line, action = row.split("\t")
        result[int(line)].append(action)
    return result


def variants(server, line, src, root):
    uri = (root / "Repairs.java").as_uri()
    server.open(uri, src)
    try:
        problems = [d for d in server.diagnostics(uri) if d["severity"] == 1]
        assert problems and all(d["range"]["start"]["line"] == line - 1 for d in problems), (line, problems)
        d = next((p for p in problems if p['code'] == 'J0100'), problems[0])
        actions = server.call("textDocument/codeAction", {"textDocument":{"uri":uri}, "range":d["range"],
                                                        "context":{"only":["quickfix"], "diagnostics":[d]}})
        for action in actions:
            if "edit" not in action or d not in action.get("diagnostics", []):
                continue
            docs = action["edit"]["documentChanges"]
            if docs[0].get("kind") == "create":
                create, change, *rest = docs
                sibling = "NewApiInterface" if line == 103 else "Widget"
                dest = root / (sibling + ".java")
                assert not dest.exists() and create["uri"] == dest.as_uri()
                assert create["options"] == {"overwrite":False,"ignoreIfExists":False}
                assert change["textDocument"] == {"uri":dest.as_uri(),"version":None}
                if line == 103:
                    [impl] = rest
                    assert impl["textDocument"] == {"uri":uri,"version":1}
                    src = apply_edits(src, impl["edits"])
                else:
                    assert not rest
                yield action["title"], src, (sibling, apply_edits("",change["edits"]))
            else:
                [change] = docs
                assert change["textDocument"] == {"uri":uri,"version":1}
                yield action["title"], apply_edits(src, change["edits"]), None
    finally:
        server.close(uri)


# Keep the raw IDE observations. Check intentionally omitted actions by name.
EXCLUDED = {
    12: ["Import static method 'java.lang.StringTemplate.combine()'",
         "Qualify static call 'java.lang.StringTemplate.combine()'"],
    21: ["Change variable 'value' type to 'int'"],
    32: ["Change 'new ArrayList<>()' to 'new ArrayList<String>()'",
         "Change variable 'names' type to 'ArrayList'",
         # Prefer an import over creating a type that hides java.util.ArrayList.
         *[f"Create {kind} 'ArrayList'" for kind in
           ("class", "record", "inner class", "inner record", "interface", "enum", "type parameter")]],
    41: ["Import static method 'sun.security.ssl.SSLScope.nameOf()'",
         "Qualify static call 'sun.security.ssl.SSLScope.nameOf()'"],
    # The JDK exposes no static lookup(int) returning String or check(String) returning boolean.
    47: ["Import static method...", "Qualify static call..."],
    49: ["Import static method...", "Qualify static call..."],
    51: ["Make 'map()' return 'java.util.List<java.lang.Object>' or ancestor",
         "Cast argument to 'Function<? super String, ?>'"],
    52: ["Create field 'twice' in 'Repairs'"],
    60: [f"Create {kind} 'HELLO'" for kind in ("class", "interface", "enum", "record", "inner class")],
    63: [f"Create {kind} 'Widget'" for kind in ("interface", "enum", "type parameter")],
    66: ["Change variable 'value' type to 'Object'"],
    77: ["<html>Migrate 'name' type to 'Optional&lt;String&gt;'</html>"],
    # An interface cast from List to Stream or Set (or the reverse)
    # compiles but fails on ordinary JDK collections. Offer real conversions.
    92: ["Cast expression to 'java.util.stream.Stream<java.lang.String>'"],
    93: ["Cast expression to 'java.util.List<java.lang.String>'"],
    94: ["Cast expression to 'java.util.Set<java.lang.String>'"],
    # Separate interactive refactorings, not one-step compiler edits.
    103: ["Extract interface", "Extract superclass"],
    105: ["Rename reference"],
    107: ["Remove 2nd parameter from method 'f'"],  # b is still read by the body.
    116: ["Rename reference"],
    117: ["Rename reference"],
    118: ["Rename reference"],
}

EXTRA = {
    79: ["Unwrap using 'orElse(null)'", "Adapt using 'toString()'"],
    80: ["Adapt using 'Arrays.asList()'"],
    82: ["Replace with 'size()'"],
    83: ["Replace with 'length'"],
    84: ["Replace with 'length()'"],
    86: ["Replace with character access"],
    89: ["Adapt using 'toString()'"],
    92: ["Adapt using 'stream()'"],
    94: ["Copy into 'LinkedHashSet'"],
    107: ["Add missing 2nd argument"],
    114: ["Add return value"],
}


def expected(line, observed):
    names = observed.copy()
    for item in EXCLUDED.get(line, []):
        names.remove(item)
    if line == 58:
        # The IDE opens a chooser. LSP lists each validated alternative.
        for prefix in ("Import static method", "Qualify static call"):
            names.remove(prefix + "...")
            names.extend(f"{prefix} 'java.lang.{owner}.max()'" for owner in ("Math","StrictMath","Integer"))
    return [normalize(line,name) for name in names] + EXTRA.get(line, [])


def normalize(line, title):
    if line == 100 and title == "Implement missing methods":
        return "Implement methods"
    if line == 102 and title == "Generate constructor":
        return "Add constructor parameter"
    if line in (107, 108, 109) and title.startswith("Create method"):
        return title.replace(" in Repairs'", "'")
    if line >= 77 and title.startswith(("Change parameter", "Make ")):
        return re.sub(r"\bjava\.(?:lang|util(?:\.stream)?|time|io|nio\.file)\.", "", title).removesuffix(" or ancestor")
    if line == 30:
        return title.replace("'IOException'", "'java.io.IOException'")
    if line == 32 and title == "Import java.util.ArrayList":
        return "Import class"
    if line == 37:
        return title.replace("'Helper'", "'Helper in Repairs'")
    if line in (52, 73) and title.startswith("Create method"):
        return title.partition(" in '")[0]
    if title.startswith("Cast expression") and line in (53, 66):
        return title.replace("'String'", "'java.lang.String'")
    if title.startswith("Make") and line in (53, 54, 56):
        return title.replace("'Object'", "'java.lang.Object'").replace("'String'", "'java.lang.String' or ancestor")
    return title


def behavior(line, name, title):
    obj = f"new {name}()"
    if line in (17, 20):
        invoke = obj + (".read" if line == 17 else ".readSize")
        value = '"test".equals(' + invoke + "(p))" if line == 17 else invoke + "(p) == 4"
        thrown = "RuntimeException" if title.startswith("Surround") else "java.io.IOException"
        check = "if (!(e.getCause() instanceof java.io.IOException)) throw e;" if thrown == "RuntimeException" else ""
        return f"""
            if (!({value})) throw new AssertionError();
            try {{ {invoke}(missing); throw new AssertionError(); }}
            catch ({thrown} e) {{ {check} }}"""
    if title.startswith("Create method") and line not in (9, 39, 73):
        call = {10: f'{name}.process("a")', 11: f'{obj}.instance("a")',
                12: f'{obj}.join(java.util.List.of("abc"))', 13: f"{obj}.test(3)",
                14: f"{obj}.sum(new int[0])", 36: f"{obj}.give(1L)", 37: f"{obj}.caller()",
                40: f"{obj}.multiply(2)", 41: f'{obj}.greet("hey")', 42: f"{obj}.valid(2)",
                43: f"{obj}.r.run()", 44: f'{obj}.handle.apply("hello")', 46: f"{obj}.assignFromCall()",
                47: f"{obj}.names(new int[]{{4}})", 48: f"{obj}.index(new int[1])",
                49: f'{obj}.correct("a")', 50: f"{obj}.lambda()", 51: f"{obj}.map()", 52: f"{obj}.methods()",
                57: f'{obj}.parseInteger("123")', 58: f"{obj}.maxValue(1,2)", 59: f'{obj}.getEnv("PATH")',
                107: f"new {name}.WrongCount().use()", 108: f"new {name}.TooMany().use()",
                109: f"new {name}.WrongOrder().call()"}[line]
        method = title.split("'")[1]
        return f"""
            try {{ {call}; throw new AssertionError(); }}
            catch (UnsupportedOperationException e) {{ assert e.getMessage().equals("{method}"); }}"""
    if line == 101:
        return f'assert new {name}.Child(new java.io.StringReader("x")).read() == 120;'
    if line == 103:
        if title.startswith("Extract"):
            return f'{{ NewApiInterface{name} api = new {name}.NewApi(); assert "ok".equals(api.label()); }}'
        return f'assert "ok".equals(new {name}.NewApi().label());'
    if line == 104:
        return f"{{ var m = new {name}.BadFinal(); m.run(); assert m.id == 2; }}"
    if line == 106:
        static = "not static" not in title
        receiver = f"{name}.InstanceCall" if static else f"new {name}.InstanceCall()"
        return f'assert "ok".equals({receiver}.show());'
    if line == 107:
        return f"assert new {name}.WrongCount().use() == 1;"
    if line == 108:
        return f"assert new {name}.TooMany().use() == {2 if '1st' in title else 1};"
    if line == 109:
        return f"new {name}.WrongOrder().call();"
    if line == 110:
        return f"""
            {{ var c = new {name}.SwitchMissing();
              assert c.code({name}.SwitchMissing.Color.RED) == 1;
              for (var color : {name}.SwitchMissing.Color.values()) if (color.ordinal() != 0) {{
                try {{ c.code(color); throw new AssertionError(); }}
                catch (IllegalStateException expected) {{}}
              }}
            }}"""
    if line == 112:
        return f"new {name}.WrongThrows().run();"
    if 116 <= line <= 118:
        use = {116: f"assert {obj}.access(api) == 0;",
               117: f"{obj}.assign(api); assert api.id == 42;",
               118: f'assert "hello".equals({obj}.call(api, 1));'}[line]
        return f"""{{ var ctor = HiddenApi{name}.class.getDeclaredConstructor();
                       ctor.setAccessible(true); var api = ctor.newInstance(); {use} }}"""
    if line == 119:
        return f"assert {obj}.make() != null;"
    if line == 39:
        return f'''
            try {{ new {name}(); throw new AssertionError(); }}
            catch (ExceptionInInitializerError e) {{ assert e.getCause() instanceof UnsupportedOperationException; }}'''
    if line == 57:
        return f'assert {obj}.parseInteger("123") == 123;'
    if line == 58:
        return f'assert {obj}.maxValue(10, -5) == 10;'
    if line == 59:
        return f'assert java.util.Objects.equals({obj}.getEnv("PATH"), System.getenv("PATH"));'
    if line == 61 and title.startswith("Create"):
        return f'''
            new {name}.Item();
            try {{ {obj}.newItem("item", 1L); throw new AssertionError(); }}
            catch (UnsupportedOperationException e) {{ assert "Item".equals(e.getMessage()); }}'''
    if line == 67 and title.startswith("Add"):
        return f"assert {obj}.required(true) == 1 && {obj}.required(false) == 0;"
    if line == 68 and title.startswith("Add"):
        return f'assert "a".equals({obj}.value(true)) && {obj}.value(false) == null;'
    if line == 70 and title.startswith("Add 'IOException'"):
        return f"assert {obj}.handle(p) == 4 && {obj}.handle(missing) == -1;"
    if line in (23, 36) and "toIntExact" in title:
        method = "narrow" if line == 23 else "give"
        return f"""
            {obj}.{method}(24L);
            try {{ {obj}.{method}(Long.MAX_VALUE); throw new AssertionError(); }}
            catch (ArithmeticException expected) {{}}"""
    if line == 23 and title.startswith("Cast"):
        return f"assert {obj}.narrow(Long.MAX_VALUE) == -1;"
    if line == 22 and title.startswith("Wrap"):
        return f'assert "42".equals({obj}.convert(42));'
    if line == 21:
        return f"assert {obj}.wrongType() == 1;"
    if line == 34 and title.startswith("Replace"):
        return f"assert {obj}.compare(4) && !{obj}.compare(5);"
    if line == 33 and title.startswith("Wrap"):
        return f"""
            {obj}.stringSwitch("10");
            try {{ {obj}.stringSwitch("bad"); throw new AssertionError(); }}
            catch (NumberFormatException expected) {{}}"""
    if line == 16:
        return f"assert {obj}.get(4) == 4;" if title.startswith("Create parameter") else f"assert {obj}.get() == 0;"
    if line == 45:
        return f"assert {obj}.increment(3, 5) == 8;" if title.startswith("Create parameter") else f"assert {obj}.increment(3) == 3;"
    if line == 63:
        return f"{obj}.missingType();"
    if 77 <= line <= 98 and not title.startswith(("Make ", "Change ")):
        checks = {
            77: 'optional("x").orElseThrow().equals("x")',
            78: 'present(32).orElseThrow() == 32',
            79: 'unwrap(java.util.Optional.of("hi")).equals("hi")' if title.startswith("Unwrap")
                else 'unwrap(java.util.Optional.of("hi")).equals("Optional[hi]")',
            80: 'fromArray(new String[]{"a","b"}).equals(java.util.List.of("a","b"))',
            81: 'fromList(java.util.List.of("cat","dog"))[1].equals("dog")',
            82: 'length(java.util.List.of("a","b")) == 2',
            83: 'arrayLength(new String[5]) == 5',
            84: 'textLength("java") == 4',
            85: 'collect(java.util.List.of("x")).equals("x")',
            86: "first(\"hi\") == 'h'",
            87: "truth(Boolean.TRUE)",
            88: "number(Integer.valueOf(3)) == 3",
            89: 'string(java.util.List.of("q")).equals("[q]")',
            90: 'getFloat("1.5") == 1.5',
            91: 'boxed("456") == 456',
            92: 'stream(java.util.List.of("a","b")).count() == 2',
            93: 'collect(java.util.stream.Stream.of("x","y")).equals(java.util.List.of("x","y"))',
            94: 'toSet(java.util.List.of("x","y","x")).stream().toList().equals(java.util.List.of("x","y"))',
            95: 'small(257) == 1',
            96: 'date("2026-01-03").getDayOfMonth() == 3',
            97: 'path("data").equals(p)',
            98: 'file(p).equals(p.toFile())',
        }
        check = f"assert {obj}.{checks[line]};"
        if line == 77 and title.startswith("Wrap"):
            check += f"assert {obj}.optional(null).isEmpty();"
        return check
    return ""


EFFECTS = """import java.util.*;
import java.util.stream.*;
import java.nio.file.*;
class Effects {
    static int i, invocations;
    static List<String> list = new ArrayList<>(Arrays.asList("x", "y"));
    static Map<String, Integer> map = new HashMap<>();
    static String value() { assert i == 1; invocations++; return "changed"; }
    static void set() { list[i++] = value(); }
    static void put() { map["a"] = i++; }
    static int get() { return map["a"]; }
    static char first() { return "text"[i++]; }
    static Path path(String text) { return text; }
    static List<String> array(String[] a) { return a; }
    static List<String> collect(Stream<String> s) { return s; }
    public static void main(String[] args) {
        set();
        assert i == 1 && invocations == 1 && list.equals(Arrays.asList("changed", "y"));
        put();
        assert get() == 1 && i == 2 && first() == 'x' && i == 3;
        assert path("dir").equals(Paths.get("dir"));
        assert array(new String[]{"z","x"}).equals(Arrays.asList("z","x"));
        assert collect(Stream.of("a","b")).equals(Arrays.asList("a","b"));
    }
    %s
}
"""
ENUM_SWITCH = """    enum Color { RED, GREEN }
    static int selections;
    static Color selector() { return selections++ == 0 ? Color.RED : Color.GREEN; }
    static int code() { return switch (selector()) { case RED: yield 1; }; }
    static {
        assert code() == 1;
        try { code(); throw new AssertionError(); }
        catch (IllegalStateException expected) { assert selections == 2; }
    }
"""
SEALED_SWITCH = """    sealed interface Shape permits Circle, Rect {}
    record Circle(int d) implements Shape {}
    record Rect(int side) implements Shape {}
    static int dim(Shape s) { return switch (s) { case Circle c -> c.d(); }; }
    static {
        assert dim(new Circle(7)) == 7;
        try { dim(new Rect(2)); throw new AssertionError(); }
        catch (IllegalStateException expected) {}
    }
"""


def check_release(level):
    switches = ""
    if level >= 14:
        switches = ENUM_SWITCH
    if level >= 21:
        switches = switches.replace("RED: yield", "RED ->") + SEALED_SWITCH
    src = EFFECTS % switches
    edits, seen = [], set()
    with tempfile.TemporaryDirectory() as work, Lsp(options={"release":level}, caps=TRANSACTIONAL) as client:
        client.ready()
        path = Path(work).resolve() / "Effects.java"
        uri = path.as_uri()
        client.open(uri, src)
        for d in client.diagnostics(uri):
            if d["severity"] != 1 or d["range"]["start"]["line"] in seen:
                continue
            seen.add(d["range"]["start"]["line"])
            actions = client.call("textDocument/codeAction", {"textDocument":{"uri":uri}, "range":d["range"],
                                                        "context":{"only":["quickfix"], "diagnostics":[d]}})
            choices = {a["title"]:a["edit"] for a in actions if "edit" in a}
            if level < 9:
                assert "Adapt using 'List.of()'" not in choices
            [edit] = [p for title, p in choices.items()
                      if title.startswith(("Replace with", "Adapt using", "Collect using", "Create missing branch"))
                      and (level < 9 or "Arrays.asList" not in title)]
            [change] = edit["documentChanges"]
            assert change["textDocument"] == {"uri":uri,"version":1}
            edits.extend(change["edits"])
        assert len(seen) == 7 + (level >= 14) + (level >= 21), (level, seen)
        fixed = apply_edits(src, edits)
        assert ("Path.of(" if level >= 11 else "Paths.get(") in fixed.split("public static void main")[0]
        assert ("s.toList()" if level >= 16 else "Collectors.toList()") in fixed
        path.write_text(fixed)
        sp.run(["javac", "-proc:none", "-Xlint:-options", "--release", str(level), "-d", work, path], check=True, cwd=work)
        sp.run(["java", "-ea", "-cp", work, "Effects"], check=True, cwd=work)
        return len(seen)


def verify():
    cases = observed()
    sources, calls, created = [], [], []
    caps = deepcopy(TRANSACTIONAL)
    caps["workspace"]["workspaceEdit"]["resourceOperations"].append("create")
    with tempfile.TemporaryDirectory() as root, Lsp(root=root, options={"release": 21}, caps=caps) as client:
        client.ready()
        for line in sorted(cases.keys() | EXTRA.keys()):
            wanted = expected(line, cases[line])
            for title, fixed, sibling in variants(client, line, scenario(line), Path(root).resolve()):
                title = normalize(line, title)
                assert title in wanted, (line, title, wanted)
                wanted.remove(title)
                name = f"Fix{line}_{len(sources)}"
                if sibling:
                    # Compile both generated top-level alternatives in one batch.
                    old, contents = sibling
                    dest = old + name
                    created.append((dest, contents.replace(old, dest)))
                    fixed = fixed.replace(old, dest)
                fixed = fixed.replace("HiddenApi", "HiddenApi" + name)
                sources.append((name, fixed.replace("class Repairs", "class " + name)))
                check = behavior(line, name, title)
                if check:
                    calls.append(check)
            assert not wanted, (line, wanted)
    matched = sum(map(len, cases.values())) - sum(map(len, EXCLUDED.values()))
    sources.append(("Verify", """package sample;
import java.nio.file.*;
class Verify {
    public static void main(String[] args) throws Exception {
        Path p = Files.writeString(Path.of("data"), "test"), missing = Path.of("missing");
        """ + "".join(calls) + """
    }
}
"""))
    with tempfile.TemporaryDirectory() as work:
        paths = []
        for name, code in sources + created:
            path = Path(work) / (name + ".java")
            path.write_text(code)
            paths.append(path)
        sp.run(["javac","-proc:none","--release","21","-d", work, *paths], check=True, cwd=work)
        sp.run(["java","-ea","-cp",work,"sample.Verify"], check=True, cwd=work)
    print(f"Matched {matched} registered compiler fixes. Compiled {len(sources)-1} edits and executed {len(calls)} behavior checks.")

    levels = (8, 11, 14, 17, 21)
    total = sum(check_release(level) for level in levels)
    print(f"Compiled and ran {total} additional edits for Java {levels}.")


if __name__ == "__main__":
    verify()
