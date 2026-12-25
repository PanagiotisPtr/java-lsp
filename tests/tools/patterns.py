"""Compile and run each accepted instanceof rewrite, then all rewrites together."""
import argparse
import json
import os
import re
from pathlib import Path
import subprocess as sp
import tempfile

from idea import BASE, SAMPLE, inputs, preferred, write
from lsp import Lsp, apply_edits


def exercise(work, release):
    src = SAMPLE / "sample/Patterns.java"
    source = src.read_text()
    expected = json.loads((BASE / "expected.json").read_text())["Patterns"]
    driver = (BASE / "PatternChecks.java").read_text()
    programs, all_edits = [source], []
    with Lsp(options={"release": release}, caps={"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        client.open(src.as_uri(), source)
        findings = client.diagnostics(src.as_uri())
        problems = sorted((d for d in findings if d["code"] == "PatternVariableCanBeUsed"),
                          key=lambda d: d["range"]["start"]["line"])
        assert [d["range"]["start"]["line"] + 1 for d in problems] == [r[0] for r in expected]
        for d in problems:
            edits, count = preferred(client, src, [d])
            assert count == 1, (release, d)
            programs.append(apply_edits(source, edits))
            all_edits.extend(edits)
        changed = apply_edits(source, all_edits)
        assert "// and this\n            // keep this too" in changed
        assert "int n = text;" in changed and "String text2)" in changed
        client.change(src.as_uri(), changed, 2)
        assert not client.diagnostics(src.as_uri())
        programs.append(changed)

    checks = []
    for i, program in enumerate(programs):
        package = f"case{i}"
        checks.append(f"{package}.PatternChecks.main(args);")
        for name, body in (("Patterns", program), ("PatternChecks", driver)):
            write(work / package / f"{name}.java", body.replace("package sample;", f"package {package};"))
    write(work / "Main.java", "class Main { public static void main(String[] args) {" + "".join(checks) + "}}")
    sp.run(["javac", "-proc:none", "--release", str(release), "-d", work, *sorted(work.rglob("*.java"))], check=True)
    sp.run(["java", "-ea", "-cp", work, "Main"], check=True)
    print(f"Java {release} ran the original, {len(problems)} isolated pattern fixes and the combined edit")


def projects(work, project):
    source, jars, _ = inputs(argparse.Namespace(commons=project == "commons", spring_core=project == "spring-core",
                                                annotations=None))
    level = 21 if project == "commons" else 17
    files = sorted(p.relative_to(source) for p in source.rglob("*.java"))
    options = {"release": level, "trusted": False, "watchFiles": False, "classpath": list(map(str, jars))}
    total = 0
    with Lsp(source, options, {"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        for path in files:
            src = source / path
            code = src.read_text()
            if "instanceof" in code:
                client.open(src.as_uri(), code)
                issues = [d for d in client.diagnostics(src.as_uri()) if d["code"] == "PatternVariableCanBeUsed"]
                changes, count = preferred(client, src, issues)
                assert count == len(issues), path
                total += count
                code = apply_edits(code, changes)
                client.close(src.as_uri())
            write(work / "changed" / path, code)
    assert total == (30 if project == "commons" else 15), total

    def build(root, out):
        sp.run(["javac", "-g:none", "-proc:none", "--release", str(level), "-d", out, "-cp",
                os.pathsep.join(map(str, jars)) or str(out), *[root / f for f in files]], check=True)
        return {p.relative_to(out): p.read_bytes() for p in out.rglob("*.class")}

    def operands(path):
        # Branch offsets and the constant pool numbers can differ.
        listing = sp.check_output(["javap", "-c", "-s", "-p", path], text=True)
        return re.findall(r"^[ \t]+\d+:[ \t]+([a-z0-9_]+)[ \t]+[^/\n]+// (.*)", listing, re.M)

    old, new = build(source, work / "before"), build(work / "changed", work / "after")
    assert old.keys() == new.keys()
    different = [p for p in old if old[p] != new[p]]
    count = 0
    for p in different:
        before = operands(work / "before" / p)
        assert before and before == operands(work / "after" / p), p
        count += len(before)
    print(f"{project} verified {total} pattern edits, {len(old)-len(different)} identical classes "
          f"and {count} symbolic operands in {len(different)} changed classes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("releases", type=int, nargs="*", default=[16, 17, 21])
    parser.add_argument("--projects", action="store_true", help="Also compare the production class files")
    args = parser.parse_args()
    if args.projects:
        for name in ("commons", "spring-core"):
            with tempfile.TemporaryDirectory() as tmp:
                projects(Path(tmp), name)
    for level in args.releases:
        with tempfile.TemporaryDirectory() as tmp:
            exercise(Path(tmp), level)
