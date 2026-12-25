"""Replay workspace edits, then compile and execute both sides of the transformation."""
import argparse
from pathlib import Path
import tempfile
import os
import subprocess as sp
from fixtures import KOTLIN, SCALA, get_cp
from mixed import compile_source
from lsp import Buffers, Lsp, TRANSACTIONAL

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
    public int read(int n) {return n + 1;}
    public String format(String name, int num) {return name + num;}
    public static String say(String msg) {return msg;}
}''',
    K: '''package user
import demo.Api
import demo.Book as B
import demo.Book.say as speak
class K : Api<String> {
    override fun read(item: String): String = "K" + item
    fun format(name: String, num: Int): String = name + num
    fun text(b: B): String = b.name + b.read("x") + b.read(1) + speak("k") +
        b.format("c", 2) + format(name = "d", num = 3) + B("K", 1).name
}
''',
    S: '''package user
import demo.{Api, Book => B}
class S extends Api[String] {
    override def read(item: String): String = "S" + item
    def format(name: String, num: Int): String = name + num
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
EXPECTED = "RaKbScBRx2kc2d3K1BRx2c2d3S2k4s5j67C3J4"


def replay():
    caps = {"workspace":{"workspaceEdit":dict(TRANSACTIONAL["workspace"]["workspaceEdit"],
                                             resourceOperations=["create","rename"])}}
    with tempfile.TemporaryDirectory() as folder, Lsp(root=folder, caps=caps, options={"release":8}) as client:
        for directory in ("demo","user","sample/dto"):
            (Path(folder)/directory).mkdir(parents=True)
        root = Path(folder).resolve().as_uri() + "/"
        sources = {root + file.removeprefix(ROOT):s for file,s in INPUTS.items()}
        api, book, k, s, app = [root + file.removeprefix(ROOT) for file in (API, BOOK, K, S, APP)]
        client.ready()
        buffers = Buffers(client, sources)
        for uri in buffers.docs:
            assert not client.diagnostics(uri), uri
        buffers.refactor("javaLsp/changeSignature", book, "Book(String", parameters=[1, 0])
        assert 'super(3, "C")' in buffers.docs[app] and 'this(0, "B")' in buffers.docs[book]
        assert 'B(1, "K")' in buffers.docs[k] and 'new B(2, "S")' in buffers.docs[s]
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
        assert "b.read(1)" in buffers.docs[s]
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
        print("Thirteen mixed-language edits applied to six unsaved documents",flush=True)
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
            for v in items:
                output = folder / v
                output.mkdir()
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
    if not args.edit_only:
        versions = (KOTLIN,SCALA) if args.all else (KOTLIN[-1:], SCALA[1:2])
        for sources in (INPUTS,transformed):
            run(sources, versions)

