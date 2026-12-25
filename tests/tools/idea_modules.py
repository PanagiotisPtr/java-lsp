"""Independent IntelliJ resolution results for a project without a build script."""
import argparse
from pathlib import Path
import subprocess as sp
import tempfile
import zipfile
from urllib.parse import unquote, urlparse

from discovery import model, wait_for, write
from editor import EDITOR, run_ide
from lsp import Buffers, Lsp, at


def libraries(root, jars):
    with tempfile.TemporaryDirectory() as work:
        sources = [write(Path(work) / f"{n}.java", f'package dep; public class {n} {{ '
                         f'public String label() {{return "{n}";}} }}') for n in jars]
        sp.run(["javac", "-proc:none", "--release", "11", "-d", work, *sources], check=True)
        for src in sources:
            jar = root / jars[src.stem]
            jar.parent.mkdir(parents=True, exist_ok=True)
            with zipfile.ZipFile(jar, "w") as archive:
                entry = f"dep/{src.stem}.class"
                archive.write(Path(work) / entry, entry)
            if src.stem == "PublicLib":
                with zipfile.ZipFile(jar.with_name("original.zip"), "w") as archive:
                    archive.writestr("dep/PublicLib.java", "// attached\n" + src.read_text())

def probes(root, names, orders, jars, excluded, extra=()):
    queries = []
    types = ["dep." + n for n in jars] + ["graph.Excluded", *extra]
    for module in names:
        for folder, suffix in (("code", "Api"), ("checks", "Spec")):
            name = module.capitalize() + suffix
            types.append("graph." + name)
            write(root / module / folder / f"graph/{name}.java",
                  f"package graph; public class {name} {{ public int size() {{return 1;}} }}")
            if module in orders:
                queries.append(f"{module}/{folder}/probe/Use{name}.java")
    write(root / excluded, "package graph; public class Excluded {}")
    write(root / "module-checks.txt", "\n".join(queries))
    for path in queries:
        body = "".join(f"    {t} f{i};\n" for i, t in enumerate(types))
        write(root / path, f"package probe;\nclass {Path(path).stem} {{\n{body}}}\n")
    return queries, types


