"""Opt-in first and recursive gd tests against Maven Central, isolated from editor and user caches."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import shutil
import subprocess as sp
import tempfile
import urllib.request
import zipfile

from fixtures import ROOT

JAVA = """import org.apache.commons.lang3.StringUtils;
class JavaJob {
    StringUtils utils;
    String empty = StringUtils.EMPTY;
    int a = StringUtils.indexOf("hello", "el");
    int b = StringUtils.indexOf("hello", 'l');
}
"""
KOTLIN = """import kotlin.Pair;
import kotlin.text.Regex;
class KotlinJob {
    Regex pattern = new Regex("ab");
    Pair<String, String> pair;
    String first() { return pair.getFirst(); }
    String use() { return pattern.replace("abc", "x"); }
    boolean test() { return pattern.matches("abc"); }
}
"""
SCALA = """import org.apache.spark.SparkConf;
import org.apache.spark.HashPartitioner;
import org.apache.spark.api.java.JavaPairRDD;
class Job {
    JavaPairRDD<String,String> partition(JavaPairRDD<String,String> pairs) {
        return pairs.partitionBy(new HashPartitioner(2));
    }
    SparkConf conf = new SparkConf(false);
    SparkConf run() {
        return conf.setAppName("smoke").setMaster("local")
            .setExecutorEnv("KEY", "value").setJars(new String[]{"a.jar"});
    }
    String first() { return conf.get("key"); }
    String second() { return conf.get("key", "default"); }
}
"""
DOCS = """/**
 * See {@link SparkConf#setAppName(String)}.
 * See {@link StringUtils#indexOf(CharSequence, int)} and
 * {@linkplain Regex#replace(CharSequence, String) the pattern}.
 * @see SparkConf#get(String)
 * @see SparkConf#get(String, String)
 */
