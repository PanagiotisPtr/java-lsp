"""Replay live and postfix eligibility and compile actual accepted snippets."""
from collections import defaultdict
from pathlib import Path
import re
import subprocess as sp
import tempfile

from lsp import Lsp, apply_edits, at, position

FIXTURE = Path("tests/idea/editor")
CAPS = {"textDocument":{"completion":{"completionItem":{"snippetSupport":True}}}}
URI = "file:///sample/TemplateCases.java"
POSTFIX = set((".if .else .while .assert .not .null .nn .notnull .for .iter .fori .forr .var .sout .soutv "
               ".souf .serr .opt .reqnonnull .par .stream .toList .toSet .return .throw .twr .switch .lambda "
               ".synchronized .arg .cast .castvar .format .inst .instanceof").split())
LIVE = set("main psvm psf psfs psfi prsf sout soutv soutp soutm souf serr fori ifn inn iter itar".split())


def templates(client, source, end):
    rows = client.call("textDocument/completion", at(URI, source, end))["items"]
    for row in rows:
        if row["kind"] == 15 and row["detail"].endswith("template"):
            assert row["insertTextFormat"] == 2, row
            yield row.get("filterText", row["label"]), row


def compare(client):
    expected = {key: set(keys.split(",")) for _, key, keys in
                (line.split("\t") for line in (FIXTURE/"templates.tsv").read_text().splitlines())}
    example = (FIXTURE/"Templates.java").read_text()
    actual = defaultdict(set)
    client.open(URI, example)
    revision = 1
    for role, keys in (("+", POSTFIX), ("@", LIVE)):
        pattern = re.compile(r"/\*" + re.escape(role) + r"(\w+)\*/")
        for prefix in sorted({k[:3] if role == "+" else k[:2] for k in keys}):
            body = pattern.sub(lambda m: prefix + m[0], example)
            revision += 1
            client.change(URI, body, revision)
            for match in pattern.finditer(body):
                choices = templates(client, body, match.start())
                actual[match[1]].update(("." if role == "+" else "") + label for label, _ in choices)
    client.close(URI)
    assert set(actual) == set(expected)
    total = matched = 0
    for key, names in expected.items():
        subset = names & (LIVE if key.endswith("Body") else POSTFIX)
        # A value return in a void method is illegal. The two extensions
        # on a parenthesized expression both compile in a Java expression.
        missing = {".return"} if ".return" in names else set()
        extra = {".arg", ".opt"} if key == "condition" else set()
        assert actual[key] == subset - missing | extra, (key, subset-actual[key], actual[key]-subset)
        matched += len(actual[key] & subset)
        total += len(subset)
    print(f"Templates matched {matched}/{total} applicable choices in scope across {len(expected)} contexts"
          f" ({sum(map(len,expected.values()))} total IDE choices)")


def expand(snippet, fields, cursor=""):
    values = dict(enumerate(fields, 1))
    values[0] = cursor
    def fill(mark):
        if mark[1]:
            return mark[1]
        i = int(mark[2] or mark[4])
        return values.setdefault(i, mark[3] or "")
    return re.sub(r"\\([\\$])|\$\{(\d+):([^}]*)\}|\$(\d+)", fill, snippet)


