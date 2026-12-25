"""Check Java options and live Java/Scala edits against a clean sbt project."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from discovery import write, model, imported, locate
from lsp import Lsp


def fixture(root):
    write(root / "project/build.properties", "sbt.version=1.10.7\n")
    write(root / "build.sbt", '''ThisBuild / scalaVersion := "2.13.16"
ThisBuild / javacOptions ++= Seq("--release", "11")
lazy val app = project.dependsOn(core).settings(
  Test / javacOptions := Seq("--release=17"),
  Compile / unmanagedSourceDirectories += baseDirectory.value / "extra"
)
lazy val core = project
lazy val root = (project in file(".")).aggregate(app,core)
''')
    api = write(root / "core/src/main/java/lib/JavaApi.java",
        'package lib; public class JavaApi { public static String answer() { return "Hello".strip(); } }')
    greeting = write(root / "core/src/main/scala/lib/Greeting.scala",
        "package lib\nobject Greeting { def hello(): String = JavaApi.answer() }\n")
    job = write(root / "app/src/main/java/app/Use.java",
        "package app; class Use { String value=lib.Greeting.hello(); String from=Extra.extra(); }")
    extra = write(root / "app/extra/app/Extra.java",
        "package app; class Extra { static String extra(){return lib.JavaApi.answer();} }")
    test = write(root / "app/src/test/java/app/Check.java",
        'package app; record Check(String value) { String smoke(){return "%s".formatted(new Use().value) + lib.JavaApi.answer();} }')
    return api, greeting, job, extra, test


def verify(root, cache, offline):
    files = fixture(root)
    api, greeting, job, extra, test = files
    invalid = job.read_text().replace("Extra.extra()", '"%s".formatted(Extra.extra())')
    for fresh in True, False:
        options = {"trusted": fresh, "offline": offline or not fresh, "watchFiles": False}
        with Lsp(root=root, cache=cache, options=options) as client:
            if fresh:
                imported(client)
            else:
                assert "7 cached" in client.ready()["message"]
            for path in files:
                m = model(client, path)
                assert m["release"] == (17 if path == test else 11) and not m["incomplete"], (path, m)
                assert m["scope"] == ("test" if path == test else "main")
                errors = [d for d in client.diagnostics(path.as_uri()) if d["severity"] == 1]
                assert not errors, (path, errors)
            assert not model(client, job, "app.Check")["source"]
            locate(client, job, "hello", greeting)
            locate(client, greeting, "answer", api)
            locate(client, job, "extra", extra)
            locate(client, test, "Use", job)
            client.open(job.as_uri(), invalid)
            assert any("formatted" in d["message"] for d in client.diagnostics(job.as_uri()))
            client.change(job.as_uri(), job.read_text(), 2)
            client.open(greeting.as_uri(), greeting.read_text())
            client.change(greeting.as_uri(), greeting.read_text().replace("hello()", "hi()"), 2)
            assert any("hello" in d["message"] for d in client.diagnostics(job.as_uri()))
    assert not list(root.glob("*/target/scala-*/**/*.class")), "import compiled project sources"
    if offline:
        os.environ["COURSIER_MODE"] = "offline"
    command = ["sbt", "-batch", "app / Test / compile"]
    subprocess.run(command, cwd=root, check=True)
    for name, major in [("JavaApi", 55), ("Use", 55), ("Extra", 55), ("Check", 61)]:
        path, = root.glob(f"*/target/scala-*/**/{name}.class")
        assert int.from_bytes(path.read_bytes()[6:8], "big") == major
    job.write_text(invalid)
    result = subprocess.run(command, cwd=root, text=True, capture_output=True)
    assert result.returncode and "formatted" in result.stdout + result.stderr, result
    print("sbt main and test releases, live Scala calls, cache, extra roots and positive/negative compilation passed")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--offline", action="store_true")
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as work:
        base = Path(work).resolve()
        verify(base / "mixed project", base / "cache", args.offline)
