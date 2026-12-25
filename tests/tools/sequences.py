"""Check both the result and exception type of Java 21 collection migrations."""
import argparse
import os
import subprocess as sp
from pathlib import Path
import tempfile

from idea import SAMPLE, compiled_edits, inputs, preferred, run_variants
from lsp import Lsp, apply_edits

CODE = "SequencedCollectionMethodCanBeUsed"
ACCEPTED = {11, 15, 18, 23, 28, 31, 34, 38, 41, 42, 45, 48, 51, 56, 75, 87, 89, 95, 134, 149}
LEGACY = """import java.util.List;
class Old {
    String item(List<String> a) { return !a.isEmpty() ? a.get(0) : ""; }
    int take(List<Integer> a) { return a.isEmpty() ? -1 : a.remove(a.size()-1); }
    void insert(List<Integer> a) { a.add(0, 7); }
    String iterator(List<String> a) { return a.iterator().next(); }
}
"""


def exercise(work, release):
    src = SAMPLE / "sample/Ends.java"
    source = src.read_text() if release >= 21 else LEGACY
    programs, all_edits = [source], []
    with Lsp(options={"release": release}, caps={"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        client.open(src.as_uri(), source)
        findings = client.diagnostics(src.as_uri())
        problems = [d for d in findings if d["code"] == CODE]
        if release < 21:
            assert not findings, findings
            print(f"Java {release} kept indexed and iterator calls")
            return
        assert len(problems) == 40, problems
        for d in problems:
            edits, count = preferred(client, src, [d])
            row = d["range"]["start"]["line"] + 1
            assert count == int(row in ACCEPTED), (row, d, edits)
            if count:
                programs.append(apply_edits(source, edits))
                all_edits.extend(edits)
        changed = apply_edits(source, all_edits)
        assert "list.get(/* first */ 0)" in changed
        assert "other.removeFirst();" in changed and "next().get(next().size()-1)" in changed
        assert "list.remove(n)" in changed
        client.change(src.as_uri(), changed, 2)
        remaining = client.diagnostics(src.as_uri())
        assert not any(d["severity"] == 1 for d in remaining), remaining
        assert sum(d["code"] == CODE for d in remaining) == len(problems) - len(ACCEPTED)
        programs.append(changed)

    run_variants(work, release, "Ends", "EndChecks", programs)
    print(f"Java {release} ran the original, {len(programs)-2} isolated collection fixes and the combined edit")


DRIVERS = {
    "commons": """
import java.util.List;
import org.apache.commons.lang3.exception.ExceptionUtils;
import org.apache.commons.lang3.reflect.MethodUtils;

public class Replay {
    @java.lang.annotation.Retention(java.lang.annotation.RetentionPolicy.RUNTIME)
    @interface Tag {}
    public static class Parent { @Tag public void parent() {} }
    public static class Child extends Parent { @Tag public void child() {} }

    public static void main(String[] args) {
        Exception root = new Exception("root");
        assert ExceptionUtils.getRootCause(new RuntimeException(root)) == root;
        assert ExceptionUtils.getRootCause(null) == null;
        var methods = MethodUtils.getMethodsListWithAnnotation(Child.class, Tag.class, true, true);
        assert methods.stream().map(m -> m.getName()).toList().equals(List.of("child", "parent")) : methods;
    }
}
""",
    "spring-core": """
import java.util.*;
import org.springframework.util.CollectionUtils;
import org.springframework.util.MultiValueMap;
import org.springframework.core.env.*;
import org.springframework.core.io.buffer.NettyDataBufferFactory;
import io.netty.buffer.UnpooledByteBufAllocator;

public class Replay {
    public static void main(String[] args) {
        assert CollectionUtils.firstElement(List.of()) == null;
        assert CollectionUtils.lastElement((List<?>) null) == null;
        assert CollectionUtils.firstElement(List.of("x", "y")).equals("x");
        assert CollectionUtils.lastElement(List.of("x", "y")).equals("y");
        var data = new HashMap<String, List<Integer>>();
        data.put("one", List.of(1, 2));
        data.put("empty", List.of());
        var values = MultiValueMap.fromMultiValue(data);
        assert values.getFirst("empty") == null && values.getFirst("one") == 1;
        assert values.asSingleValueMap().get("one") == 1;
        assert values.toSingleValueMap().equals(Map.of("one", 1));
        var single = MultiValueMap.fromSingleValue(new HashMap<String, Integer>());
        single.put("k", List.of(3));
        assert single.getFirst("k") == 3;
        MutablePropertySources props = new MutablePropertySources();
        props.addFirst(new MapPropertySource("a", Map.of()));
        props.addFirst(new MapPropertySource("b", Map.of()));
        assert props.iterator().next().getName().equals("b");
        assert Profiles.of("dev").matches("dev"::equals);
        var factory = new NettyDataBufferFactory(UnpooledByteBufAllocator.DEFAULT);
        var buffer = factory.wrap(new byte[]{1});
        try {
            assert factory.join(List.of(buffer)) == buffer;
        } finally {
            org.springframework.core.io.buffer.DataBufferUtils.release(buffer);
        }
    }
}
"""}


def production(work, project):
    count, old, new = compiled_edits(work, project, CODE, level=21, partial=True)
    assert count == (2 if project == "commons" else 20) and old.keys() == new.keys()
    jars = inputs(argparse.Namespace(commons=project == "commons", spring_core=project == "spring-core",
                                    annotations=None))[1]
    src = work / "Replay.java"
    src.write_text(DRIVERS[project])
    for build in ("before", "after"):
        classes = work / build
        cp = os.pathsep.join(map(str, [classes, *jars]))
        sp.run(["javac", "-proc:none", "--release", "21", "-d", classes, "-cp", cp, src], check=True)
        sp.run(["java", "-ea", "-cp", cp, "Replay"], check=True)
    print(f"{project} ran before and after {count} fixes across {len(old)} compiled classes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("releases", type=int, nargs="*", default=[8, 11, 17, 20, 21])
    parser.add_argument("--projects", action="store_true", help="Run the edited library APIs on JDK 21")
    args = parser.parse_args()
    if args.projects:
        for project in DRIVERS:
            with tempfile.TemporaryDirectory() as tmp:
                production(Path(tmp), project)
    for version in args.releases:
        with tempfile.TemporaryDirectory() as tmp:
            exercise(Path(tmp), version)
