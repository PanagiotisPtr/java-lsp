"""Verify live Kotlin annotations in Java and execute both sides of each rename."""
from pathlib import Path
import argparse
import os
import subprocess as sp
from tempfile import TemporaryDirectory

from fixtures import KOTLIN, get_cp
from mixed import compile_source
from lsp import Lsp, TRANSACTIONAL, Buffers, at

API = "file:///test/api/Labels.kt"
USE = "file:///test/client/Use.java"
SOURCES = {
    API: """package api
enum class Level { LOW, HIGH }
annotation class Label(val value: String, val size: Int = 3, val level: Level = Level.LOW)
annotation class Marker
@Label(value = "test", size = 8)
class Sample
""",
    USE: """package client;
import api.*;
@Marker
@Label("main")
public class Use {
    @Label(value = "field", size = 5, level = Level.HIGH)
    public int n;

    static String show(Label t) { return t.value() + t.size() + t.level().name(); }
    public static void main(String[] args) throws Exception {
        System.out.println(show(Use.class.getAnnotation(Label.class)));
        System.out.println(show(Use.class.getField("n").getAnnotation(Label.class)));
        System.out.println(show(Sample.class.getAnnotation(Label.class)));
    }
}"""
}


def run(version, sources, libs):
    with TemporaryDirectory() as work:
        root = Path(work)
        kt, java = root / "Labels.kt", root / "Use.java"
        kt.write_text(sources[API])
        java.write_text(sources[USE])
        compile_source("kotlin", version, root, kt)
        cp = os.pathsep.join([str(root), *libs])
        sp.run(["javac", "-proc:none", "-cp", cp, "-d", root, java], check=True)
        result = sp.check_output(["java", "-cp", cp, "client.Use"], text=True).splitlines()
        assert result == ["main3LOW", "field5HIGH", "test8LOW"], result


def check(version, compile_edits):
    libs = [s for s in get_cp("kotlin-" + version).split(os.pathsep)
            if Path(s).name.startswith("kotlin-stdlib-")]
    with Lsp(options={"classpath": libs, "kotlinVersion": version}, caps=TRANSACTIONAL) as client:
        client.ready()
        buffers = Buffers(client, SOURCES)
        for step in range(3):
            for uri in buffers.docs:
                issues = client.diagnostics(uri)
                assert not issues, (version, step, uri, issues)
            if compile_edits:
                run(version, buffers.docs, libs)
            if step == 2:
                break
            key, new = [("size", "width"), ("value", "name")][step]
            code = buffers.docs[USE]
            for needle in [key + " =", key + "()"]:
                p = at(USE, code, needle)
                result = client.call("textDocument/definition", p)
                assert result["uri"] == API and result["range"]["start"] == at(
                    API, buffers.docs[API], key + ":")["position"], (version, result)
            buffers.refactor("textDocument/rename", USE, key + " =", newName=new)
        assert '@Label(name = "main")' in buffers.docs[USE]
        assert 'name = "test", width = 8' in buffers.docs[API]
        print(version, "verified annotation defaults, enum, named arguments and two renames", flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--versions", nargs="*", default=KOTLIN)
    cli.add_argument("--compile", action="store_true")
    args = cli.parse_args()
    for version in args.versions:
        check(version, args.compile)

