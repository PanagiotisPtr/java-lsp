"""Check Maven-selected JDKs independently from target API releases and compiler output."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

from discovery import write, model, imported, wait_for
from fixtures import ROOT
from lsp import Lsp
from maven_builds import errors


def jdk(version, variable):
    return f"""<toolchain><type>jdk</type>
    <provides><version>{version}</version><vendor>test-lsp</vendor></provides>
    <configuration><jdkHome>${{env.{variable}}}</jdkHome></configuration></toolchain>"""


def toolchain(goal, config=""):
    return f"""<plugin><artifactId>maven-toolchains-plugin</artifactId><version>3.2.0</version>
        <executions><execution><goals><goal>{goal}</goal></goals></execution></executions>
        {f'<configuration>{config}</configuration>' if config else ''}
    </plugin>"""


def selector(version, vendor="test-lsp"):
    return f"<jdkToolchain><vendor>{vendor}</vendor><version>{version}</version></jdkToolchain>"


def verify(base, name, expected, offline, *, plugin="", main="", test="", prop="", flags=""):
    root, cache = base / name, base / "cache"
    user = write(base / "config/user tools.xml", "<toolchains>" + jdk("11", "JDK11")
                 + jdk("17.0.4", "MAIN_JDK") + "</toolchains>")
    global_file = write(base / "config/shared.xml", "<toolchains>" + jdk("25", "JDK25") + "</toolchains>")
    config = write(root / ".mvn/maven.config", f"-q\n-t\n{user}\n-gt\n{global_file}\n{flags}")
    write(root / "pom.xml", f"""<project><modelVersion>4.0.0</modelVersion>
    <groupId>example</groupId><artifactId>{name}</artifactId><version>1</version>
    <properties>{prop}</properties>
    <build><plugins>{plugin}
      <plugin><artifactId>maven-compiler-plugin</artifactId><version>3.13.0</version>
        <configuration><release>11</release>{main}</configuration>
        <executions><execution><id>default-testCompile</id>
          <configuration><release>17</release>{test}</configuration>
        </execution></executions>
      </plugin>
    </plugins></build></project>""")
    app = write(root / "src/main/java/Main.java", 'class Main { String text = "sample".strip(); }')
    check = write(root / "src/test/java/Test.java", 'record Test(String text) { static String msg = "x".formatted(); }')
    caps = {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": True}}}
    options = {"trusted": True, "offline": offline, "watchFiles": name == "override"}
    if name == "override":
        with Lsp(root=root, cache=cache, options={**options, "trusted": False}) as client:
            client.ready()
            assert model(client, app)["scope"] is None
    with Lsp(root=root, cache=cache, caps=caps, options=options) as client:
        imported(client)
        for doc, level in [(app, 11), (check, 17)]:
            current = model(client, doc)
            assert current["release"] == level and not current["stale"], current
            missing = expected is None
            incompatible = name == "incompatible" and doc == check
            assert current["incomplete"] == (missing or incompatible), current
            if missing:
                assert "Maven JDK toolchain" in current["unresolved"], current
            elif incompatible:
                assert any("requested Java release" in e for e in current["unresolved"]), current
            else:
                assert not errors(client, doc), errors(client, doc)
        selection = [Path(model(client, doc)["jdk"]).resolve() for doc in (app, check)]
        if name == "override":
            # A change in the external file must refresh the model while
            # leaving the unsaved, intentionally invalid editor buffer intact.
            client.open(app.as_uri(), app.read_text())
            client.change(app.as_uri(), app.read_text().replace("strip", "formatted"), 2)
            original = user.read_text()
            for value, key in [("<toolchains/>", "JDK25"), (original, "JDK17")]:
                write(user.with_suffix(".tmp"), value).replace(user)
                wait_for(client, lambda: Path(model(client, app)["jdk"]).resolve() == homes[key]
                         and not model(client, app)["stale"])
                assert any("formatted" in msg for msg in errors(client, app)), errors(client, app)
        assert not list(root.rglob("*.class")), "import must not invoke compilation"
    if name == "override":
        # A changed env interpolation must invalidate a warm disk model.
        os.environ["MAIN_JDK"] = str(homes["JDK25"])
        with Lsp(root=root, cache=cache, options={**options, "trusted": False}) as client:
            client.ready()
            assert model(client, app)["stale"]
        with Lsp(root=root, cache=cache, options=options) as client:
            imported(client)
            assert Path(model(client, app)["jdk"]).resolve() == homes["JDK25"]
        os.environ["MAIN_JDK"] = str(homes["JDK17"])

    # Check what the compiler actually used. Missing log entries mean
    # Maven ran the in-process compiler in the launch JDK for both goals.
    config.write_text(config.read_text().removeprefix("-q\n"))
    command = ["mvn", "-B", "-ntp", "-C", "test-compile"]
    if offline:
        command.append("--offline")
    run = subprocess.run(command, cwd=root, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    actual = [Path(s).resolve() for s in re.findall(r"Toolchain in maven-compiler-plugin: JDK\[(.+?)\]", run.stdout)]
    if expected is None:
        assert run.returncode and "Cannot find matching toolchain" in run.stdout, run.stdout
    elif name == "incompatible":
        assert run.returncode and "testCompile" in run.stdout and (root / "target/classes/Main.class").is_file()
        assert actual == [homes["JDK11"]] * 2 and selection[0] == actual[0] and selection[1] != actual[1]
        javac = subprocess.run([actual[1] / "bin/javac", "--release", "17", check], text=True, capture_output=True)
        assert javac.returncode and "release version 17 not supported" in javac.stderr, javac
    else:
        assert run.returncode == 0, run.stdout
        actual = actual or [homes["JAVA_HOME"]] * 2
        assert actual == selection == [homes[key] for key in expected], (name, actual, selection, run.stdout)
        for file, major in [("classes/Main", 55), ("test-classes/Test", 61)]:
            assert int.from_bytes((root / "target" / f"{file}.class").read_bytes()[6:8], "big") == major
    print("Maven JDK selection", name, expected or "unresolved", flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--offline", action="store_true")
    args = cli.parse_args()
    homes = {key: Path(os.environ[key]).resolve() for key in ["JAVA_HOME", "JDK11", "JDK17", "JDK25"]}
    with tempfile.TemporaryDirectory() as work:
        base = Path(work).resolve()
        os.environ["JAVA_TOOL_OPTIONS"] = f'"-Dmaven.repo.local={ROOT / "repo"}" "-Duser.home={base / "user"}"'
        os.environ["JAVA17_HOME"] = os.environ["MAIN_JDK"] = str(homes["JDK17"])
        verify(base, "override", ["JDK17", "JDK25"], args.offline,
               main=selector("[17,)", "TEST-lsp"), test=selector("25"))
        verify(base, "required", ["JDK11", "JDK25"], args.offline, test=selector("25"), plugin=toolchain(
            "toolchain", "<toolchains><jdk><version>[11,16)</version></jdk></toolchains>"))
        verify(base, "fallback", ["JAVA_HOME"] * 2, args.offline, main=selector("17", "absent"))
        verify(base, "incompatible", ["JDK11", "unsupported"], args.offline, main=selector("11"))
        goal = "select-jdk-toolchain"
        verify(base, "declared", ["JDK17", "JDK25"], args.offline, test=selector("25"), plugin=toolchain(
            goal, "<version>[17,18)</version><vendor>test-lsp</vendor>"))
        verify(base, "current", ["JAVA_HOME"] * 2, args.offline, plugin=toolchain(goal),
               prop="<toolchain.jdk.version>[21,22)</toolchain.jdk.version>")
        verify(base, "discovered", ["JDK17"] * 2, args.offline, plugin=toolchain(goal),
               flags="-Dtoolchain.jdk.env=JAVA17_HOME\n")
        verify(base, "missing", None, args.offline, plugin=toolchain(
            goal, "<version>17</version><vendor>test-lsp</vendor>"))
