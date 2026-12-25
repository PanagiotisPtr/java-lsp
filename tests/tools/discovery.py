"""Import clean projects over stdio. Keep the workspace, model and user tooling separate."""
import os
import subprocess
import tempfile
import time
import zipfile
from unittest.mock import patch
from urllib.parse import unquote, urlparse
from pathlib import Path

from lsp import Lsp, at


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    return path


def model(client, path, name=None):
    return client.call("javaLsp/projectModel", {"textDocument": {"uri": path.as_uri()}, "className": name})


def imported(client, expected="Imported "):
    message = client.wait("window/logMessage", lambda p: p["message"].startswith(
        ("Build import failed", "Imported ")))["message"]
    assert message.startswith(expected), message


def locate(client, path, needle, dest, token=None):
    result = client.call("textDocument/definition", at(path.as_uri(), path.read_text(), needle))
    assert result and result["uri"] == dest.as_uri(), (needle, result, dest)
    assert result["range"]["start"] == at("", dest.read_text(), token or needle)["position"], result


def wait_for(client, predicate):
    end = time.monotonic() + 15
    while not predicate():
        assert time.monotonic() < end, client.notes[-6:]
        time.sleep(.04)


def classes(root, cache):
    output = root / "vendor/classes"
    api = root.parent / "compile/lib/Api.java"
    original = """package lib;
public class Api<T> {
    public T first(T item) { return item; }
    public static String description() { return "api"; }
    public static class Inner { public long number; }
}
"""

    def compile_api(method="first"):
        write(api, original.replace("first(", method + "("))
        subprocess.run(["javac", "-parameters", "--release", "11", "-proc:none",
                        "-d", str(output), str(api)], check=True)

    compile_api()
    app = write(root / "src/main/java/app/Use.java", 'package app; import lib.Api; class Use { '
                'String value = new Api<String>().first("hey"); long n = new Api.Inner().number; }')
    code = app.read_text()
    uri = app.as_uri()

    def jump(client, source=False):
        assert Path(model(client, app, "lib.Api")["archive"]) == output
        assert not [d for d in client.diagnostics(uri) if d["severity"] == 1]
        loc = client.call("textDocument/definition", at(uri, code, "first"))
        if isinstance(loc, list):
            loc, = loc
        path = Path(unquote(urlparse(loc["uri"]).path))
        text = path.read_text()
        assert "T first(T item)" in text and not path.stat().st_mode & 0o222, text
        assert (text == original) == source
        assert loc["range"]["start"] == at("", text, "first")["position"]

    caps = {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": True}}}
    options = {"trusted": False, "offline": True, "classpath": ["vendor/classes"]}
    with Lsp(root=root, cache=cache, options=options, caps=caps) as client:
        client.ready()
        client.open(uri, code)
        jump(client)
        compile_api("other")
        wait_for(client, lambda: any("first" in d["message"] for d in client.diagnostics(uri)))
        for p in (output / "lib").glob("*.class"):
            p.unlink()
        (output / "lib").rmdir()
        output.rmdir()
        wait_for(client, lambda: model(client, app, "lib.Api")["origin"] is None)
        assert "classes" in model(client, app)["unresolved"]
        compile_api()
        wait_for(client, lambda: model(client, app, "lib.Api")["origin"] == "classpath")
        jump(client)
    with zipfile.ZipFile(root / "vendor/source.zip", "w") as archive:
        archive.write(api, "lib/Api.java")
    library(root / "vendor/only-test.jar", "TestOnly")
    library(output / "unrelated.jar", "Hidden")
    eclipse_file = write(root / ".classpath", """<classpath>
    <classpathentry kind="lib" path="vendor/classes" sourcepath="vendor/source.zip"/>
    <classpathentry kind="lib" path="vendor/only-test.jar" test="true"/>
    </classpath>""")
    test = write(root / "src/test/java/app/Tests.java", "package app; class Tests { dep.TestOnly t; }")
    with Lsp(root=root, cache=cache, options={"trusted": False}) as client:
        client.ready()
        jump(client, source=True)
        assert model(client, test, "dep.TestOnly")["archive"]
        assert not model(client, app, "dep.TestOnly")["archive"]
        assert not model(client, test, "dep.Hidden")["archive"]
    eclipse_file.unlink()
    write(root / "settings.gradle", "rootProject.name='shop'")
    write(root / "build.gradle", "plugins { id 'java' }\ndependencies { implementation files('vendor/classes') }\n")
    for first in True, False:
        with Lsp(root=root, cache=cache, options={"trusted": first, "offline": True, "watchFiles": False}) as client:
            if first:
                imported(client, "Imported 2 ")
            else:
                assert "2 cached" in client.ready()["message"]
            jump(client)
    print("Compiled directories passed for explicit, Eclipse and Gradle classpaths, including live recompilation")


def linked(root, cache):
    lib = root.parent / "sibling"
    settings = write(root / "settings.gradle", "rootProject.name='shop'\nincludeBuild('../sibling')\n")
    build = write(root / "build.gradle", "plugins { id 'java' }\ndependencies { implementation 'demo:tool:1.0' }\n")
    write(lib / "settings.gradle", "rootProject.name='tool'\n")
    config = write(lib / "build.gradle", """plugins { id 'java-library' }
group='demo'
version='1.0'
tasks.withType(JavaCompile).configureEach { options.release=11 }
sourceSets.main.java.srcDirs('alias', 'optional/code')
""")
    helper = write(lib / "src/main/java/example/Helper.java",
                   "package example; public class Helper { public static int run(){return 2;} }")
    app = write(root / "src/main/java/example/Job.java",
                "package example; public class Job { int test(){return Helper.run();} }")
    write(lib / "misc/Secret.java", "package misc; public class Secret {}")
    write(lib / "src/main/resources/SecretData.java", "class SecretData {}")
    other = write(root.parent / "unrelated/Secret.java", "package unrelated; public class Secret {}")
    (lib / "alias").symlink_to(other.parent)

    def start(trusted=True, watch=False):
        caps = {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": True}}}
        return Lsp(root=root, cache=cache, caps=caps,
                   options={"trusted": trusted, "offline": True, "watchFiles": watch})

    def check(client, release=11):
        assert model(client, helper)["release"] == release
        m = model(client, app, "example.Helper")
        assert m["origin"] == "source" and not m["incomplete"], m
        assert m["dependencyTarget"] in m["sourceDependencies"]
        locate(client, app, "run", helper)
        assert not client.call("workspace/symbol", {"query": "Secret"})
        assert not [d for d in client.diagnostics(app.as_uri()) if d["severity"] == 1]

    with start() as client:
        imported(client, "Imported 4 ")
        check(client)
    with start(False) as client:
        assert "4 cached" in client.ready()["message"]
        m = model(client, app, "example.Helper")
        assert m["source"] is None and m["incomplete"], m
        assert not client.call("workspace/symbol", {"query": "Helper"})

    with start(watch=True) as client:
        assert "4 cached" in client.ready()["message"]
        check(client)
        helper.write_text("\n" + helper.read_text())
        position = at(app.as_uri(), app.read_text(), "run")
        wait_for(client, lambda: client.call("textDocument/definition", position)["range"]["start"]["line"] == 1)
        new = write(lib / "optional/code/example/NewApi.java", "package example; public class NewApi {}")
        wait_for(client, lambda: model(client, app, "example.NewApi")["origin"] == "source")
        assert model(client, app, "example.NewApi")["source"]["uri"] == new.as_uri()
        config.write_text(config.read_text().replace("release=11", "release=17"))
        wait_for(client, lambda: model(client, helper)["release"] == 17)
        check(client, 17)
        client.open(helper.as_uri(), helper.read_text())
        client.change(helper.as_uri(), helper.read_text().replace("run()", "other()"), 2)
        assert any("run" in d["message"] for d in client.diagnostics(app.as_uri()))
    settings.write_text("rootProject.name='shop'\n")
    build.write_text("plugins { id 'java' }\n")
    with start() as client:
        imported(client, "Imported 2 ")
        assert not client.call("workspace/symbol", {"query": "Helper"})
    print("Linked builds passed clean navigation, trust boundaries, watched edits, release changes and removal")


def composite(root, cache):
    lib = root / "library"
    engine = lib / "engine"
    write(root / "settings.gradle", "rootProject.name='app'\nincludeBuild('library')\n")
    write(root / "build.gradle", """plugins { id 'java' }
dependencies {
    implementation 'demo:tool:1.0'
    testImplementation(testFixtures('demo:tool:1.0'))
}
tasks.withType(JavaCompile).configureEach { options.release=17 }
""")
    write(lib / "settings.gradle", "rootProject.name='tool'\nincludeBuild('engine')\n")
    config = write(lib / "build.gradle", """plugins { id 'java-library'; id 'java-test-fixtures' }
group='demo'
version='1.0'
dependencies { api 'demo:engine:1.0' }
tasks.withType(JavaCompile).configureEach { options.release=11 }
sourceSets.main.java.srcDir('gen/custom')
""")
    write(engine / "settings.gradle", "rootProject.name='engine'\n")
    write(engine / "build.gradle", """plugins { id 'java-library' }
group='demo'
version='1.0'
tasks.withType(JavaCompile).configureEach { options.release=11 }
""")
    api = write(engine / "src/main/java/api/Engine.java", "package api; public class Engine {}")
    helper = write(lib / "src/main/java/lib/Helper.java",
                   'package lib; public class Helper { public static String label() {return "ok";} }')
    generated = write(lib / "gen/custom/lib/Generated.java", "package lib; public class Generated {}")
    fixture = write(lib / "src/testFixtures/java/lib/Fixture.java", "package lib; public class Fixture {}")
    write(lib / "src/test/java/lib/Private.java", "package lib; public class Private {}")
    app = write(root / "src/main/java/app/Use.java",
                "package app; import lib.Helper; class Use { api.Engine e; lib.Generated g; "
                "String get() {return Helper.label();}}")
    test = write(root / "src/test/java/app/Check.java",
                 "package app; import lib.Helper; class Check { lib.Fixture f; String get(){return Helper.label();}}")

    def start(trusted=True):
        return Lsp(root=root, cache=cache, options={"trusted": trusted, "offline": True, "watchFiles": False})

    def check(client, release=11):
        library = model(client, helper)
        assert Path(library["buildRoot"]) == lib and library["release"] == release, library
        for path in app, test:
            status = model(client, path, "lib.Helper")
            assert status["release"] == 17 and status["origin"] == "source", status
            assert status["dependencyTarget"] == library["target"] in status["sourceDependencies"]
            assert status["source"]["uri"] == helper.as_uri() and not status["archive"]
            assert not status["stale"] and not status["incomplete"], status
            assert model(client, path, "lib.Private")["source"] is None
            assert model(client, path, "java.lang.String")["origin"] == "jdk"
            locate(client, path, "label", helper)
            errors = [d for d in client.diagnostics(path.as_uri()) if d["severity"] == 1]
            assert not errors, errors
        assert model(client, app, "lib.Fixture")["source"] is None
        locate(client, test, "Fixture", fixture)
        locate(client, app, "Engine", api)
        locate(client, app, "Generated", generated)

    with start() as client:
        client.open(app.as_uri(), app.read_text())
        imported(client, "Imported 7 ")
        check(client)
        client.open(helper.as_uri(), helper.read_text())
        client.change(helper.as_uri(), helper.read_text().replace("label()", "other()"), 2)
        assert any("label" in d["message"] for d in client.diagnostics(app.as_uri()))
    with start(False) as client:
        assert "7 cached" in client.ready()["message"]
        check(client)
    # Changing a producer invalidates its consumer. Preserve the last working graph on failure.
    original = config.read_text()
    config.write_text("throw new GradleException('intentionally invalid')\n")
    with start() as client:
        imported(client, "Build import failed")
        status = model(client, app, "lib.Helper")
        assert status["stale"] and status["incomplete"], status
        locate(client, app, "label", helper)
    config.write_text(original.replace("release=11", "release=17"))
    with start() as client:
        imported(client, "Imported 7 ")
        check(client, 17)
    assert not list(root.rglob("*.class"))
    print("Gradle composite passed on clean import, live edit, cached restart, failed sync and recovery")


def library(jar, name, members=""):
    """Compile one dependency outside of the workspace."""
    with tempfile.TemporaryDirectory() as work:
        source = write(Path(work) / f"{name}.java", f"package dep; public class {name} {{{members}}}")
        subprocess.run(["javac", "-proc:none", "--release", "11", "-d", work, source], check=True)
        jar.parent.mkdir(parents=True, exist_ok=True)
        entry = f"dep/{name}.class"
        with zipfile.ZipFile(jar, "w") as archive:
            archive.write(Path(work) / entry, entry)


def unmanaged(root, cache):
    cases = []
    for name, folder, release in [("one", "lib/sdk/v1", 11), ("two", "libs", 17), ("three", "jars", 21)]:
        area = root / name
        jar = area / folder / "data.jar"
        library(jar, "Thing", f"public int {name}() {{return {release};}}")
        write(area / ".java-version", str(release))
        src = area / "src/main/java/p"
        helper = write(src / "Helper.java", "package p; class Helper { String name(){return null;} }")
        app = write(src / "Main.java", "package p; class Main { dep.Thing data; Helper h; "
                    f"int run() {{ return data.{name}(); }} }}")
        cases.append((area, release, app, helper, jar))

    for with_build in False, True:
        if with_build:
            write(root / "broken/settings.gradle", "rootProject.name='broken'")
        with Lsp(root=root, cache=cache, options={"trusted": False, "watchFiles": False}) as client:
            client.ready()
            for area, release, app, helper, jar in cases:
                status = model(client, app, "dep.Thing")
                assert status["release"] == release and status["origin"] == "unmanaged", status
                assert status["localRoot"].rstrip("/") == area.as_uri(), status
                assert Path(status["archive"]) == jar and not status["incomplete"], status
                locate(client, app, "Helper", helper)
                assert not [d for d in client.diagnostics(app.as_uri()) if d["severity"] == 1]
                code = app.read_text()
                items = client.call("textDocument/completion",
                                    at(app.as_uri(), code, code.index("data.") + len("data.")))["items"]
                labels = {item["label"] for item in items}
                assert labels.intersection({"one", "two", "three"}) == {area.name}, labels
    print("Independent unmanaged projects passed with duplicate classes, distinct JAR APIs and Java versions")


def vscode(root, cache):
    member = 'public String label() { return "primary"; }'
    lib = root / "vendor"
    first, second = lib / "current/v2/tool.jar", lib / "a/prior.jar"
    library(first, "Tool", member)
    library(second, "Tool", "public int old() {return 1;}")
    library(lib / "archive/discard.jar", "Discard")
    library(root / "lib/default.jar", "Other")
    library(lib / "original.jar", "Attachment")
    source = f"package dep;\npublic class Tool {{ {member} }}\n"
    with zipfile.ZipFile(lib / "original.jar", "a") as archive:
        archive.writestr("dep/Tool.java", source)
    data = root.parent / "shared dependencies"
    library(data / "external.jar", "Outside")
    (lib / "link").symlink_to(data, target_is_directory=True)
    (lib / "linked.jar").symlink_to(data / "external.jar")
    write(root / "docs/Conflicting.java", "package app; class Helper {}")
    write(root / "src/generated/Helper.java", "package app; class Helper {}")
    helper = write(root / "build/source/app/Helper.java", "package app; class Helper { int n; }")
    app = write(root / "src/app/Main.java", "package app; class Main { Helper h; dep.Tool t; "
                "String run() { return t.label(); } }")
    text = r'''{
        // Variables in unrelated settings are data only.
        "homepage": "https://example.invalid/a/*b*/",
        "java.configuration.runtimes": [{"name": "JavaSE-11", "default": true}],
        "java.project.sourcePaths": ["src", "build/source", "pending",],
        "java.project.outputPath": "src/generated",
        "java.project.referencedLibraries": {
            "include": ["vendor/current/**/t?ol.jar", "vendor/**/*.jar",],
            "exclude": ["vendor/{archive,temp}/**"], /* nested archive */
            "sources": {"vendor/current/v2/tool.jar": "vendor/original.jar"},
        },
    }'''
    settings = write(root / ".vscode/settings.json", text)
    options = {"trusted": False, "offline": True}
    with Lsp(root=root, cache=cache, options=options) as client:
        client.ready()
        client.open((root / "scratch/Helper.java").as_uri(), "package app; class Helper {}")
        pending = root / "pending/app/New.java"
        client.open(pending.as_uri(), "package app; class New {}")
        status = model(client, app, "dep.Tool")
        assert status["archive"] == str(first) and status["shadowed"] == [str(second)], status
        assert status["release"] == 11 and not status["incomplete"], status
        assert set(status["sourceRoots"]) == {(root / p).as_uri() + "/" for p in ["src", "build/source", "pending"]}
        assert model(client, app, "app.New")["source"]["uri"] == pending.as_uri()
        for name in "Discard", "Other", "Outside", "Attachment":
            assert model(client, app, "dep." + name)["origin"] is None, name
        locate(client, app, "Helper", helper)
        assert not [d for d in client.diagnostics(app.as_uri()) if d["severity"] == 1]
        loc = client.call("textDocument/definition", at(app.as_uri(), app.read_text(), "label"))
        if isinstance(loc, list):
            loc, = loc
        dest = Path(unquote(urlparse(loc["uri"]).path))
        assert dest.read_text() == source and not dest.stat().st_mode & 0o222, dest
        assert loc["range"]["start"] == at("", source, "label")["position"], loc
        archive = lib / "original.jar"
        outside = archive.rename(data / "copy.jar")
        archive.symlink_to(outside)
        local = client.call("textDocument/definition", at(app.as_uri(), app.read_text(), "label"))
        if isinstance(local, list):
            local, = local
        assert "Source code is unavailable" in Path(unquote(urlparse(local["uri"]).path)).read_text()
        archive.unlink()
        outside.rename(archive)
        settings.write_text('{"java.project.referencedLibraries": ["vendor/a/*.jar", "new/**/*.jar"]}')
        wait_for(client, lambda: model(client, app, "dep.Tool")["archive"] == str(second))
        assert not model(client, app, "dep.Tool")["shadowed"]
        library(root / "new/v1/later.jar", "Later")
        wait_for(client, lambda: model(client, app, "dep.Later")["origin"] == "unmanaged")
    settings.write_text('{"java.project.referencedLibraries": ["../shared dependencies/**/*.jar"]}')
    caps = {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": True}}}
    for trust in False, True, False:
        with Lsp(root=root, cache=cache, options=dict(options, trusted=trust), caps=caps) as client:
            client.ready()
            status = model(client, app, "dep.Outside")
            assert bool(status["origin"]) == trust and status["incomplete"] != trust, status
            if trust:
                library(data / "more/new.jar", "Additional")
                wait_for(client, lambda: model(client, app, "dep.Additional")["origin"] == "unmanaged")
    settings.write_text(text)
    with Lsp(root=root, cache=cache, options=dict(options, classpath=[str(second)])) as client:
        client.ready()
        assert model(client, app, "dep.Tool")["archive"] == str(second)
        assert model(client, app)["sourceRoots"] is None
    write(root / "pom.xml", "<project/>")
    with Lsp(root=root, cache=cache, options=options) as client:
        client.ready()
        assert model(client, app, "dep.Tool")["origin"] is None
        assert model(client, app)["sourceRoots"] is None
    print("VS Code Java settings passed for ordered globs, overrides, source roots, attachments, trust and live updates")


def eclipse(root, cache):
    library(root / "vendor/sdk.jar", "Tool")
    library(root / "lib/old.jar", "Old")
    write(root / ".classpath", """<classpath>
    <classpathentry kind="src" path="src"/>
    <classpathentry kind="src" path="checks"><attributes>
      <attribute name="test" value="true"/></attributes></classpathentry>
    <classpathentry kind="lib" path="vendor/sdk.jar"/>
    <classpathentry kind="lib" path="vendor/test.jar" sourcepath="vendor/original.zip">
      <attributes><attribute name="test" value="true"/></attributes></classpathentry>
    </classpath>""")
    app = write(root / "src/p/App.java", "package p; class App { dep.Tool t; }")
    test = root / "checks/p/Check.java"
    code = "package p; class Check { dep.Tool t; dep.Test v; App a; String call() { return v.label(); } }"
    for complete in False, True:
        if complete:
            member = 'public String label() { return "fixture"; }'
            library(root / "vendor/test.jar", "Test", member)
            with zipfile.ZipFile(root / "vendor/original.zip", "w") as archive:
                archive.writestr("dep/Test.java", f"package dep; public class Test {{{member}}}")
        with Lsp(root=root, cache=cache, options={"trusted": False, "watchFiles": False}) as client:
            client.ready()
            client.open(test.as_uri(), code)
            assert not test.parent.exists()
            main = model(client, app, "dep.Tool")
            assert main["scope"] == "main" and main["origin"] == "unmanaged" and not main["incomplete"]
            for name in "dep.Test", "p.Check", "dep.Old":
                assert model(client, app, name)["origin"] is None
            checks = model(client, test, "dep.Test")
            assert checks["scope"] == "test" and checks["incomplete"] != complete, checks
            assert checks["unresolved"] == ([] if complete else ["test.jar"])
            assert model(client, test, "p.App")["source"]["uri"] == app.as_uri()
            assert model(client, test, "dep.Tool")["origin"] == "unmanaged"
            if complete:
                assert not [d for d in client.diagnostics(test.as_uri()) if d["severity"] == 1]
                target = client.call("textDocument/definition", at(test.as_uri(), code, "label"))
                if isinstance(target, list):
                    assert len(target) == 1, target
                    target = target[0]
                source = Path(unquote(urlparse(target["uri"]).path)).read_text()
                assert member in source and target["range"]["start"] == at("", source, "label")["position"]
    print("Eclipse test scope passed for an unsaved source root, missing test JAR and local source attachment")


def external(root, cache):
    repo = root.parent / "maven-local"
    helper = repo / "dev/fixture/helper/1.0/helper-1.0.jar"
    vendor = root.parent / "shared library"
    other = vendor / "other.jar"
    direct = root.parent / "sdk/tools.jar"
    member = 'public String label() { return "test"; }'
    library(root / "vendor/local.jar", "Local")
    for jar, name in [(helper, "Helper"), (other, "Other"), (direct, "Tool")]:
        library(jar, name, member)
        source = f"package dep;\npublic class {name} {{ {member} }}\n"
        if name == "Other":
            file = write(vendor / "src/dep/Other.java", source)
        else:
            with zipfile.ZipFile(jar.with_suffix(".zip"), "w") as archive:
                archive.writestr(f"dep/{name}.java", source)
    write(root / ".project", f"""<projectDescription><linkedResources><link>
    <name>shared</name><locationURI>{vendor.as_uri()}</locationURI>
    </link></linkedResources></projectDescription>""")
    write(root / ".classpath", f"""<classpath>
    <classpathentry kind="lib" path="vendor/local.jar"/>
    <classpathentry kind="var" path="M2_REPO/{helper.relative_to(repo)}"
        sourcepath="M2_REPO/{helper.relative_to(repo).with_suffix('.zip')}"/>
    <classpathentry kind="lib" path="shared/other.jar" sourcepath="shared/src"/>
    <classpathentry kind="lib" path="{direct}" sourcepath="../sdk/tools.zip"/>
    </classpath>""")
    code = ("package app; class Use { String labels(){ return new dep.Other().label() + "
            "new dep.Helper().label() + new dep.Tool().label(); } }")
    app = write(root / "src/main/java/app/Use.java", code)

    def jump(name, original=True):
        pos = at(app.as_uri(), code, code.index("label()", code.index(name)))
        loc = client.call("textDocument/definition", pos)
        if isinstance(loc, list):
            loc, = loc
        dest = Path(unquote(urlparse(loc["uri"]).path))
        text = dest.read_text()
        assert (member in text) == original and not dest.stat().st_mode & 0o222, text
        assert loc["range"]["start"] == at("", text, "label")["position"], loc
        return dest

    caps = {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": True}}}
    for trust in False, True, False:
        options = {"trusted": trust, "offline": True}
        with patch.dict(os.environ, M2_REPO=str(repo)), Lsp(root=root, cache=cache, options=options, caps=caps) as client:
            client.ready()
            assert model(client, app, "dep.Local")["origin"] == "unmanaged"
            for name in "Helper", "Other", "Tool":
                status = model(client, app, f"dep.{name}")
                assert bool(status["origin"]) == trust and status["incomplete"] != trust, status
                assert set(status["unresolved"]) == (set() if trust else {helper.name, other.name, direct.name})
            if trust:
                jump("Helper")
                jump("Tool")
                old = jump("Other")
                file.write_text("// moved\n" + file.read_text())
                new = jump("Other")
                assert new != old and new.read_text() == file.read_text()
                outside = write(root.parent / "unrelated/Other.java", file.read_text())
                file.unlink()
                file.symlink_to(outside)
                assert "Source code is unavailable" in jump("Other", False).read_text()
                library(direct, "Replacement")
                wait_for(client, lambda: model(client, app, "dep.Replacement")["origin"] == "unmanaged")
                assert model(client, app, "dep.Tool")["origin"] is None
    print("External Eclipse JARs, variables, source attachments, trust changes and library replacements passed")


def partial(root, cache):
    write(root / "settings.gradle", "rootProject.name='partial'")
    write(root / "build.gradle", """plugins { id 'java' }
repositories { maven { url = uri('../repo') } }
dependencies {
    implementation files('libs/ok.jar')
    testImplementation files('libs/late.jar')
    testImplementation 'demo:tool:1.0'
}
""")
    library(root / "libs/ok.jar", "Ready")
    app = write(root / "src/main/java/app/Use.java", "package app; class Use { dep.Ready ready; }")
    test = write(root / "src/test/java/app/Check.java",
                 "package app; class Check { Use use; dep.Ready ready; dep.Tool tool; dep.Late late; }")

    def start(trusted=True):
        return Lsp(root=root, cache=cache, options={"trusted": trusted, "offline": True, "watchFiles": False})

    def check(client, complete):
        for path in app, test:
            status = model(client, path, "dep.Ready")
            assert status["origin"] == "build" and status["archive"].endswith("ok.jar"), status
            assert not status["stale"] and status["incomplete"] == (path == test and not complete), status
            missing = set(status["unresolved"])
            assert missing == ({"demo:tool:1.0", "late.jar"} if status["incomplete"] else set()), status
            assert not [d for d in client.diagnostics(path.as_uri()) if d["severity"] == 1]
        locate(client, test, "Use", app)
        client.open(app.as_uri(), app.read_text().replace("Ready", "BadType"))
        assert any("BadType" in d["message"] for d in client.diagnostics(app.as_uri()))
        assert not model(client, app, "dep.Tool")["origin"]

    with start() as client:
        imported(client, "Imported 2 ")
        check(client, False)
    with start(False) as client:
        assert "2 cached" in client.ready()["message"]
        check(client, False)
    # A missing repository artifact can appear without a build file changing.
    dest = root.parent / "repo/demo/tool/1.0"
    write(dest / "tool-1.0.pom", "<project><modelVersion>4.0.0</modelVersion><groupId>demo</groupId>"
          "<artifactId>tool</artifactId><version>1.0</version></project>")
    library(dest / "tool-1.0.jar", "Tool")
    library(root / "libs/late.jar", "Late")
    with start() as client:
        imported(client, "Imported 2 ")
        check(client, True)
        assert model(client, test, "dep.Tool")["origin"] == "build"
    # A separate broken build must not turn off diagnostics in this one.
    write(root / "other/settings.gradle", "throw new GradleException('independent broken build')")
    other = write(root / "other/src/main/java/Other.java", "class Other {}")
    with start() as client:
        imported(client, "Build import failed")
        assert model(client, other)["stale"]
        check(client, True)
    print("Gradle partial resolution passed with local JARs, offline recovery and independent build failure")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        unmanaged(base / "unmanaged", base / "cache")
        vscode(base / "vscode [a]", base / "cache")
        eclipse(base / "eclipse", base / "cache")
        external(base / "external", base / "cache")
        composite(base / "app", base / "cache")
        partial(base / "partial", base / "cache")
        linked(base / "linked", base / "cache")
        classes(base / "classes", base / "cache")
