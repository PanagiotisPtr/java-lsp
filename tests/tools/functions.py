"""Compare both Java callable rewrites with IDEA, then compile and run each result."""
from collections import Counter
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile

from lsp import TRANSACTIONAL, Lsp, apply_edits, position

EDITOR = Path(__file__).resolve().parents[1] / "idea/editor"
URI = "file:///sample/Functions.java"
VERIFY = """    static void verify() {
        Functions f = new Functions(5);
        assert f.parse().apply("21")==21 && f.refParse().apply("23")==23;
        assert f.trim().apply(" a ").equals("a") && f.refTrim().apply(" b ").equals("b");
        assert f.slice().apply("abc",1).equals("bc") && f.refSlice().apply("xyz",2).equals("z");
        assert f.multiply().applyAsInt(2)==10 && f.refMultiply().applyAsInt(3)==15;
        assert f.unbound().applyAsInt(f,5)==25 && f.refUnbound().applyAsInt(f,6)==30;
        assert f.makeList().get().add("a") && f.refList().get().add("b");
        assert f.ctor().make(3).scale==3 && f.refCtor().make(4).scale==4;
        assert f.table().apply(3).length==3 && f.table().apply(3)[0]==null;
        assert f.refTable().apply(2).length==2 && f.refTable().apply(1)[0]==null;
        assert f.vector().apply(3)[1]==0 && f.refVector().apply(4).length==4;
        f.consume().accept("abc");
        f.refConsume().accept("z");
        assert writes==4;
        assert f.vararg().apply("x","y").equals("x:y") && f.refVararg().apply("l","r").equals("l:r");
        String[] parts={"A","B","C"};
        assert f.passArray().apply(parts).equals("A:B:C") && f.refArray().apply(parts).equals("A:B:C");
        assert f.generic().apply("a").equals("a") && f.refGeneric().apply("b").equals("b");
        assert f.inherit().apply("a").equals("<a>") && f.refInherit().apply("b").equals("<b>");
        assert f.block().apply(" c ").equals("c");
        assert f.index().apply(Arrays.asList(parts),0).equals("A") && f.refIndex().apply(Arrays.asList(parts),1).equals("B");
        IntUnaryOperator first=f.refBound(), second=f.refConflict(6,7);
        assert created==2;
        assert first.applyAsInt(7)==7 && second.applyAsInt(7)==14 && first.applyAsInt(2)==2;
        assert created==2;
        assert f.refLocal(f).applyAsInt(3)==15 && f.refNullable(f).applyAsInt(2)==10;
        try {f.refNullable(null); throw new AssertionError();} catch (NullPointerException expected) {}
        try {f.refLocal(null); throw new AssertionError();} catch (NullPointerException expected) {}
        assert f.mapped("abc").get()==3 && f.refMapped("de").get()==2;
        assert f.sum("2,3")==5 && f.refSum("7,9")==16;
        IntUnaryOperator lazy=f.delayed(), nullable=f.nullable(null);
        assert created==2 && lazy.applyAsInt(2)==6 && lazy.applyAsInt(2)==8;
        try {nullable.applyAsInt(0); throw new AssertionError();} catch (NullPointerException expected) {}
        assert f.conditional(false).applyAsInt(3)==15 && created==4;
        IntUnaryOperator selected=f.conditional(true);
        assert created==5 && selected.applyAsInt(3)==15 && created==5;
    }
"""


def actions(client, text, at, requested="refactor.rewrite", uri=URI):
    pos = position(text, at)
    return client.call("textDocument/codeAction", {
        "textDocument": {"uri": uri}, "range": {"start":pos, "end":pos},
        "context": {"only":[requested], "diagnostics":[]}})


def variants(release):
    # Preserve comments, delayed evaluation and conditional captures.
    omitted = Counter(["comment", "delayed", "nullable", "conditional"])
    expected = Counter()
    for line in (EDITOR / "functions.tsv").read_text().splitlines():
        _, name, action = line.split("\t")
        expected[name, action] += 1
    text = (EDITOR / "Functions.java").read_text()
    got = Counter()
    edits = []
    yield text
    with Lsp(options={"release":release, "offline":True, "trusted":False}, caps=TRANSACTIONAL) as client:
        client.ready()
        client.open(URI, text)
        assert not [d for d in client.diagnostics(URI) if d["severity"]==1]
        for marker in re.finditer(r"::|->", text):
            line = text[text.rfind("\n", 0, marker.start())+1:marker.start()]
            name = line.split("(")[0].split()[-1]
            items = actions(client, text, marker.start())
            if not items:
                continue
            [action] = items
            assert action["kind"] == "refactor.rewrite"
            got[name, action["title"]] += 1
            [change] = action["edit"]["documentChanges"]
            assert change["textDocument"] == {"uri":URI,"version":1}
            edits.extend(change["edits"])
            updated=apply_edits(text,change["edits"])
            assert updated.count("/* keep */")==2
            yield updated
        assert not got - expected, got - expected
        missing = Counter(key[0] for key in (expected-got).elements())
        assert missing == omitted, missing
        combined = apply_edits(text, edits)
        for version, src in enumerate((combined, text),2):
            client.change(URI,src,version)
            errors = [d for d in client.diagnostics(URI) if d["severity"]==1]
            assert not errors, errors[:2]
        yield combined


def verify(release):
    with tempfile.TemporaryDirectory() as work:
        paths, calls = [], []
        for i, original in enumerate(variants(release)):
            code = original.rstrip()[:-1] + VERIFY + "}\n"
            path = Path(work) / f"Functions{i}.java"
            path.write_text(code.replace("Functions", f"Functions{i}").replace("Parent", f"Parent{i}"))
            paths.append(path)
            calls.append(f"Functions{i}.verify();")
        main = Path(work) / "Verify.java"
        main.write_text("package sample; class Verify {public static void main(String[] args) {" + "".join(calls) + "}}")
        sp.run(["javac", "-proc:none", "-Xlint:-options", "--release", str(release), "-d", work, main, *paths], check=True)
        sp.run(["java", "-ea", "-cp", work, "sample.Verify"], check=True)
        print(f"Java {release} compiled and ran {len(paths)-2} individual rewrites, the original and the combined edit")


if __name__ == "__main__":
    for level in sys.argv[1:] or ["21"]:
        verify(int(level))
