"""Java 25 module imports and compact programs, checked with javac and java."""
from pathlib import Path
import os
import subprocess as sp
import tempfile
from urllib.parse import unquote, urlparse
from zipfile import ZipFile

from lsp import Lsp, at, apply_edits, position

HOME = Path(os.environ["JAVA_HOME"]) / "bin"
OPTIONS = {"release": 25, "trusted": False, "offline": True}


def run(tool, *args, cwd, fails=False):
    p = sp.run([HOME / tool, *args], cwd=cwd, capture_output=True, text=True)
    assert bool(p.returncode) == fails, (tool, args, p.stdout, p.stderr)
    return p.stderr if fails else p.stdout.strip()


def errors(client, uri):
    return [d["message"] for d in client.diagnostics(uri) if d["severity"] == 1]


def target(client, uri, text, word):
    d = client.call("textDocument/definition", at(uri, text, word))
    if isinstance(d, list):
        d, = d
    assert d, (word, text)
    path = Path(unquote(urlparse(d["uri"]).path))
    if "sources-v1" in path.parts:
        assert path.stat().st_mode & 0o222 == 0, path
    return path, d["range"]


def complete(client, uri, text, word):
    result = client.call("textDocument/completion", at(uri, text, text.index(word) + len(word)))
    return {i.get("detail"): i for i in result["items"]}


def optimize(client, uri, text):
    params = {"textDocument": {"uri": uri}, "range": {"start": position(text, 0), "end": position(text, len(text))},
              "context": {"diagnostics": [], "only": ["source.organizeImports"]}}
    actions = client.call("textDocument/codeAction", params)
    edits = [e for a in actions if a["kind"] == "source.organizeImports" for e in a["edit"]["changes"][uri]]
    return apply_edits(text, edits) if edits else text


MODEL = "shop.model/module-info.java"
API = "shop.api/module-info.java"
APP = "shop.app/module-info.java"
MAIN = "shop.app/demo/Main.java"
SOURCES = {
    MODEL: "module shop.model { exports model to shop.api, shop.app; }",
    "shop.model/model/User.java": "package model; public record User(String name) {}",
    API: "module shop.api { requires transitive shop.model; exports api; }",
    "shop.api/api/Group.java": """package api;
public class Group {
    public static model.User lead(int id) { return new model.User("ID#" + id); }
    public static model.User lead(String name) { return new model.User(name); }
}""",
    APP: "module shop.app { requires shop.api; requires java.sql; }",
    MAIN: """package demo;
import module shop.api;
import module java.sql;
public class Main {
    void main() {
        Logger logger = Logger.getLogger("test");
        User user = Group.lead("Ada");
        IO.println(user.name());
    }
}""",
}


def save(folder, files):
    for name, code in files.items():
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(code)