def create(root):
    # A jar per scope, built in one javac invocation.
    jars = {"PublicLib": "jars/public.jar", "PrivateLib": "core/private.jar",
            "ProvidedLib": "core/provided.jar", "RuntimeLib": "core/runtime.jar",
            "TestLib": "core/test.jar", "ExtraLib": "addons/v2/extra.jar",
            "AppTest": "app/tests.jar", "AppRuntime": "app/runtime.jar", "DeepLib": "base/deep.jar"}
    libraries(root, jars)
    write(root / ".idea/libraries/sdk.xml", """<component name="libraryTable">
      <library name="Shared API">
        <CLASSES><root url="jar://$PROJECT_DIR$/jars/public.jar!/" /></CLASSES>
        <JAVADOC/><SOURCES><root url="jar://$PROJECT_DIR$/jars/original.zip!/" /></SOURCES>
      </library></component>""")
    write(root / ".idea/misc.xml", """<project version="4">
      <component name="ProjectRootManager" version="2" languageLevel="JDK_21"
        project-jdk-name="jdk21" project-jdk-type="JavaSDK"/></project>""")

    def library(jar, flags=""):
        return (f'<orderEntry type="module-library" {flags}><library><CLASSES>'
                f'<root url="jar://$MODULE_DIR$/{jar}.jar!/" /></CLASSES>'
                '<JAVADOC/><SOURCES/></library></orderEntry>')

    def edge(module, flags=""):
        return f'<orderEntry type="module" module-name="{module}" {flags}/>'

    export = 'exported=""'
    orders = {
        "app": edge("core") + edge("optional", 'scope="TEST"') +
               edge("dynamic", 'scope="RUNTIME"') + edge("api", 'scope="PROVIDED"') +
               library("tests", 'scope="TEST"') + library("runtime", 'scope="RUNTIME"'),
        "core": edge("base", export) + edge("hidden") + edge("testkit", export + ' scope="TEST"') +
                edge("runtime", export + ' scope="RUNTIME"') + edge("provided", export + ' scope="PROVIDED"') +
                '<orderEntry type="library" exported="" name="Shared API" level="project"/>' +
                library("private") + library("test", export + ' scope="TEST"') +
                library("runtime", export + ' scope="RUNTIME"') + library("provided", export + ' scope="PROVIDED"'),
        "base": edge("deep", export) + library("deep", export) + """
            <orderEntry type="module-library" exported=""><library>
              <CLASSES><root url="file://$MODULE_DIR$/../addons"/></CLASSES>
              <JAVADOC/><SOURCES/><jarDirectory url="file://$MODULE_DIR$/../addons" recursive="true"/>
            </library></orderEntry>""",
    }
    names = [*orders, "deep", "hidden", "optional", "testkit", "runtime", "provided", "dynamic", "api", "other"]
    nodes = []
    for module in names:
        nodes.append(f'<module fileurl="file://$PROJECT_DIR$/{module}/{module}.iml" '
                     f'filepath="$PROJECT_DIR$/{module}/{module}.iml"/>')
        level = 'LANGUAGE_LEVEL="JDK_11"' if module == "core" else ""
        write(root / module / (module + ".iml"), f"""<module type="JAVA_MODULE" version="4">
          <component name="NewModuleRootManager" inherit-compiler-output="true" {level}>
            <content url="file://$MODULE_DIR$">
              <sourceFolder url="file://$MODULE_DIR$/code" isTestSource="false"/>
              <sourceFolder url="file://$MODULE_DIR$/checks" isTestSource="true"/>
              <excludeFolder url="file://$MODULE_DIR$/code/ignored"/>
            </content>
            <orderEntry type="inheritedJdk"/><orderEntry type="sourceFolder" forTests="false"/>
            {orders.get(module, "")}
          </component></module>""")
    write(root / ".idea/modules.xml", '<project version="4"><component name="ProjectModuleManager"><modules>'
          + "".join(nodes) + "</modules></component></project>")
    probes(root, names, orders, jars, "app/code/ignored/Excluded.java")


def compile_live(root, docs):
    from fixtures import KOTLIN, SCALA, get_cp
    from mixed import compile_source
    import os
    with tempfile.TemporaryDirectory() as work:
        out = Path(work)
        files = [write(out / path.name, code) for path, code in docs.items()]
        cp = [out, root / "jars/public.jar"]
        sp.run(["javac", "-proc:none", "--release", "11", "-cp", cp[1], "-d", out,
                *(f for f in files if f.suffix == ".java")], check=True)
        for lang, version, suffix in ("kotlin", KOTLIN[-1], ".kt"), ("scala", SCALA[1], ".scala"):
            compile_source(lang, version, out, next(f for f in files if f.suffix == suffix), str(out))
            cp.append(get_cp(lang + "-" + version))
        driver = write(out / "Run.java", """class Run { public static void main(String[] args) {
            graph.CoreApi c = new graph.CoreApi();
            if (new Main().n != 1 || new Check().n != 1 || KotlinClientKt.read(c) != 1
              || ScalaClient.read(c) != 1 || !new Main().s.equals("PublicLib")) throw new AssertionError();
        }}""")
        classpath = os.pathsep.join(map(str, cp))
        sp.run(["javac", "-proc:none", "--release", "11", "-cp", classpath, "-d", out, driver], check=True)
        sp.run(["java", "-cp", classpath, "Run"], check=True)


def update(client, root, app):
    module = root / "core/core.iml"
    initial = module.read_text()
    # Export an additional dependency from the module. No source file has been saved.
    assert model(client, app, "graph.HiddenApi")["origin"] is None
    module.write_text(initial.replace('module-name="hidden"', 'module-name="hidden" exported=""'))
    wait_for(client, lambda: model(client, app, "graph.HiddenApi")["origin"] == "source")
    module.write_text(initial)
    wait_for(client, lambda: model(client, app, "graph.HiddenApi")["origin"] is None)
    # Check project library changes and recovery without an LSP restart.
    descriptor = root / ".idea/libraries/sdk.xml"
    library = descriptor.read_text()
    descriptor.write_text(library.replace("public.jar", "missing.jar"))
    wait_for(client, lambda: "missing.jar" in model(client, app)["unresolved"])
    assert model(client, app, "dep.PublicLib")["origin"] is None
    assert not model(client, root / "other/code/graph/OtherApi.java")["incomplete"]
    descriptor.write_text(library)
    wait_for(client, lambda: model(client, app, "dep.PublicLib")["origin"] == "unmanaged")


