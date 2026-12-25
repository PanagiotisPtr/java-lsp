"""Compile and execute Java loop edits and replay Spring's CGLIB APIs."""
import argparse
from pathlib import Path
import tempfile

from idea import SAMPLE, preferred, run_production, run_variants
from lsp import Lsp, apply_edits

CODE = "ForCanBeForeach"
GUARDS = """import java.util.*;
class Guards {
    int field;
    void assign(int[] a) { for (int i=0; i<a.length; ++i) (a[i]) += 2; }
    void left(int[] a) { for (int i=0; i<a.length; ++i) ++a[i]; }
    void move(int[] a) { for (int i=0; i<a.length; ++i) a[i] = 4; }
    void update(int[] a) { for (int i=0; i<a.length; ++i,field++) field = a[i]; }
    void more(int[] a) { for (int i=0,n=field++; i<a.length; ++i) field = a[i]; }
    void size(int[] a) { int n=a.length; n--; for (int i=0; i<n; ++i) field = a[i]; }
    void data(int[] a) { int n=a.length; a=new int[3]; for (int i=0; i<n; ++i) field = a[i]; }
    void mutation(int[] a) { for (int i=0; i<a.length; ++i) {int[] b=a; b[i]=2; field=a[i];} }
    int call() { return ++field; }
    int twice(int a, int b) { return a+b; }
    void argument(Iterable<Integer> a) { for (Iterator<Integer> it=a.iterator(); it.hasNext();) twice(call(),it.next()); }
    void repeat(Iterable<Integer> a) { for (Iterator<Integer> it=a.iterator(); it.hasNext();) twice(it.next(),it.next()); }
    void control(Iterable<Integer> a, boolean flag) { for (Iterator<Integer> it=a.iterator(); it.hasNext();) if ((flag) && it.next()>0) field++; }
    void annotated(Iterable<Integer> a) { int n=0; for (@Deprecated Iterator<Integer> it=a.iterator(); it.hasNext();) n+=it.next(); }
    void delayed(Iterable<Integer> a) { for (Iterator<Integer> it=a.iterator(); it.hasNext();) { Runnable r=() -> it.next(); r.run(); } }
    void unbox(Iterable<Integer> a, Integer b) { for (Iterator<Integer> it=a.iterator(); it.hasNext();) b+=it.next(); }
    void write(Iterable<Integer> a) { for (Iterator<Integer> it=a.iterator(); it.hasNext();) field+=it.next(); }
    void extra(int[] a) { for (int i=0; i<a.length; ++i) field=a[i]+call()+a[i]; }
    @SuppressWarnings("ForCanBeForeach")
    int suppressed(int[] a) { int sum=0; for(int i=0; i<a.length; ++i) sum+=a[i]; return sum; }
}"""
REPLAY = """import java.util.*;
import org.springframework.cglib.beans.*;
import org.springframework.cglib.core.CollectionUtils;
import org.springframework.cglib.core.MethodWrapper;
import org.springframework.cglib.core.TypeUtils;
import org.springframework.cglib.proxy.*;

public class Replay {
    public interface A { String first(); }
    public interface B { int second(); }
    public static class Api {
        public String value() { return "before"; }
        public void setValue(String name) {}
    }
    public static void main(String[] args) throws Exception {
        List<String> names = List.of("value", "name", "name", "zero");
        assert CollectionUtils.getIndexMap(names).equals(Map.of("value", 0, "name", 2, "zero", 3));
        assert CollectionUtils.transform(names, v -> ((String) v).length()).equals(List.of(5, 4, 4, 4));
        var m = Api.class.getMethod("value");
        assert MethodWrapper.createSet(List.of(m, m, Api.class.getMethod("setValue", String.class))).size() == 2;
        assert TypeUtils.parseSignature("String full(int, String)").getDescriptor()
            .equals("(ILjava/lang/String;)Ljava/lang/String;");
        var delegates = new Object[]{ (A) () -> "one", (B) () -> 2 };
        assert Set.of(Mixin.getClasses(delegates)).equals(Set.of(A.class, B.class));
        Mixin composed = Mixin.create(delegates);
        assert ((A) composed).first().equals("one") && ((B) composed).second() == 2;
        BeanGenerator gen = new BeanGenerator();
        BeanGenerator.addProperties(gen, Map.of("name", String.class, "count", int.class));
        BeanMap map = BeanMap.create(gen.create());
        map.put("name", "abc");
        map.put("count", 7);
        assert map.containsValue("abc") && map.containsValue(7);
        assert new HashSet<>(map.values()).equals(Set.of("abc", 7));
        Enhancer enhancer = new Enhancer();
        enhancer.setSuperclass(Api.class);
        enhancer.setCallback((MethodInterceptor) (o, method, params, proxy) -> proxy.invokeSuper(o, params) + " after");
        assert ((Api)enhancer.create()).value().equals("before after");
        assert ((Api)Enhancer.create(Api.class, (FixedValue) () -> "fixed")).value().equals("fixed");
        assert ((Api)Enhancer.create(Api.class, (LazyLoader) Api::new)).value().equals("before");
        assert ((Api)Enhancer.create(Api.class, (Dispatcher) Api::new)).value().equals("before");
        assert ((Api)Enhancer.create(Api.class, (InvocationHandler) (o, method, params) -> "invoke")).value().equals("invoke");
        InterfaceMaker maker = new InterfaceMaker();
        maker.add(Api.class);
        assert maker.create().getMethod("value").getReturnType() == String.class;
    }
}"""


