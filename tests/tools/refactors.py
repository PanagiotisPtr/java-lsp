"""Replay workspace edits, then compile and execute both sides of the transformation."""
import argparse
from pathlib import Path
import tempfile
import os
import subprocess as sp
from fixtures import KOTLIN, SCALA, get_cp
from mixed import compile_source
from lsp import Buffers, Lsp, TRANSACTIONAL, position

ROOT = "file:///src/"
API, BOOK, K, S, APP = [ROOT + path for path in [
    "demo/Api.java", "demo/Book.java", "user/K.kt", "user/S.scala", "user/App.java"]]
INPUTS = {
    API: "package demo; public interface Api<T> { T read(T item); }",
    BOOK: '''package demo;
public class Book implements Api<String> {
    private final String label;
    public Book() {this("B", 0);}
    public Book(String label, int edition) {this.label = edition == 0 ? label : label + edition;}
    public String getName() {return label;}
    public String read(String item) {return "R" + item;}
    public int read(int n) {return n + 010;}
    public String currency() {return "$key\\040";}
    public final int fee(int quantity) {return quantity * 3;}
    public double rate() {return 1.25D;}
    public String format(String name, int num) {return name + num;}
    public int pack(int tens, int ones, int... rest) {
        int value = tens * 10 + ones;
        for (int digit : rest) value = value * 10 + digit;
        return value;
    }
    public static String say(String msg) {return msg;}
}''',
    K: '''package user
import demo.Api
import demo.Book as B
import demo.Book.say as speak
class K : Api<String> {
    override fun read(item: String): String = "K" + item
    fun format(name: String, num: Int): String = name + num
    fun fee(b: B): Int = b.fee(2)
    fun price(b: B): String = b.currency() + b.rate()
    fun digits(b: B, tail: IntArray): Int = b.pack(1, 2, 3, 4) + b.pack(5, 6) + b.pack(7, 8, *tail)
    fun text(b: B): String = b.name + b.read("x") + b.read(1) + speak("k") +
        b.format("c", 2) + format(name = "d", num = 3) + B("K", 1).name
}
''',
    S: '''package user
import demo.{Api, Book => B}
class S extends Api[String] {
    override def read(item: String): String = "S" + item
    def format(name: String, num: Int): String = name + num
    def fee(b: B): Int = b.fee(3)
    def price(b: B): String = b.currency() + b.rate()
    def digits(b: B, tail: Array[Int]): Int = b.pack(1, 2, 3, 4) + b.pack(5, 6) + b.pack(7, 8, tail: _*)
    def text(b: B): String = b.getName() + b.read("x") + b.read(1) +
        b.format("c", 2) + format(name = "d", num = 3) + new B("S", 2).getName()
}
''',
    APP: '''package user;
import demo.Book;
import demo.Api;
class Child extends Book { Child() {super("C", 3);} }
class App {
    static int calls;
    static String label() {calls = calls * 10 + 1; return "P";}
    static int number() {calls = calls * 10 + 2; return 7;}
    public static void main(String[] args) {
        Book b = new Book();
        K k = new K();
        S s = new S();
        Api<String> model = b;
        if (b.pack(1,2,new int[]{3,4}) != 1234 || k.digits(b, new int[]{9}) != 2079 || s.digits(b, new int[]{9}) != 2079)
            throw new AssertionError();
        if (k.fee(b) != 6 || s.fee(b) != 9 || b.fee(4) != 12) throw new AssertionError();
        if (!k.price(b).equals("$key 1.25") || !s.price(b).equals("$key 1.25")) throw new AssertionError();
        String book = b.format(label(), number());
        String kotlin = k.format(label(), number());
        String scala = s.format(label(), number());
        if (calls != 121212 || !(book+kotlin+scala).equals("P7P7P7")) throw new AssertionError();
        System.out.print(model.read("a") + k.read("b") + s.read("c") +
            k.text(b) + s.text(b) + k.format("k", 4) + s.format("s", 5) +
            b.format("j", 6) + b.read(6) + new Child().getName() + new Book("J", 4).getName());
    }
}'''
}
EXPECTED = "RaKbScBRx9kc2d3K1BRx9c2d3S2k4s5j614C3J4"


def modern(text):
    return text.replace("tail: _*", "tail*")