def live(client, root, run, refresh=update):
    api = root / "core/code/graph/CoreApi.java"
    app = root / "app/code/Main.java"
    check = root / "app/checks/Check.java"
    code = "class Main { int n = new graph.CoreApi().measure(); String s = new dep.PublicLib().label(); }"
    cases = {api: api.read_text().replace("size", "measure"), app: code, check: code.replace("Main", "Check")}
    cases[root / "app/code/KotlinClient.kt"] = "fun read(c: graph.CoreApi) = c.measure()"
    cases[root / "app/checks/ScalaClient.scala"] = "object ScalaClient { def read(c: graph.CoreApi) = c.measure() }"
    docs = Buffers(client, {p.as_uri(): s for p, s in cases.items()})
    for path in cases:
        assert not [d for d in client.diagnostics(path.as_uri()) if d["severity"] == 1]
    docs.refactor("textDocument/rename", api.as_uri(), "measure", newName="units")
    assert all(docs.docs[p.as_uri()] == s.replace("measure", "units") for p, s in cases.items())
    refresh(client, root, app)
    for path in cases.keys() - {api}:
        where = at(path.as_uri(), docs.docs[path.as_uri()], "units")
        loc = client.call("textDocument/definition", where)
        assert loc["uri"] == api.as_uri() and loc["range"]["start"] == at("", docs.docs[api.as_uri()], "units")["position"]
    assert "size" in api.read_text() and not app.exists() and not check.exists()
    if run:
        compile_live(root, cases)
        compile_live(root, {path: docs.docs[path.as_uri()] for path in cases})
        print("Java, Kotlin and Scala compiled and ran before and after the cross-module rename")
    print("Cross-module rename, export changes, missing dependency recovery and live overlays passed")


def resolutions(client, root, build, rows):
    errors = []
    for row in rows:
        path, name, result = row.split("\t")
        doc = root / path
        code = doc.read_text()
        status = model(client, doc, name)
        assert status["build"] == build and not status["incomplete"], status
        assert status["release"] == (11 if path.startswith("core/") else 21)
        assert status["scope"] == ("test" if "/checks/" in path else "main")
        pos = at(doc.as_uri(), code, code.index(name) + name.rindex(".") + 1)
        loc = client.call("textDocument/definition", pos)
        if (result != "-") != bool(status["origin"]) or bool(loc) != (result != "-"):
            errors.append((path, name, result, status["origin"], loc))
        elif status["source"]:
            assert loc == status["source"], (loc, status)
        elif loc:
            dest = Path(unquote(urlparse(loc["uri"]).path))
            assert dest.name == name.split(".")[-1] + ".java" and not dest.stat().st_mode & 0o222
            assert ("// attached" in dest.read_text()) == (name == "dep.PublicLib")
    assert not errors, (len(errors), errors[:12])
    print(f"Matched {len(rows)} {build} module resolutions and definitions")


def verify(root, cache, run):
    create(root)
    caps = {"workspace": {"workspaceEdit": {"documentChanges": True}}}
    options = {"trusted": False, "offline": True}
    with Lsp(root=root, cache=cache, options=options, caps=caps) as client:
        client.ready()
        resolutions(client, root, "IntelliJ", (EDITOR / "modules.tsv").read_text().splitlines())
        live(client, root, run)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--idea", type=Path)
    ap.add_argument("--work", type=Path)
    ap.add_argument("--run", action="store_true")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        base = (args.work or Path(tmp)).resolve()
        if args.idea:
            run_ide(args.idea.resolve(), base, create, "modules.tsv")
        else:
            verify(base / "modules", base / "cache", args.run)
