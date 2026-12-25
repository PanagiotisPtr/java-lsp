"""Scala 3 surface, JVM entry points and contextual search against dotc."""
import os
import re
from pathlib import Path
import subprocess as sp
import sys
import zipfile

from fixtures import ROOT, SCALA, KOTLIN as VERSIONS, get_cp
from lsp import Lsp, at, Buffers, TRANSACTIONAL
from mixed import compile_source

API = """package demo
enum Color:
  case Red, Green, Blue
trait Render[A]:
  def render(x: A): String
object Extras:
  opaque type Id = Long
  def make(n: Long): Id = n
  def raw(id: Id): Long = id
  given renderText: Render[String] with
    def render(x: String): String = "[" + x + "]"
  given Render[Int] with
    def render(x: Int): String = x.toString
  extension (x: String)
    def twice: String = x + x
    def append(times: Int): String = x * times
  def format[A](x: A)(using r: Render[A]): String = r.render(x)
  def renderInt(x: Int)(using Render[Int]): String = format(x)
  def accept(x: String | Int): String = x.toString
end Extras
"""

USER = """package demo
import demo.Extras.{given, *}
object Use:
  def check: String =
    val a = "ok".twice
    val b = "a".append(3)
    val c = format("good")
    val d = format("value")(using renderText)
    val e = format(7)
    val n = renderInt(2)
    val id = make(9L)
    val j = raw(id)
    val u = accept(1)
    val v = accept("text")
    val col = Color.fromOrdinal(1)
    val red = Color.Red
    a + b + c + d + e + n + j + u + v + col + red
"""

JAVA = """package demo;
public class Viewer {
    public static String show() {
        long id = Extras.make(3L);
        return Extras.twice("go") + Extras.append("a", 2) + Extras.raw(id)
            + Color.fromOrdinal(1) + Color.valueOf("Red") + Color.values().length;
    }
    public static void main(String[] args) {
        System.out.println(show());
        System.out.println(Use.check());
    }
}"""

KOTLIN = """package demo
fun fromKotlin(): String {
    val id = Extras.make(3L)
    return Extras.twice("go") + Extras.append("a", 2) + Extras.raw(id) + Color.fromOrdinal(1)
}
fun main() = println(fromKotlin())
"""
SOURCES = {"Extras.scala": API, "Use.scala": USER, "Viewer.java": JAVA, "Read.kt": KOTLIN}
SCALAS = [v for v in SCALA if v.startswith("3.")]


def build(v, folder, sources=SOURCES, kotlin=VERSIONS[-1]):
    out = folder / "classes"
    out.mkdir(exist_ok=True, parents=True)
    for name, code in sources.items():
        (folder / name).write_text(code)
    compile_source("scala", v, out, [folder / k for k in SOURCES if k.endswith(".scala")])
    with zipfile.ZipFile(folder / "extras.jar", "w") as jar:
        for path in sorted((out / "demo").glob("*")):
            if path.name.startswith(("Extras", "Color", "Render")):
                jar.write(path, path.relative_to(out))
    with zipfile.ZipFile(folder / "extras-sources.jar", "w") as jar:
        jar.writestr("demo/Extras.scala", sources["Extras.scala"])
    cp = os.pathsep.join([str(out), get_cp("scala-" + v)])
    sp.run(["javac", "-proc:none", "-cp", cp, "-d", out, folder / "Viewer.java"], check=True)
    expected = ["gogoaa3GreenRed3", "okokaaa[good][value]7291textGreenRed"]
    assert sp.check_output(["java", "-cp", cp, "demo.Viewer"], text=True).splitlines() == expected
    compile_source("kotlin", kotlin, out, folder / "Read.kt", cp)
    cp += os.pathsep + get_cp("kotlin-" + kotlin)
    assert sp.check_output(["java", "-cp", cp, "demo.ReadKt"], text=True).strip() == "gogoaa3Green"
    print(v, "Scala, Java and Kotlin compiled and ran", flush=True)


INVALID = [
    ("{given, *}", "*", [7, 8, 9, 10]),
    ("raw(id)", "raw(4L)", [12]),
    ("accept(1)", "accept(true)", [13]),
    ("append(3)", 'append("a")', [6]),
]


