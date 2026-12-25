"""Multifile Kotlin APIs and common/JVM declaration pairs, compiled before and after refactoring."""
from pathlib import Path
import argparse
import os
import subprocess as sp
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from fixtures import KOTLIN, get_cp
from mixed import compile_source
from lsp import Lsp, TRANSACTIONAL, Buffers, at

FIRST, SECOND, COMMON, CLIENT, USE = [
    "file:///test/" + name for name in ("First.kt", "Second.kt", "Common.kt", "Client.kt", "Use.java")]
HEADER = '@file:kotlin.jvm.JvmName("Tools")\n@file:kotlin.jvm.JvmMultifileClass\npackage lib\n'
API = {
    FIRST: HEADER + """fun one(s: String) = s.length
fun Int.triple(): Int = this*3
""",
    SECOND: HEADER.replace("kotlin.jvm.", "") + """fun two(x: Int): Int = x*2
actual fun title(n: Int): String = "number $n"
actual class Title actual constructor(val n: Int)
""",
    COMMON: """package lib
expect fun title(n: Int): String
expect class Title(n: Int)
"""
}
USERS = {
    CLIENT: """package example
import lib.*
fun test() = one("a") + two(3) + 4.triple() + title(Title(3).n).length
""",
    USE: """package example;
import lib.*;
public class Use {
    public static void main(String[] args) {
        int n = Tools.one("test") + Tools.two(10) + Tools.triple(3);
        System.out.println(Tools.title(new Title(n).getN()) + "/" + ClientKt.test());
    }
}"""
}
RENAMES = [("one", "lengthOf", FIRST), ("two", "twice", SECOND), ("title", "format", SECOND),
           ("Title", "Card", SECOND), ("triple", "thrice", FIRST)]


def check_uses(client, docs, changed, binary):
    for uri, text in docs.items():
        issues = client.diagnostics(uri)
        assert not issues, (uri, issues)
        if uri not in USERS:
            continue
        for before, after, src in RENAMES:
            name = after if changed else before
            p = at(uri, text, name + "(")
            info = client.call("javaLsp/resolve", p)
            assert info and info["name"] in (name, "<init>"), (uri, name, info)
            assert not info.get("issue") and info.get("precise", True), (uri, info)
            if not binary:
                dest = client.call("textDocument/definition", p)
                needle = name + (" " if name[0].isupper() else "(")
                expected = at(src, docs[src], needle)["position"]
                assert dest["uri"] == src and dest["range"]["start"] == expected, (name, dest)


def compile_check(version, docs, libs, changed):
    with TemporaryDirectory() as work:
        root = Path(work)
        api, caller = root / "api", root / "users"
        api.mkdir()
        caller.mkdir()
        paths = {uri: root / Path(uri).name for uri in docs}
        for uri, path in paths.items():
            path.write_text(docs[uri])
        compile_source("kotlin", version, api, ["-Xmulti-platform", f"-Xcommon-sources={paths[COMMON]}",
                                               *[paths[uri] for uri in API]])
        jar = root / "lib.jar"
        with ZipFile(jar, "w") as archive:
            for path in api.rglob("*"):
                if path.is_file():
                    archive.write(path, path.relative_to(api))
        compile_source("kotlin", version, caller, paths[CLIENT], str(jar))
        cp = os.pathsep.join([str(caller), str(jar), *libs])
        sp.run(["javac", "-proc:none", "-cp", cp, "-d", caller, paths[USE]], check=True)
        result = sp.check_output(["java", "-cp", cp, "example.Use"], text=True).strip()
        assert result == "number 33/27", result
        with Lsp(options={"classpath": [str(jar), *libs], "kotlinVersion": version}) as l:
            l.ready()
            users = Buffers(l, {uri: docs[uri] for uri in USERS})
            check_uses(l, users.docs, changed, True)


def check(version, compile_edits):
    libs = [s for s in get_cp("kotlin-" + version).split(os.pathsep)
            if Path(s).name.startswith("kotlin-stdlib-")]
    with Lsp(options={"classpath": libs, "kotlinVersion": version}, caps=TRANSACTIONAL) as client:
        client.ready()
        buffers = Buffers(client, {**API, **USERS})
        for changed in (False, True):
            if changed:
                for old, new, _ in RENAMES:
                    buffers.refactor("textDocument/rename", USE, old + "(", newName=new)
            check_uses(client, buffers.docs, changed, False)
            if compile_edits:
                compile_check(version, buffers.docs, libs, changed)
        print(version, "verified multifile and expect/actual bindings and five renames", flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--versions", nargs="*", default=KOTLIN)
    cli.add_argument("--compile", action="store_true")
    args = cli.parse_args()
    for version in args.versions:
        check(version, args.compile)
