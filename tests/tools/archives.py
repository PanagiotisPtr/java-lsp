"""Verify release and classpath precedence on real javac outputs."""
import json
import os
import time
from lsp import Lsp, at, apply_edits
from urllib.parse import urlparse, unquote
from pathlib import Path
import subprocess as sp
import tempfile
import zipfile

with tempfile.TemporaryDirectory() as work:
    root = Path(work)
    variants = [8, 11, 17]
    declarations = {}
    for v in variants:
        source = root / "Model.java"
        source.write_text(f"""package api;
class Base<T> {{ public T value() {{ return null; }} }}
public class Model extends Base<String> {{ /** From release {v}. */ public int since{v}() {{return {v};}} }}
""")
        declarations[v] = source.read_bytes()
        sp.run(["javac", "-Xlint:-options", "--release", str(v), "-d", root / str(v), source], check=True)

    def archive(name, multi):
        path = root / name
        with zipfile.ZipFile(path, "w") as jar:
            jar.writestr("META-INF/MANIFEST.MF", "Manifest-Version: 1.0\r\nMulti-Release: " + multi + "\r\n\r\n")
            for v in variants:
                for file in (root / str(v) / "api").glob("*.class"):
                    prefix = "" if v == 8 else f"META-INF/versions/{v}/"
                    jar.write(file, prefix + "api/" + file.name)
        with zipfile.ZipFile(path.with_name(path.stem + "-sources.jar"), "w") as jar:
            for v, code in declarations.items():
                prefix = "" if v == 8 else f"META-INF/versions/{v}/"
                jar.writestr(prefix + "api/Model.java", code)
        return path

    a, b = archive("multi.jar", "true"), archive("plain.jar", "false")
    for release in [8, 9, 11, 16, 17]:
        for first, second in [(a, b), (b, a)]:
            v = max(i for i in variants if i <= release) if first == a else 8
            probe = root / "Use.java"
            probe.write_text(f"class Use {{ int x = new api.Model().since{v}(); String s = new api.Model().value(); }}")
            sp.run(["javac", "-Xlint:-options", "--release", str(release), "-proc:none", "-cp", f"{first}:{second}", probe], check=True)
            result = json.loads(sp.check_output([os.environ.get("JAVA_LSP", "target/release/java-lsp"), "--inspect", root, first, second,
                                                 "--release", str(release), "--class", "api.Model"]))
            methods = result["methods"]["api.Model"]
            assert [m["name"] for m in methods if m["name"].startswith("since")] == [f"since{v}"], methods
            assert next(m for m in methods if m["name"] == "value")["generic"][1] == "java.lang.String"
            with Lsp(options={"release": release, "classpath": [str(first), str(second)],
                              "trusted": False, "offline": True}) as lsp:
                lsp.ready()
                uri, text = probe.as_uri(), probe.read_text()
                lsp.open(uri, text)
                query = at(uri, text, text.index("since") + 3)
                items = lsp.call("textDocument/completion", query)["items"]
                item = next(i for i in items if i["label"] == f"since{v}")
                doc = lsp.call("completionItem/resolve", item)["documentation"]
                assert doc["value"] == f"From release {v}.", (first, release, doc)
                for key in ["Model()", f"since{v}"]:
                    info = lsp.call("javaLsp/projectModel", at(uri, text, key))
                    assert info["className"] == "api.Model" and info["archive"] == str(first), info
                    assert not info["ambiguous"] and info["shadowed"] == [str(second)], info
                    loc = lsp.call("textDocument/definition", at(uri, text, key))
                    loc = loc[0] if isinstance(loc, list) else loc
                    path = Path(unquote(urlparse(loc["uri"]).path))
                    assert path.read_bytes() == declarations[v], (first, release, key, path)
    print("10 classpath and multi-release selections matched javac, documentation and source definitions")
    with Lsp(options={"release": 17, "classpath": [str(a), str(b)], "offline": True}) as lsp:
        lsp.ready()
        code = "class Use { api.Model value = new api.Model(); }"
        lsp.open(uri, code)
        left = (root / "left/Model.java").as_uri()
        right = (root / "right/Model.java").as_uri()
        for src in [right, left]:
            lsp.open(src, "package api; public class Model {}")
        for key in ["Model value", "Model()"]:
            query = at(uri, code, key)
            info = lsp.call("javaLsp/projectModel", query)
            assert info["ambiguous"] and info["archive"] is None, info
            assert info["shadowed"] == [str(a), str(b)]
            loc = lsp.call("textDocument/definition", query)
            assert loc == info["sourceCandidates"] and [item["uri"] for item in loc] == [left, right], loc
        lsp.close(right)
        info = lsp.call("javaLsp/projectModel", query)
        assert info["source"]["uri"] == left and info["shadowed"] == [str(a), str(b)], info
        lsp.close(left)
        info = lsp.call("javaLsp/projectModel", query)
        assert info["archive"] == str(a) and info["shadowed"] == [str(b)], info
    print("Conflicting live sources, ordered shadowed archives and recovery passed")

    # A member class needs an enclosing instance in bytecode. A static
    # nested class can instead take the outer type as an ordinary input.
    outer = root / "Outer.java"
    outer.write_text("""package api;
public class Outer {
  public class Node {
    public Node(int id) {}
    public Node(String label, int id) {}
  }
  public static class Item { public Item(Outer outer) {} }
}""")
    sp.run(["javac", "-parameters", "--release", "17", "-d", root/"nested", outer], check=True)
    lib=root/"nested.jar"
    sp.run(["jar","cf",lib,"-C",root/"nested","api"],check=True)
    descriptors = sp.check_output(["javap","-cp",lib,"-s","api.Outer$Node"],text=True)
    source = """import api.Outer;
class Client extends Outer {
  class Example extends Node { Example() {super(3);} }
  Object a = new Node(1);
  Object b = new Node("two",2);
  Object c = new Item(this);
  Object from(Outer o){ return o.new Node(9); }
}"""
    uri=(root/"Client.java").as_uri()
    with Lsp(options={"release":17,"classpath":[str(lib)]}) as lsp:
        lsp.ready()
        lsp.open(uri,source)
        for word, names in [("super(3", ["id"]), ("Node(1", ["id"]), ('Node("two',["label","id"]),
                            ("Item(this",["outer"]), ("Node(9",["id"])]:
            start=source.index(word)
            resolved=lsp.call("javaLsp/resolve",at(uri,source,start))
            if not word.startswith("Item"):
                assert resolved["descriptor"] in descriptors, resolved
            help_=lsp.call("textDocument/signatureHelp",at(uri,source,start+word.index("(")+1))
            active=help_["signatures"][help_["activeSignature"]]
            assert [p["documentation"] for p in active["parameters"]]==names,(word,help_)
            assert [p["label"] for p in active["parameters"]]==resolved["arguments"]
        print("Five binary constructor references and source signatures matched")

    # A constructor may live two levels down in a different package.
    # Compile what an editor would insert with no package prefix or imports.
    parts = {
        "Task": "package api; public interface Task<T> {}",
        "Base": "package impl; abstract class Base<T> implements api.Task<T> {}",
        "Generic": "package impl; public class Generic<T extends Comparable<T>> extends Base<T> {}",
        "Text": "package impl; public class Text extends Base<String> { public Text(int n){} }",
        "Other": "package impl; public class Other extends Base<Integer> {}",
        "Numeric": "package impl; public class Numeric<T extends Number> extends Base<T> {}",
        "Hidden": "package impl; public class Hidden extends Base<String> { private Hidden(){} }",
        "Local": "package impl; class Local extends Base<String> {}",
    }
    sources = []
    for name, body in parts.items():
        path = root / (name + ".java")
        path.write_text(body)
        sources.append(path)
    cmd = ["javac", "-proc:none", "--release", "17"]
    sp.run([*cmd, "-d", root/"tasks", *sources], check=True)
    lib = root / "tasks.jar"
    sp.run(["jar", "cf", lib, "-C", root/"tasks", "."], check=True)
    source = "package demo;\nclass Main { api.Task<String> value = new /*here*/; }"
    caps = {"textDocument": {"completion": {"completionItem": {"snippetSupport": True}}}}
    for run in range(2):
        with Lsp(options={"release": 17, "classpath": [str(lib)], "offline": True},
                 caps=caps, cache=root/"cache") as lsp:
            lsp.ready()
            lsp.open(uri, source)
            deadline = time.monotonic() + 15
            while True:
                result = lsp.call("textDocument/completion", at(uri, source, "/*here*/"))
                group = [r for r in result["items"] if r["sortText"].startswith("0")]
                if group or time.monotonic() > deadline:
                    break
            assert [r["detail"] for r in group] == ["impl.Generic", "impl.Text"], group
            assert not {"Hidden", "Local"}.intersection(r["label"] for r in result["items"])
            for row in group:
                edits = row["additionalTextEdits"]
                ctor = row["insertText"].replace("$1", "3").replace("$0", "")
                applied = apply_edits(source, edits).replace("/*here*/", ctor)
                probe.write_text(applied)
                sp.run([*cmd, "-Xlint:rawtypes", "-Werror", "-cp", lib, "-d", root/"classes", probe], check=True)
    print("Cold and cached generic constructor suggestions compiled with their imports")

    # A generic type variable has a different erasure in each overload.
    bound = root / "Bound.java"
    body = """package api;
public class Bound {
  public static <T extends Number> String show(T n){return "number";}
  public static <T extends CharSequence> String show(T text){return "text";}
  public static <T> String show(T value){return "value";}
}
"""
    bound.write_text(body)
    lib = root / "bounds.jar"
    sp.run([*cmd, "-parameters", "-d", root/"bounds", bound], check=True)
    sp.run(["jar", "cf", lib, "-C", root/"bounds", "."], check=True)
    with zipfile.ZipFile(root/"bounds-sources.jar", "w") as jar:
        jar.writestr("api/Bound.java", body)
    source = """import api.Bound;
/** {@link Bound#show(Number)} {@link Bound#show(CharSequence)} {@link Bound#show(Object)} */
class Client {
  public static void main(String[] args) {
    System.out.print(Bound.show(3) + Bound.show("ok") + Bound.show(new Object()));
  }
}
"""
    probe = root / "Client.java"
    probe.write_text(source)
    sp.run([*cmd, "-cp", lib, "-d", root/"bounds", probe], check=True)
    assert sp.check_output(["java", "-cp", root/"bounds", "Client"]) == b"numbertextvalue"
    for compiled in [False, True]:
        with Lsp(options={"release": 17, "classpath": [str(lib)] if compiled else [],
                          "trusted": False, "offline": True}) as lsp:
            lsp.ready()
            if not compiled:
                lsp.open(bound.as_uri(), body)
            lsp.open(uri, source)
            for ty, arg, name in [("Number", "3", "n"), ("CharSequence", '"ok"', "text"), ("Object", "new Object()", "value")]:
                help_ = lsp.call("textDocument/signatureHelp", at(uri, source, arg))
                labels = [r["label"] for r in help_["signatures"]]
                assert len(set(labels)) == 3, help_
                active = help_["signatures"][help_["activeSignature"]]
                assert active["parameters"][0]["documentation"] == name, (compiled, ty, help_)
                for key in [ty, arg]:
                    dest = lsp.call("textDocument/definition", at(uri, source, f"show({key})"))
                    dest = dest[0] if isinstance(dest, list) and len(dest) == 1 else dest
                    assert dest["range"]["start"] == at(uri, body, f"show(T {name})")["position"], dest
                    assert Path(unquote(urlparse(dest["uri"]).path)).read_text() == body
    print("Three generic overloads matched javac in signature help, Javadoc and source and binary definitions")
