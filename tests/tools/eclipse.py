"""Replay local Eclipse project dependency lookups. Optionally compare to the JDT builder."""
import argparse
from pathlib import Path
import shutil
import subprocess as sp
import tempfile

from discovery import model, wait_for, write
from idea_modules import libraries, live, probes, resolutions
from lsp import Lsp

COMPILER = Path(__file__).resolve().parents[1] / "compiler"
EXPECTED = COMPILER / "eclipse.tsv"
PREFS = ".settings/org.eclipse.jdt.core.prefs"


def create(root):
    jars = {"PublicLib": "jars/public.jar", "PrivateLib": "core/private.jar",
            "TestLib": "core/test.jar", "DeepLib": "base/deep.jar", "AppTest": "app/tests.jar"}
    libraries(root, jars)

    def entry(path, exported=False, test=False, main_only=False, extra=""):
        kind = "lib" if path.endswith(".jar") else "src"
        attrs = "".join(f'<attribute name="{key}" value="true"/>'
                        for key, value in (("test", test), ("without_test_code", main_only)) if value)
        return (f'<classpathentry kind="{kind}" path="{path}" {extra} exported="{str(exported).lower()}">'
                f'<attributes>{attrs}</attributes></classpathentry>\n')

    orders = {
        "app": entry("/JCore") + entry("/JOptional", test=True) + entry("tests.jar", test=True),
        "core": entry("/JBase", exported=True) + entry("/JHidden") +
                entry("/JTestkit", exported=True, test=True) + entry("private.jar") +
                entry("/JJars/public.jar", exported=True, extra='sourcepath="/JJars/original.zip"') +
                entry("test.jar", exported=True, test=True),
        "base": entry("/JDeep", exported=True) + entry("deep.jar", exported=True),
        "limited": entry("/JCore", exported=True, main_only=True),
        "consumer": entry("/JLimited"),
        "tests": entry("/JCore", test=True, main_only=True),
        "diamond": entry("/JLimited") + entry("/JBase"),
    }
    names = [*orders, "deep", "hidden", "optional", "testkit", "jars"]
    for module in names:
        folder = root / module
        write(folder / ".project", f"""<projectDescription>
          <name>J{module.capitalize()}</name>
          <buildSpec><buildCommand><name>org.eclipse.jdt.core.javabuilder</name></buildCommand></buildSpec>
          <natures><nature>org.eclipse.jdt.core.javanature</nature></natures>
        </projectDescription>""")
        if module == "core":
            write(folder / PREFS, "eclipse.preferences.version=1\norg.eclipse.jdt.core.compiler.source=11\n"
                  "org.eclipse.jdt.core.compiler.compliance=11\norg.eclipse.jdt.core.compiler.codegen.targetPlatform=11\n")
        roots = 'output="classes/main"'
        if module == "app":
            roots += ' including="graph/|probe/|*.java|*.kt|api/" excluding="**/Excl?ded.java|api/internal/"'
        write(folder / ".classpath", f"""<classpath>
          {entry("code", extra=roots)}
          {entry("checks", test=True, extra='output="classes/test"')}
          <classpathentry kind="con" path="org.eclipse.jdt.launching.JRE_CONTAINER/org.eclipse.jdt.internal.debug.ui.launcher.StandardVMType/JavaSE-21"/>
          {orders.get(module, "")}
          <classpathentry kind="output" path="classes/default"/>
        </classpath>""")
    write(root / "app/code/masked/Mask.java", "package masked; public class Mask {}")
    write(root / "app/code/api/internal/Hidden.java", "package api.internal; public class Hidden {}")
    return probes(root, names, orders, jars, "app/code/graph/Excluded.java", ("masked.Mask", "api.internal.Hidden"))


