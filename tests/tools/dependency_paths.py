"""Cross-archive definition chains in two projects sharing binaries at incompatible versions."""
import os
from pathlib import Path
import subprocess as sp
import tempfile
from urllib.parse import urlparse, unquote
import zipfile

from discovery import write
from fixtures import get_cp
from lsp import Lsp, at
from mixed import compile_source
from navigation import session

KT = "2.4.0"
SC = "2.13.18"
FRONT = """package transit;
public class Front {
    public static String route(String s) { return new SMiddle().pass(s); }
    public static String route(int i) { return new KMiddle().pass(i); }
}
"""
SOURCES = {
    "KWorker.kt": """package transit
class KWorker {
    fun feed(i: Int): String = "wrong"
    fun feed(s: String): String = Leaf().step(s)
}
""",
    "SWorker.scala": """package transit
class SWorker {
    def feed(s: String): String = "wrong"
    def feed(i: Int): String = new Leaf().step(i)
}
""",
    "SMiddle.scala": """package transit
class SMiddle {
    def pass(i: Int): String = "wrong"
    def pass(s: String): String = new KWorker().feed(s)
}
""",
    "KMiddle.kt": """package transit
class KMiddle {
    fun pass(s: String): String = "wrong"
    fun pass(i: Int): String = SWorker().feed(i)
}
""",
}
JOB = """package application;
import transit.Front;
class Job {
    public static void main(String[] args) {
        assert Front.route("go").equals(args[0]+"go");
        assert Front.route(29).equals(args[0]+"29");
    }
}
"""


def build(root):
    project = root / "projects"
    jars = project / "shared"
    jars.mkdir(parents=True)
    (project / ".git").mkdir()

    def jar(src, classes, name):
        with zipfile.ZipFile(jars / (name + ".jar"), "w") as archive:
            for entry in (classes / "transit").glob(src.stem + "*.class"):
                archive.write(entry, "transit/" + entry.name)
        with zipfile.ZipFile(jars / (name + "-sources.jar"), "w") as archive:
            archive.write(src, "transit/" + src.name)

    def javac(source, output, cp=""):
        output.mkdir(exist_ok=True)
        sp.run(["javac", "-proc:none", "--release", "11", "-cp", cp, "-d", output, source], check=True)

    for name in ("red", "blue"):
        src = write(root / name / "Leaf.java", f"""package transit;
public class Leaf {{
    public String step(String s) {{ return "{name}" + s; }}
    public String step(int i) {{ return "{name}" + i; }}
}}
""")
        javac(src, src.parent)
        jar(src, src.parent, name)
    cp = [str(jars / "red.jar")]
    out = root / "out"
    out.mkdir()
    for filename, code in SOURCES.items():
        src = write(root / filename, code)
        kotlin = src.suffix == ".kt"
        compile_source("kotlin" if kotlin else "scala", KT if kotlin else SC,
                       out, src, os.pathsep.join(cp))
        jar(src, out, src.stem)
        cp.append(str(jars / (src.stem + ".jar")))
    src = write(root / "Front.java", FRONT)
    javac(src, out, os.pathsep.join(cp))
    jar(src, out, src.stem)
    cp.append(str(jars / "Front.jar"))
    modules = []
    for name in ("red", "blue"):
        cp[0] = str(jars / (name + ".jar"))
        job = write(project / name / "src/application/Job.java", JOB)
        javac(job, root / name, os.pathsep.join(cp))
        run_cp = os.pathsep.join([*cp, str(root / name), get_cp("kotlin-" + KT), get_cp("scala-" + SC)])
        sp.run(["java", "-ea", "-cp", run_cp, "application.Job", name], check=True)
        modules.append(f'<module filepath="$PROJECT_DIR$/{name}/{name}.iml"/>')
        libs = "".join(f"""
          <orderEntry type="module-library"><library>
            <CLASSES><root url="jar://$PROJECT_DIR$/shared/{Path(path).name}!/"/></CLASSES>
          </library></orderEntry>""" for path in cp)
        write(project / name / (name + ".iml"), f"""<module type="JAVA_MODULE" version="4">
          <component name="NewModuleRootManager" LANGUAGE_LEVEL="JDK_11">
            <content url="file://$MODULE_DIR$"><sourceFolder url="file://$MODULE_DIR$/src"/></content>
            {libs}
          </component></module>""")
    write(project / ".idea/modules.xml", '<project><component name="ProjectModuleManager"><modules>'
          + "".join(modules) + "</modules></component></project>")
    return project


