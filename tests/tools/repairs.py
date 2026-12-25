"""Verify IDE quick fixes by compiling the resulting unsaved buffers together."""
from collections import defaultdict
from pathlib import Path
import subprocess as sp
import tempfile

from lsp import TRANSACTIONAL, Lsp, apply_edits

EDITOR = Path(__file__).resolve().parents[1] / "idea/editor"
URI = "file:///test/sample/Repairs.java"


def scenario(line):
    """Keep the original line numbers, the error, and any declarations it needs."""
    src = (EDITOR / "Repairs.java").read_text().splitlines()
    extra = {26: {25, 27}, 29: {28}, 36: {35}, 37: {38}}.get(line, set())
    return "\n".join(s if i <= 8 or i == len(src) or i == line or i in extra else ""
                     for i, s in enumerate(src, 1)) + "\n"


def observed():
    result = defaultdict(list)
    for row in (EDITOR / "repairs.tsv").read_text().splitlines():
        _, line, action = row.split("\t")
        result[int(line)].append(action)
    return result


def variants(server, line, src):
    server.open(URI, src)
    try:
        problems = [d for d in server.diagnostics(URI) if d["severity"] == 1]
        assert problems and all(d["range"]["start"]["line"] == line - 1 for d in problems), (line, problems)
        d = problems[0]
        actions = server.call("textDocument/codeAction", {"textDocument":{"uri":URI}, "range":d["range"],
                                                        "context":{"only":["quickfix"], "diagnostics":[d]}})
        for action in actions:
            if "edit" not in action or d not in action.get("diagnostics", []):
                continue
            [change] = action["edit"]["documentChanges"]
            assert change["textDocument"] == {"uri":URI,"version":1}
            yield action["title"], apply_edits(src, change["edits"])
    finally:
        server.close(URI)


def verify():
    cases = observed()
    sources = []
    calls = []
    matched = 0
    with Lsp(options={"release":21}, caps=TRANSACTIONAL) as client:
        client.ready()
        for line in (17,18,19,20,24,26,29,30):
            wanted = cases[line].copy()
            for title, fixed in variants(client, line, scenario(line)):
                if title == "Delete catch for 'IOException'":
                    title = "Delete catch for 'java.io.IOException'"
                assert title in wanted, (line, title, wanted)
                wanted.remove(title)
                matched += 1
                name = f"Fix{line}_{matched}"
                sources.append((name, fixed.replace("class Repairs", "class " + name)))
                if line in (17, 20):
                    invoke = f"new {name}()." + ("read" if line == 17 else "readSize")
                    value = '"test".equals(' + invoke + "(p))" if line == 17 else invoke + "(p) == 4"
                    thrown = "RuntimeException" if title.startswith("Surround") else "java.io.IOException"
                    check = "if (!(e.getCause() instanceof java.io.IOException)) throw e;" if thrown == "RuntimeException" else ""
                    calls.append(f"""
            if (!({value})) throw new AssertionError();
            try {{ {invoke}(missing); throw new AssertionError(); }}
            catch ({thrown} e) {{ {check} }}""")
            assert not wanted, (line, wanted)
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
        for name, code in sources:
            path = Path(work) / (name + ".java")
            path.write_text(code)
            paths.append(path)
        sp.run(["javac","-proc:none","--release","21","-d", work, *paths], check=True, cwd=work)
        sp.run(["java","-cp",work,"sample.Verify"], check=True, cwd=work)
    print(f"Matched {matched} registered compiler fixes. Compiled {len(sources)-1} edits and executed {len(calls)} behavior checks.")


if __name__ == "__main__":
    verify()