CASES = [
    # Key, statement or expression, expected expansion with $0 removed, optional placeholder values.
    ("main", "ma|", "public static void main(String[] args)"),
    ("psvm", "psv|", "public static void main(String[] args)"),
    ("psf", "psf|", "public static final String MSG", "String", "MSG", '""'),
    ("psfs", "psfs|", 'public static final String NAME = "";'),
    ("psfi", "psfi|", "public static final int NAME = 0;"),
    ("prsf", "prs|", "private static final int N", "int", "N", "1"),
    ("sout", "sou|", "System.out.println(n);", "n"),
    ("serr", "ser|;", "System.err.println(n);", "n"),
    ("souf", "sou|", 'System.out.printf("%d",n);', "%d", ",n"),
    ("soutm", "soutm|", 'run")'),
    ("soutp", "soutp|", '"n = " + n'),
    ("soutv", "soutv|", '"values = " + values'),
    ("fori", "fori|", "i < n", "n"),
    ("ifn", "ifn|", "values == null"),
    ("inn", "inn|", "values != null"),
    ("iter", "ite|", "item : values"),
    ("itar", "ita|", "values.length"),
    (".if", "ok.if|;", "if (ok) {"),
    (".else", "ok.el|", "if (!ok) {"),
    (".not", "assert ok.no|;", "assert !ok;"),
    (".while", "ok.wh|", "while (ok) {"),
    (".assert", "ok.as|", "assert ok;"),
    (".null", "text.nu|", "if (text == null)"),
    (".nn", "text.nn|;", "if (text != null)"),
    (".notnull", "text.notn|", "if (text != null)"),
    (".inst", "ref.ins|", "ref instanceof String", "String"),
    (".instanceof", "ref.insta|", "ref instanceof String", "String"),
    (".for", "values.fo|", "item : values"),
    (".iter", "names.it|", "item : names"),
    (".fori", "names.for|", "size = names.size()"),
    (".forr", "n.for|", "i = n - 1"),
    (".var", "text.trim().va|;", "text2 = text.trim()"),
    (".var", "return text.trim().va|;", "return text2;"),
    (".var", "accept(names.get(0).va|);", "accept(text2);"),
    (".sout", "text.sou|", "System.out.println(text);"),
    (".soutv", '("$" + text).soutv|', r'\"$\" + text) = " + ("$" + text)'),
    (".souf", "text.sou|;", 'System.out.printf("%s%n", text);'),
    (".serr", "text.se|", "System.err.println(text);"),
    (".opt", "return text.op|;", "return java.util.Optional.ofNullable(text);"),
    (".opt", "return (ok && n>0).op|;", "Optional.of((ok && n>0))"),
    (".reqnonnull", "return text.req|;", "Objects.requireNonNull(text)"),
    (".par", "return text.pa|;", "return (text);"),
    (".stream", "return values.st|;", "Arrays.stream(values)"),
    (".toList", "return words.toL|;", "Arrays.asList(words)"),
    (".toList", "return names.toL|;", "new java.util.ArrayList<>(names)"),
    (".toSet", "return names.toS|;", "new java.util.HashSet<>(names)"),
    (".return", "text.ret|", "return text;"),
    (".throw", "new IllegalArgumentException().th|", "throw new IllegalArgumentException();"),
    (".twr", "names.stream().tw|", "resource = names.stream()"),
    (".switch", "n.sw|;", "switch (n)"),
    (".lambda", "text.trim().lam|", "Supplier<String> supplier = () -> text.trim();"),
    (".lambda", "task.run().la|", "Runnable task2 = () -> task.run();"),
    (".synchronized", "ref.syn|", "synchronized (ref)"),
    (".arg", "(ok && n>0).ar|;", "accept((ok && n>0));", "accept"),
    (".cast", "return ref.ca|;", "((String) ref)", "String"),
    (".castvar", "ref.castv|", "String object = (String) ref;", "String"),
    (".format", "return text.for|;", '"x"', '"x"'),
]

def accepted(client, i, key, initial, expected, *fields):
    name = f"Demo{i}"
    head = f"""package sample;
import java.util.List;
class {name} {{
    static void accept(Object o) {{}}
"""
    inner = not expected.startswith(("public static", "private static"))
    if inner:
        result = "Object" if initial.startswith("return ") or key == ".return" else "void"
        head += (f"    {result} run(String text, int n, boolean ok, Object ref, List<String> names, "
                 "String[] words, Runnable task, int[] values) {\n        ")
    else:
        head += "    "
    source = head + initial.replace("|","") + ("\n    }" if inner else "") + "\n}"
    end = len(head) + initial.index("|")
    client.open(URI, source)
    choices = [(label,row) for label,row in templates(client, source, end) if label == key.lstrip(".")]
    client.close(URI)
    assert len(choices)==1, (key, initial, choices)
    _, row = choices[0]
    start = re.search(r"\w+$",source[:end]).start()
    edit = row.get("textEdit", {"range":{"start":position(source,start),"end":position(source,end)},
                                "newText":row["insertText"]})
    edit["newText"] = expand(edit["newText"], fields)
    result = apply_edits(source, [edit, *row.get("additionalTextEdits",[])])
    assert expected in result, (key, initial, result)
    return result


