"""Cross-check Scala Spark SQL, collection types and implicit searches against scalac."""
import argparse
from pathlib import Path
import os
import re
import subprocess as sp

from fixtures import ROOT, SPARK, SCALA, get_cp
from lsp import Lsp, at
from mixed import compile_source

HEADER = """package client
import org.apache.spark.sql.{Column, Dataset, Row, SparkSession}
import org.apache.spark.sql.functions._
import org.apache.spark.sql.types._
import org.apache.spark.sql.catalyst.expressions.{Ascending, Literal, SortOrder, NullsFirst}
import org.apache.spark.sql.catalyst.encoders.ExpressionEncoder
class Queries {
"""
PARAMS = "(s: SparkSession, d: Dataset[Row], a: Column, xs: Seq[String], opt: Option[String], conf: org.apache.spark.sql.internal.SQLConf)"
CASES = [
    ('conf.resolver', 'resolver'), ('conf.resolver("a", "b")','resolver'),
    ('conf.resolver.apply("a", "b")','apply'),
    ('s.range(4L)', 'range'), ('s.range(0L, 10L, 2L)', 'range'),
    ('s.range(5L).toDF("id")', 'toDF'), ('s.sql("select 1")', 'sql'),
    ('d.select("a", "b")','select'), ('d.select(a, a)', 'select'),
    ('d.filter(a)', 'filter'), ('d.filter("a")', 'filter'),
    ('d.withColumn("n", lit(1))', 'withColumn'), ('d.orderBy(col("a").desc)', 'orderBy'),
    ('d.groupBy("a").count()', 'count'), ('d.distinct().limit(2).collect()', 'collect'),
    ('d.select(col("a").cast(StringType))', 'select'), ('a.as("a")', 'as'),
    ('concat(a, lit("x"))','concat'), ('coalesce(a, lit(0))','coalesce'),
    ('when(a.isNotNull, a).otherwise(lit(""))', 'otherwise'),
    ('StructField("key", StringType, nullable = false)','StructField'),
    ('StructType(Seq(StructField("key", IntegerType)))', 'StructType'),
    ('Literal("abc")', 'Literal'), ('Literal(1)', 'Literal'),
    ('SortOrder(Literal(1), Ascending)', 'SortOrder'),
    ('Seq("x", "y")', 'Seq'), ('xs.map(_.trim)', 'map'),
    ('xs.map(_.length)', 'map'), ('xs.map(x => x.trim).toList', 'toList'),
    ('xs.filter(_.isEmpty)', 'filter'), ('xs.headOption', 'headOption'),
    ('xs.mkString(",")', 'mkString'), ('xs.sorted', 'sorted'),
    ('opt.orNull', 'orNull'), ('opt.map(_.length)', 'map'),
    ('opt.getOrElse("ok")', 'getOrElse'), ('Option("ok")', 'Option'),
    ('Some("x")', 'Some'), ('List("x", "y").map(_.length)', 'map'),
    ('Array("x", "y")', 'Array'), ('xs.toArray', 'toArray'),
    ('d.select(xs.map(col): _*)', 'select'),
    ('d("key")','d'), ('xs(0)', 'xs'), ('xs(0).trim','trim'), ('xs.lift(1)', 'lift'),
    ('xs.map(s => s"key:${s.length}")', 'map'),
    ('xs.map(s => s -> 1)', 'map'),
    ('xs.map(x => (x, x.length)).map { case (s, n) => s + n }', 'map'),
    ('xs.filter(_ => true)', 'filter'),
    ('s.catalog.listDatabases().head()', 'head'),
    ('xs.map(x => (x, x.length)).head._1', '_1'),
    ('xs.toArray.map(_.trim)', 'map'),
    ('xs.toArray.map(_.length)', 'map'),
    ('xs.map(x => x -> 1).toMap', 'toMap'),
    ('xs.map(x => (x,x)).toMap.get("a")', 'get'),
    ('xs.map(_.length).sum', 'sum'),
    ('xs(0)(1)','xs'), ('xs.toArray.toSeq','toSeq'), ('xs.toArray.head','head'),
    ('xs.toArray.mkString(",")','mkString'), ('xs.head.toInt', 'toInt'),
    ('Seq.empty[String]','empty'), ('opt.orElse(None)','orElse'),
    ('a.isin(Seq.empty: _*)','isin'),
    ('SortOrder(Literal(1),Ascending,NullsFirst,Seq.empty)','SortOrder'),
    ('ExpressionEncoder[String]()','ExpressionEncoder'),
    ('{ import s.implicits._; xs.toDS() }', 'toDS'),
    ('{ import s.implicits._; xs.toDF("name") }', 'toDF'),
    ('{ import s.implicits._; List("a","b").toDS() }', 'toDS'),
    ('{ import s.implicits._; Seq(1,2).toDS() }', 'toDS'),
    ('{ import s.implicits._; Seq(1L).toDF("n") }', 'toDF'),
    ('{ import s.implicits._; s.sparkContext.parallelize(xs).toDS() }', 'toDS'),
    ('{ import s.implicits._; $"col" }', '$'),
    ('{ import s.implicits._; d.select($"id", $"key") }', 'select'),
    ('{ import s.implicits._; d.filter($"id".isNull) }', 'filter'),
]
INVALID = ['s.range(false)', 'd.select(42)', 'd.filter(42)', 'a.cast(22)',
           'd.limit("1")', 'xs("bad")', 'xs(1)(true)', 'xs.apply("bad")', 'd(42)', 'xs.filter(x => 2)', 'StructField(1, StringType)']


