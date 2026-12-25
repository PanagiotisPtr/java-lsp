"""Compare Javadoc links with the compiler's DocTrees and source positions."""
import argparse
from collections import Counter
import os
from pathlib import Path
import subprocess as sp
import tempfile

from corpus import project
from lsp import Lsp, at
from project_bindings import destination, definition, normalized

EXAMPLE = """package demo;
import java.io.IOException;
import java.util.List;
import java.util.Map;
/** Links in a class header.
 * {@link DocExample} {@link String} {@link Map.Entry}
 * {@link #read(int)} or {@link DocExample#read(String, long) default}
 * {@link DocExample#DocExample(String)} {@value #MAX}
 * {@link List#add(Object)} {@link String#valueOf(int)} {@link Integer#parseInt(String)}
 * {@link #size(int[])} {@link #size(String...)}
 * {@link #version()} {@link #close()}
 * {@link #show(Number)} {@link #show(CharSequence)} {@link #show(Object)}
 * @see DocExample#read(String, long)
 * @see #join(int, String...)
 */
public class DocExample extends Base {
    static <T extends Number> String show(T n){return "number";}
    static <T extends CharSequence> String show(T text){return "text";}
    static <T> String show(T value){return "value";}
    public static final int MAX=20;
    public DocExample(String s){}
    int read(int n){return n;}
    String read(String a,long b){return a;}
    String join(int i,String... s){return "";}
    long size(int[] a){return a.length;}
    long size(String... a){return a.length;}
    String version(){return "1";}
    /** See {@linkplain #read(int n) this one}.
     * @throws IOException expected
     */
    void use() throws IOException {}
}
class Base {
    public void close(){}
}
"""


def check(client, line):
    path, begin, signature, owner, name, params, dest = line.split("\t")
    # Select the actual target identifier, e.g. Entry in Map.Entry.
    prefix = signature[:(signature.find("#") if "#" in signature else signature.rfind(".")) + 1]
    start = int(begin) + len(prefix.encode("utf-16-le")) // 2
    uri, loc = destination(f"{path}:{start}")
    pos = {"textDocument": {"uri": uri}, "position": loc}
    info = client.call("javaLsp/resolve", dict(pos, includeLocation=False))
    if not info:
        # Without a parameter list the compiler chooses one arbitrarily.
        # Require that declaration among the alternatives and refuse rename.
        assert name not in ("-", "@") and "(" not in signature
        locations = client.call("textDocument/definition", pos)
        assert isinstance(locations, list) and len(locations) > 1, locations
        if dest != "-":
            assert destination(dest) in [(d["uri"], d["range"]["start"]) for d in locations]
        else:
            hover = client.call("textDocument/hover", pos)["contents"]["value"]
            assert hover.count(name) >= 2 and params in hover, hover
        assert not client.call("textDocument/prepareRename", pos)
        return "overloaded"
    if name != "@":
        cls = info["result" if name == "-" else "owner"]
        assert cls and normalized(cls) == normalized(owner), info
        expected = [None] if name == "-" else [name]
        if name == "<init>":
            expected.append(normalized(owner).split(".")[-1])
        assert info.get("name") in expected, info
    if dest != "-":
        mismatch = definition(client, pos, dest)
        assert not mismatch, mismatch
        return "source"
    assert name != "@"
    if params != "-":
        assert normalized(",".join(info["arguments"])) == normalized(params), info
    return "binary"


def compare(root, options, args, folder):
    files = sorted((root / "src/main/java" if args.commons else root).rglob("*.java"))
    compiler = Path("tests/compiler")
    sp.run([args.home/"bin/javac", "-proc:none", "-d", folder,
            compiler/"DocLinks.java", compiler/"Bindings.java"], check=True)
    lines = sp.check_output([args.home/"bin/java", f"-DskipUnresolved={str(args.commons).lower()}",
                             "-cp", folder, "DocLinks", str(options["release"]), *files], text=True)
    counts, failed = Counter(), []
    with Lsp(root=root, options=dict(options, javaHome=str(args.home), offline=True),
             caps={"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        if not args.commons:
            client.open(files[0].as_uri(), EXAMPLE)
        for line in lines.splitlines():
            try:
                counts[check(client, line)] += 1
            except AssertionError as error:
                failed.append((line, error))
        if not args.commons:
            uri = files[0].as_uri()
            source = EXAMPLE.replace("Links in a class header.", """{@link #read(float)} {@code {@link #read(long)}}
 * {@link #read(int) read-label}""")
            client.change(uri, source, 2)
            for word in ("read(float)", "read(long)", "read-label"):
                assert not client.call("textDocument/definition", at(uri, source, word)), word
    print(f"{len(lines.splitlines())} compiler links, {dict(counts)}, {len(failed)} mismatches")
    for line, error in failed[:6]:
        print(*line.split("\t")[1:6], error)
    assert not failed and counts["binary"] and counts["source"]
    if args.commons:
        assert sum(counts.values()) >= 5544 and counts["overloaded"] == 6


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--home", type=Path, default=os.getenv("JAVA_HOME"), required=not os.getenv("JAVA_HOME"))
    cli.add_argument("--commons", action="store_true")
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work).resolve()
        if args.commons:
            root, options = project("commons-lang", False)
        else:
            root = folder / "demo"
            root.mkdir()
            (root/"DocExample.java").write_text(EXAMPLE)
            options = {"trusted": False, "watchFiles": False, "release": 21}
        compare(root, options, args, folder)
