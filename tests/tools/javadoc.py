"""Check Javadoc before and after refactoring unsaved Java declarations."""
import argparse
import os
from pathlib import Path
import subprocess as sp
import tempfile

from lsp import Buffers, Lsp, TRANSACTIONAL, at

API = """package demo;
/**
 * Two choices.
 * @param <T> element type
 */
public final class Choice<T> {
    private Choice() {}

    /**
     * Pick the first of two values.
     * @param <E> value type
     * @param first the initial {@code value}
     *     on two lines 🌱
     * @param ignored obsolete {@link #pick(Object, int, Object)}
     *     description
     * @param last the final value, see {@link #pick(Object a, int b, Object c)}
     * @return the first value
     */
    public static <E> E pick(E first, int ignored, E last) {return first;}

    /** @param first alternative */
    private static int pick(int first) {return first;}
}
"""
CALLER = '''package demo;
/**
 * Use {@linkplain Choice#pick(Object, int, Object) pick} for two values.
 * @see demo.Choice#pick(Object,int,Object)
 */
public final class Caller {
    private Caller() {}
    String run(){return Choice.pick("one", 0, "two");}
}
'''


def verify(home, release, markdown):
    with tempfile.TemporaryDirectory() as work:
        root = Path(work).resolve()
        src, user = root / "Choice.java", root / "Caller.java"
        a, b = src.as_uri(), user.as_uri()
        code = API
        if markdown:
            code = "\n".join(line.replace("* ", "/// ", 1) if line.lstrip().startswith("* ") else line
                             for line in API.splitlines() if line.strip() not in ("/**", "*/"))
        code = code.replace("\n", "\r\n")
        with Lsp(root=root, options={"javaHome":str(home), "release":release}, caps=TRANSACTIONAL) as client:
            client.ready()
            buffers = Buffers(client, {a:code, b:CALLER})
            for phase in ("original", "changed"):
                if phase == "changed":
                    for tag, declaration, new in [("T> element","T> {","Item"), ("E> value","E> E","Value"),
                                                   ("first the initial","first,", "initial")]:
                        p = at(a, buffers.docs[a], tag)
                        location = client.call("textDocument/definition", p)
                        assert location["uri"] == a and location["range"]["start"] == at(a, buffers.docs[a], declaration)["position"]
                        refs = client.call("textDocument/references", dict(p,context={"includeDeclaration":False}))
                        assert any(r["range"]["start"] == p["position"] for r in refs)
                        prep = client.call("textDocument/prepareRename", p)
                        assert prep["range"]["start"] == p["position"] and prep["placeholder"] == tag.split(">")[0].split()[0]
                        buffers.refactor("textDocument/rename", a, tag, newName=new)
                    marker = "pick(Object, int, Object) pick"
                    link = at(b, buffers.docs[b], marker)
                    prep = client.call("textDocument/prepareRename", link)
                    assert prep["placeholder"] == "pick" and prep["range"]["start"] == link["position"]
                    refs = client.call("textDocument/references", dict(link, context={"includeDeclaration": True}))
                    assert len(refs) == 6 and {x["uri"] for x in refs} == {a, b}, refs
                    buffers.refactor("textDocument/rename", b, marker, newName="choose")
                    assert "int pick(int first)" in buffers.docs[a] and buffers.docs[b].count("choose(") == 3
                    buffers.refactor("javaLsp/changeSignature", b, "choose(Object,int,Object)",
                                     newName="select", parameters=[2, {"index":0, "name":"start"}])
                    text = buffers.docs[a]
                    assert "@param <Item> element type" in text and "@param <Value> value type" in text
                    assert text.index("@param last") < text.index("@param start the initial")
                    assert "@param first alternative" in text and "obsolete" not in text and "description" not in text
                    assert "\n" not in text.replace("\r\n","")
                    assert "#select(Object c, Object start)" in text, text
                    assert 'select("two", "one")' in buffers.docs[b]
                    assert "#select(Object, Object) pick}" in buffers.docs[b]
                    assert "demo.Choice#select(Object,Object)" in buffers.docs[b]
                help_ = client.call("textDocument/signatureHelp", at(b, buffers.docs[b], '"one"'))
                active = help_["signatures"][help_["activeSignature"]]
                doc = active["parameters"][help_["activeParameter"]]["documentation"]
                name = "first" if phase == "original" else "start"
                assert doc == name + " — the initial value\non two lines 🌱", doc
                hover = client.call("textDocument/hover", at(a, buffers.docs[a], name+";"))
                assert "on two lines 🌱" in hover["contents"]["value"], hover
                for path in (src,user):
                    path.write_bytes(buffers.docs[path.as_uri()].encode())
                flags = ["--release",str(release),"-encoding","UTF-8"]
                sp.run([home/"bin/javac", *flags, "-proc:none", "-d", root/phase, src, user], check=True)
                sp.run([home/"bin/javadoc", *flags, "-quiet", "-Werror", "-Xdoclint:all",
                        "-d", root/phase, src, user], check=True)
        print(f"Java {release} {'Markdown' if markdown else 'block'} tags, navigation, rename, signature edits, hover, signature help, javac and doclint passed")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--home", type=Path, default=Path(os.environ["JAVA_HOME"]))
    cli.add_argument("release", type=int, nargs="*", default=[21])
    args = cli.parse_args()
    for level in args.release:
        verify(args.home, level, False)
        if level >= 23:
            verify(args.home, level, True)
