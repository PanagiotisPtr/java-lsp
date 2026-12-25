"""Verify IDE quick fixes by compiling the resulting unsaved buffers together."""
from collections import defaultdict
from copy import deepcopy
from pathlib import Path
import subprocess as sp
import tempfile

from lsp import TRANSACTIONAL, Lsp, apply_edits

EDITOR = Path(__file__).resolve().parents[1] / "idea/editor"


def scenario(line):
    """Keep the original line numbers, the error, and any declarations it needs."""
    src = (EDITOR / "Repairs.java").read_text().splitlines()
    extra = {26: {25, 27}, 29: {28}, 36: {35}, 37: {38}, 61: {62}, 73: {72, 74}}.get(line, set())
    return "\n".join(s if i <= 8 or i == len(src) or i == line or i in extra else ""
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
                create, change = docs
                dest = root / "Widget.java"
                assert not dest.exists() and create["uri"] == dest.as_uri()
                assert create["options"] == {"overwrite":False,"ignoreIfExists":False}
                assert change["textDocument"] == {"uri":dest.as_uri(),"version":None}
                yield action["title"], src, apply_edits("",change["edits"])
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
    return names


def normalize(line, title):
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
                57: f'{obj}.parseInteger("123")', 58: f"{obj}.maxValue(1,2)", 59: f'{obj}.getEnv("PATH")'}[line]
        method = title.split("'")[1]
        return f"""
            try {{ {call}; throw new AssertionError(); }}
            catch (UnsupportedOperationException e) {{ assert e.getMessage().equals("{method}"); }}"""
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
    return ""


def verify():
    cases = observed()
    sources, calls, created = [], [], []
    caps = deepcopy(TRANSACTIONAL)
    caps["workspace"]["workspaceEdit"]["resourceOperations"].append("create")
    with tempfile.TemporaryDirectory() as root, Lsp(root=root, options={"release": 21}, caps=caps) as client:
        client.ready()
        for line in sorted(cases):
            wanted = expected(line, cases[line])
            for title, fixed, sibling in variants(client, line, scenario(line), Path(root).resolve()):
                title = normalize(line, title)
                assert title in wanted, (line, title, wanted)
                wanted.remove(title)
                name = f"Fix{line}_{len(sources)}"
                if sibling:
                    # Compile both generated top-level alternatives in one batch.
                    dest = "Widget" + name
                    created.append((dest, sibling.replace("Widget", dest)))
                    fixed = fixed.replace("Widget", dest)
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


if __name__ == "__main__":
    verify()