def negatives(v, folder):
    cp = get_cp("scala-" + v)
    src = folder / "Bad.scala"
    for old, new, lines in INVALID:
        src.write_text(USER.replace(old, new))
        result = sp.run(["java", "-cp", cp, "dotty.tools.dotc.Main", "-color:never",
                         "-classpath", os.pathsep.join([str(folder / "extras.jar"), cp]),
                         "-d", folder, src], capture_output=True, text=True)
        assert result.returncode == 1, result.stdout
        actual = sorted(int(n) for n in re.findall(r"Bad\.scala:(\d+):\d+", result.stderr))
        assert lines == actual, (v, old, actual, result.stderr)
    print(v, "dotc confirmed all negative cases", flush=True)


def validate(v, folder, binary):
    cp = [s for s in get_cp("scala-" + v).split(os.pathsep) if "library" in Path(s).name]
    if binary:
        cp.append(str(folder / "extras.jar"))
    prefix = "file:///unsaved/"
    api, user = prefix + "Extras.scala", prefix + "Use.scala"
    files = {prefix + k: s for k, s in SOURCES.items() if not (binary and s == API)}
    with Lsp(options={"classpath": cp}, caps=TRANSACTIONAL) as l:
        l.ready()
        buffers = Buffers(l, files)
        version = l.call("javaLsp/projectModel", at(user, USER, 0))["scalaVersion"]
        assert v == version, version
        checked = 0
        for uri, code in files.items():
            ds = l.diagnostics(uri)
            assert not ds, (v, uri, binary, ds)
            if code == API:
                continue
            for key, ty in [("twice", "java.lang.String"), ("append", "java.lang.String"),
                            ("make(", "demo.Extras.Id" if uri == user else "long"), ("raw(", "long"),
                            ("fromOrdinal", "demo.Color"), ("Red", "demo.Color"),
                            ("format(\"good\")", "java.lang.String"), ("format(7)", "java.lang.String"),
                            ('format("value")', "java.lang.String"), ("renderInt(2)", "java.lang.String"),
                            ("accept(1)", "java.lang.String"), ('accept("text")', "java.lang.String")]:
                if key not in code or key == "Red" and uri != user:
                    continue
                q = at(uri, code, key)
                binding = l.call("javaLsp/resolve", q)
                assert binding and binding["result"] == ty and binding.get("precise", True), (v, key, uri, binding)
                loc = l.call("textDocument/definition", q)
                assert loc, (v, key, uri, binding)
                pos = (loc[0] if isinstance(loc, list) else loc)["range"]["start"]
                row = API.splitlines()[pos["line"]]
                expected = "Color" if key == "fromOrdinal" else key.split("(")[0]
                assert row[pos["character"]:].startswith(expected), (v, binary, uri, key, loc, row)
                checked += 1
        for version, (old, new, lines) in enumerate(INVALID, 2):
            l.change(user, USER.replace(old, new), version)
            actual = sorted(d["range"]["start"]["line"] + 1 for d in l.diagnostics(user))
            assert actual == lines, (v, binary, old, actual, lines)
        buffers.versions[user] = len(INVALID) + 2
        l.change(user, USER, buffers.versions[user])
        assert not l.diagnostics(user)
        print(v, "jar" if binary else "live", checked, "bindings and definitions, 7 diagnostics and undo", flush=True)
        if binary:
            return
        for key, expected, new in [("twice", 4, "doubled"), ("append", 4, "repeatString"),
                                   ("Id", 3, "Key"), ("renderText", 2, "textRenderer")]:
            refs = l.call("textDocument/references", {
                **at(api, buffers.docs[api], key), "context": {"includeDeclaration": True}})
            assert refs and len(refs) == expected, (key, refs)
            buffers.refactor("textDocument/rename", api, key, newName=new)
            assert sum(s.count(new) for s in buffers.docs.values()) == expected, buffers.docs
            for uri in files:
                assert not l.diagnostics(uri), (uri, l.diagnostics(uri))
        print(v, "verified four renames", flush=True)
        if "--build" in sys.argv:
            build(v, folder / "renamed", {u.removeprefix(prefix): s for u, s in buffers.docs.items()})


if __name__ == "__main__":
    for v in SCALAS:
        folder = ROOT / ("modern-" + v)
        if "--build" in sys.argv:
            build(v, folder)
            negatives(v, folder)
        validate(v, folder, False)
        validate(v, folder, True)
