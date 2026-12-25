"""Replay a Java job with unsaved Kotlin and Scala helpers against real Spark."""
from fixtures import ROOT, SPARK, SCALA, KOTLIN, get_cp
from mixed import compile_source
from lsp import Lsp, at, TRANSACTIONAL, apply_edits
from functions import actions
from pathlib import Path
from urllib.parse import urlparse, unquote
import argparse
import os
import subprocess as sp

SC = '''package example
import org.apache.spark.sql.{Dataset, Row, SparkSession}
class Ranges {
  def build(session: SparkSession, n: Long): Dataset[Row] =
    session.range(n).toDF("id")
}
'''
KT = '''package example
import org.apache.spark.sql.Dataset
import org.apache.spark.sql.Row
class Columns {
    fun keep(data: Dataset<Row>, key: String) = data.select(data.col(key))
}
'''
JAVA = '''package example;
import org.apache.spark.sql.*;
public class Job {
    public static long execute(SparkSession session) {
        Dataset<Row> rows = new Ranges().build(session, 5L);
        Dataset<Row> data = new Columns().keep(rows, "id");
        Dataset<Row> selected = data.filter("id >= 2");
        long count = selected.count();
        int cells = selected.javaRDD().map(r -> r.size()).reduce(Integer::sum);
        if (cells != count) throw new AssertionError(cells);
        return count;
    }
    public static void main(String[] args) throws java.io.IOException {
        try (SparkSession s = SparkSession.builder().appName("java-lsp")
                .master("local[1]").config("spark.ui.enabled", "false")
                .config("spark.driver.host","127.0.0.1").getOrCreate()) {
            long answer = execute(s);
            if (answer != 3) throw new AssertionError(answer);
            System.out.println("OK 3");
        }
    }
}
'''


def job(folder, cp, version, run, converted):
    output = folder / "classes"
    output.mkdir(exist_ok=True)
    job = folder / "Job.java"
    ko = folder / "Columns.kt"
    sc = folder / "Ranges.scala"
    # Execute both the original and the LSP rewrites in the same Spark session.
    original = next(s for s in JAVA.splitlines() if "int cells =" in s)
    job.write_text(converted.replace("        if (cells != count)",
        original.replace("int cells", "int before") + "\n        if (before != count || cells != count)"))
    sc.write_text(SC)
    ko.write_text(KT)
    compiler = next(v for v in SCALA if v.startswith(version+"."))
    compile_source("scala", compiler, output, sc, cp)
    compile_source("kotlin", KOTLIN[-1], output, ko, cp)
    runtime = os.pathsep.join([str(output), cp, *[s for s in get_cp("kotlin-"+KOTLIN[-1]).split(os.pathsep)
                                                 if Path(s).name.startswith("kotlin-stdlib-")]])
    sp.run(["javac", "-proc:none", "-cp", runtime, "-d", output, job], check=True)
    if run:
        opens = ["java.lang", "java.lang.invoke", "java.nio", "java.util", "sun.nio.ch"]
        opts = ["--add-opens=java.base/"+p+"=ALL-UNNAMED" for p in opens]
        cmd = ["java", "-Xmx1g", *opts, "-cp", runtime, "example.Job"]
        with (folder / "runtime.log").open("w") as log:
            result = sp.run(cmd, check=True, stdout=sp.PIPE, stderr=log, cwd=folder, text=True,
                            env=dict(os.environ, SPARK_LOCAL_IP="127.0.0.1"), timeout=90)
            assert "OK 3" in result.stdout, result.stdout


def replay(label, binary, build=False, run=False):
    cp = get_cp(label)
    folder = ROOT / label / "job"
    folder.mkdir(exist_ok=True)
    opts = {"classpath":cp.split(os.pathsep), "trusted":False}
    with Lsp(options=opts, caps=TRANSACTIONAL) as lsp:
        java, kt, scala = [(folder/f).as_uri() for f in ("Job.java","Columns.kt","Ranges.scala")]
        for uri, code in [(java,JAVA),(kt,KT),(scala,SC)]:
            lsp.open(uri, code)
        lsp.ready()
        model = lsp.call("javaLsp/projectModel", {**at(scala, SC, 0), "className": "org.apache.spark.sql.SparkSession"})
        assert model["scalaVersion"].startswith(binary + "."), model
        assert ("_" + binary + "-") in Path(model["archive"]).name, model
        errors = [(uri,lsp.diagnostics(uri)) for uri in (scala,kt,java)]
        for uri, ds in errors:
            assert not ds, (label,uri,ds)
        for word, owner in [("filter","Dataset"),("count","Dataset"),("builder","SparkSession"),
                            ("appName","SparkSession"),("getOrCreate","SparkSession")]:
            p = at(java,JAVA,word+"(")
            resolved = lsp.call("javaLsp/resolve",p)
            assert owner in resolved["owner"], (label,word,resolved)
            completion = lsp.call("textDocument/completion",p)
            assert word in [v["label"] for v in completion["items"]], (label,word)
            loc = lsp.call("textDocument/definition",p)
            assert loc, (label,word)
            path = Path(unquote(urlparse(loc[0]["uri"]).path))
            line = path.read_text().splitlines()[loc[0]["range"]["start"]["line"]]
            assert word in line and path.suffix==".scala", (label,word,line)
        for helper, before, after, symbol in [
                (kt, KT, KT.replace("key: String","key: Int"),"keep"),
                (scala, SC, SC.replace("n: Long","n: String"),"build")]:
            p = at(java,JAVA,symbol+"(")
            assert lsp.call("textDocument/definition",p)["uri"] == helper
            lsp.change(helper, after, 2)
            diagnostics = lsp.diagnostics(java)
            assert any(d["range"]["start"]["line"] == p["position"]["line"] for d in diagnostics), diagnostics
            lsp.change(helper,before,3)
            assert not lsp.diagnostics(java)
        # The document version sent to the server differs from the on-disk fixture.
        partial = JAVA.replace("data.filter", "data.fi/*cursor*/")
        lsp.change(java, partial, 2)
        items = lsp.call("textDocument/completion",at(java,partial,"/*cursor*/"))["items"]
        assert any(i["label"]=="filter" for i in items)
        lsp.change(java,JAVA,3)
        assert not lsp.diagnostics(java)
        edits = []
        for mark in ("->", "::sum"):
            [action] = actions(lsp, JAVA, JAVA.index(mark), uri=java)
            [change] = action["edit"]["documentChanges"]
            assert change["textDocument"] == {"uri":java, "version":3}
            edits.extend(change["edits"])
        converted = apply_edits(JAVA, edits)
        assert ".map(Row::size)" in converted and "-> Integer.sum(" in converted, converted
        lsp.change(java, converted, 4)
        assert not lsp.diagnostics(java)
        lsp.change(java, JAVA, 5)
        assert not lsp.diagnostics(java)
    if build:
        job(folder, cp, binary, run, converted)
    print(label, "passed", "including execution" if run else "", flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--build", action="store_true")
    cli.add_argument("--run", action="store_true")
    cli.add_argument("--version")
    a = cli.parse_args()
    for v, binary in SPARK:
        label = f"spark-{v}-{binary}"
        if not a.version or a.version==label:
            replay(label,binary,a.build or a.run,a.run)
