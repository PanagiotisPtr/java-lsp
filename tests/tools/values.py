"""Verify Java annotation and enum insertions against IDEA, javac and executed switches."""
import re
import subprocess as sp
import sys
import tempfile
from pathlib import Path

from editor import EDITOR, EXPECTED
from lsp import Lsp, at

MARK = re.compile(r"(\w*)/\*([+!^])(\w+)\*/")
# The platform completion service also offers constants already covered
# by another label. Prove these exclusions with independent javac errors.
DUPLICATES = {
    "caseSmart": ["NEXT"], "caseSome": ["NORMAL"], "caseEmpty": ["NORMAL"],
    "caseEmptyComma": ["NEXT", "NOW"], "caseCompound": ["NEXT", "NOW"],
    "caseExcluded": ["LAST"], "caseInner": ["NEXT"], "caseOuter": ["NORMAL"],
    "caseGrouped": ["TUESDAY"], "caseQualified": ["NEXT"],
}


def verify(release):
    code = (EDITOR / "Completion.java").read_text()
    code = "package sample;\n\nimport java.util.List;\n" + code[code.index("enum Priority"):]
    if release < 9:
        code = re.sub(r".*@Deprecated.*\n", "", code)
    if release < 14:
        code = code[:code.index("class EnumRules")]
    elif release < 21:
        code = code.replace("case Priority.", "case ")
    expected = {key: set(result.split(",")) for kind, key, result, *_ in (s.split("\t") for s in EXPECTED)
                if kind in ("enum", "attribute")}
    uri = "file:///sample/EnumSites.java"
    choices = {}
    with Lsp(options={"release": release, "trusted": False}, caps={"textDocument": {
            "completion": {"completionItem": {"snippetSupport": True}}}}) as lsp:
        lsp.open(uri, code)
        lsp.ready()
        for mark in MARK.finditer(code):
            prefix, mode, key = mark.groups()
            rows = lsp.call("textDocument/completion", at(uri, code, mark.end(1)))["items"]
            chosen = [r for r in rows if r["kind"] == (10 if mode == "+" else 20)
                      and r["label"].startswith(prefix)]
            assert mode == "!" or rows == chosen, (key, rows[:4])
            assert all(r["sortText"].startswith("0") for r in chosen), key
            labels = {r["label"] for r in chosen}
            blocked = set(DUPLICATES.get(key, []))
            assert labels.isdisjoint(blocked) and labels | blocked == expected.pop(key), (key, labels)
            choices[key] = chosen
    assert release < 14 or not expected, expected
    with tempfile.TemporaryDirectory() as work:
        paths = []
        main = []
        cmd = ["javac", "-proc:none", "--release", str(release), "-d", work]
        failures = [(key, bad) for key in choices for bad in DUPLICATES.get(key, [])]

        def program(index, rejected=None):
            imports, selected = set(), {}
            def insert(mark):
                key = mark[3]
                if rejected and key == rejected[0]:
                    return rejected[1]
                row = choices[key][index % len(choices[key])]
                for edit in row.get("additionalTextEdits", []):
                    imports.add(edit["newText"])
                text = row.get("insertText", row["label"])
                argument = "Priority.NEXT" if row["label"] in ("otherwise", "value") else ""
                selected[key] = row["label"]
                return text.replace("$0", argument)

            body = MARK.sub(insert, code)
            pkg = f"sample.check{index}"
            body = body.replace("package sample;\n", f"package {pkg};\n" + "".join(sorted(imports)))
            if not rejected:
                body += f"""
class Run {{
    public static void main(String[] args) {{
        EnumSites site = new EnumSites();
        assert site.day() == DayOfWeek.FRIDAY;
        assert site.field == Priority.{selected['enumField']};
        assert site.any() == Priority.{selected['enumBlank']};
        assert site.first(Priority.{selected['caseSome']}) == 2;
        assert site.grouped(DayOfWeek.THURSDAY) == 1;
        assert site.nestedSwitch(Priority.NORMAL, Priority.{selected['caseInner']}) == 2;
        assert site.nestedSwitch(Priority.{selected['caseOuter']}, Priority.NEXT) == 4;
    }}
}}
"""
                main.append(pkg + ".Run")
            path = Path(work) / f"Check{index}.java"
            path.write_text(body)
            return path

        paths = [program(i) for i in range(max(map(len, choices.values())))]
        sp.run([*cmd, *paths], check=True)
        for name in main:
            sp.run(["java", "-ea", "-cp", work, name], check=True)
        paths = [program(i, bad) for i, bad in enumerate(failures)]
        result = sp.run([*cmd, "-XDrawDiagnostics", *paths], capture_output=True, text=True)
        errors = re.findall(r"Check(\d+).java:\d+:\d+: compiler.err.([\w.]+)", result.stderr)
        assert sorted((int(i), msg) for i, msg in errors) == [
            (i, "duplicate.case.label") for i in range(len(failures))], result.stderr
        print(f"Java {release} compiled and ran {sum(map(len,choices.values()))} choices at {len(choices)} sites"
              f" and confirmed {len(errors)} duplicate labels")


if __name__ == "__main__":
    for level in map(int, sys.argv[1:] or [8, 11, 17, 21]):
        verify(level)
