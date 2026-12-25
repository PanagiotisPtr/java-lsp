"""Shared UTF-16 replay for the Kotlin and Scala compiler fixtures."""
from bisect import bisect_right
from collections import Counter
import json
import re
import time

from lsp import Lsp
from project_bindings import destination


def arguments(cli):
    cli.add_argument("--build",action="store_true")
    cli.add_argument("--report",default="report")
    cli.add_argument("--file")
    cli.add_argument("--definitions",action="store_true")
    cli.add_argument("--diagnostics",action="store_true")
    cli.add_argument("--check",action="store_true")
    cli.add_argument("--check-definitions", action="store_true", help="Require every compiler-provided declaration location to match")
    cli.add_argument("--check-navigation",action="store_true",
                     help="Require a type at every site, all available definitions and no error diagnostics")

def array_suffix(ty, name):
    prefix = name + "<"
    # A JVM array suffix can follow a parameterized or nested element.
    while prefix in ty:
        start = ty.rfind(prefix)
        element = start + len(prefix)
        depth = 1
        for end in range(element, len(ty)):
            depth += (ty[end] == "<") - (ty[end] == ">")
            if depth == 0:
                ty = ty[:start]+ty[element:end]+"[]"+ty[end+1:]
                break
        else: break
    return ty


def replay(label, opts, root, options, work, files, normalized):
    if opts.check_definitions:
        opts.definitions = True
    if opts.check_navigation:
        opts.definitions = opts.diagnostics = True
    count = Counter()
    misses = []
    start = time.monotonic()
    with Lsp(root=root, options=options, caps={"textDocument":{"diagnostic":{}}}) as client:
        client.ready()
        for path, rows in files.items():
            name = str(path.relative_to(root))
            if path.suffix not in {".scala", ".kt"} or opts.file and not re.search(opts.file,name): continue
            count["files"] += 1
            text = path.read_bytes().decode("utf-8")
            uri = path.as_uri()
            client.open(uri,text)
            starts = [0]
            for part in text.split("\n"):
                starts.append(starts[-1] + len(part.encode("utf-16-le")) // 2 + 1)
            raw = text.encode("utf-16-le")
            if opts.diagnostics:
                for d in client.diagnostics(uri):
                    if d["severity"]==1:
                        count["diagnostic"] += 1
                        misses.append(dict(kind="diagnostic",file=name,line=d["range"]["start"]["line"]+1,issue=d["message"]))
            for tag,offset,owner,word,result,dest in rows:
                n = int(offset)
                assert raw.startswith(word.encode("utf-16-le"), n*2), (path,word,n)
                line = bisect_right(starts, n)-1
                site = {"line":line, "character":n-starts[line]}
                source = opts.definitions and dest!="-"
                q = {"textDocument":{"uri":uri}, "position":site, "includeLocation":source}
                data = client.call("javaLsp/resolve",q) or {}
                kind = []
                count[tag] += 1
                count["bindings"] += 1
                if data.get("result") in ("?",None):
                    kind.append("missing")
                elif result == "?":
                    kind.append("unrendered")
                elif normalized(result) != normalized(data["result"]):
                    kind.append("type")
                if path.suffix == ".scala" and tag != "local" and (normalized(owner) != normalized(data.get("owner")) or word != data.get("name")):
                    kind.append("member")
                if not data.get("precise"): kind.append("uncertain")
                if source:
                    count["targets"] += 1
                    target = destination(dest)
                    loc = data.get("location") or {}
                    if isinstance(loc,list):loc = loc[0]
                    if (loc.get("uri"), loc.get("range",{}).get("start")) != target:
                        kind.append("definition")
                if kind:
                    count.update(kind)
                    misses.append(dict(file=name,line=site["line"]+1,char=site["character"],tag=tag,
                                       kind=" ".join(kind),word=word,owner=owner,result=result,
                                       found=data.get("result"),parent=data.get("owner"),name=data.get("name"),
                                       issue=data.get("issue"), expected=dest if source else None,
                                       actual=loc if source and "definition" in kind else None))
            client.close(uri)
            client.notes.clear()
    print(label, dict(count), f"{time.monotonic()-start:.1f}s", f"{client.peak_mb:.0f} MiB", flush=True)
    assert count["bindings"]>0
    (work/(opts.report+".json")).write_text(json.dumps({"count":count,"misses":misses},ensure_ascii=False))
    if opts.check_definitions and (not count["targets"] or count["definition"]):
        raise SystemExit(f"{label} failed the definition checks")
    if opts.check_navigation and (not count["targets"] or any(count[k] for k in ("definition","missing","diagnostic"))):
        raise SystemExit(f"{label} failed the navigation checks")
    return len(misses)
