"""Check native live Lombok declarations against javac with the real processor."""
import argparse
import os
from pathlib import Path
import re
import subprocess as sp
import tempfile

from fixtures import KOTLIN, SCALA, get_cp
from lsp import Buffers, Lsp, TRANSACTIONAL, at
from mixed import compile_source

ROOT = "file:///probe/demo/"
MODEL, CALLER, K, S = [ROOT + n for n in ["Person.java", "Caller.java", "K.kt", "S.scala"]]
DOCS = {
    MODEL: """package demo;
import lombok.*;
import lombok.experimental.Accessors;
import java.util.*;

@Data @Builder(toBuilder = true)
public class Person {
    private final String name;
    private int age;
    private boolean active;
    @Getter(AccessLevel.NONE) @Setter(AccessLevel.NONE) private int hidden;
    private static String tag;
    public String label() { return getName() + getAge(); }
}

@Value @With class Point { int x; int y; }
@Data(staticConstructor="of") class Box<T> { private final T item; }
@Getter @Setter @Accessors(fluent=true) class Entry { private long count; }
@NoArgsConstructor @AllArgsConstructor class Pair {
    @Getter private String first;
    @Setter private long second;
}
class Tail { int length(Person p) { return p.getName().length(); } }

@Data @Builder(toBuilder = true)
class Basket<T> {
    @Singular private final List<T> items;
    @Singular private final Set<String> categories;
    @Singular("person") private final List<String> people;
    @Singular private final SortedMap<String, Long> totals;
    @Builder.Default private final String label = "base";
}
@Value @Builder(setterPrefix="with", builderClassName="Plan", builderMethodName="make", buildMethodName="finish",toBuilder=true)
class Order {
    @Singular private final List<String> addresses;
    @Singular private final Map<String, Integer> counts;
    @Builder.Default private final int requestNumber = 3;
}
@Getter @Setter @Accessors(prefix={"m","_"}, chain=true) @Builder
class Prefixed {
    private int mAge;
    private String _name;
    private boolean mActive;
}
@Getter @Setter
class Custom {
    @Accessors(prefix="m") private String mLabel;
    @Accessors(fluent=true) private boolean isReady;
    private boolean isVisible;
    @Getter(lazy=true) private final String deferred = "late";
}
class Product {
 final String text;
 @Builder(builderMethodName="create",builderClassName="Options",setterPrefix="set")
 Product(String label, int id) { text=label+id; }
}
class Factory {
 @Builder(builderMethodName="compose",buildMethodName="run")
 static String concat(String left, String right) {return left+right;}
}
@Builder record Card(String suit, int value){}
""",
    CALLER: """package demo;

class Caller {
    public static void main(String[] args) {
        Person p = Person.builder().name("Ben").age(2).active(true).build();
        p.setAge(3);
        Point point = new Point(4, 9).withX(5);
        Person other = p.toBuilder().name("Sally").build();
        Box<Person> box = Box.of(p);
        Pair pair = new Pair("a", 3);
        new Pair().setSecond(7);
        Entry entry = new Entry().count(42L);
        assert p.getName().equals("Ben");
        assert p.isActive() && p.getAge() == 3 && point.getX() == 5 && point.getY() == 9;
        assert other.getName().equals("Sally") && box.getItem() == p;
        assert entry.count() == 42 && pair.getFirst().equals("a");
        Basket<String> basket = Basket.<String>builder().item("a").items(java.util.List.of("b"))
            .clearItems().item("c").category("Bean").person("Pat").total("n", 2L).build();
        assert basket.getItems().equals(java.util.List.of("c")) && basket.getLabel().equals("base");
        assert basket.getCategories().contains("Bean") && basket.getTotals().get("n") == 2L;
        assert basket.getPeople().get(0).equals("Pat");
        Order order = Order.make().withAddress("A").withCount("a", 3).finish();
        Order again = order.toBuilder().clearAddresses().withAddresses(java.util.List.of("B"))
            .withCounts(java.util.Map.of("b", 4)).finish();
        assert again.getAddresses().get(0).equals("B") && again.getCounts().get("a") == 3;
        assert again.getRequestNumber() == 3;
        Prefixed px = Prefixed.builder().age(4).name("a").active(true).build().setAge(5);
        assert px.getAge() == 5 && px.isActive() && px.getName().equals("a");
        Custom custom = new Custom().isReady(true);
        custom.setLabel("L");
        assert custom.isReady() && custom.getLabel().equals("L") && custom.getDeferred().equals("late");
        assert Product.create().setLabel("A").setId(3).build().text.equals("A3");
        assert Factory.compose().left("a").right("b").run().equals("ab");
        assert Card.builder().suit("S").value(7).build().value() == 7;
        System.out.print(p.label());
    }
}
""",
    K: """package demo
class K {
    fun text(p:Person):String = p.name + p.age
    fun value():Int {
        val p = Prefixed.builder().age(4).name("a").build()
        return p.age + p.name.length
    }
}
""",
    S: """package demo
class S {
    def text(p:Person):String = p.getName() + p.getAge()
    def value():Int = Prefixed.builder().age(4).name("a").build().getAge() + 1
}
"""
}


