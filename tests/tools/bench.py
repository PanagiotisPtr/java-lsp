"""Replay a mixed-language editing session. --reference uses a real offline Gradle model."""
import argparse
import json
import math
import os
from pathlib import Path
import platform
import re
import subprocess as sp
import tempfile
import threading
from time import perf_counter as clock, sleep
import zipfile

from fixtures import get_cp
from lsp import Lsp, at

METRICS = """package m0
class Metrics {
    fun measure(data: String): Int = data.length
    fun samples(): List<String> = listOf("spark")
}
"""
CALLER = """package m1;
import m0.Metrics;
import m0.Counter;
public class Job {
    public int count(Metrics metrics, Counter counter) {
        return metrics.measure("input") + counter.count();
    }
}
"""
SPARK = """    public static org.apache.spark.sql.SparkSession session() {
        return org.apache.spark.sql.SparkSession.builder().appName("job").getOrCreate();
    }
"""
LIMITS = {"completion": 50, "indexing": 100, "definition": 30, "hover": 30, "diagnostic": 250}


def dependencies(root, managed):
    if managed:
        jars = set()
        for name, label in [("legacy", "spark-3.5.6-2.12"), ("modern", "spark-4.0.0-2.13"),
                            ("common", "kotlin-2.4.0")]:
            paths = [Path(p) for p in get_cp(label).split(os.pathsep)]
            if name == "common":
                paths = [p for p in paths if p.name.startswith(
                    ("kotlin-stdlib-", "kotlin-script-runtime-", "annotations-", "kotlinx-coroutines-"))]
            assert paths and all(p.is_file() for p in paths)
            jars.update(paths)
            (root / name).write_text("\n".join(map(str, paths)))
        assert len(jars) == 300, len(jars)
        (root / "settings.gradle").write_text(
            "rootProject.name = 'replay'\n(0..<20).each { include 'module' + it }\n")
        (root / "build.gradle").write_text("""
subprojects {
    apply plugin: 'java-library'
    sourceSets.main.java.srcDirs 'src/main/kotlin', 'src/main/scala'
    def n = project.name.minus('module') as int
    dependencies {
        if (n % 2 == 1) implementation project(':module' + (n - 1))
        implementation files(rootProject.file(n < 10 ? 'modern' : 'legacy').readLines())
        implementation files(rootProject.file('common').readLines())
    }
}
""")
        (root / "gradle.properties").write_text(
            "org.gradle.daemon=false\norg.gradle.workers.max=4\norg.gradle.java.installations.auto-download=false\n")
        return sum(p.stat().st_size for p in jars)
    lib = root / "lib"
    lib.mkdir()
    with tempfile.TemporaryDirectory() as work:
        source = Path(work) / "Types.java"
        source.write_text("package testlib;\n" + "\n".join(f"class Library{i} {{}}" for i in range(300)))
        sp.run(["javac", "-proc:none", "-d", work, str(source)], check=True)
        for file in (Path(work) / "testlib").glob("*.class"):
            with zipfile.ZipFile(lib / (file.stem + ".jar"), "w") as archive:
                archive.write(file, "testlib/" + file.name)
    return sum(p.stat().st_size for p in lib.iterdir())


def fixture(root, managed):
    for module in range(20):
        base = root / f"module{module}" / "src" / "main"
        for lang in ["java", "kotlin", "scala"]:
            (base / lang / f"m{module}").mkdir(parents=True)
        for i in range(250):
            name = f"Model{module}_{i}"
            pkg = f"package m{module}"
            folder, file, code = [
                ("java", name + ".java", f"""{pkg};
import java.util.List;
public final class {name}<T> {{
    private final List<T> samples;
    public {name}(List<T> data) {{ this.samples = data; }}
    public int size() {{ return samples.size(); }}
    public T item(int index) {{ return samples.get(index); }}
    public List<String> labels() {{ return samples.stream().map(Object::toString).toList(); }}
}}
"""),
                ("kotlin", name + ".kt", f"""{pkg}
data class {name}<out T>(val samples: List<T>) {{
    val size: Int get() = samples.size
    fun labels(prefix: String = "") = samples.map {{ prefix + it.toString() }}
    operator fun get(i: Int): T = samples[i]
}}
"""),
                ("scala", name + ".scala", f"""{pkg}
case class {name}[+T](samples: List[T]) {{
    def size: Int = samples.size
    def apply(i: Int): T = samples(i)
    def labels(prefix: String = ""): List[String] = samples.map(item => prefix + item.toString)
}}
""")][i % 3]
            if module == 0 and i == 1:
                file, code = "Metrics.kt", METRICS
            if module == 0 and i == 2:
                file, code = "Counter.scala", "package m0\nclass Counter { def count(): Int = 1 }\n"
            if module == 1 and i == 0:
                file, code = "Job.java", CALLER[:-2] + SPARK + "}\n" if managed else CALLER
            (base / folder / f"m{module}" / file).write_text(code)
    return dependencies(root, managed)


