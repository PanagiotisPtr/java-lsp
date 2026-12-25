"""Check Kotlin grammar, stable language levels and cross-language JVM calls."""
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import zipfile

from fixtures import ROOT, KOTLIN, get_cp
from lsp import Lsp, at, Buffers, TRANSACTIONAL

GUARD = '''fun work(x: Any): String = when (x) {
    is String if x.length > 3 -> x.trim()
    else -> "?"
}
'''
DOLLAR = '''fun greet(name: String): String = $$"hello $one $$name"
'''
FIELD = '''class User {
    val items: List<String>
        field: MutableList<String> = mutableListOf()
}
'''
CONTEXT = '''class Logger(val message: String)
context(logger: Logger)
fun emit(x: String): String = logger.message + x
fun render(log: Logger): String = with(log) { emit("test") }
context(dest: Logger)
fun nested(): String = emit("nested")
'''
CASES = [(2, GUARD), (2, DOLLAR), (4, FIELD), (4, CONTEXT)]
ALL = "package demo\n" + "".join(code for _, code in CASES)


def compiler(v, folder, minor, source=ALL):
    folder.mkdir(exist_ok=True, parents=True)
    file = folder / "Sample.kt"
    cp = get_cp("kotlin-" + v)
    out = folder / "classes"
    out.mkdir(exist_ok=True)
    cmd = ["java", "-cp", cp, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
           "-no-reflect", "-no-stdlib", "-classpath", cp, "-language-version", "2." + str(minor),
           "-jvm-target", "1.8", "-d", out, file]
    file.write_text(source)
    response = sp.run(cmd, capture_output=True, text=True)
    lines = sorted(set(int(n) for n in re.findall(r"Sample\.kt:(\d+):\d+: error", response.stderr)))
    (folder / "compiler.log").write_text(response.stderr)
    print(v, "level", minor, response.returncode, "errors at lines", lines, flush=True)
    return lines


MODEL = "file:///test/Sample.kt"
USE = "file:///test/Use.kt"
JOB = "file:///test/Job.java"
CLIENT = '''package demo
fun run(log: Logger): String = with(log) { emit("test") }
'''
JAVA = '''package demo;
public class Job {
    public static void main(String[] args) {
        Logger log = new Logger("log:");
        System.out.println(SampleKt.emit(log, "hi"));
        System.out.println(SampleKt.render(log));
        System.out.println(SampleKt.nested(log));
        System.out.println(SampleKt.greet("Joe"));
        System.out.println(SampleKt.work(" hello "));
        System.out.println(new User().getItems().size());
        System.out.println(UseKt.run(log));
    }
}
'''


def levels(v, folder, minor):
    if "--build" in sys.argv:
        compiler(v, folder, minor)
    log = (folder / "compiler.log").read_text()
    # Report the primary feature sites without copying cascading errors.
    sites = {3, 6, 9, 12, 15}
    expected = {int(n) for n in re.findall(r"Sample\.kt:(\d+):\d+: error", log)} & sites
    assert expected == ({9, 12, 15} if minor < 4 else set()) | ({3, 6} if minor < 2 else set())
    with Lsp(options={"kotlinVersion": f"2.{minor}"}) as client:
        client.ready()
        client.open(MODEL, ALL)
        ds = client.diagnostics(MODEL)
        assert all(d["code"] == "language-version" for d in ds), ds
        assert {d["range"]["start"]["line"] + 1 for d in ds} == expected, ds


def run(folder, files):
    out = folder / "classes"
    assert compiler(KOTLIN[-1], folder, 4, files[MODEL]) == []
    cp = os.pathsep.join([str(out), get_cp("kotlin-" + KOTLIN[-1])])
    (folder / "Use.kt").write_text(files[USE])
    (folder / "Job.java").write_text(files[JOB])
    sp.run(["java", "-cp", cp, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
            "-no-reflect", "-no-stdlib", "-classpath", cp, "-module-name","consumer", "-d", out, folder / "Use.kt"], check=True)
    sp.run(["javac", "-proc:none", "-cp", cp, "-d", out, folder / "Job.java"], check=True)
    actual = sp.check_output(["java", "-cp", cp, "demo.Job"], text=True).splitlines()
    assert actual == ["log:hi", "log:test", "log:nested", "hello $one Joe", "hello", "0", "log:test"], actual
    missing = folder / "Bad.kt"
    missing.write_text('package demo\nfun bad() = emit("bad")')
    # The renamed API uses a different name. Validate the original error once.
    if "fun emit(" in files[MODEL]:
        p = sp.run(["java", "-cp", cp, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
                    "-no-reflect", "-no-stdlib", "-classpath", cp, "-d", out, missing],
                   capture_output=True, text=True)
        assert p.returncode and "context" in p.stderr.lower(), p.stderr
    print("Compiled Kotlin and executed Java consumer", flush=True)


