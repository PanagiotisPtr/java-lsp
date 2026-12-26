"""Replay all javac-resolved method calls and references in a real Java source tree."""
import argparse
from functools import lru_cache
from collections import Counter
import json
import os
from pathlib import Path
import re
import subprocess as sp
import tempfile
import time

from corpus import project, source_file
from lsp import Lsp, at, position


def compile_project(home, root, release, cp, symbols=False):
    with tempfile.TemporaryDirectory() as work:
        paths = sorted(p for p in root.rglob("*.java")
                       if source_file(root, p.relative_to(root)))
        assert paths, root
        listing = Path(work) / "sources"
        listing.write_text("\n".join(map(str, paths)))
        sp.run([home/"bin/javac", "-d", work, "tests/compiler/Bindings.java"], check=True)
        return sp.check_output([home/"bin/java", "-cp", work, "Bindings", "--symbols" if symbols else "--project",
                                str(release), cp, listing], text=True)


def normalized(result):
    return re.sub(r"capture#\d+ of ", "", result).replace(" ", "").replace("$", ".")


@lru_cache(maxsize=256)
def file_text(path):
    return Path(path).read_bytes().decode("utf-8").encode("utf-16-le")


@lru_cache(maxsize=65536)
def destination(target):
    path, begin = target.rsplit(":", 1)
    prefix = file_text(path)[:int(begin)*2].decode("utf-16-le")
    return Path(path).as_uri(), position(prefix, len(prefix))


def definition(client, args, target):
    dest = client.call("textDocument/definition", args) or {}
    if isinstance(dest, list):
        if len(dest) != 1:
            return destination(target), (None, dest)
        dest = dest[0]
    location = (dest.get("uri"), dest.get("range", {}).get("start"))
    expected = destination(target)
    return (expected, location) if location != expected else None


def replay(home, root, release, cp, oracle, options):
    opts = {"javaHome": str(home), "release": release, "trusted": False, "watchFiles": False}
    if cp and not options.discover:
        opts["classpath"] = cp.split(os.pathsep)
    files = {}
    for line in oracle.splitlines():
        category, *row = line.split("\t")
        if category == "file":
            calls = files[Path(row[0])] = []
        else:
            assert options.symbols == (category != "call"), "Incompatible oracle, regenerate it"
            calls.append([category,*row])
    caps = {"textDocument":{"diagnostic":{}}}
    failed = []
    kinds = Counter()
    coverage = Counter()
    count = definitions = params = 0
    start = time.monotonic()
    with Lsp(root=root, options=opts, caps=caps) as client:
        print(client.ready()["message"], flush=True)
        for file, calls in files.items():
            uri = file.as_uri()
            source = file.read_bytes().decode("utf-8")
            utf16 = source.encode("utf-16-le")
            client.open(uri, source)
            model = client.call("javaLsp/projectModel", {"textDocument":{"uri":uri}, "includeAnalysis":True})
            if model["analysis"]["limited"]:
                failed.append(dict(file=str(file.relative_to(root)), line=1, kind="limited", issue=model["analysis"]))
                kinds["limited"] += 1
            for d in client.diagnostics(uri):
                if d.get("severity") == 1:
                    failed.append(dict(file=str(file.relative_to(root)), line=d["range"]["start"]["line"]+1,
                                       issue=d["message"], kind="diagnostic"))
                    kinds["diagnostic"] += 1
            for category, offset, owner, member, descriptor, result, arguments, target in calls:
                coverage[category] += 1
                pos = int(offset)
                if len(utf16) != 2 * len(source):
                    pos = len(utf16[:pos*2].decode("utf-16-le"))
                args = at(uri, source, pos)
                data = client.call("javaLsp/resolve", args) or {}
                have = [data.get(k) for k in ("owner", "name", "descriptor", "result")]
                want = [owner, member, descriptor, result]
                count += 1
                mismatch = []
                if arguments != "-":
                    params += 1
                    supplied = data.get("arguments")
                    actual = "|".join(supplied) if supplied is not None else "<missing>"
                    if normalized(arguments) != normalized(actual):
                        mismatch.append(("parameters", [owner, member, descriptor, arguments], [actual]))
                if target != "-":
                    definitions += 1
                    if diff := definition(client, args, target):
                        mismatch.append(("definition", [owner, member, descriptor, *diff[0]], list(diff[1])))
                if owner == "-":
                    kind = "type" if normalized(result) != normalized(str(have[3])) else None
                elif have[0] is None:
                    kind = "unresolved"
                elif have[:3] != want[:3]:
                    kind = "overload" if have[1:3] != want[1:3] else "owner"
                elif result != "-" and normalized(result) != normalized(str(have[3])):
                    kind = "type"
                else:
                    kind = None
                if kind:
                    mismatch.append((kind, want, have))
                for kind, expected, actual in mismatch:
                    kinds[kind] += 1
                    failed.append(dict(file=str(file.relative_to(root)), line=args["position"]["line"]+1,
                                       char=args["position"]["character"], category=category, kind=kind, expected=expected, actual=actual))
            client.close(uri)
            client.notes.clear()
    print(f"Java {release}, {len(files)} files, {count} bindings {dict(coverage)}, "
          f"{len(failed)} differences {dict(kinds)}, {time.monotonic()-start:.2f}s, {client.peak_mb:.0f} MiB, "
          f"{definitions} definitions, {params} signatures")
    if options.output:
        options.output.write_text(json.dumps(failed, indent=2))
    for row in failed[:options.show]:
        print(row)
    return bool(failed)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--home", type=Path, default=Path(os.environ["JAVA_HOME"]))
    cli.add_argument("--root", type=Path, help="Defaults to Apache Commons Lang production sources")
    cli.add_argument("--release", type=int, default=8)
    cli.add_argument("--classpath", default="")
    cli.add_argument("--symbols", action="store_true", help="Compare fields, locals, types and constructors")
    cli.add_argument("--discover", action="store_true", help="Only supply the classpath to javac")
    cli.add_argument("--oracle", type=Path, help="Store or reuse a test-only javac transcript on fixed sources")
    cli.add_argument("--output", type=Path, help="Write all discrepancies in JSON")
    cli.add_argument("--show", type=int, default=4)
    args = cli.parse_args()
    root = args.root.resolve() if args.root else project("commons-lang", False)[0] / "src/main/java"
    if args.oracle and args.oracle.is_file():
        oracle = args.oracle.read_text()
    else:
        oracle = compile_project(args.home, root, args.release, args.classpath, args.symbols)
        if args.oracle:
            args.oracle.write_text(oracle)
    raise SystemExit(replay(args.home, root, args.release, args.classpath, oracle, args))