def runtime(client):
    source = r"""package sample;
import java.util.*;
import java.util.stream.Stream;
class Probe {
    static int calls, count, closed;
    static List<Integer> next() {calls++; return Arrays.asList(1,2,3);}
    static Stream<Integer> acquire() {return next().stream().onClose(() -> closed++);}
    static String trim(String input) {return input.trim().va/*var*/;}
    static void run(int[] values, boolean ok) {
        next().fori/*fori*/;
        next().fo/*for*/;
        acquire().tw/*twr*/;
        ok.if/*if*/;
        values.nn/*nn*/;
    }
    public static void main(String[] args) {
        run(new int[]{3}, true);
        assert calls == 3 && closed == 1 && count == 16;
        assert trim(" x ").equals("x");
    }
}
"""
    client.open(URI, source)
    for version, (marker, cursor) in enumerate([
            ("var",""), ("fori","count++;"), ("for","count += item;"),
            ("twr","count += resource.count();"), ("if","count++;"), ("nn","count += values[0];")], 2):
        token = f"/*{marker}*/"
        end = source.index(token)
        start = source.rindex(".", 0, end) + 1
        [row] = [row for label,row in templates(client, source, end) if label == marker]
        snippet = expand(row["insertText"], [], cursor)
        edit = {"range": {"start": position(source,start), "end": position(source,end)}, "newText":snippet}
        source = apply_edits(source, [edit, *row.get("additionalTextEdits",[])]).replace(token, "")
        client.change(URI, source, version)
    client.close(URI)
    return source


def excluded(client):
    for line, key in [
        ("ok.re|", "return"), ("ok.nn|", "nn"), ("0.if|", "if"),
        ("name.if|", "if"), ("task.run().va|", "var"), ("System.so|","sout"),
        ("values.tw|", "twr"), ("name.for|", "for"), ("name.st|", "stream"),
        ("consume(first(),name.trim().va|);", "var"), ("first().consume(name.va|);", "var"),
        ("if (ok) return name.va|;", "var"), ('"name.nn|"', "nn"),
        ("return so|;", "sout"), ("// ok.if|", "if"), ("psvm|", "psvm"),
    ]:
        src = ("class Example {void f(boolean ok,String name,int[] values,Runnable task){\n"
               + line + "\n}}")
        client.open(URI,src.replace("|",""))
        assert key not in dict(templates(client,src.replace("|",""),src.index("|"))), line
        client.close(URI)


def verify(release):
    assert set(row[0] for row in CASES) == POSTFIX | LIVE
    with Lsp(options={"release": release, "trusted": False, "offline": True}, caps=CAPS) as client:
        client.ready()
        if release == 21:
            compare(client)
        excluded(client)
        run = runtime(client)
        programs = [accepted(client,i,*case) for i,case in enumerate(CASES)]
    with tempfile.TemporaryDirectory() as work:
        path = Path(work)/"Samples.java"
        path.write_text(programs[0] + "\n".join(s[s.index("class Demo"):] for s in programs[1:]))
        cmd = ["javac","-proc:none","-Xlint:-options","--release",str(release),"-d",work]
        probe = Path(work)/"Probe.java"
        probe.write_text(run)
        sp.run([*cmd,path,probe],check=True)
        sp.run(["java","-ea","-cp",work,"sample.Probe"],check=True)
        if release==21:
            probe.write_text("class Invalid { void run(int number){return number;} }")
            rejection = sp.run([*cmd,"-XDrawDiagnostics",probe],capture_output=True,text=True)
            assert rejection.returncode and "unexpected.ret.val" in rejection.stderr, rejection.stderr
    print(f"Java {release} compiled {len(programs)} expansions covering {len(LIVE)} live and {len(POSTFIX)} postfix shortcuts")


if __name__ == "__main__":
    import sys
    for level in sys.argv[1:] or [21]:
        verify(int(level))
