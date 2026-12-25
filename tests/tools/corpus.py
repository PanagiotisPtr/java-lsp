"""Repeatable source and diagnostic workloads. Never evaluate repository builds."""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import time
from zipfile import ZipFile

from fixtures import ROOT, KOTLIN, SCALA, SPARK, get_cp
from lsp import Lsp

FIXTURES = ROOT.parent / "fixtures"
REPOS = {
    "commons-lang": ("apache", "rel/commons-lang-3.17.0", "29ccc7665f3bc5d84155a3092ab2209a053324e6"),
    "spring-framework": ("spring-projects", "v6.2.3", "debd312d506a16e9337a647af9093a58cf3adaed"),
}
JARS = {
    "kotlin": ("kotlin-" + KOTLIN[-1], "kotlin-stdlib-"),
    "scala": ("scala-" + SCALA[1], "scala-library-"),
    **{f"spark-{v}-{s}": (f"spark-{v}-{s}", "spark-sql_") for v, s in SPARK}
}


def project(name, fetch):
    root = FIXTURES / name
    opt = {"trusted": False, "watchFiles": False}
    if name in REPOS:
        owner, tag, rev = REPOS[name]
        if fetch and not root.exists():
            sp.run(["git", "clone", "--depth=1", "--branch", tag, "--single-branch",
                    f"https://github.com/{owner}/{name}.git", root], check=True)
        assert sp.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip() == rev
        if name == "commons-lang":
            opt["release"] = 8
        else:
            opt["release"] = 17
    elif name in JARS:
        label, prefix = JARS[name]
        paths = get_cp(label).split(os.pathsep)
        binary = next(Path(p) for p in paths if Path(p).name.startswith(prefix))
        jar = binary.with_name(binary.stem + "-sources.jar")
        if not root.exists():
            if not jar.exists():
                raise RuntimeError(f"Run fixtures.py sources for {jar.name}")
            with ZipFile(jar) as archive:
                total = 0
                for item in archive.infolist():
                    path = Path(item.filename)
                    if path.is_absolute() or ".." in path.parts or path.suffix not in (".kt", ".java", ".scala"):
                        continue
                    total += item.file_size
                    assert total < 128 * 1024**2
                    dest = root / path
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    dest.write_bytes(archive.read(item))
        if not name.startswith("spark"):
            paths = [p for p in paths if Path(p).name.startswith(("scala-library-", "kotlin-stdlib-", "annotations-"))]
        opt["classpath"] = paths
        if name == "kotlin":
            with ZipFile(binary) as classes:
                names = [Path(p).stem for p in classes.namelist() if p.endswith(".kotlin_module")]
                if names:
                    opt["kotlinModule"] = min(names, key=len)
    else:
        root = Path(name).resolve(strict=True)
    return root, opt


def inspect(root, options):
    args = [os.getenv("JAVA_LSP", "target/release/java-lsp"), "--inspect", root]
    if "release" in options:
        args += ["--release", str(options["release"])]
    result = json.loads(sp.check_output(args))
    return {k: result[k] for k in ("elapsedMs", "sources", "reused", "declaredClasses", "members", "parseErrors", "incomplete")}


def source_file(root, path):
    # Java packages may be named target or build, as in Spring AOP.
    if {".git", ".jdtls", ".gradle"} & set(path.parts):
        return False
    if root.name in {"src", "java", "kotlin", "scala"}:
        return True
    for part in path.parts:
        if part == "src":
            break
        if part in {"target", "build", "dist", "out"}:
            return False
    return True


def check(root, options, cli):
    if root.name == "commons-lang":
        root = root / "src/main/java"
    times = []
    kinds = Counter()
    details = []
    with Lsp(root=root, options=options, caps={"textDocument":{"diagnostic":{}}}) as l:
        status = l.ready()["message"]
        for src in sorted(root.rglob("*")):
            path = src.relative_to(root)
            if not source_file(root, path):
                continue
            if src.suffix not in (".kt", ".scala", ".java") or cli.ext and src.suffix != "." + cli.ext:
                continue
            if root.name == "spring-framework" and "/src/main/" not in str(src):
                continue
            if cli.limit and len(times) >= cli.limit:
                break
            uri = src.as_uri()
            text = src.read_text()
            t = time.perf_counter()
            l.open(uri, text)
            ds = l.diagnostics(uri)
            dt = (time.perf_counter() - t) * 1000
            times.append(dt)
            for d in ds:
                kinds[(d["severity"], d.get("code"))] += 1
            if ds or dt >= 250:
                details.append({"path":str(path), "ms":round(dt,2), "diagnostics":ds})
            l.close(uri)
            l.notes.clear()
            if cli.verbose and (len(times) % 50 == 0 or dt >= 250):
                print(root.name,len(times),path,round(dt,1),len(ds),file=sys.stderr,flush=True)
    times.sort()
    assert times, root
    return {"indexed":status, "files":len(times), "errors":sum(v for (severity, _),v in kinds.items() if severity == 1),
            "codes":{str(k):v for k,v in kinds.most_common()}, "peakMiB":round(l.peak_mb, 1),
            "ms":[round(times[int(len(times)*n/100)],2) for n in (50,95,99)] + [round(times[-1],2)],
            "details":details}


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("projects", nargs="+")
    cli.add_argument("--fetch", action="store_true")
    cli.add_argument("--inspect", action="store_true")
    cli.add_argument("--check", action="store_true")
    cli.add_argument("--limit", type=int)
    cli.add_argument("--ext")
    cli.add_argument("--verbose", action="store_true")
    cli.add_argument("--output", type=Path)
    args = cli.parse_args()
    reports = {}
    failed = False
    for name in args.projects:
        root, options = project(name, args.fetch)
        report = inspect(root, options) if args.inspect else check(root, options, args)
        failed |= bool(report.get("errors") or report.get("parseErrors") or report.get("incomplete"))
        reports[root.name] = report
        print(root.name, {k: len(v) if k in ("parseErrors","details") else v for k,v in report.items()}, flush=True)
        if args.output:
            args.output.write_text(json.dumps(reports, indent=2))
    sys.exit(1 if args.check and failed else 0)