class Guide {}
"""
DOC_CASES = [
    ["setAppName(String)", "SparkConf.scala", "scala", "def setAppName(name: String)", "setAppName"],
    ["indexOf(CharSequence, int)", "StringUtils.java", "java", "indexOf(final CharSequence seq, final int searchChar)", "indexOf"],
    ["replace(CharSequence, String)", "Regex.kt", "kotlin", "fun replace(input: CharSequence, replacement: String)", "replace"],
    ["get(String)", "SparkConf.scala", "scala", "def get(key: String)", "get"],
    ["get(String, String)", "SparkConf.scala", "scala", "def get(key: String, defaultValue: String)", "get"],
]
JAVA_CASES = [
    ["StringUtils utils", "StringUtils.java", "java", "public class StringUtils", "StringUtils"],
    ["indexOf(seq, searchSeq, 0)", "CharSequenceUtils.java", "java",
     "int indexOf(final CharSequence cs, final CharSequence searchChar,", "indexOf",
     "return CharSequenceUtils.indexOf(seq, searchSeq, 0)", 49],
    ["EMPTY_CHAR_ARRAY", "ArrayUtils.java", "java", "char[] EMPTY_CHAR_ARRAY", "EMPTY_CHAR_ARRAY",
     "return ArrayUtils.EMPTY_CHAR_ARRAY", 83],
    ["EMPTY;", "StringUtils.java", "java", "String EMPTY =", "EMPTY"],
    ['indexOf("hello", "el")', "StringUtils.java", "java", "indexOf(final CharSequence seq, final CharSequence searchSeq)", "indexOf"],
    ['indexOf("hello", \'l\')', "StringUtils.java", "java", "indexOf(final CharSequence seq, final int searchChar)", "indexOf"],
]
KOTLIN_CASES = [
    ["Regex pattern", "Regex.kt", "kotlin", "class Regex", "Regex"],
    ["MatchResult?", "MatchResult.kt", "kotlin", "interface MatchResult", "MatchResult",
     "fun find(input: CharSequence,", 48],
    ["IntRange", "PrimitiveRanges.kt", "kotlin", "class IntRange(", "IntRange", "val range: IntRange", 54],
    ["IntProgression(", "Progressions.kt", "kotlin", "class IntProgression", "IntProgression", "", 79],
    ["Pair<String", "Tuples.kt", "kotlin", "class Pair", "Pair"],
    ["getFirst()", "Tuples.kt", "kotlin", "val first: A", "first"],
    ["replace(", "Regex.kt", "kotlin", "fun replace(input: CharSequence, replacement: String)", "replace"],
    ["matches(", "Regex.kt", "kotlin", "fun matches(input: CharSequence)", "matches"],
]


def spark_cases(extra):
    cases = [
        ["SparkConf conf", "class SparkConf(loadDefaults: Boolean)", "SparkConf"],
        ["SparkConf(false)", "class SparkConf(loadDefaults: Boolean)", "SparkConf"],
        ["setMaster(", "def setMaster(master: String)", "setMaster"],
        ["setAppName(", "def setAppName(name: String)", "setAppName"],
    ]
    if extra:
        cases.extend([
            ["setExecutorEnv(", "def setExecutorEnv(variable: String, value: String)", "setExecutorEnv"],
            ["setJars(", "def setJars(jars: Array[String])", "setJars"],
            ['get("key")', "def get(key: String)", "get"],
            ['get("key",', "def get(key: String, defaultValue: String)", "get"],
        ])
    return [[mark, "SparkConf.scala", "scala", line, word] for mark, line, word in cases]


def materialize(group, name, version):
    rel = f"{group.replace('.', '/')}/{name}/{version}/{name}-{version}.jar"
    path = ROOT / "repo" / rel
    if not path.exists():
        url = f"https://repo.maven.apache.org/maven2/{rel}"
        body = urllib.request.urlopen(url, timeout=30).read()
        expected = urllib.request.urlopen(url + ".sha1", timeout=10).read().decode().strip()
        assert hashlib.sha1(body).hexdigest() == expected
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body)
    return path


def session(root, doc, cases, label, prompts=0, allow=True, **options):
    config = root / "session.json"
    report = root / "visited"
    binary = Path(os.environ.get("JAVA_LSP", "target/release/java-lsp")).resolve()
    config.write_text(json.dumps(dict(doc=str(doc), binary=str(binary), cases=cases, prompts=prompts,
                                      allow=allow, options={"watchFiles": False, **options}, report=str(report))))
    env = dict(os.environ, HOME=str(root / "home"), XDG_CACHE_HOME=str(root / "cache"),
               XDG_CONFIG_HOME=str(root / "config"), XDG_DATA_HOME=str(root / "data"),
               XDG_STATE_HOME=str(root / "state"))
    for name in ("GRADLE_USER_HOME", "IVY_HOME", "COURSIER_CACHE", "MAVEN_REPO_LOCAL", "NVIM_APPNAME"):
        env.pop(name, None)
    print(label, flush=True)
    sp.run([os.environ.get("NVIM_BIN", "nvim"), "--headless", "-i", "NONE", "-u", "NONE",
            "-l", "tests/tools/navigation.lua", str(config)], check=True, env=env, timeout=55)
    return [Path(p) for p in report.read_text().splitlines()]


PARTITION = [
    ["partitionBy(", "JavaPairRDD.scala", "scala",
     "def partitionBy(partitioner: Partitioner): JavaPairRDD[K, V]", "partitionBy", False, 482],
    ["Partitioner", "Partitioner.scala", "scala", "abstract class Partitioner extends", "Partitioner", "", 41],
    ["RDD[_]", "RDD.scala", "scala", "abstract class RDD[T: ClassTag]", "RDD", "def defaultPartitioner(", 84],
    ["SparkContext", "SparkContext.scala", "scala", "class SparkContext(config: SparkConf)", "SparkContext",
     "private var _sc: SparkContext", 86],
    ["SparkConf", "SparkConf.scala", "scala", "class SparkConf(loadDefaults: Boolean)", "SparkConf", "", 287],
    ["Logging", "Logging.scala", "scala", "trait Logging", "Logging", "with Logging", 120],
    ["Logger", "Logger.java", "java", "interface Logger", "Logger", "private var log_ : Logger", 84],
    ["Marker", "Marker.java", "java", "interface Marker", "Marker", "isTraceEnabled(Marker", 44],
]


def archives(root):
    return sorted((root / "cache/java-lsp/source-jars-v1").glob("*.jar"))


def replay(root, doc, cases):
    assert not archives(root)
    cold = session(root, doc, cases, "Cold first gd", prompts=1)
    jars = archives(root)
    assert jars, "No downloaded classifier"
    source = {}
    for path in jars:
        with zipfile.ZipFile(path) as jar:
            for filename in jar.namelist():
                key = Path(filename).name
                if any(c[1] == key for c in cases):
                    source.setdefault(key, set()).add(jar.read(filename))
    for path in cold:
        assert path.read_bytes() in source[path.name], path
    stamps = [p.stat().st_mtime_ns for p in jars]
    cached = session(root, doc, cases, "New process offline", offline=True, trusted=False)
    assert cached == cold and [p.stat().st_mtime_ns for p in jars] == stamps


STUB = [
    ["SparkConf conf", "SparkConf.java", "java", "public class SparkConf implements ReadOnlySparkConf", "SparkConf"],
    ["setAppName(", "SparkConf.java", "java", "setAppName(String name);", "setAppName"],
    ["setExecutorEnv(", "SparkConf.java", "java", "setExecutorEnv(String variable, String value)", "setExecutorEnv"],
    ["setJars(", "SparkConf.java", "java", "setJars(String[] jars)", "setJars"],
    ['get("key")', "SparkConf.java", "java", "String get(String key)", "get"],
]


def restricted(root, doc):
    for label, options in [
            ("Trust declined", dict(prompts=1, allow=False)),
            ("Explicitly untrusted", dict(trusted=False)),
            ("Offline before download", dict(trusted=True, offline=True)),
            ("Downloads disabled", dict(trusted=True, downloadSources=False))]:
        paths = session(root, doc, STUB, label, **options)
        assert not archives(root)
        text = paths[0].read_text()
        assert "import java.io.Serializable;" in text and "\n\n    public SparkConf setAppName" in text
        for clutter in ("$default$", "$anonfun", "$$", "java.lang.String", "arg0"):
            assert clutter not in text, clutter


def local_sources(root, doc):
    """Provide an explicitly attached source and exercise the no-sources fallback."""
    source = """package demo;