def code(expressions):
    return HEADER + "".join(f"  def probe{i}{PARAMS} = {expr}\n" for i, expr in enumerate(expressions)) + "}\n"


def verify(version, binary, build):
    label = f"spark-{version}-{binary}"
    cp = get_cp(label)
    compiler = next(v for v in SCALA if v.startswith(binary + "."))
    folder = ROOT / label / "bindings"
    folder.mkdir(exist_ok=True, parents=True)
    file, invalid = folder / "Queries.scala", folder / "Invalid.scala"
    src = code(e for e, _ in CASES)
    bad = code(INVALID)
    if build:
        file.write_text(src)
        invalid.write_text(bad)
        compile_source("scala",compiler,folder,file,cp)
        tool = get_cp("scala-" + compiler)
        p = sp.run(["java", "-cp",tool,"scala.tools.nsc.Main","-classpath",os.pathsep.join([cp,tool]),
                    "-d",folder,invalid],capture_output=True,text=True)
        (folder / "errors").write_text(p.stderr+p.stdout)
    assert file.read_text()==src and invalid.read_text()==bad
    lines = set(map(int,re.findall(r'Invalid.scala:(\d+):',(folder/"errors").read_text())))
    assert len(lines)==len(INVALID), (lines, (folder/"errors").read_text())
    out = sp.check_output(["javap","-classpath",folder,"-public","client.Queries"],text=True)
    result = {int(i): ty for ty,i in re.findall(r"public (.+?) probe(\d+)\(",out)}
    assert len(result)==len(CASES),out
    issues = 0
    with Lsp(options={"classpath":cp.split(os.pathsep)}) as lsp:
        lsp.ready()
        uri = "file:///test/client/Queries.scala"
        lsp.open(uri,src)
        errors = lsp.diagnostics(uri)
        for error in errors:
            print("error",error["range"]["start"]["line"]-HEADER.count("\n"),error["message"])
            issues += 1
        for i,(expr, name) in enumerate(CASES):
            offset = src.index(expr,src.index(f"probe{i}(")) + expr.rindex(name)
            item = lsp.call("javaLsp/resolve",at(uri,src,offset)) or {}
            inferred = item.get("result","")
            expected = result[i]
            if expr=="conf.resolver":
                assert inferred=="scala.Function2<java.lang.String, java.lang.String, scala.Boolean>", item
            # In Scala, primitive type arguments are erased to Object. Preserve their narrower live types.
            projected = re.sub(r"\bscala\.(Int|Char|Long|Float|Double|Byte|Short|Boolean)\b", "java.lang.Object", inferred)
            if expected not in (inferred, projected) or not item.get("precise") or not item.get("location"):
                print(i,expr,expected,"got",inferred,item.get("precise"),item.get("owner"),
                      "nav" if item.get("location") else "no-nav")
                issues += 1
        p = at(uri, src, src.index("trim)"))
        trim = lsp.call("javaLsp/resolve", p)
        assert trim and trim["owner"]=="java.lang.String" and trim["location"], trim
        p = at(uri, src, src.index("col): _*"))
        col = lsp.call("javaLsp/resolve", p)
        assert col and col["precise"] and col["location"], col
        assert col["owner"] == "org.apache.spark.sql.functions" and col["arguments"] == ["java.lang.String"], col
        assert col["result"] == "scala.Function1<java.lang.String, org.apache.spark.sql.Column>", col
        assert lsp.call("textDocument/definition", p)
        outside = src[:-2] + f"  def outside{PARAMS} = xs.toDS()\n}}\n"
        lsp.change(uri, outside, 2)
        assert not lsp.call("textDocument/definition", at(uri,outside,outside.rindex("toDS")))
        lsp.change(uri,bad,3)
        actual = {d["range"]["start"]["line"]+1 for d in lsp.diagnostics(uri)}
        if actual != lines:
            print("invalid","expected",lines,"got",actual)
            issues += 1
    print(label,len(CASES),"bindings",len(lines),"diagnostics",issues,"differences",flush=True)
    return issues


if __name__=="__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--build",action="store_true")
    cli.add_argument("--first",action="store_true")
    args = cli.parse_args()
    raise SystemExit(bool(sum(verify(v,b,args.build) for v,b in (SPARK[:1] if args.first else SPARK))))
