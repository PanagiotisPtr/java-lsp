"""Verify primitive conversion fixes independently, together and in unsafe contexts."""
import argparse
from pathlib import Path
import tempfile

from idea import SAMPLE, preferred, run_variants
from lsp import Lsp, apply_edits

GUARDS = """import java.util.List;
class Guards {
    static final int NON_CONSTANT = Integer.valueOf(7);
    String interned() { return "n=" + Integer.valueOf(7); }
    Number narrow(boolean b, byte n) { return b ? Integer.valueOf(7) : n; }
    static int pick(Number value) { return 1; }
    static int pick(long value) { return 2; }
    int narrow(Character x) { return (short) x.charValue(); }
    int widen(Long x) { return x.intValue(); }
    int overload(Integer x) { return pick(x.intValue()); }
    Integer instance() { throw new AssertionError(); }
    Integer sideEffect(int n) { return instance().valueOf(n); }
    <T extends Number> T generic(int n) { return (T) Integer.valueOf(n); }
    Object avoidNull(Integer n) { return n.intValue(); }
    String concat(Integer n) { return ("n=" + n.intValue()); }
    boolean two(Integer x, Integer y) { return (x.intValue()) == (y.intValue()); }
    boolean keepIdentity(Integer x, Integer y) { return x == y; }
    boolean compare(Integer i, int j) { return i == Integer.valueOf(j); }
    Integer maybe(Integer x, boolean b) { return b ? Integer.valueOf(42) : x; }
    void remove(List<Integer> ints, Integer i, int j) {
        ints.remove(i.intValue());
        ints.remove(Integer.valueOf(j));
    }
}"""


def exercise(work, release):
    src = SAMPLE / "sample/Boxing.java"
    source = src.read_text()
    if release < 10:
        source = "\n".join("" if "var " in s else s for s in source.split("\n"))
    programs, all_edits = [source], []
    with Lsp(options={"release": release}, caps={"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        client.open(src.as_uri(), source)

        def issues():
            diagnostics = client.diagnostics(src.as_uri())
            assert not [d for d in diagnostics if d["severity"] == 1], diagnostics
            return [d for d in diagnostics if d["code"] in ("UnnecessaryBoxing", "UnnecessaryUnboxing")]

        problems = issues()
        assert len(problems) == 46, problems
        for d in problems:
            edits, count = preferred(client, src, [d])
            if d["range"]["start"]["line"] == 81:
                assert not count, "Do not remove the enclosed comment"
                continue
            assert count == 1, (release, d)
            programs.append(apply_edits(source, edits))
            all_edits.extend(edits)
        changed = apply_edits(source, all_edits)
        assert "/* also keep */ i" in changed and "Long wider(int i) { return (long) i; }" in changed
        assert "int chained(int i) { return i; }" in changed
        client.change(src.as_uri(), changed, 2)
        assert [d["range"]["start"]["line"] for d in issues()] == [81]
        programs.append(changed)
        client.change(src.as_uri(), GUARDS, 3)
        assert not issues(), issues()

    run_variants(work, release, "Boxing", "BoxingChecks", programs)
    print(f"Java {release} ran the original, {len(programs)-2} isolated conversion fixes and the combined edit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("releases", type=int, nargs="*", default=[8, 11, 17, 21])
    for version in parser.parse_args().releases:
        with tempfile.TemporaryDirectory() as tmp:
            exercise(Path(tmp), version)
