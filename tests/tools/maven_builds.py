"""Exercise a Maven reactor without packaging or installing its sibling artifacts."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from discovery import write, model, imported, locate, library
from fixtures import ROOT
from lsp import Lsp

def make(root):
    write(root / ".mvn/maven.config", "-q\n-Pmodern\n")
    write(root / "pom.xml", """<project><modelVersion>4.0.0</modelVersion>
  <groupId>example</groupId><artifactId>parent</artifactId><version>1.0</version><packaging>pom</packaging>
  <modules><module>lib</module><module>app</module></modules>
  <properties><maven.compiler.release>8</maven.compiler.release></properties>
  <profiles><profile><id>modern</id>
    <properties><maven.compiler.release>11</maven.compiler.release></properties>
  </profile></profiles>
  <build><plugins><plugin>
    <artifactId>maven-compiler-plugin</artifactId><version>3.13.0</version>
    <executions><execution><id>default-testCompile</id>
      <configuration><release>17</release></configuration>
    </execution></executions>
  </plugin></plugins></build>
</project>""")
    parent = """<project><modelVersion>4.0.0</modelVersion><parent>
    <groupId>example</groupId><artifactId>parent</artifactId><version>1.0</version>
  </parent>"""
    write(root / "lib/pom.xml", parent + """<artifactId>lib</artifactId>
  <build>
    <directory>out</directory>
    <sourceDirectory>code</sourceDirectory>
    <testSourceDirectory>checks</testSourceDirectory>
    <plugins>
      <plugin><artifactId>maven-jar-plugin</artifactId><version>3.4.1</version>
        <executions><execution><goals><goal>test-jar</goal></goals></execution></executions>
      </plugin>
      <plugin><groupId>org.codehaus.mojo</groupId><artifactId>build-helper-maven-plugin</artifactId>
        <version>3.6.1</version><executions>
          <execution><id>more</id><goals><goal>add-source</goal></goals>
            <configuration><sources><source>extra</source></sources></configuration>
          </execution>
        </executions>
      </plugin>
    </plugins>
  </build>
</project>""")
    write(root / "app/pom.xml", parent + """<artifactId>app</artifactId>
  <dependencies>
    <dependency><groupId>example</groupId><artifactId>lib</artifactId><version>1.0</version>
      <type>test-jar</type><scope>test</scope>
    </dependency>
    <dependency><groupId>org.apache.commons</groupId><artifactId>commons-lang3</artifactId>
      <version>3.14.0</version><scope>runtime</scope>
    </dependency>
  </dependencies>
