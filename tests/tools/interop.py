"""Check live result types against kotlinc/scalac output, then navigate JARs."""
from fixtures import KOTLIN, SCALA, ROOT, get_cp
from mixed import KT, SC, compile_source
from lsp import Lsp, at
import argparse
import os
import re
import subprocess as sp

JOB = '''package demo;
public class Job {
    public String getName() {return "user";}
    public int run(int i) {return 1;}
    public String run(String text) {return text;}
    public Number run(Number n) {return n;}
    public static <T> T first(java.util.List<T> entries) {return entries.get(0);}
}
'''
SHARED = [
    ('j.run("a")', 'run'), ('j.run(1)', 'run'), ('c.item', 'item'),
    ('Codec.make("x").item', 'item'), ('Person("p").copy(id=2).name', 'name'),
    ('j.getName().trim()', 'trim'), ('Person("p").id','id'),
]
KT_EXPRESSIONS = [
    ('j.name','name'), ('c.label(text="hello")','label'), ('c.maybe(null)','maybe'),
    ('c.read("ok")','read'), ('"hi".greet()','greet'), ('s?.trim()','trim'),
    ('Person("p").component1()','component1'), ('c.label("hi", suffix="!")','label'),
    ('Codec("value").item','item'),
]
SC_EXPRESSIONS = [
    ('c.label','label'), ('c.read("value")','read'), ('c.read(1)','read'),
    ('c.order(42)','order'), ('c.order("key")','order'), ('c.read(text = "v", n = 2)','read'),
    ('new Codec("value").item','item'),
]


def generate(kotlin):
    expressions = SHARED + (KT_EXPRESSIONS if kotlin else SC_EXPRESSIONS)
    header = "fun probe{}(j: Job, c: Codec<String>, s: String?)" if kotlin else "def probe{}(j: Job, c: Codec[String], s: String)"
    src = "package demo\nclass Calls {\n"
    probes = []
    for i, (expr, name) in enumerate(expressions):
        src += "    " + header.format(i) + " = "
        probes.append((len(src) + expr.rindex(name), name, expr))
        src += expr + "\n"
    return src + "}\n", probes


def compile_probes(lang, version, level, folder, ext, src):
    model = folder / ("Example." + ext)
    job = folder / "Job.java"
    use = folder / ("Calls." + ext)
    output = folder / ("interop-" + level)
    output.mkdir(exist_ok=True)
    job.write_text(JOB)
    use.write_text(src)
    java = folder / "Use.java"
    expr = ('Codec.make("hey").getItem().trim()+c.label("ok")+c.readJava("x")+Messages.greet("msg",1)'
            if lang == "kotlin" else 'Codec.make("hey").item().trim()+c.read("ok",2)+c.read(1)')
    java.write_text("package demo; class Use { String test(Codec<String> c){return " + expr + ";} }")
    sp.run(["javac", "-proc:none", "--release", "8", "-Xlint:-options", "-d", output, job], check=True)
    compile_source(lang, version, output, [model, use], str(output), level)
    cp = os.pathsep.join([str(output), get_cp(lang+"-"+version)])
    sp.run(["javac", "-proc:none", "-cp", cp, "-d", output, java], check=True)


def check(lang, version, level, build):
    folder = ROOT / (lang + "-" + version)
    kt = lang == "kotlin"
    ext = "kt" if kt else "scala"
    src, probes = generate(kt)
    if build:
        compile_probes(lang, version, level, folder, ext, src)
    output = folder / ("interop-" + level)
    info = sp.check_output(["javap", "-classpath", output, "-public", "demo.Calls"], text=True)
    results = {int(i): ty for ty, i in re.findall(r"public (?:final )?(\S+) probe(\d+)\(", info)}
    assert len(results) == len(probes), info
    fail = 0
    for mode in ["live", "binary"]:
        cp = [str(folder/"example.jar")] if mode == "binary" else []
        with Lsp(options={"classpath":cp, "release": 8, "kotlinVersion": level if kt else None,
                          "scalaVersion": None if kt else level}) as lsp:
            lsp.ready()
            use = "file:///test/demo/Calls." + ext
            model = "file:///test/demo/Example." + ext
            caller = "file:///test/demo/Use.java"
            job = "file:///test/demo/Job.java"
            lsp.open(job, JOB)
            if mode == "live":
                lsp.open(model, KT if kt else SC)
            lsp.open(use, src)
            lsp.open(caller, (folder/"Use.java").read_text())
            for uri in [caller, use]:
                diags = lsp.diagnostics(uri)
                if diags:
                    print(lang, version, mode, uri, diags[:3])
                    fail += 1
            for i, (offset, name, expr) in enumerate(probes):
                args = at(use, src, offset)
                result = lsp.call("javaLsp/resolve", args) or {}
                ty = result.get("result","")
                if ty.rstrip("?") != results[i] or not result.get("precise") or not result.get("location"):
                    print(lang, version, mode, expr, "expected", results[i], "got", result)
                    fail += 1
                elif kt and name in ("maybe","trim") and ty.endswith("?") != ("?" in expr or name=="maybe"):
                    print("nullability differs", expr, ty)
                    fail += 1
            lsp.change(job, JOB.replace("run(String", "run(Boolean"), 2)
            diagnostics = lsp.diagnostics(use)
            if not any(d["range"]["start"]["line"] == 2 for d in diagnostics):
                print("missing unsaved diagnostic", version, mode, diagnostics[:2])
                fail += 1
            lsp.change(job, JOB, 3)
            if any(d["range"]["start"]["line"] == 2 for d in lsp.diagnostics(use)):
                print("stale diagnostic", version, mode)
                fail += 1
    print(lang, version, "language", level, 2*len(probes), "bindings,", fail, "differences",flush=True)
    return fail


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--build", action="store_true")
    cli.add_argument("--versions", nargs="*", default=KOTLIN+SCALA)
    cli.add_argument("--levels", action="store_true")
    options = cli.parse_args()
    errors = 0
    for v in options.versions:
        lang = "kotlin" if v in KOTLIN else "scala"
        levels = [v.rsplit(".", 1)[0]]
        if options.levels and v == KOTLIN[-1]:
            levels = ["2.2", "2.3", "2.4"]
        for level in levels:
            errors += check(lang, v, level, options.build)
    raise SystemExit(bool(errors))