def exercise(work, release):
    src = SAMPLE / "sample/Loops.java"
    code = src.read_text()
    if release < 10:
        code = code.replace("var i =", "int i =").replace("var it =", "Iterator<String> it =")
        code = code.replace("var n =", "Number n =").replace("var next =", "String next =")
    programs, edits = [code], []
    with Lsp(options={"release": release}, caps={"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        client.open(src.as_uri(), code)

        def issues():
            diagnostics = client.diagnostics(src.as_uri())
            assert not [d for d in diagnostics if d["severity"] == 1], diagnostics
            return [d for d in diagnostics if d["code"] == CODE]

        warnings = issues()
        assert len(warnings) == 26, warnings
        for d in warnings:
            change, count = preferred(client, src, [d])
            if d["range"]["start"]["line"] + 1 in (82, 143, 151, 159, 164, 228):
                assert not count, d
                continue
            assert count == 1, (release, d)
            programs.append(apply_edits(code, change))
            edits.extend(change)
        changed = apply_edits(code, edits)
        assert "for (int value : values)" in changed and "for (int entry : entries)" in changed
        assert "for (final String name : names)" in changed and "for (int value2 : values)" in changed
        assert "/* limit */" in changed and "(String) element" in changed
        client.change(src.as_uri(), changed, 2)
        assert len(issues()) == 6, issues()
        programs.append(changed)
        client.change(src.as_uri(), GUARDS, 3)
        assert not preferred(client, src, issues())[0], issues()

    run_variants(work, release, "Loops", "LoopChecks", programs)
    print(f"Java {release} ran the original, {len(programs)-2} loop edits and their combination")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("releases", type=int, nargs="*", default=[8, 11, 17, 21])
    parser.add_argument("--projects", action="store_true", help="Run the edited library on JDK 21")
    args = parser.parse_args()
    if args.projects:
        with tempfile.TemporaryDirectory() as tmp:
            # CGLIB uses ClassLoader.defineClass for generated types without a lookup context.
            run_production(Path(tmp), "spring-core", CODE, 22, REPLAY,
                           java_args=["--add-opens=java.base/java.lang=ALL-UNNAMED"])
    for version in args.releases:
        with tempfile.TemporaryDirectory() as tmp:
            exercise(Path(tmp), version)