def modular(tmp, jars):
    folder = tmp / ("binary" if jars else "source")
    files = {path: text for path, text in SOURCES.items() if not jars or path.startswith("shop.app/")}
    save(folder, files)
    classes = tmp / "classes"
    libs = folder / "libs"
    if jars:
        libs.mkdir()
        for module in ("shop.api", "shop.model"):
            run("jar", "--create", "--file", libs / f"{module}.jar", "-C", classes / module, ".", cwd=folder)
            with ZipFile(libs / f"{module}-sources.jar", "w") as archive:
                for path, text in SOURCES.items():
                    if path.startswith(module + "/"):
                        archive.writestr(path.split("/", 1)[1], text)
    output = (tmp / "bin") if jars else classes

    run("javac", "-proc:none", "--release", "25", "-d", output,
        "--module-path", libs, "--module-source-path", ".", *files, cwd=folder)
    assert run("java", "-p", os.pathsep.join(map(str, (output, libs))),
               "-m", "shop.app/demo.Main", cwd=folder) == "Ada"
    uri, code = (folder / MAIN).as_uri(), files[MAIN]
    with Lsp(folder, OPTIONS, cache=tmp / "cache") as client:
        client.ready()
        client.open(uri, code)
        for path, text in files.items():
            if path != MAIN:
                client.open((folder / path).as_uri(), text)
        for path in files:
            problems = errors(client, (folder / path).as_uri())
            assert not problems, (path, problems)
        for name, expected in (("Group", "api.Group"), ("User", "model.User"),
                               ("Logger", "java.util.logging.Logger")):
            item = complete(client, uri, code, name)[expected]
            assert not item.get("additionalTextEdits"), item
            path, _ = target(client, uri, code, name)
            assert path.name == name + ".java", (name, path)
        path, span = target(client, uri, code, "lead")
        assert path.read_text() == SOURCES["shop.api/api/Group.java"] and span["start"]["line"] == 3, (path, span)
        assert complete(client, uri, code, "shop.a")["module shop.api"]["label"] == "api"
        options = complete(client, (folder / APP).as_uri(), files[APP], "requires shop.a")
        assert "module shop.app" not in options and options["module shop.api"]["label"] == "api"
        if not jars:
            options = complete(client, (folder / API).as_uri(), files[API], "shop.m")
            assert options["module shop.model"]["label"] == "model"
        path, span = target(client, uri, code, "shop.api")
        assert path.name == "module-info.java" and path.read_text() == SOURCES[API], path
        assert span["start"] == position(SOURCES[API], SOURCES[API].index("shop.api"))
        assert target(client,(folder/APP).as_uri(),files[APP],"shop.api")[0]==path
        if not jars:
            refs = client.call("textDocument/references", {**at(uri,code,"shop.api"), "context":{"includeDeclaration": True}})
            assert {r["uri"] for r in refs} == {(folder/name).as_uri() for name in (MAIN, API, MODEL, APP)}, refs
        jdk, _ = target(client, uri, code, "java.sql")
        assert jdk.name == "module-info.java" and "module java.sql {" in jdk.read_text(), jdk
        assert "Module outline" not in jdk.read_text()
        cases = [(APP, "requires shop.api;"), (APP, "requires java.sql;")]
        if not jars:
            cases += [(MODEL, ", shop.app"), (API, "transitive ")]
        for n, (path, pattern) in enumerate(cases):
            new = files[path].replace(pattern, "")
            # Compile the negative on disk separately. The live server sees only unsaved changes.
            shadow = tmp / "negative"
            save(shadow, {**files, path: new})
            run("javac", "-proc:none", "-d", tmp / f"bad{n}", "--module-path", libs,
                "--module-source-path", ".", *files, cwd=shadow, fails=True)
            desc = (folder / path).as_uri()
            client.change(desc, new, n * 2 + 2)
            assert errors(client, uri), (path, new)
            blocked = "User" if path != APP else "Logger" if "java.sql" in pattern else "Group"
            assert not client.call("textDocument/definition", at(uri, code, blocked)), (new, blocked)
            client.change(desc, files[path], n * 2 + 3)
            assert not errors(client, uri), (path, errors(client, uri))
            assert target(client, uri, code, blocked)[0].name == blocked + ".java"
    print("modular JARs" if jars else "live modules", len(cases), "visibility changes and restorations, executed Ada")


COMPACT = """import module java.base;
import module java.xml;
import java.sql.*;
import java.util.ArrayList;
import module java.logging;

record Ticket(String label) {}
int number = 1;
List<Ticket> tickets = List.of(new Ticket("🎟"));
String describe(Ticket item) {
    return item.label() + number + ":" + Date.valueOf(LocalDate.of(2026, 1, 2));
}
void main() {
    Logger logger = Logger.getLogger("test");
    IO.println(describe(this.tickets.getFirst()));
}
"""