def replay(scala3=False):
    caps = {"workspace":{"workspaceEdit":dict(TRANSACTIONAL["workspace"]["workspaceEdit"],
                                             resourceOperations=["create","rename"])}}
    options = {"release":8, "scalaVersion": SCALA[-1] if scala3 else SCALA[1]}
    with tempfile.TemporaryDirectory() as folder, Lsp(root=folder, caps=caps, options=options) as client:
        for directory in ("demo","user","sample/dto"):
            (Path(folder)/directory).mkdir(parents=True)
        root = Path(folder).resolve().as_uri() + "/"
        sources = {root + file.removeprefix(ROOT):s for file,s in INPUTS.items()}
        api, book, k, s, app = [root + file.removeprefix(ROOT) for file in (API, BOOK, K, S, APP)]
        if scala3:
            sources[s] = modern(sources[s])
        client.ready()
        buffers = Buffers(client, sources)
        for uri in buffers.docs:
            assert not client.diagnostics(uri), uri
        for literal, name in [("010", "increment"), ('"$key\\040"', "currencyName"), ("1.25D", "exchange"), ("quantity * 3", "amount")]:
            text = buffers.docs[book]
            start = text.index(literal)
            buffers.refactor("javaLsp/extract", book, literal, kind="parameter", name=name, delegate=name == "amount",
                             range={"start": position(text, start), "end": position(text, start+len(literal))})
        assert "return fee(quantity, quantity * 3);" in buffers.docs[book]
        for uri, arg in ((k, 2), (s, 3), (app, 4)):
            assert f"b.fee({arg})" in buffers.docs[uri]
        assert "int read(int n, int increment) {return n + increment;}" in buffers.docs[book]
        assert "b.read(6, 010)" in buffers.docs[app]
        assert 'b.currency("\\$key ")' in buffers.docs[k] and 'b.currency("$key ")' in buffers.docs[s]
        for caller in k, s:
            assert 'b.read("x") + b.read(1, 8)' in buffers.docs[caller]
            assert 'b.rate(1.25)' in buffers.docs[caller]
        buffers.refactor("javaLsp/changeSignature", book, "Book(String", parameters=[1, 0])
        assert 'super(3, "C")' in buffers.docs[app] and 'this(0, "B")' in buffers.docs[book]
        assert 'B(1, "K")' in buffers.docs[k] and 'new B(2, "S")' in buffers.docs[s]
        buffers.refactor("javaLsp/changeSignature", book, "pack(", parameters=[1, 0, {"index":2, "name":"digits"}])
        assert "int pack(int ones, int tens, int... digits)" in buffers.docs[book]
        for uri, spread in [(k, "*tail"), (s, "tail*" if scala3 else "tail: _*")]:
            assert f"b.pack(2, 1, 3, 4) + b.pack(6, 5) + b.pack(8, 7, {spread})" in buffers.docs[uri], buffers.docs[uri]
        for uri, mark, name in [(book,"getName","getDisplayName"), (api,"read(","decode"),
                                (book,"say(","speakNow"), (k,"B\n","Alias")]:
            buffers.refactor("textDocument/rename", uri, mark, newName=name)
        buffers.refactor("javaLsp/extract", book, "format(", kind="interface", name="FormatterApi")
        contract = root + "demo/FormatterApi.java"
        assert "String format(String name, int num);" in buffers.docs[contract]
        for uri in [book, k, s]:
            buffers.refactor("javaLsp/changeSignature", uri, "format(",
                             parameters=[1, {"index": 0, "name": "label"},
                                         {"name": "more", "type": "String", "defaultValue": '"!"'}],
                             newName="render")
        assert "String render(int num, String label, String more);" in buffers.docs[contract]
        buffers.refactor("textDocument/rename", book, "Book implements", newName="Volume")
        assert "b.displayName" in buffers.docs[k]
        assert "import demo.Volume as Alias" in buffers.docs[k]
        assert "import demo.Volume.speakNow as speak" in buffers.docs[k]
        assert "b.read(1, 8)" in buffers.docs[s]
        assert "b.decode(\"x\")" in buffers.docs[s]
        assert 'k.render(4, "k", "!")' in buffers.docs[app]
        assert buffers.docs[app].count(" = label();") == buffers.docs[app].count(" = number();") == 3
        for uri in (root+"demo/Volume.java", k, s):
            buffers.refactor("javaLsp/move", uri, "package", newPackage="sample.dto")
        assert "import sample.dto.{Volume => B}" in buffers.docs[root+"sample/dto/S.scala"]
        assert "import sample.dto.K;" in buffers.docs[app]
        for uri in buffers.docs:
            diagnostics = client.diagnostics(uri)
            assert not diagnostics, (uri,diagnostics,buffers.docs[uri])
        print(f"Eighteen mixed-language edits applied to six unsaved documents with Scala {options['scalaVersion']}",flush=True)
        return {ROOT + path.removeprefix(root):text for path,text in buffers.docs.items()}


def run(sources, versions):
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        java = []
        paths = {}
        for uri, text in sources.items():
            out = folder / uri.removeprefix(ROOT)
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_text(text)
            paths[out.name] = out
            if uri != APP and out.suffix == ".java":
                java.append(out)
        model = folder / "base"
        model.mkdir()
        javac = ["javac","-proc:none","--release","8","-Xlint:-options"]
        sp.run([*javac,"-d",model,*java],check=True)
        kts,scs = versions
        for lang, items, path in [("kotlin",kts,"K.kt"),("scala",scs,"S.scala")]:
            original = paths[path].read_text()
            for v in items:
                output = folder / v
                output.mkdir()
                if lang == "scala":
                    paths[path].write_text(modern(original) if v.startswith("3.") else original)
                compile_source(lang,v,output,paths[path],str(model))
        for kv in kts:
            for sv in scs:
                cp = os.pathsep.join(map(str,[model, folder / kv, folder / sv, get_cp("kotlin-"+kv), get_cp("scala-"+sv)]))
                sp.run([*javac,"-cp",cp,"-d",model,folder / "user/App.java"],check=True)
                result = sp.check_output(["java","-cp",cp,"user.App"],text=True)
                assert result == EXPECTED,(result,EXPECTED)
                print("Kotlin",kv,"Scala",sv,result,flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--all", action="store_true")
    cli.add_argument("--edit-only", action="store_true")
    args = cli.parse_args()
    transformed = replay()
    assert replay(True) == {uri:modern(src) for uri,src in transformed.items()}
    if not args.edit_only:
        versions = (KOTLIN,SCALA) if args.all else (KOTLIN[-1:], SCALA[1:2])
        for sources in (INPUTS,transformed):
            run(sources, versions)

