"""Compare static bean targets to a live, local Spring application context."""
import os
from pathlib import Path
import subprocess as sp
import tempfile

from fixtures import get_cp
from lsp import Buffers, Lsp, TRANSACTIONAL, at


ROOT = "file:///src/demo/"
SERVICES, CONFIG, USE, APP = [ROOT + n + ".java" for n in ("Services", "Config", "Consumer", "App")]
DOCS = {
    SERVICES: """package demo;

import org.springframework.stereotype.Service;
import org.springframework.context.annotation.*;
import org.springframework.beans.factory.annotation.Qualifier;

interface Port {}
@Primary @Service class Local implements Port {}
@Service("remote") @Qualifier("edge") class Remote implements Port {}
class Spare implements Port {}
interface Pipe<T> {}
@Service class Numbers implements Pipe<Integer> {}
@Service class Texts implements Pipe<String> {}
interface Store {}
@Fallback @Service class Archive implements Store {}
@Service class Live implements Store {}
interface Choice {}
class Select implements Choice {}
interface Cell<T> {}
class Shelf<T> implements Cell<T> {}
interface Filter {}
@Service("blue") class Blue implements Filter {}
@Service("green") class Green implements Filter {}
""",
    CONFIG: """package demo;

import java.util.List;
import org.springframework.context.annotation.*;
import org.springframework.beans.factory.annotation.*;

@Configuration(proxyBeanMethods=false)
class Config {
    @Bean(defaultCandidate=false) Choice extra(){return new Select();}
    @Bean Choice standard(){return new Select();}
    @Bean(autowireCandidate=false) Choice manual(){return new Select();}
    @Bean Cell<Integer> item(){return new Shelf<>();}
    @Bean Cell<Double> price(){return new Shelf<>();}
    @Bean Cell<String> text(){return new Shelf<>();}
    @Bean List<String> contents(){return List.of("item");}

    @Bean(name={"backup","standby"}) Port alternate(){return new Spare();}
    @Bean String label(@Qualifier("remote") Port connector){return connector.getClass().getName();}
}
""",
    USE: """package demo;

import java.util.*;
import org.springframework.beans.factory.annotation.*;
import org.springframework.stereotype.Component;

@Component class Consumer {
    @jakarta.annotation.Resource Port remote;
    @jakarta.annotation.Resource(name="standby") Port byAlias;
    @jakarta.annotation.Resource(name="manual") Choice byName;
    @jakarta.annotation.Resource Port byType;
    Port configured;
    @jakarta.annotation.Resource() void setBackup(Port value) { configured = value; }
    @Autowired Optional<Port> possible;
    @Autowired org.springframework.beans.factory.ObjectProvider<Port> provider;
    @Autowired jakarta.inject.Provider<Port> factory;
    @Autowired Port[] array;
    @Autowired Map<String, Port> byKey;
    @Autowired Optional<List<Port>> nested;
    @Autowired List<Cell<? extends Number>> numeric;
    @Autowired Filter green;
    @Autowired Choice selected;
    @Autowired @Qualifier("extra") Choice explicit;
    @Autowired List<Choice> defaults;
    @Autowired @Qualifier("contents") List<String> labeled;
    @Autowired Port single;
    @Autowired @Qualifier("standby") Port other;
    @Autowired List<Port> all;
    @Autowired Pipe<String> strings;
    @Autowired Store defaultStore;
    @Autowired @Qualifier("label") String description;
    @Autowired @Qualifier("edge") Port qualified;
    @jakarta.inject.Inject @jakarta.inject.Named("remote") Port named;
    private final Port received;
    Consumer(@Qualifier("remote") Port direct) { this.received = direct; }
    Port get() { return received; }
}
""",
    APP: """package demo;

import java.util.*;
import org.springframework.context.annotation.AnnotationConfigApplicationContext;

class App {
    static void unrelated(AnnotationConfigApplicationContext ctx, String suffix) {
        ctx.getBean("edge");
        ctx.getBean("standby" + suffix);
        ctx.getBean("manual", Port.class);
    }
    static String name(AnnotationConfigApplicationContext c, Object needle) {
        for (String id : c.getBeanDefinitionNames()) if (c.getBean(id)==needle) return id;
        throw new AssertionError();
    }
    public static void main(String[] args) {
        try (AnnotationConfigApplicationContext ctx = new AnnotationConfigApplicationContext(
            Config.class, Green.class, Blue.class, Local.class, Remote.class, Numbers.class,
            Texts.class, Archive.class, Live.class, Consumer.class)) {
            Consumer u = ctx.getBean(Consumer.class);
            System.out.println("single="+name(ctx,u.single));
            System.out.println("other="+name(ctx,u.other));
            System.out.println("direct="+name(ctx,u.get()));
            System.out.println("strings="+name(ctx,u.strings));
            System.out.println("defaultStore="+name(ctx,u.defaultStore));
            System.out.println("description="+name(ctx,u.description));
            System.out.println("qualified="+name(ctx,u.qualified));
            System.out.println("named="+name(ctx,u.named));
            for (Port item : u.all) System.out.println("all="+name(ctx,item));
            System.out.println("remote="+name(ctx,u.remote));
            System.out.println("byAlias="+name(ctx,u.byAlias));
            System.out.println("byName="+name(ctx,u.byName));
            System.out.println("byType="+name(ctx,u.byType));
            System.out.println("possible="+name(ctx,u.possible.get()));
            System.out.println("provider="+name(ctx,u.provider.getObject()));
            System.out.println("factory="+name(ctx,u.factory.get()));
            System.out.println("green="+name(ctx,u.green));
            System.out.println("selected="+name(ctx,u.selected));
            System.out.println("explicit="+name(ctx,u.explicit));
            System.out.println("labeled="+name(ctx,u.labeled));
            System.out.println("configured="+name(ctx,u.configured));
            for (Object element : u.array) System.out.println("array="+name(ctx,element));
            for (Object element : u.byKey.values()) System.out.println("byKey="+name(ctx,element));
            for (Object element : u.nested.get()) System.out.println("nested="+name(ctx,element));
            for (Object element : u.numeric) System.out.println("numeric="+name(ctx,element));
            for (Object element : u.defaults) System.out.println("defaults="+name(ctx,element));
            System.out.println("lookup="+name(ctx,ctx.getBean(Port.class)));
            System.out.println("typed="+name(ctx,ctx.getBean("manual", Choice.class)));
            System.out.println("provided="+name(ctx,ctx.getBeanProvider(demo.Port.class).getObject()));
            try {
                ctx.getBean(Choice.class);
                throw new AssertionError("Expected ambiguity");
            } catch (org.springframework.beans.factory.NoUniqueBeanDefinitionException ex) {
                for (String id : ex.getBeanNamesFound()) System.out.println("ambiguous="+id);
            }
            for (String id : ctx.getBeanNamesForType(Choice.class)) System.out.println("ids="+id);
            for (Port item : ctx.getBeansOfType(Port.class).values()) System.out.println("ports="+name(ctx,item));
            assert ctx.getBean("standby")==u.other;
            assert u.description.equals("demo.Remote");
        }
    }
}
"""
}


