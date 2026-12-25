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
""",
    CONFIG: """package demo;

import org.springframework.context.annotation.*;
import org.springframework.beans.factory.annotation.*;

@Configuration(proxyBeanMethods=false)
class Config {
    @Bean(name={"backup","standby"}) Port alternate(){return new Spare();}
    @Bean String label(@Qualifier("remote") Port connector){return connector.getClass().getName();}
}
""",
    USE: """package demo;

import java.util.*;
import org.springframework.beans.factory.annotation.*;
import org.springframework.stereotype.Component;

@Component class Consumer {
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
    static String name(AnnotationConfigApplicationContext c, Object needle) {
        for (String id : c.getBeanDefinitionNames()) if (c.getBean(id)==needle) return id;
        throw new AssertionError();
    }
    public static void main(String[] args) {
        try (AnnotationConfigApplicationContext ctx = new AnnotationConfigApplicationContext(
            Config.class,Local.class,Remote.class,Numbers.class,Texts.class,Archive.class,Live.class,Consumer.class)) {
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
    for site in ("single", "other", "direct", "strings", "defaultStore", "description", "qualified", "named", "all"):
        p = at(USE, code, site + (")" if site == "direct" else ";"))
        result = server.call("javaLsp/beans", p)
        assert result["status"] == ("collection" if site == "all" else "unique"), (site, result)
        locs = server.call("textDocument/implementation", p)
        assert (locs if isinstance(locs, list) else [locs]) == [t["location"] for t in result["targets"]]
        for target in result["targets"]:
            observed.append(site + "=" + target["names"][0])
    actual = runtime(docs)
    assert sorted(observed) == actual, (observed, actual)
    print("Matched", len(actual), "injection targets", actual, flush=True)


def check():
    with Lsp(options={"trusted": False, "classpath": get_cp("spring").split(os.pathsep), "release": 17},
             caps=TRANSACTIONAL) as client:
        client.ready()
        buffers = Buffers(client, DOCS)
        compare(client, buffers.docs)
        use = at(APP, DOCS[APP], "single));")
        assert client.call("javaLsp/beans", use)["targets"][0]["names"] == ["local"]
        p = at(USE, DOCS[USE], "standby")
        choices = client.call("textDocument/completion", p)["items"]
        assert {it["label"] for it in choices} == {"backup", "standby", "remote", "local", "edge"}, choices
        loc = client.call("textDocument/definition", p)
        assert loc["uri"] == CONFIG and loc["range"]["start"] == at(CONFIG, DOCS[CONFIG], "alternate")["position"]
        refs = client.call("textDocument/references", dict(p, context={"includeDeclaration": True}))
        assert sorted(ref["uri"] for ref in refs) == sorted([USE, CONFIG, APP]), refs
        conflict = client.send("textDocument/rename", dict(p, newName="remote"), True)
        assert "error" in client.result(conflict, errors=True)
        buffers.refactor("textDocument/rename", USE, "standby", newName="secondary")
        buffers.refactor("textDocument/rename", SERVICES, '"remote"', newName="network")
        buffers.refactor("textDocument/rename", CONFIG, "label(", newName="display")
        assert '@Qualifier("display")' in buffers.docs[USE], buffers.docs[USE]
        assert 'getBean("secondary")' in buffers.docs[APP], buffers.docs[APP]
        compare(client, buffers.docs)
        service = buffers.docs[SERVICES]
        version = buffers.versions[SERVICES]
        p = at(USE, buffers.docs[USE], "single;")
        client.change(SERVICES, service.replace("@Primary ", ""), version + 1)
        result = client.call("javaLsp/beans", p)
        assert result["status"] == "ambiguous" and len(result["targets"]) == 3, result
        client.change(SERVICES, service, version + 2)
        assert client.call("javaLsp/beans", p)["status"] == "unique"
        print("Alias links, qualifier suggestions, conflicts, three renames and live undo passed")


if __name__ == "__main__":
    check()