def live(server, docs):
    for uri in docs:
        errors = [d for d in server.diagnostics(uri) if d["severity"] == 1]
        assert not errors, (uri, errors)
    code = docs[CALLER]
    calls = set()
    for match in re.finditer(r"\b([a-z]\w*)\(", code):
        if match[1] in {"main", "equals", "get", "contains", "print"} or code[:match.start()].endswith(("List.", "Map.")):
            continue
        pos = at(CALLER, code, match.start())
        result = server.call("javaLsp/resolve", pos)
        assert result and result["name"] == match.group(1), (match, result)
        calls.add((result["owner"], result["name"], result["descriptor"]))
        loc = server.call("textDocument/definition", pos)
        assert loc and loc["uri"] == MODEL, (match, loc)
    assert len(calls) == 71, calls
    name = "fullName" if "getFullName" in code else "name"
    getter = "get" + name[0].upper() + name[1:]
    expected = at(MODEL, docs[MODEL], " " + name + ";")["position"]
    expected["character"] += 1
    for uri, fragment in [(K, f"{name} +"), (S, getter), (CALLER, getter), (CALLER, name + '("Ben"')]:
        loc = server.call("textDocument/definition", at(uri, docs[uri], fragment))
        assert loc and loc["range"]["start"] == expected and loc["uri"] == MODEL, (uri, loc, expected)
    tail = docs[MODEL].index(getter, docs[MODEL].index("class Tail"))
    loc = server.call("textDocument/definition", at(MODEL, docs[MODEL], tail))
    assert loc["range"]["start"] == expected
    return (docs.copy(), calls)


def replay():
    cp = get_cp("lombok")
    with Lsp(caps=TRANSACTIONAL, options={"classpath": [cp], "release": 17, "trusted": False}) as server:
        server.ready()
        buffers = Buffers(server, DOCS)
        before = live(server, buffers.docs)
        buffers.refactor("textDocument/rename", MODEL, "name;", newName="fullName")
        for needle, new in [("items;", "entries"), ("people;", "contacts"), ("addresses;", "boxes"),
                            ("counts;", "scores"), ("mAge;", "mYears"), ("_name;", "_title"),
                            ("isReady;", "prepared"), ("label, int", "title"), ("left, String", "first")]:
            buffers.refactor("textDocument/rename", MODEL, needle, newName=new)
        after = live(server, buffers.docs)
        m, c = after[0][MODEL], after[0][CALLER]
        assert "clearEntries()" in c and '.entry("c")' in c and '.person("Pat")' in c
        assert 'withBox("A")' in c and 'withScores(' in c
        assert "p.years + p.title.length" in after[0][K] and "getYears()" in after[0][S]
        for field, new in [("mYears;", "wrong"), ("entries;", "people"), ("mYears;", "mTitle")]:
            pos = at(MODEL, m, field)
            refused = server.result(server.send("textDocument/rename", {**pos, "newName": new}, True), True)
            assert "error" in refused, refused
        vc, vm = buffers.versions[CALLER], buffers.versions[MODEL]
        server.change(CALLER, c.replace("p.setAge(3);", "p.getHidden(); p.getTag();"), vc + 1)
        errors = server.diagnostics(CALLER)
        assert all(any(name in d["message"] for d in errors) for name in ("getHidden", "getTag")), errors
        server.change(CALLER, c, vc + 2)
        server.change(MODEL, m.replace("@Data @Builder", "@Builder"), vm + 1)
        errors = server.diagnostics(CALLER)
        assert any("getFullName" in d["message"] for d in errors), errors
        server.change(MODEL, m, vm + 2)
        assert live(server, after[0]) == after
        print("Ten unsaved Lombok renames, negative checks, refresh and undo passed", flush=True)
        return before, after


def compile_check(docs, calls, versions):
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        paths = {uri: root / uri.split("/")[-1] for uri in docs}
        for uri, code in docs.items():
            paths[uri].write_text(code)
        lombok = get_cp("lombok")
        sp.run(["javac", "-cp", lombok, "-processorpath", lombok, "-processor",
                "lombok.launch.AnnotationProcessorHider$AnnotationProcessor", "--release", "17",
                "-d", root, paths[MODEL], paths[CALLER]], check=True)
        listing = sp.check_output(["javap", "-cp", root, "-c", "demo.Caller"], text=True)
        compiled = {(owner.replace("/", "."), name, descriptor)
                    for owner, name, descriptor in re.findall(r"// Method (demo/[^.]+)\.(\w+):(\S+)", listing)}
        assert calls == compiled, (calls - compiled, compiled - calls)
        assert sp.check_output(["java", "-ea", "-cp", root, "demo.Caller"], text=True) == "Ben3"
        print(len(calls), "distinct owner, method and JVM descriptors matched the processor", flush=True)
        runner = root / "Check.java"
        runner.write_text("""package demo;
        public class Check { public static void main(String[] args) {
            Person p = Person.builder().NAME("Ben").age(3).build();
            assert new K().text(p).equals("Ben3");
            assert new S().text(p).equals("Ben3");
            assert new K().value() == 5 && new S().value() == 5;
        }}""".replace("NAME", "fullName" if "fullName" in docs[MODEL] else "name"))
        for lang, items, uri in [("kotlin", versions[0], K), ("scala", versions[1], S)]:
            for version in items:
                output = root / version
                output.mkdir()
                compile_source(lang, version, output, paths[uri], str(root))
        for kv in versions[0]:
            for sv in versions[1]:
                cp = os.pathsep.join(map(str, [root, root / kv, root / sv, get_cp("kotlin-"+kv), get_cp("scala-"+sv)]))
                sp.run(["javac", "-proc:none", "-cp", cp, "-d", root, runner], check=True)
                sp.run(["java", "-ea", "-cp", cp, "demo.Check"], check=True)
                print("Verified Kotlin", kv, "Scala", sv, flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--all", action="store_true")
    cli.add_argument("--edit-only", action="store_true")
    args = cli.parse_args()
    pairs = replay()
    if not args.edit_only:
        versions = (KOTLIN, SCALA) if args.all else (KOTLIN[-1:], SCALA[1:2])
        for sources, links in pairs:
            compile_check(sources, links, versions)