def runtime(docs):
    cp = get_cp("spring")
    with tempfile.TemporaryDirectory() as work:
        paths = []
        for uri, source in docs.items():
            path = Path(work) / uri.split("/")[-1]
            path.write_text(source)
            paths.append(path)
        sp.run(["javac", "-parameters", "-proc:none", "--release", "17", "-cp", cp, "-d", work, *paths], check=True)
        output = sp.check_output(["java", "-ea", "-cp", cp+os.pathsep+work, "demo.App"], text=True)
    return sorted(output.splitlines())


def compare(server, docs):
    observed = []
    code = docs[USE]
    for uri in docs:
        diagnostics = [d for d in server.diagnostics(uri) if d["severity"] == 1]
        assert not diagnostics, (uri, diagnostics[:4])
    multiple = ("all", "array", "byKey", "nested", "numeric", "defaults")
    for site in ("single", "other", "direct", "strings", "defaultStore", "description", "qualified", "named",
                 "remote", "byAlias", "byName", "byType", "possible", "provider", "factory", "green", "selected",
                 "explicit", "labeled", "configured", *multiple):
        p = at(USE, code, {"direct": "direct)", "configured": "setBackup"}.get(site, site + ";"))
        result = server.call("javaLsp/beans", p)
        assert result["status"] == ("collection" if site in multiple else "unique"), (site, result)
        locs = server.call("textDocument/implementation", p)
        assert (locs if isinstance(locs, list) else [locs]) == [t["location"] for t in result["targets"]]
        for target in result["targets"]:
            observed.append(site + "=" + target["names"][0])
    app = docs[APP]
    for label, fragment in [
        ("lookup", "getBean(Port.class)"), ("typed", 'getBean("manual", Choice.class)'),
        ("provided", "getBeanProvider(demo.Port.class)"), ("ambiguous", "getBean(Choice.class)"),
        ("ids", "getBeanNamesForType(Choice.class)"), ("ports", "getBeansOfType(Port.class)"),
    ]:
        pos = at(APP, app, fragment)
        result = server.call("javaLsp/beans", pos)
        status = "collection" if label in ("ids", "ports") else "ambiguous" if label == "ambiguous" else "unique"
        assert result["status"] == status, (label, result)
        observed.extend(label + "=" + t["names"][0] for t in result["targets"])
    # The class literal keeps Java navigation, while implementations use the container.
    pos = at(APP, app, app.index("getBean(Port.class)") + len("getBean("))
    assert server.call("textDocument/definition", pos)["range"]["start"] == at(SERVICES, docs[SERVICES], "Port {}")["position"]
    assert server.call("textDocument/implementation", pos)["range"]["start"] == at(SERVICES, docs[SERVICES], "Local implements")["position"]
    actual = runtime(docs)
    assert sorted(observed) == actual, (observed, actual)
    print("Matched", len(actual), "injection targets in a live Spring context", flush=True)


