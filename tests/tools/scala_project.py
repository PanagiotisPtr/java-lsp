"""Replay compiler-typed selections from the Scala library and Spark SQL."""
import argparse
import os
from pathlib import Path
import re
import subprocess as sp

from corpus import project
from fixtures import ROOT, SCALA, SPARK, get_cp
from mixed_project import arguments, array_suffix, replay


def compiler(root, version, cp, work):
    # The source JAR includes documentation for compiler-defined types.
    builtins = {"Any.scala", "AnyRef.scala", "Null.scala", "Nothing.scala", "Singleton.scala"}
    files = sorted(str(p) for p in root.rglob("*.scala")
                   if not (p.parent == root/"scala" and p.name in builtins))
    # Spark 4 publishes shaded classes. Type-check against its original Java
    # protobuf declaration, which still references com.google.protobuf.
    files.extend(str(p) for p in root.rglob("StateMessage.java"))
    paths = work/"sources"
    paths.write_text("\n".join(files))
    classes = work/"classes"
    classes.mkdir(exist_ok=True)
    lib = get_cp("scala-"+version)
    sp.run(["java", "-cp", lib, "scala.tools.nsc.Main", "-classpath", lib,
            "-d", classes, "tests/compiler/ScalaBindings.scala"],check=True)
    data = sp.check_output(["java", "-Xmx4g", "-Xss8m", "-cp", str(classes)+os.pathsep+lib,
                            "ScalaBindings", os.pathsep.join(cp), paths], text=True)
    assert data.startswith("file\t"), data[:1000]
    (work/"oracle.tsv").write_text(data)


def normalized(ty):
    if not ty: return ty
    if ty.endswith("[]"): return "scala.Array<" + normalized(ty[:-2]) + ">"
    if ty in ("int", "byte", "char", "double", "float", "boolean", "short", "long"):
        return "scala." + ty.capitalize()
    if ty == "void": return "scala.Unit"
    ty = ty.replace("scala.runtime.Nothing$", "scala.Nothing").replace("scala.runtime.BoxedUnit", "scala.Unit")
    return re.sub(r"\bscala.Any(?:Ref)?\b", "java.lang.Object", ty.replace(" ", "")).replace("$", ".").rstrip(".")


def structural_type(ty):
    # Compare Array[T] and T[] even when nested in a generic argument.
    # Preserve the element, rank and all wildcard / refinement information.
    if not ty: return ty
    ty = re.sub(r"(?<![\w.])(?:int|byte|char|double|float|boolean|short|long)(?=\[\])",
                lambda m: "scala." + m[0].capitalize(), ty)
    return array_suffix(normalized(ty), "scala.Array")


def local_target(dest, word, path, source):
    # Scala 2.12 sometimes reports the opening parenthesis when a tuple
    # pattern has one named binding. Compare the exact identifier in that
    # header while keeping the raw compiler position in the default report.
    file, point = dest.rsplit(":",1)
    n = int(point)
    if path == Path(file) and source.startswith(b"(\0",2*n):
        text = source[2*n:2*n+1024].decode("utf-16-le",errors="ignore")
        header = re.match(r"\(\s*(?:_\s*,\s*)*(" + re.escape(word) + r")(?:\s*,\s*_)*\s*\)\s*=", text)
        if header:
            return f"{file}:{n + header.start(1)}"
    return dest


def run(label, opts):
    root, options = project(label, False)
    work = ROOT/"scala-corpus"/label
    work.mkdir(parents=True, exist_ok=True)
    version = SCALA[int(not label.endswith("2.12"))]
    options["scalaVersion"] = version
    if opts.build:
        compiler(root, version, options["classpath"], work)
    files = {}
    for line in (work/"oracle.tsv").read_text().splitlines():
        tag, *args = line.split("\t")
        if tag == "file":
            path = Path(args[0])
            rows = files[path] = []
            if opts.locals_only and opts.structural:
                source = path.read_bytes().decode().encode("utf-16-le")
        else:
            pos, owner, name, result, dest, structural = args
            if (tag == "local") == opts.locals_only:
                if tag == "local" and opts.structural:
                    dest = local_target(dest, name, path, source)
                rows.append([tag,pos,owner,name,structural if opts.structural else result,dest])
    if opts.check_definitions and opts.locals_only and not opts.file:
        expected = {"scala":29208, "spark-3.5.6-2.12":31994, "spark-3.5.6-2.13":29948,
                    "spark-4.0.0-2.13":36471}
        assert sum(len(items) for items in files.values()) == expected[label], label
    return replay(label, opts, root, options, work, files, structural_type if opts.structural else normalized)

if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("projects",nargs="*",default=["scala"]+[f"spark-{v}-{s}" for v,s in SPARK])
    cli.add_argument("--structural", action="store_true", help="Expand refinement and existential types")
    cli.add_argument("--locals-only", action="store_true", help="Replay local bindings separately")
    arguments(cli)
    options=cli.parse_args()
    fails=sum(run(label,options) for label in options.projects)
    raise SystemExit(options.check and fails>0)