def chain(name, string):
    job = name + "/src/application/Job.java"
    if string:
        return [
            ['route("go")', "Front.java", "java", "String route(String s)", "route", {"doc": job}, 3],
            ["pass(s)", "SMiddle.scala", "scala", "def pass(s: String)", "pass", "", 4],
            ["feed(s)", "KWorker.kt", "kotlin", "fun feed(s: String)", "feed", "", 4],
            ["step(s)", "Leaf.java", "java", f'String step(String s) {{ return "{name}"', "step", "", 3],
        ]
    return [
        ["route(29)", "Front.java", "java", "String route(int i)", "route", {"doc": job}, 4],
        ["pass(i)", "KMiddle.kt", "kotlin", "fun pass(i: Int)", "pass", "", 4],
        ["feed(i)", "SWorker.scala", "scala", "def feed(i: Int)", "feed", "", 4],
        ["step(i)", "Leaf.java", "java", f'String step(int i) {{ return "{name}"', "step", "", 4],
    ]


def editor(root, project):
    doc = project / "red/src/application/Job.java"
    cases = chain("red", True) + chain("blue", True) + chain("blue", False) + chain("red", False) + chain("red", True)
    paths = session(root, doc, cases, "Two target-specific source contexts", trusted=False, offline=True)
    assert paths[0] != paths[4] and paths[0] == paths[12] and paths[:4] == paths[16:]
    assert paths[3] == paths[15] != paths[7] == paths[11]
    return paths


def retarget(root, project):
    # A standard LSP client sends no Neovim-specific capabilities. Reopen
    # the caller after changing its classpath, keeping the old worker open.
    doc = project / "red/src/application/Job.java"
    module = project / "red/red.iml"
    initial = module.read_text()
    with Lsp(project, {"trusted": False, "offline": True, "watchFiles": False}, cache=root / "cache") as client:
        client.ready()
        def step(src, case, close=True):
            needle, name, _, line, token, *rest = case
            loc = client.call("textDocument/definition", at(src.as_uri(), src.read_text(), needle))
            if isinstance(loc, list):
                loc, = loc
            path = Path(unquote(urlparse(loc["uri"]).path))
            assert path.name == name and path.stat().st_mode & 0o777 == 0o400, loc
            text = path.read_text()
            start = text.index(token, text.index(line))
            assert loc["range"]["start"] == at("", text, start)["position"], (loc, text)
            client.open(path.as_uri(), text)
            assert not client.diagnostics(path.as_uri()), path
            target = at(path.as_uri(), text, start)
            assert not client.call("textDocument/formatting", target)
            assert not client.call("textDocument/codeAction", dict(target, range=loc["range"], context={"diagnostics": []}))
            seq = client.send("textDocument/rename", dict(target, newName="renamed"), True)
            assert "error" in client.result(seq, errors=True)
            if close:
                client.close(src.as_uri())
            return path

        def worker(flavor):
            client.open(doc.as_uri(), JOB)
            src = doc
            for case in chain(flavor, True)[:-1]:
                src = step(src, case)
                data = client.call("javaLsp/projectModel", {"textDocument": {"uri": src.as_uri()},
                                                           "className": "transit.Leaf"})
                assert Path(data["archive"]).name == flavor + ".jar" and data["release"] == 11, data
            return src

        try:
            red = worker("red")
            module.write_text(initial.replace("/red.jar", "/blue.jar"))
            client.send("workspace/didChangeWatchedFiles", {"changes": [{"type": 2, "uri": module.as_uri()}]})
            client.ready()
            blue = worker("blue")
            assert blue != red
            for src, stale in [(red, True), (blue, False)]:
                data = client.call("javaLsp/projectModel", {"textDocument": {"uri": src.as_uri()},
                                                           "className": "transit.KWorker"})
                assert Path(data["archive"]).name == "KWorker.jar" and data["stale"] == stale, data
            leaf = step(red, chain("red", True)[-1], close=False)
            assert leaf != step(blue, chain("blue", True)[-1])
            # Do not silently use newer sources if a build replaces the
            # binary under an old snapshot, even at the exact same path.
            for suffix in (".jar", "-sources.jar"):
                red_jar = project / "shared" / ("red" + suffix)
                red_jar.replace(root / red_jar.name)
                red_jar.write_bytes(red_jar.with_name("blue" + suffix).read_bytes())
            assert not client.call("textDocument/definition", at(red.as_uri(), red.read_text(), "step(s)"))
        finally:
            module.write_text(initial)
            for original in root.glob("red*.jar"):
                original.replace(project / "shared" / original.name)
    print("Both dependency versions remained navigable after closing the callers and refreshing the classpath")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        root = Path(work).resolve()
        project = build(root)
        cold = editor(root, project)
        assert editor(root, project) == cold
        retarget(root, project)
