"""Compiler fixtures for source and binary interop, after fixtures.py."""
from fixtures import ROOT, KOTLIN, SCALA, SPARK, get_cp
from pathlib import Path
import json
import os
import subprocess as sp
import sys
import zipfile

KT = """@file:JvmName("Messages")
package demo
data class Person(val name: String, var id: Int = 0)
class Codec<out T>(val item:T) {
    @JvmOverloads fun label(text:String, n:Int = 1, suffix:String = "!"):String = text.repeat(n) + suffix
    fun maybe(text:String?):String? = text
    @JvmName("readJava") fun read(text:String): String = text
    companion object { @JvmStatic fun make(s:String):Codec<String> = Codec(s) }
}
fun String.greet(times:Int = 1):String = repeat(times)
"""
SC = """package demo
case class Person(name:String, var id:Int = 0)
trait Label { def label: String }
class Codec[+T](val item:T) extends Label {
  def label: String = "value"
  def read(text:String, n:Int = 1):String = text * n
  def read(text:Int):Int = text
  def order[U](key:U)(implicit ordering: Ordering[U]):Int = ordering.compare(key, key)
}
object Codec { def make(s:String):Codec[String] = new Codec(s) }
"""
SC3 = """package demo
enum Color:
  case Red, Green, Blue
object Extras:
  extension (x:String) def twice:String = x + x
  given Ordering[Color] = Ordering.by(_.ordinal)
  opaque type ID = Long
"""


def compile_source(suite, version, directory, source, cp="", level=None):
    tool_cp = get_cp(suite + "-" + version)
    opts = ["java", "-cp", tool_cp]
    if suite == "kotlin":
        opts += ["org.jetbrains.kotlin.cli.jvm.K2JVMCompiler", "-no-reflect", "-no-stdlib",
                 "-language-version", level or version.rsplit(".", 1)[0], "-jvm-target", "1.8"]
    else:
        opts += ["dotty.tools.dotc.Main" if version.startswith("3.") else "scala.tools.nsc.Main"]
    files = [source] if isinstance(source, Path) else source
    sp.run([*opts, "-classpath", os.pathsep.join(filter(None, (cp, tool_cp))), "-d", directory, *files], check=True)


def build(suite, version):
    folder = ROOT / (suite + "-" + version)
    output = folder / "classes"
    output.mkdir(exist_ok=True)
    source = folder / ("Example.kt" if suite == "kotlin" else "Example.scala")
    source.write_text(KT if suite == "kotlin" else SC)
    extra = []
    if version.startswith("3."):
        extra = [folder / "Modern.scala"]
        extra[0].write_text(SC3)
    compile_source(suite, version, output, [source, *extra])
    with zipfile.ZipFile(folder / "example.jar", "w") as archive:
        for path in sorted(output.rglob("*")):
            if path.is_file():
                archive.write(path, path.relative_to(output))
    with zipfile.ZipFile(folder / "example-sources.jar", "w") as archive:
        for path in [source, *extra]:
            archive.write(path, "demo/" + path.name)
    print("compiled", suite, version, flush=True)


def metadata(lang, version):
    folder = ROOT / (lang + "-" + version)
    classes = ["demo.Person", "demo.Codec", "demo.Messages" if lang == "kotlin" else "demo.Extras"]
    args = ["target/release/java-lsp", "--inspect", ROOT / "empty", folder / "example.jar"]
    (ROOT / "empty").mkdir(exist_ok=True)
    for cls in classes:
        args.extend(["--class", cls])
    result = json.loads(sp.check_output(args))
    info = result["details"]["demo.Codec"]
    assert info["typeParameters"][0]["variance"] == 1, info
    assert info["source"] == ("Example.kt" if lang == "kotlin" else "Example.scala")
    methods = result["methods"]["demo.Codec"]

    def method(name, arity, owner="demo.Codec"):
        items = result["methods"][owner]
        return next(m for m in items if m["name"] == name and len(m["args"]) == arity)

    if lang == "kotlin":
        assert info["language"] == "Kotlin " + version.rsplit(".", 1)[0]
        assert sorted(len(m["args"]) for m in methods if m["name"] == "label") == [1, 2, 3]
        assert [p["optional"] for p in method("label", 3)["parameters"]] == [False, True, True]
        assert method("maybe", 1)["parameters"][0]["nullable"] is True
        assert method("getItem", 0)["sourceName"] == "item"
        assert method("readJava", 1)["sourceName"] == "read"
        assert method("greet", 2, "demo.Messages")["receiver"] == "java.lang.String"
    else:
        assert info["language"].startswith("Scala " + version[0]), info
        assert method("read", 2)["parameters"][1]["optional"]
        assert not method("read", 1)["parameters"][0]["optional"]
        assert method("order", 2)["parameters"][1]["implicit"]
        assert method("item", 0)["sourceName"] == "item"
        if version.startswith("3."):
            assert method("twice", 1, "demo.Extras")["receiver"] == "java.lang.String"
            assert "TASTy" in info["language"]
    assert method("make", 1)["static"]
    print(lang, version, "binary metadata passed", flush=True)


if __name__ == "__main__":
    for lang, versions in [("kotlin", KOTLIN), ("scala", SCALA)]:
        for ver in versions:
            if "build" in sys.argv:
                build(lang, ver)
            metadata(lang, ver)
