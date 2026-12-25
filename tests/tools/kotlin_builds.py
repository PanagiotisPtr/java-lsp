"""Verify trusted build import and internal JVM method names against real Kotlin build outputs."""
import argparse
import os
from pathlib import Path
import subprocess as sp
from tempfile import TemporaryDirectory
from fixtures import get_cp
from lsp import Lsp, TRANSACTIONAL, Buffers, at

KOTLIN = """package api
class Model internal constructor(internal val n: Int, @JvmField internal var x: String) {
    internal fun f(n: Int) = n
    @JvmName("friendly") internal fun rename(s: String) = s
    @PublishedApi internal fun pub() {}
    @JvmOverloads internal fun over(a: Int=1, b:String="") = "$a$b"
    companion object { @JvmStatic internal fun bar() = "" }
}
internal fun show(t: Model) = t.n
internal fun Model.g() = n
"""
JAVA = """package use;
import api.*;
public class Caller {
    public static void main(String[] args) {
        Model m = new Model(2, "text");
        m.friendly(m.x);
        m.pub();
        m.over$example_jvm_demo();
        Model.bar$example_jvm_demo();
        System.out.println(m.getN$example_jvm_demo() + m.f$example_jvm_demo(3));
    }
}"""
GRADLE = """plugins { kotlin("jvm") version "2.4.0" }
repositories { mavenCentral() }
kotlin {
   compilerOptions { languageVersion.set(org.jetbrains.kotlin.gradle.dsl.KotlinVersion.KOTLIN_2_2) }
}
"""
MAVEN = """<project>
  <modelVersion>4.0.0</modelVersion><groupId>app</groupId><artifactId>example.jvm-demo</artifactId><version>1</version>
  <dependencies>
    <dependency><groupId>org.jetbrains.kotlin</groupId><artifactId>kotlin-stdlib</artifactId><version>2.4.0</version></dependency>
  </dependencies>
  <build><plugins><plugin>
    <groupId>org.jetbrains.kotlin</groupId><artifactId>kotlin-maven-plugin</artifactId><version>2.4.0</version>
    <configuration><languageVersion>2.2</languageVersion></configuration>
    <executions>
      <execution><id>compile</id><configuration><sourceDirs><sourceDir>src/main/kotlin</sourceDir></sourceDirs></configuration>
        <goals><goal>compile</goal></goals></execution>
      <execution><id>test-compile</id><configuration><sourceDirs><sourceDir>src/test/kotlin</sourceDir></sourceDirs></configuration>
        <goals><goal>test-compile</goal></goals></execution>
    </executions>
  </plugin></plugins></build>
</project>"""


def check(root, gradle, offline):
    project = "example.jvm-demo"
    tool = "Gradle" if gradle else "Maven"
    if gradle:
        (root / "settings.gradle.kts").write_text(
            'pluginManagement { repositories { mavenCentral(); gradlePluginPortal() } }\n'
            f'rootProject.name = "{project}"\n')
        (root / "build.gradle.kts").write_text(GRADLE)
        build = ["gradle", "-q", "-Pkotlin.compiler.execution.strategy=in-process", "compileTestKotlin"]
        main, test = (root / "build/classes/kotlin" / name for name in ("main", "test"))
    else:
        (root / "pom.xml").write_text(MAVEN)
        build = ["mvn", "-q", "-B", "-ntp", "-Dkotlin.compiler.daemon=false", "test-compile"]
        main, test = root / "target/classes", root / "target/test-classes"
    src = root / "src/main/kotlin/api/Use.kt"
    tests = root / "src/test/kotlin/api/Test.kt"
    caller = root / "src/main/java/use/Caller.java"
    for file in (src, tests, caller):
        file.parent.mkdir(parents=True, exist_ok=True)
    src.write_text(KOTLIN)
    tests.write_text('package api\nclass Test { internal fun example() = "ok" }\n')
    module = {}
    for warm in (False, True):
        opts = {"trusted": True, "offline": offline or warm, "watchFiles": False}
        with Lsp(root=root, options=opts, caps=TRANSACTIONAL) as client:
            ready = client.ready()["message"]
            if warm:
                assert "2 cached" in ready, ready
            else:
                log = client.wait("window/logMessage", lambda p: "Imported" in p["message"] or "failed" in p["message"])
                assert "Imported 2" in log["message"], log
            for file in (src, tests):
                model = client.call("javaLsp/projectModel", {"textDocument": {"uri": file.as_uri()}})
                assert model["build"] == tool and not model["incomplete"] and model["kotlinVersion"] == "2.2", model
                module[file] = model["kotlinModule"]
            uri = caller.as_uri()
            buffers = Buffers(client, {src.as_uri(): KOTLIN, uri: JAVA})
            for name in ("friendly", "pub(", "over$", "bar$", "getN$", "f$"):
                loc = client.call("textDocument/definition", at(uri, JAVA, name))
                assert loc["uri"] == src.as_uri(), (name, loc)
            for before, after in (("getN$", "amount"), ("f$", "compute")):
                buffers.refactor("textDocument/rename", uri, before, newName=after)
            for doc in buffers.docs:
                assert not client.diagnostics(doc), (doc, client.diagnostics(doc))
    # Verify both programs independently and compare module names with actual compiler output.
    for modified in (False, True):
        src.write_text(buffers.docs[src.as_uri()] if modified else KOTLIN)
        sp.run([*build, *(["--offline"] if offline or modified else [])], cwd=root, check=True)
        for file, folder in [(src, main), (tests, test)]:
            assert [p.stem for p in (folder / "META-INF").glob("*.kotlin_module")] == [module[file]], module
        with TemporaryDirectory() as work:
            java = Path(work) / "Caller.java"
            java.write_text(buffers.docs[uri] if modified else JAVA)
            cp = os.pathsep.join([str(main), work, get_cp("kotlin-2.4.0")])
            sp.run(["javac", "-proc:none", "-cp", cp, "-d", work, java], check=True)
            assert sp.check_output(["java", "-cp", cp, "use.Caller"], text=True).strip() == "5"
    print(tool, "fresh + warm offline, main + test, two internal renames and JVM output verified", flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--offline", action="store_true")
    args = cli.parse_args()
    for gradle in (True, False):
        with TemporaryDirectory() as work:
            check(Path(work).resolve(), gradle, args.offline)