def check():
    with Lsp(options={"trusted": False, "classpath": get_cp("spring").split(os.pathsep), "release": 17},
             caps=TRANSACTIONAL) as client:
        client.ready()
        buffers = Buffers(client, DOCS)
        compare(client, buffers.docs)
        for key in ('"edge"', '"manual", Port.class'):
            assert client.call("javaLsp/beans", at(APP, DOCS[APP], key))["status"] == "unresolved"
        assert not client.call("javaLsp/beans", at(APP, DOCS[APP], '"standby" +'))
        use = at(APP, DOCS[APP], "single));")
        assert client.call("javaLsp/beans", use)["targets"][0]["names"] == ["local"]
        p = at(USE, DOCS[USE], "standby")
        by_name = client.call("textDocument/completion", p)["items"]
        assert {it["label"] for it in by_name} == {"backup", "standby", "remote", "local"}, by_name
        p = at(USE, DOCS[USE], DOCS[USE].rindex("standby"))
        choices = client.call("textDocument/completion", p)["items"]
        assert {it["label"] for it in choices} == {"backup", "standby", "remote", "local", "edge"}, choices
        loc = client.call("textDocument/definition", p)
        assert loc["uri"] == CONFIG and loc["range"]["start"] == at(CONFIG, DOCS[CONFIG], "alternate")["position"]
        refs = client.call("textDocument/references", dict(p, context={"includeDeclaration": True}))
        assert sorted(ref["uri"] for ref in refs) == sorted([USE, USE, CONFIG, APP]), refs
        conflict = client.send("textDocument/rename", dict(p, newName="remote"), True)
        assert "error" in client.result(conflict, errors=True)
        # A Java-valid rename can silently rebind or disambiguate by property name.
        for uri, key, new in [(USE, "green;", "blue"), (SERVICES, '"green"', "lime")]:
            bad = dict(at(uri, buffers.docs[uri], key), newName=new)
            reply = client.result(client.send("textDocument/rename", bad, True), errors=True)
            assert "Spring injection" in reply["error"]["message"], reply
        buffers.refactor("textDocument/rename", USE, "standby", newName="secondary")
        buffers.refactor("textDocument/rename", SERVICES, '"remote"', newName="network")
        buffers.refactor("textDocument/rename", CONFIG, "label(", newName="display")
        buffers.refactor("textDocument/rename", CONFIG, '"backup"', newName="spare")
        assert '@Qualifier("display")' in buffers.docs[USE], buffers.docs[USE]
        assert '@jakarta.annotation.Resource(name="network") Port remote;' in buffers.docs[USE]
        assert '@jakarta.annotation.Resource(name="spare") void setBackup' in buffers.docs[USE]
        assert 'getBean("secondary")' in buffers.docs[APP], buffers.docs[APP]
        assert 'getBean("standby" + suffix)' in buffers.docs[APP]
        compare(client, buffers.docs)
        service = buffers.docs[SERVICES]
        version = buffers.versions[SERVICES]
        p = at(USE, buffers.docs[USE], "single;")
        client.change(SERVICES, service.replace("@Primary ", ""), version + 1)
        result = client.call("javaLsp/beans", p)
        assert result["status"] == "ambiguous" and len(result["targets"]) == 3, result
        client.change(SERVICES, service, version + 2)
        assert client.call("javaLsp/beans", p)["status"] == "unique"
        print("Alias links, qualifier suggestions, conflicts, four renames and live undo passed")


if __name__ == "__main__":
    check()