def process_tree(pid):
    # A separate, nonpersistent Gradle home/daemon makes descendants attributable.
    rows = (tuple(map(int, row.split())) for row in
            sp.check_output(["ps", "-ax", "-o", "pid=,ppid=,rss="], text=True).splitlines())
    children, memory = {}, {}
    for child, parent, rss in rows:
        memory[child] = rss / 1024
        children.setdefault(parent, []).append(child)
    tree = [pid]
    for child in tree:
        tree.extend(children.get(child, []))
    return memory.get(pid, 0), sum(memory.get(p, 0) for p in tree[1:])


class Tracking(threading.Thread):
    def __init__(self, client):
        super().__init__(daemon=True)
        self.client = client
        self.stop = threading.Event()
        self.samples = []
        self.start()

    def run(self):
        while not self.stop.is_set():
            self.samples.append((clock() - self.client.start, *process_tree(self.client.process.pid)))
            self.stop.wait(.07)

    def report(self):
        self.stop.set()
        self.join()
        builders = [time for time, _, build in self.samples if build]
        return dict(serverPeakMiB=max(rss for _, rss, _ in self.samples),
                    buildPeakMiB=max(build for _, _, build in self.samples),
                    combinedPeakMiB=max(server + build for _, server, build in self.samples),
                    buildFirstS=builders[0] if builders else None, buildLastS=builders[-1] if builders else None)


def measure(values):
    values = sorted(values)
    return dict(correct=len(values), **{f"p{p}": round(values[math.ceil(p * len(values) / 100) - 1], 3)
                                       for p in [50, 95, 99]})