def eclipse(home, base, root):
    # Only use a temporary copy. Keep the editor and its language server out of this process.
    install = base / "jdt"
    plugins = shutil.copytree(home / "plugins", install / "plugins")
    config = install / "configuration"
    template = next(home.glob("config_*/config.ini")).read_text()
    bundle = "checks_1.0.0.jar"
    lines = []
    for line in template.splitlines():
        if line.startswith("osgi.bundles="):
            bundles = [b for b in line.split("=", 1)[1].split(",") if "org.eclipse.jdt.ls.core_" not in b]
            line = "osgi.bundles=" + ",".join(bundles + ["reference:file:" + bundle + "@4"])
        if line.startswith("osgi."):
            lines.append(line)
    write(config / "config.ini", "\n".join(lines) + "\n")
    classes = base / "classes"
    manifest = write(base / "manifest", """Manifest-Version: 1.0
Bundle-ManifestVersion: 2
Bundle-Name: Project checks
Bundle-SymbolicName: checks;singleton:=true
Bundle-Version: 1.0.0
Require-Bundle: org.eclipse.core.runtime,org.eclipse.core.resources,org.eclipse.jdt.core,org.eclipse.jdt.launching
""")
    write(classes / "plugin.xml", """<plugin><extension id="projects" point="org.eclipse.core.runtime.applications">
    <application><run class="checks.EclipseProjects"/></application></extension></plugin>""")
    sp.run(["javac", "-proc:none", "-cp", plugins / "*", "-d", classes, COMPILER / "EclipseProjects.java"], check=True)
    sp.run(["jar", "cfm", plugins / bundle, manifest, "-C", classes, "."], check=True)
    sp.run(["java", f"-Duser.home={base}", f"-Dchecks.root={root}", "-jar",
            next(plugins.glob("org.eclipse.equinox.launcher_*.jar")), "-application", "checks.projects",
            "-configuration", config, "-data", base / "workspace", "-consoleLog"], check=True, timeout=90)
    actual = (root / "resolutions.tsv").read_text()
    assert actual == EXPECTED.read_text(), actual
    print("Matched the Eclipse Java builder")


def refresh(client, root, app):
    # A filtered file must stay hidden even when it has its own live overlay.
    excluded = root / "app/code/graph/Excluded.java"
    client.open(excluded.as_uri(), excluded.read_text())
    assert model(client, app, "graph.Excluded")["origin"] is None
    folder = root / "app/.classpath"
    old = folder.read_text()
    folder.write_text(old.replace("**/Excl?ded.java|", ""))
    wait_for(client, lambda: model(client, app, "graph.Excluded")["origin"] == "source")
    folder.write_text(old)
    wait_for(client, lambda: model(client, app, "graph.Excluded")["origin"] is None)
    client.close(excluded.as_uri())
    path = root / "core/.classpath"
    original = path.read_text()
    path.write_text(original.replace('"/JHidden"  exported="false"', '"/JHidden" exported="true"'))
    wait_for(client, lambda: model(client, app, "graph.HiddenApi")["origin"] == "source")
    path.write_text(original)
    wait_for(client, lambda: model(client, app, "graph.HiddenApi")["origin"] is None)
    desc = root / "core/.project"
    description = desc.read_text()
    desc.write_text(description.replace("JCore", "Renamed"))
    wait_for(client, lambda: "JCore" in model(client, app)["unresolved"])
    assert model(client, app, "graph.CoreApi")["origin"] is None
    assert not model(client, root / "base/code/graph/BaseApi.java")["incomplete"]
    desc.write_text(description)
    wait_for(client, lambda: model(client, app, "dep.PublicLib")["origin"] == "unmanaged")
    other = root / "jars/.project"
    original = other.read_text()
    other.write_text(original.replace("JJars", "JCore"))
    wait_for(client, lambda: "JCore" in model(client, app)["unresolved"])
    assert model(client, app, "graph.CoreApi")["origin"] is None
    assert not model(client, root / "base/code/graph/BaseApi.java")["incomplete"]
    other.write_text(original)
    wait_for(client, lambda: not model(client, app)["incomplete"])
    prefs = write(root / "app" / PREFS, "org.eclipse.jdt.core.compiler.source=1.8\n")
    wait_for(client, lambda: model(client, app)["release"] == 8)
    write(prefs.with_suffix(".tmp"), "org.eclipse.jdt.core.compiler.source=17\n"
          "org.eclipse.jdt.core.compiler.problem.enablePreviewFeatures=enabled\n").replace(prefs)
    wait_for(client, lambda: model(client, app)["release"] == 17 and model(client, app)["preview"])
    prefs.unlink()
    wait_for(client, lambda: model(client, app)["release"] == 21 and not model(client, app)["preview"])


def verify(root, cache, run):
    queries, types = create(root)
    expected = dict(line.split("\t") for line in EXPECTED.read_text().splitlines())
    assert set(queries) == set(expected)
    rows = [f"{q}\t{t}\t{t if t.split('.')[-1] in expected[q].split() else '-'}" for q in queries for t in types]
    caps = {"workspace": {"workspaceEdit": {"documentChanges": True}}}
    with Lsp(root=root, cache=cache, options={"trusted": False, "offline": True}, caps=caps) as client:
        client.ready()
        resolutions(client, root, "Eclipse", rows)
        live(client, root, run, refresh)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--jdtls", type=Path)
    ap.add_argument("--run", action="store_true")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        if args.jdtls:
            create(base / "reference")
            eclipse(args.jdtls.resolve(), base, base / "reference")
        verify(base / "projects", base / "cache", args.run)