def validate(folder, binary):
    options = {"kotlinVersion": "2.4"}
    files = {MODEL: ALL, USE: CLIENT, JOB: JAVA}
    if binary:
        del files[MODEL]
        with zipfile.ZipFile(folder / "test.jar", "w") as archive:
            for path in (folder / "classes").rglob("*"):
                if path.is_file() and path.name not in ("UseKt.class", "Job.class"):
                    archive.write(path, path.relative_to(folder / "classes"))
        with zipfile.ZipFile(folder / "test-sources.jar", "w") as archive:
            archive.writestr("demo/Sample.kt", ALL)
        options["classpath"] = [str(folder / "test.jar")]
    with Lsp(options=options, caps=TRANSACTIONAL) as client:
        client.ready()
        buffers = Buffers(client, files)
        for uri in files:
            assert not client.diagnostics(uri), (uri, client.diagnostics(uri))
        q = at(USE, CLIENT, "emit")
        for uri, code, count in [(USE, CLIENT, 1), (JOB, JAVA, 2)]:
            p = at(uri, code, "emit")
            binding = client.call("javaLsp/resolve", p)
            assert binding["owner"] == "demo.SampleKt" and binding["result"] == "java.lang.String"
            loc = client.call("textDocument/definition", p)
            assert (loc[0] if isinstance(loc, list) else loc)["range"]["start"] == at(MODEL, ALL, "emit")["position"]
            sig = client.call("textDocument/signatureHelp", at(uri, code, code.index("emit(")+5))
            assert len(sig["signatures"][sig["activeSignature"]]["parameters"]) == count, (binary, uri, sig)
        client.change(USE, 'package demo\nfun bad() = emit("bad")', 2)
        ds = client.diagnostics(USE)
        assert len(ds) == 1 and "context" in ds[0]["message"], ds
        client.change(USE, CLIENT, 3)
        buffers.versions[USE] = 3
        assert not client.diagnostics(USE)
        if binary:
            return
        for key, ty in [("length", "int"), ("trim", "java.lang.String"), ("logger.", "demo.Logger"),
                        ("message +", "java.lang.String"), ("items:", "java.util.List<java.lang.String>")]:
            assert client.call("javaLsp/resolve", at(MODEL, ALL, key))["result"] == ty, key
        for old, new, n in [("logger:", "sink", 2), ("name:", "user", 2), ("emit(", "write", 5)]:
            args = at(MODEL, buffers.docs[MODEL], old)
            refs = client.call("textDocument/references", {**args, "context":{"includeDeclaration": True}})
            assert len(refs) == n, refs
            buffers.refactor("textDocument/rename", MODEL, old, newName=new)
            assert sum(s.count(new) for s in buffers.docs.values()) == n, buffers.docs
            for uri in files:
                assert not client.diagnostics(uri), (uri, client.diagnostics(uri))
        assert "$one $$user" in buffers.docs[MODEL]
        if "--build" in sys.argv:
            run(folder / "original", files)
            run(folder / "renamed", buffers.docs)


if __name__ == "__main__":
    for v in KOTLIN:
        for minor in ([2, 3, 4] if v == KOTLIN[-1] else [int(v.split(".")[1])]):
            folder = ROOT / ("kotlin-" + v) / ("levels-2." + str(minor))
            levels(v, folder, minor)
    print("Matched the feature sites across seven compiler and language combinations", flush=True)
    for binary in (True, False):
        validate(folder, binary)
        print("Kotlin", "JAR" if binary else "live", "passed", flush=True)