def run(root, cache, opts, cold):
    managed = opts.reference
    helper = (root / "module0/src/main/kotlin/m0/Metrics.kt").as_uri()
    job = root / "module1/src/main/java/m1/Job.java"
    uri, code = job.as_uri(), job.read_text()
    params = at(uri, code, "measure")
    times = {key: [] for key in LIMITS}
    metrics = {}
    with Lsp(root, {"trusted": True, "offline": True, "watchFiles": False},
             {"textDocument": {"diagnostic": {}}}, cache) as client:
        monitor = Tracking(client)
        client.open(uri, code)
        if cold:
            client.open(helper, METRICS)
            while len(times["indexing"]) < opts.samples and not any(
                    note["params"].get("message", "").startswith("Imported " if managed else "Indexed ")
                    for note in client.notes):
                # The requested member is available in an open, unsaved dependency.
                start = clock()
                res = client.call("textDocument/completion", params)
                times["indexing"].append((clock() - start) * 1000)
                assert any(i["label"] == "measure" for i in res["items"]), res
                if len(times["indexing"]) == 1:
                    metrics["firstCompletionS"] = clock() - client.start
                if managed:
                    sleep(.001)
        ready = client.ready()["message"]
        assert "5000 sources" in ready, ready
        if managed and cold:
            built = client.wait("window/logMessage", lambda p: p["message"].startswith(
                ("Imported ", "Build import failed")))["message"]
            assert "Imported 40 " in built, built
            metrics["postBuildS"] = int(re.search(r"(\d+) µs after last model", built)[1]) / 1e6
        if managed and not cold:
            assert "40 cached" in ready, ready
        metrics["indexS"] = clock() - client.start
        first = client.call("textDocument/definition", params)
        metrics["firstDefinitionS"] = clock() - client.start
        assert first and first["uri"] == helper, first
        if not cold:
            client.open(helper, METRICS)
        if managed:
            for n in range(20):
                module = (root / f"module{n}/src/main/java/m{n}/Sample.java").as_uri()
                model = client.call("javaLsp/projectModel", {"textDocument": {"uri": module},
                                    "className": "org.apache.spark.sql.SparkSession"})
                expected = "2.13-4.0.0" if n < 10 else "2.12-3.5.6"
                assert not model["incomplete"] and expected in model["archive"], model
                assert len(model["sourceDependencies"]) == n % 2, model
            spark = client.call("textDocument/completion", at(uri, code, "appName"))
            assert "appName" in [i["label"] for i in spark["items"]], spark
        print("cold" if cold else "warm", metrics, flush=True)
        for i in range(opts.samples):
            name, other = ("measure", "compute") if i % 4 < 2 else ("compute", "measure")
            active = code.replace("measure", name)
            start = clock()
            if i % 2 == 0:
                client.change(helper, METRICS.replace("measure", name), i + 2)
            bad = bool(i % 2)
            client.change(uri, active.replace('"input"', "42") if bad else active, i + 2)
            errors = [d for d in client.diagnostics(uri) if d["severity"] == 1]
            times["diagnostic"].append((clock() - start) * 1000)
            assert bool(errors) == bad, (i, errors)
            if bad:
                assert errors[0]["range"]["start"]["line"] == params["position"]["line"], errors
            for method in ["definition", "hover", "completion"]:
                start = clock()
                result = client.call("textDocument/" + method, params)
                times[method].append((clock() - start) * 1000)
                if method == "definition":
                    assert result and result["uri"] == helper, (i, result)
                elif method == "hover":
                    assert result and "Metrics." + name in result["contents"]["value"], (i, result)
                else:
                    names = [item["label"] for item in result["items"]]
                    assert name in names and other not in names, (i, names)
        metrics["steadyMiB"] = process_tree(client.process.pid)[0]
        metrics["reloadMiB"] = []
        for _ in range(opts.reloads):
            client.send("workspace/didChangeWatchedFiles", {"changes": [{"type": 2, "uri": job.as_uri()}]})
            client.ready()
            assert client.call("textDocument/definition", params)["uri"] == helper
            metrics["reloadMiB"].append(process_tree(client.process.pid)[0])
        metrics.update(monitor.report())
    # wait4 may include a subprocess high-water mark on macOS.
    metrics["wait4MaxMiB"] = client.peak_mb
    metrics["cacheMiB"] = sum(f.stat().st_size for f in cache.rglob("*") if f.is_file()) / (1024 ** 2)
    metrics["ms"] = {k: measure(v) for k, v in times.items() if v}
    return metrics


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--samples", type=int, default=1000)
    parser.add_argument("--reloads", type=int, default=3)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--check", action="store_true")
    opts = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        path = Path(work).resolve()
        os.environ["GRADLE_USER_HOME"] = str(path / "gradle")
        size = fixture(path / "project", opts.reference)
        results = dict(machine=platform.platform(), cores=os.cpu_count(), reference=opts.reference,
                       jarBytes=size, samples=opts.samples, cancellations=0)
        for key in ["cold", "warm"]:
            value = run(path / "project", path / "cache", opts, key == "cold")
            results[key] = value
            print(json.dumps(value, indent=2), flush=True)
        if opts.output:
            opts.output.write_text(json.dumps(results, indent=2) + "\n")
        if opts.check:
            assert opts.reference and opts.samples >= 1000
            assert results["warm"]["firstDefinitionS"] < 1 and not results["warm"]["buildLastS"]
            assert results["cold"]["firstCompletionS"] < results["cold"]["indexS"]
            assert 0 < results["cold"]["postBuildS"] < 30 and results["cold"]["ms"]["indexing"]["correct"] >= 1000
            for data in (results["cold"], results["warm"]):
                assert max([data["steadyMiB"]] + data["reloadMiB"]) < 2048
                for name, values in data["ms"].items():
                    assert values["p95"] < LIMITS[name], (name, values)


if __name__ == "__main__":
    main()