</project>""")
    api = write(root / "lib/code/lib/Api.java",
                'package lib; public class Api { public String m() {return Extra.value().strip();} }')
    generated = write(root / "lib/extra/lib/Extra.java",
                      'package lib; public class Extra { public static String value() {return "ok";} }')
    fixture = write(root / "lib/checks/lib/Fixture.java",
                    'package lib; public record Fixture(int number) { public static int value() {return 1;} }')
    job = write(root / "app/src/main/java/app/Job.java", "package app; class Job {}")
    check = write(root / "app/src/test/java/app/Check.java",
                  'package app; class Check { int value = lib.Fixture.value(); '
                  'boolean valid = org.apache.commons.lang3.StringUtils.isNotBlank("ok"); }')
    return api, generated, fixture, job, check


def errors(client, doc):
    return [d["message"] for d in client.diagnostics(doc.as_uri()) if d["severity"] == 1]


def missing_artifact(root, cache, docs, repo):
    api, extra, fixture, app, check = docs
    pom = root / "app/pom.xml"
    original = pom.read_text()
    group = repo / "fixture/java-lsp"
    group.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="library-", dir=group) as tmp:
        artifact = Path(tmp).name
        gav = f"<groupId>fixture.java-lsp</groupId><artifactId>{artifact}</artifactId><version>1.0</version>"
        dependency = f"<dependency>{gav}<scope>test</scope></dependency>"
        pom.write_text(original.replace("</dependencies>", dependency + "</dependencies>"))
        for complete in False, True:
            if complete:
                directory = Path(tmp) / "1.0"
                write(directory / f"{artifact}-1.0.pom", f"<project><modelVersion>4.0.0</modelVersion>{gav}</project>")
                library(directory / f"{artifact}-1.0.jar", "Late")
            # Never send fixture-only coordinates to a public repository.
            with Lsp(root=root, cache=cache, options={"trusted": True, "offline": True, "watchFiles": False}) as client:
                imported(client, "Imported 4 ")
                status = model(client, check, "dep.Late")
                assert not status["stale"] and status["incomplete"] != complete, status
                assert status["unresolved"] == ([] if complete else [f"fixture.java-lsp:{artifact}:1.0"]), status
                assert bool(status["archive"]) == complete
                assert model(client, check, "org.apache.commons.lang3.StringUtils")["archive"]
                assert all(not model(client, p)["incomplete"] for p in (app, api, extra, fixture))
                locate(client, check, "Fixture", fixture)
        pom.write_text(original)
    print("Maven partial classpath and offline recovery without a project edit passed")


def linked(root, cache):
    _, _, old, app, check = make(root)
    lib = root.parent / "sibling"
    (root / "lib").rename(lib)
    pom = root / "pom.xml"
    pom.write_text(pom.read_text().replace("<module>lib", "<module>../sibling"))
    pom = lib / "pom.xml"
    pom.write_text(pom.read_text().replace("</parent>", f"<relativePath>../{root.name}/pom.xml</relativePath></parent>"))
    fixture = lib / old.relative_to(root / "lib")
    for mode in "fresh", "cached", "untrusted":
        with Lsp(root=root, cache=cache, options={"trusted": mode != "untrusted",
                 "offline": True, "watchFiles": False}) as client:
            if mode == "fresh":
                imported(client, "Imported 4 ")
            else:
                assert "4 cached" in client.ready()["message"]
            assert not model(client, app, "lib.Fixture")["source"]
            m = model(client, check, "lib.Fixture")
            if mode == "untrusted":
                assert m["incomplete"] and not m["source"], m
            else:
                assert not m["incomplete"] and not errors(client, check), m
                locate(client, check, "Fixture", fixture)
                assert model(client, fixture)["release"] == 17
    print("Maven sibling module navigation, classifier visibility, cache and trust passed")


def verify(root, cache, offline):
    repo = ROOT / "repo"
    os.environ["JAVA_TOOL_OPTIONS"] = f'"-Dmaven.repo.local={repo}"'
    files = make(root)
    api, extra, fixture, app, check = files
    negative = check.read_text().replace("int value", "lib.Api hidden; int value")
    for mode in "fresh", "cached", "profile":
        if mode == "profile":
            write(root / ".mvn/maven.config", "-q\n")
        options = {"trusted": mode != "cached", "offline": offline or mode != "fresh", "watchFiles": False}
        with Lsp(root=root, cache=cache, options=options) as client:
            if mode == "cached":
                assert "4 cached" in client.ready()["message"]
            else:
                imported(client, "Imported 4 ")
            for path in files:
                status = model(client, path)
                main = path in (api, extra, app)
                release = (8 if mode == "profile" else 11) if main else 17
                assert not status["incomplete"] and status["release"] == release, (path, status)
                assert status["scope"] == ("main" if main else "test")
                failures = errors(client, path)
                if mode == "profile" and path == api:
                    assert len(failures) == 1 and "strip" in failures[0], failures
                else:
                    assert not failures, (path, failures)
            locate(client, api, "Extra", extra)
            locate(client, check, "Fixture", fixture)
            assert not model(client, app, "lib.Fixture")["source"]
            assert not model(client, check, "lib.Api")["source"]
            dependency = "org.apache.commons.lang3.StringUtils"
            assert not model(client, app, dependency)["archive"]
            assert model(client, check, dependency)["coordinates"] == "org.apache.commons:commons-lang3:3.14.0"
            client.open(check.as_uri(), negative)
            assert any("Api" in e for e in errors(client, check))
        assert not list(root.rglob("*.class")), "import must not invoke compilation"

    # Independently compile the same positive and negative inputs with Maven.
    write(root / ".mvn/maven.config", "-q\n-Pmodern\n")
    missing_artifact(root, cache, files, repo)
    command = ["mvn", "-B", "-ntp", "test-compile"]
    if offline:
        command.append("--offline")
    subprocess.run(command, cwd=root, check=True)
    for rel, major in [("lib/out/classes/lib/Extra.class", 55),
                       ("lib/out/test-classes/lib/Fixture.class", 61),
                       ("app/target/test-classes/app/Check.class", 61)]:
        assert int.from_bytes((root / rel).read_bytes()[6:8], "big") == major
    check.write_text(negative)
    if not offline:
        command.append("--offline")
    result = subprocess.run(command, cwd=root, text=True, capture_output=True)
    assert result.returncode and "Api" in result.stdout + result.stderr, result
    print("Maven profile, custom roots, runtime scope, test-only reactor JAR and positive/negative compilation passed")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--offline", action="store_true")
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as work:
        base = Path(work).resolve()
        verify(base / "reactor", base / "cache", args.offline)
        linked(base / "aggregator", base / "cache")