def compact(tmp):
    folder = tmp / "compact"
    folder.mkdir()
    uri = (folder / "Example.java").as_uri()

    def execute(text):
        save(folder, {"Example.java": text})
        run("javac", "-proc:none", "Example.java", cwd=folder)
        assert run("java", "Example", cwd=folder) == "🎟1:2026-01-02"

    execute(COMPACT)
    with Lsp(options=OPTIONS, cache=tmp / "cache") as client:
        client.ready()
        client.open(uri, COMPACT)
        assert not errors(client, uri), errors(client, uri)
        code = optimize(client, uri, COMPACT)
        assert code.startswith("import java.sql.Date;\n\nimport module java.logging;\n\nrecord"), code
        client.change(uri, code, 2)
        assert not errors(client, uri), errors(client, uri)
        assert optimize(client, uri, code) == code
        for word, owner in (("List.of", "java.util.List"), ("Date.valueOf", "java.sql.Date"),
                            ("LocalDate.of", "java.time.LocalDate"), ("Logger logger", "java.util.logging.Logger")):
            short = word.split(".")[0].split()[0]
            target_path, _ = target(client, uri, code, word)
            assert target_path.name == short + ".java", target_path
            hover = client.call("textDocument/hover", at(uri, code, word))
            assert hover["contents"]["value"].startswith(owner), hover
            item = complete(client, uri, code, short)[owner]
            assert not item.get("additionalTextEdits"), item
        execute(code)
        for version, (name, new_name, count) in enumerate((
            ("number", "serial", 2), ("describe", "formatTicket", 2),
            ("Ticket", "Pass", 4), ("label", "title", 2), ("tickets", "passes", 2)
        ), 3):
            site = at(uri, code, name)
            refs = client.call("textDocument/references", {**site, "context":{"includeDeclaration": True}})
            assert len(refs) == count, (name, refs)
            change = client.call("textDocument/rename", {**site, "newName": new_name})
            assert len(change["changes"][uri]) == count, change
            code = apply_edits(code, change["changes"][uri])
            client.change(uri, code, version)
            assert not errors(client, uri), (code, errors(client, uri))
        execute(code)
        client.change(uri, COMPACT, 8)
        assert not errors(client, uri)
    print("compact source, imports, five member/type renames and undo, three executions")


def programs(tmp):
    folder = tmp / "ordinary"
    folder.mkdir()
    uri = (folder / "Test.java").as_uri()
    cases = [
        ("import module java.base; class Test { List<String> s = List.of(); }", None),
        ("import module java.sql; class Test { Logger log; Driver d; }", None),
        ("import module java.sql; class Test { List<Integer> data; }", "List"),
        ("import module java.base; import module java.sql; class Test { Date d; }", "Date"),
        ("import module java.base; import module java.sql; import java.util.*; class Test { Date d; }", None),
        ("import module java.base; import java.sql.*; class Test { Date d; }", None),
        ("import module java.se; class Test {}", "java.se"),
        ("import module unknown; class Test {}", "unknown"),
        ("import module java.base; class Test { Entry e; }", "Entry"),
        ("import module java.base; class Test { Map.Entry<String,String> e; }", None),
        ("import module java.base; class Test { Unsafe u; }", "Unsafe"),
        ("import module java.base; class Test { /** {@link BigInteger} */ int i; }", None),
    ]
    with Lsp(options=OPTIONS, cache=tmp / "cache") as client:
        client.ready()
        for version, (text, expected) in enumerate(cases, 1):
            save(folder, {"Test.java": text})
            run("javac", "-proc:none", "Test.java", cwd=folder, fails=bool(expected))
            if version == 1:
                client.open(uri, text)
            else:
                client.change(uri, text, version)
            problems = errors(client, uri)
            assert (any(expected in msg for msg in problems) if expected else not problems), (text, problems)
            if "Date" in text:
                dest = client.call("textDocument/definition", at(uri, text, "Date"))
                if expected:
                    assert not dest, dest
                else:
                    owner = "java.util.Date" if "java.util.*" in text else "java.sql.Date"
                    hover = client.call("textDocument/hover", at(uri, text, "Date"))
                    assert hover["contents"]["value"].startswith(owner), hover
            if "BigInteger" in text:
                assert optimize(client, uri, text) == text
                assert target(client, uri, text, "BigInteger")[0].name == "BigInteger.java"
    with Lsp(options={**OPTIONS, "release": 21}, cache=tmp / "cache") as client:
        client.ready()
        for version, text in enumerate([cases[0][0], "void main() { IO.println(42); }"], 1):
            save(folder, {"Test.java": text})
            run("javac", "-proc:none", "--release", "21", "Test.java", cwd=folder, fails=True)
            if version == 1:
                client.open(uri, text)
            else:
                client.change(uri, text, version)
            assert errors(client, uri), text
    print(len(cases), "module import programs, two pre-25 release guards")


def main():
    with tempfile.TemporaryDirectory() as work:
        tmp = Path(work).resolve()
        compact(tmp)
        programs(tmp)
        modular(tmp, False)
        modular(tmp, True)


if __name__ == "__main__":
    main()