import java.util.ArrayList;
import java.io.Closeable;
import java.io.IOException;
import java.util.Date;
import java.util.List;

public final class Values<T> extends ArrayList<T> implements Closeable {
    public Values(int capacity) { super(capacity); }
    public void close() throws IOException {}
    public <E extends Exception> void raise(E cause) throws E { throw cause; }
    public void push(long count, double score, String label, List<T> items) {}
    public static void take(Date instant) {}
    public static void take(java.sql.Date day) {}
}
"""
    tmp = root / "build"
    tmp.mkdir()
    java = tmp / "Values.java"
    java.write_text(source)
    sp.run(["javac", "-g", "--release", "17", "-d", tmp, java], check=True)
    lib = doc.parent / "lib/values.jar"
    with zipfile.ZipFile(lib, "w") as jar:
        jar.write(tmp / "demo/Values.class", "demo/Values.class")
    doc.write_text("""import demo.Values;
class Uses {
    Values<String> values = new Values<>(10);
    void run(java.sql.Date day, java.util.Date instant) throws java.io.IOException {
        values.push(10L, 3.14, "name", values);
        Values.take(day);
        Values.take(instant);
        values.close();
        values.raise(new java.io.IOException());
    }
}
""")
    cases = [
        ["Values<String>", "Values.java", "java", "class Values<T> extends ArrayList<T> implements Closeable", "Values"],
        ["Values<>", "Values.java", "java", "Values(int capacity)", "Values"],
        ["push(", "Values.java", "java", "push(long count, double score, String label, List<T> items)", "push"],
        ["take(day)", "Values.java", "java", "take(java.sql.Date day)", "take"],
        ["take(instant)", "Values.java", "java", "take(Date instant)", "take"],
        ["close()", "Values.java", "java", "close() throws IOException", "close"],
        ["raise(", "Values.java", "java", "raise(E cause) throws E", "raise"],
    ]
    paths = session(root, doc, cases, "No published sources", trusted=True)
    assert "Source code is unavailable" in paths[0].read_text()
    assert "import java.io.IOException;" in paths[0].read_text()
    assert not archives(root)
    with zipfile.ZipFile(doc.parent / "linked-archive.zip", "w") as jar:
        jar.writestr("source-set/demo/Values.java", source)
    cp = doc.parent / ".classpath"
    cp.write_text('<classpath><classpathentry kind="lib" path="lib/values.jar" sourcepath="linked-archive.zip"/></classpath>')
    paths = session(root, doc, cases, "Explicit local attachment", trusted=False, offline=True)
    assert all(p.read_text() == source for p in paths)
    cp.unlink()
    settings = doc.parent / ".vscode/settings.json"
    settings.parent.mkdir()
    settings.write_text(json.dumps({"java.project.referencedLibraries": {"include": ["lib/**/*.jar"],
                              "sources": {"lib/values.jar": "linked-archive.zip"}}}))
    paths = session(root, doc, cases, "VS Code Java source attachment", trusted=False, offline=True)
    assert all(p.read_text() == source for p in paths)
    settings.unlink()
    external = root / "external sources/demo/Values.java"
    external.parent.mkdir(parents=True)
    external.write_text(source)
    cp.write_text('<classpath><classpathentry kind="lib" path="lib/values.jar" sourcepath="../external sources"/></classpath>')
    paths = session(root, doc, cases, "External source directory through trust", prompts=1, offline=True)
    assert all(p.read_text() == source and p != external for p in paths)
    external.parent.parent.rename(doc.parent / "attached")
    cp.write_text('<classpath><classpathentry kind="lib" path="lib/values.jar" sourcepath="attached"/></classpath>')
    paths = session(root, doc, cases, "Unpacked local attachment", trusted=False, offline=True)
    assert all(p.read_text() == source and not p.is_relative_to(doc.parent) for p in paths)
    cp.unlink()
    shutil.rmtree(doc.parent / "attached")
    with zipfile.ZipFile(lib, "a") as jar:
        jar.writestr("demo/Values.java", source)
    paths = session(root, doc, cases, "Source embedded in binary JAR", trusted=False, offline=True)
    assert all(p.read_text() == source for p in paths)


def module_navigation(root, doc, lib):
    # No build, lib/ directory, adjacent sources or previously warmed caches.
    project = doc.parent
    lib.rename(project / "bundle")
    (project / "app/code").mkdir(parents=True)
    doc = doc.rename(project / "app/code/Job.java")
    (project / ".idea").mkdir()
    (project / ".idea/modules.xml").write_text("""<project version="4">
      <component name="ProjectModuleManager"><modules>
        <module filepath="$PROJECT_DIR$/app/app.iml"/>
      </modules></component></project>""")
    (project / "app/app.iml").write_text("""<module type="JAVA_MODULE" version="4">
      <component name="NewModuleRootManager">
        <content url="file://$MODULE_DIR$"><sourceFolder url="file://$MODULE_DIR$/code"/></content>
        <orderEntry type="module-library"><library>
          <CLASSES><root url="file://$MODULE_DIR$/../bundle"/></CLASSES>
          <jarDirectory url="file://$MODULE_DIR$/../bundle" recursive="false"/>
        </library></orderEntry>
      </component></module>""")
    profile = root / "idea"
    profile.mkdir()
    replay(profile, doc, JAVA_CASES + KOTLIN_CASES + spark_cases(True))


def recover(root, doc, lib):
    binary = lib / "spark-core_2.13-4.2.1.jar"
    sha = hashlib.sha1(binary.read_bytes()).hexdigest()
    jar = next(p for p in archives(root) if p.name.startswith(sha))
    pristine = jar.read_bytes()
    jar.write_bytes(b"partial download")
    session(root, doc, STUB, "Corrupt cache offline", offline=True)
    session(root, doc, spark_cases(True), "Corrupt cache online", trusted=True)
    assert jar.read_bytes() == pristine
    jar.unlink()
    # Find this unmanaged binary's sources in another tool's cache.
    for rel in (".m2/repository/org/apache/spark/spark-core_2.13/4.2.1",
                ".gradle/caches/modules-2/files-2.1/org.apache.spark/spark-core_2.13/4.2.1/hash",
                ".ivy2/cache/org.apache.spark/spark-core_2.13/srcs",
                ".cache/coursier/v1/https/repo1.maven.org/maven2/org/apache/spark/spark-core_2.13/4.2.1"):
        local = root / "home" / rel / "spark-core_2.13-4.2.1-sources.jar"
        local.parent.mkdir(exist_ok=True, parents=True)
        local.write_bytes(pristine)
        session(root, doc, spark_cases(False), f"Local cache {rel.split('/')[0]}", trusted=False)
        local.unlink()


def gradle_navigation(root):
    # The binary is invisible until the trusted project is imported. Wait for
    # the trust reply, then use the exact source on the original request.
    from discovery import library, write
    project = root / "managed"
    member = 'public String name() {return "ok";}'
    source = "package dep;\npublic class Tool { " + member + " }\n"
    library(project / "other/tools.jar", "Tool", member)
    with zipfile.ZipFile(project / "other/tools-sources.jar", "w") as archive:
        archive.writestr("dep/Tool.java", source)
    doc = write(project / "src/main/java/example/Job.java",
                "package example; class Job { String get(){return new dep.Tool().name();} }")
    write(project / "settings.gradle", "rootProject.name='shop'")
    write(project / "build.gradle", "plugins { id 'java' }\ndependencies { implementation files('other/tools.jar') }\n")
    cases = [["name()", "Tool.java", "java", "public String name()", "name"]]
    cold = session(root, doc, cases, "Cold Gradle dependency through trust", prompts=1, offline=True)
    warm = session(root, doc, cases, "Cached Gradle dependency", trusted=False, offline=True)
    assert cold == warm and cold[0].read_text() == source


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--proof", type=Path, help="Also test an existing Spark 4.2.1 Proof.java read-only")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        project = root / "unmanaged project"
        lib = project / "lib"
        lib.mkdir(parents=True)
        for group, name, version in [
            ("org.apache.commons", "commons-lang3", "3.17.0"),
            ("org.jetbrains.kotlin", "kotlin-stdlib", "2.4.0"),
            ("org.apache.spark", "spark-core_2.13", "4.2.1"),
            ("org.apache.spark", "spark-common-utils_2.13", "4.2.1"),
            ("org.slf4j", "slf4j-api", "2.0.17"),
            ("org.scala-lang", "scala-library", "2.13.18"),
        ]:
            path = materialize(group, name, version)
            shutil.copyfile(path, lib / ("renamed.jar" if name == "kotlin-stdlib" else path.name))
        # Spark's distribution can differ from Central in release metadata.
        with zipfile.ZipFile(lib / "spark-common-utils_2.13-4.2.1.jar", "a") as jar:
            jar.comment = b"distribution build"
        doc = project / "Job.java"
        imports = []
        classes = []
        for line in (JAVA + KOTLIN + SCALA).splitlines():
            (imports if line.startswith("import ") else classes).append(line)
        doc.write_text("\n".join(imports + classes) + "\n" + DOCS)
        restricted(root, doc)
        replay(root, doc, DOC_CASES + JAVA_CASES + KOTLIN_CASES + spark_cases(True) + PARTITION)
        recover(root, doc, lib)
        module_navigation(root, doc, lib)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        doc = root / "local project/Uses.java"
        (doc.parent / "lib").mkdir(parents=True)
        local_sources(root, doc)
        gradle_navigation(root)
    if args.proof:
        with tempfile.TemporaryDirectory() as tmp:
            replay(Path(tmp).resolve(), args.proof.resolve(), spark_cases(False))
        failure = args.proof.resolve().with_name("FailureTests.java")
        if failure.exists():
            with tempfile.TemporaryDirectory() as tmp:
                replay(Path(tmp).resolve(), failure, PARTITION)


if __name__ == "__main__":
    main()
