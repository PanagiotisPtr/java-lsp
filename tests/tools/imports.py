"""Replay IntelliJ Java import optimization and check the resulting programs."""
from pathlib import Path
import argparse
import json
import os
import subprocess as sp
import tempfile

from editor import EDITOR, run_ide
from idea import inputs
from lsp import Lsp, at, apply_edits

SUPPORT = {
    "sample/Local.java": "package sample; public class Local { public static class Inner {} }",
    "util/One.java": """package util;
public class One {
    public static int pick(int i) {return i;}
    public static final int MAGIC=7;
    public static class Nested {}
}""",
    "util/Two.java": 'package util; public class Two extends One { public static int pick(String s){ return 0; } }',
    "util/Other.java": 'package util; public class Other { public static int pick(String s){ return s.length(); } }',
    "util/Api.java": 'package util; public @interface Api { Class<?> value(); }',
}
CASES = {}


def case(name, imports, fields="", run="return 7;", doc=""):
    entries = "".join(f'import {p.replace("+", "static ")};\n' for p in imports.split())
    CASES[name + ".java"] = f"""package sample;

{entries}
{doc}class {name} {{
    {fields}
    static int run() {{ {run} }}
}}
"""


case("Ordinary", "java.util.Set java.util.Map java.util.List java.util.List", "Map<String,List<Integer>> map;")
case("SamePackage", "sample.Local sample.Local.Inner java.lang.Thread.State java.lang.String", "Local l; String s; State state; Inner i;")
case("Qualified", "java.util.List java.util.Map java.util.Date", "java.util.Map<String,java.util.List<java.util.Date>> m;")
case("Comments", "java.util.Map java.util.List java.util.Date", "/* No Date needed */ String s = \"List\";", doc="/** Map here means a picture. */\n")
case("Clash", "java.util.List java.sql.Date java.util.Map", "int Date; <List> List identity(List a) { return a; } int Map(){return 1;}")
case("OwnClass", "java.util.List", "static class List {} List list;")
case("PartialName", "java.util.Map java.util.Map.Entry java.util.List", "Map.Entry<String, String> entry;")
case("InnerType", "java.util.Map java.util.Map.Entry", "Entry<String, String> entry;")
case("NestedOnDemand", "java.util.Map.* java.util.*", "Entry<String,String> entry;")
case("StaticNested", "+java.util.Map.Entry java.util.Set", "Entry<String,String> entry;")
case("Implicit", "java.lang.Math java.lang.String +java.lang.Math.abs", "String s;", "return abs(-7);")
case("ImplicitPackage", "java.lang.* sample.* java.util.*", "Local a; String s; List<String> list;")
case("MixedGroups", "javax.swing.JButton +java.util.Collections.singletonList util.Api java.util.Set java.io.File java.util.List util.One",
     "@Api(One.class) File f; List<JButton> items;", "return singletonList(7).get(0);")
case("StarSingle", "java.util.* java.io.* java.time.*", "List<String> ls;")
case("StarZero", "java.net.* java.lang.* +java.util.Collections.*")
case("StarNested", "java.util.* java.util.Map.Entry", "Set<Entry<String,String>> set;")
case("Four", "java.util.List java.util.Map java.util.Set java.util.ArrayList java.util.Arrays",
     "Map<String, List<Set<String>>> m; ArrayList<String> x;")
case("Five", "java.util.Set java.util.List java.util.Map java.util.ArrayList java.util.Optional",
     "Map<String, List<Set<String>>> m; ArrayList<Optional<String>> x;")
case("SixWithNested", "java.util.Set java.util.List java.util.Map java.util.ArrayList java.util.Optional java.util.Date java.util.Map.Entry",
     "Map<Date, List<Set<Entry<String,String>>>> m; ArrayList<Optional<String>> x;")
case("StarDate", "java.sql.* java.util.* java.util.Date", "Date d; Time t;")
case("Competing", "java.sql.* java.util.* java.util.Date",
     "Date d; Time t; Map<String,List<String>> r; Set<Optional<String>> s; ResultSet rs; Connection c; PreparedStatement p; SQLException e;")
case("CompetingExplicit", "java.util.List java.util.Optional java.util.Set java.util.Date java.util.Map java.sql.Time java.sql.ResultSet java.sql.Connection java.sql.PreparedStatement java.sql.SQLException",
     "Date d; Time t; Map<String,List<String>> r; Set<Optional<String>> s; ResultSet rs; Connection c; PreparedStatement p; SQLException e;")
case("StaticSingle", "+java.lang.Math.* +java.util.Collections.*", run="return abs(-7);")
case("StaticTwo", "+java.lang.Math.min +java.lang.Math.abs +java.lang.Math.sin", run="return min(abs(-7),9);")
case("StaticThree", "+java.lang.Math.min +java.lang.Math.max +java.lang.Math.abs", run="return min(abs(-7),max(9,8));")
case("StaticFour", "+java.lang.Math.min +java.lang.Math.max +java.lang.Math.abs +java.lang.Math.PI", run="return min(abs(-7),max(9,(int) PI));")
case("QualifiedStatic", "+java.lang.Math.abs +java.lang.Math.PI +java.lang.Math.max", "int PI;", "return Math.abs(-7);")
case("HiddenStatic", "+java.lang.Math.abs +util.One.MAGIC", "static int abs(int n){return n;} int MAGIC;", "return abs(7);")
case("StaticOverload", "+util.Other.pick +util.One.pick", run="return pick(7);")
case("BothOverloads", "+util.Other.pick +util.One.pick", run='return pick(3)+pick("four");')
case("StaticInherited", "+util.Two.*", "Nested n;", "return MAGIC;")
case("StaticUsed", "+util.One.* +java.lang.Math.*", run="return abs(-MAGIC);")
case("EnumCase", "java.time.DayOfWeek +java.time.DayOfWeek.MONDAY", run="switch(DayOfWeek.MONDAY){case MONDAY: return 7; default: return 0;}")
case("Annotated", "java.lang.Deprecated java.util.List java.util.Map util.Api", "@Deprecated @Api(List.class) String s;")
case("Documentation", "java.util.Map java.util.List java.util.Set", doc="/** Use {@link List} and {@link Map.Entry}. Set is prose. */\n")
case("DocOnlyStar", "java.util.* java.io.*", doc="/** @see ArrayList */\n")
case("DocQualified", "java.util.Map java.util.List", doc="/** See {@link java.util.List}.\n * @see java.util.Map\n */\n")
case("DocParameter", "java.util.Set java.util.Map java.util.List", doc="/** See {@link java.util.Collections#sort(List)}. */\n")
case("TypeParameter", "java.util.* java.util.function.*", "<T extends List<String>> void add(T a, Function<T, Integer> f) {}")
case("NestedExpressions", "java.util.* java.util.function.* java.util.stream.*",
     "static final Supplier<Set<String>> make = HashSet::new;", "return Stream.of(7).collect(Collectors.toList()).get(0);")


case("Awt", "java.awt.Color java.awt.Dimension java.util.List", "Color color; Dimension dim; List<String> list;")
case("SingleSwing", "javax.swing.JLabel", "JLabel label;")
case("OtherSwing", "javax.swing.event.ChangeListener java.awt.event.ActionEvent", "ActionEvent a; ChangeListener c;")
case("MixedStatic", "+util.One.pick +java.lang.Integer.max +java.util.Collections.singletonList",
     run="return max(pick(7), singletonList(1).get(0));")
case("Utility", "java.util.* java.nio.file.* java.time.* java.util.stream.*",
     "Map<String, List<Path>> files; LocalDate date; Stream<String> all;")
case("StaticFactory", "java.util.Optional +java.util.Optional.of", "Optional<Integer> n;", "return of(7).get();")
case("StaticEnum", "+java.time.DayOfWeek.MONDAY +java.time.DayOfWeek.THURSDAY +java.time.DayOfWeek.TUESDAY",
     run="return MONDAY.getValue()+THURSDAY.getValue()+TUESDAY.getValue();")
case("ClassLiteral", "java.util.* java.lang.reflect.*", "Class<?> type = List.class;")
case("ArrayType", "java.util.List java.util.Optional java.util.Date java.util.ArrayList", "List<Optional<String>>[] arr; Date[] dates;")
case("NestedClassLiteral", "java.util.*", "Class<?> type = Map.Entry.class;")
case("QualifiedCall", "java.util.Arrays java.util.stream.Stream +java.util.Arrays.stream",
     run="return java.util.Arrays.stream(new int[]{7}).sum();")
case("Lambdas", "java.util.* java.util.function.*", "Function<List<String>, Integer> count = List::size;")
case("MethodRef", "java.util.* java.util.function.* java.time.*", "Supplier<LocalDate> now = LocalDate::now;")
case("TypeBound", "java.io.* java.lang.annotation.* java.util.*", "static class I<T extends Serializable & Comparable<T>> {}")
case("Thrown", "java.io.* java.util.*", "void work() throws IOException {}")
case("DocThrows", "java.io.* java.util.*", "/** @throws UncheckedIOException on failure */ public void work() {}")
case("DocValue", "+util.One.MAGIC util.One", doc="/** {@value One#MAGIC} */\n")
case("FirstCollision", "java.util.List java.util.Set java.util.Map java.util.Arrays java.util.Optional java.awt.Point",
     "Map<String, List<Optional<Point>>> map; Set<String> s;", "return Arrays.asList(7).get(0);")
case("StaticConstant", "+java.lang.Integer.MAX_VALUE +java.lang.Integer.MIN_VALUE +java.lang.Integer.sum",
     run="return sum(MAX_VALUE, MIN_VALUE) + 8;")
case("OverriddenStatic", "+util.One.pick +util.Other.pick", 'static int pick(int i){return i;}', "return pick(7);")
case("DuplicateStar", "java.util.* java.util.* java.util.List java.util.ArrayList", "List<String> items = new ArrayList<>();")
case("OuterShadow", "java.util.Map java.util.List", "static class Outer { int Map; } Map<String,List<String>> h;")
case("LambdaShadow", "java.util.Date java.util.List java.util.function.IntUnaryOperator",
     "IntUnaryOperator v = Date -> Date + 1;", "int List = 7; return List;")
case("DefaultClash", "conflict.A conflict.B conflict.C conflict.D conflict.E",
     "A a; B b; C c; D d; E e; String s = \"seven\";")
case("LocalClash", "conflict.A conflict.B conflict.C conflict.D conflict.Local",
     "A a; B b; C c; D d; Local l = new Local(3);")
case("ImplicitNew", "util.One java.util.Set", "Object o = new One();")
case("ImplicitNewStar", "util.* java.sql.*", "Object o = new One();")
case("ParamAnnotation", "java.lang.annotation.Documented java.lang.annotation.ElementType java.lang.annotation.Retention java.lang.annotation.RetentionPolicy java.lang.annotation.Target",
     "@Target(ElementType.TYPE) @Retention(RetentionPolicy.CLASS) @Documented @interface Marker {}")
case("NamedArgument", "util.Api util.One java.util.Set", "@Api(value=One.class) class Member {}")
case("FieldDocs", "java.util.HashMap java.util.List java.util.Map", "/** @see Map.Entry */ int value;")
case("ConflictingStars", "+java.lang.Math.abs +java.lang.Math.min +java.lang.Math.max +java.lang.StrictMath.cos +java.lang.StrictMath.sin +java.lang.StrictMath.tan",
     "double angle = sin(7)+cos(7)+tan(0);", "return min(max(abs(-7),1),9);")
case("CompetingStatic", "+java.lang.Math.* +java.lang.StrictMath.max",
     run="return max(min(abs(-7),9), (int) PI);")
case("InheritedType", "util.One.Nested java.util.*", "Object o = new Nested();")
case("EnumDefault", "java.time.DayOfWeek +java.time.DayOfWeek.*", run="switch(MONDAY){case MONDAY: return 7; default: return 0;}")
case("InScope", "java.util.List java.util.Collections java.util.*", "static class Nest { interface List {} List x; }", "return Collections.singletonList(7).get(0);")
case("OwnStatic", "+java.lang.Math.abs +java.lang.Math.max +util.Two.MAGIC", "int max;", "return abs(MAGIC);")
case("ExplicitClass", "java.io.* java.util.* java.util.Date java.lang.String", "File file; List<String> s; Date date;")
case("StaticInheritedType", "+util.Two.Nested +util.Two.MAGIC util.One", "Object o = new Nested();", "return MAGIC;")
case("DocOnlyNested", "java.util.Map.Entry java.util.Map java.util.Set", doc="/** {@link Entry#getKey()} */\n")
case("DocAndCode", "java.util.* java.util.stream.* java.util.function.Function",
     "/** @return a {@link Stream} of {@linkplain List lists} */ Stream<List<Integer>> rows(){return Stream.empty();}")
for name in "ABCDE":
    SUPPORT[f"conflict/{name}.java"] = f"package conflict; public class {name} {{}}"
SUPPORT["conflict/String.java"] = "package conflict; public class String {}"
SUPPORT["conflict/Local.java"] = "package conflict; public class Local { public Local(int v) {} }"


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def create(root):
    for name, source in SUPPORT.items():
        write(root / "src" / name, source)
    for name, source in CASES.items():
        write(root / "src/sample" / name, source)
    write(root / "import-checks.txt", "\n".join(f"src/sample/{name}" for name in CASES))


def organize(client, uri, text):
    pos = at(uri, text, 0)["position"]
    actions = client.call("textDocument/codeAction", {"textDocument": {"uri": uri},
                          "range": {"start": pos, "end": pos},
                          "context": {"diagnostics": [], "only": ["source.organizeImports"]}})
    if not actions:
        return text
    action, = actions
    assert action["kind"] == "source.organizeImports"
    return apply_edits(text, action["edit"]["changes"][uri])


def block(code):
    lines = code.splitlines()
    imports = [i for i, s in enumerate(lines) if s.startswith("import ")]
    return "|".join(lines[imports[0]:imports[-1] + 1]) if imports else "-"


def compiled(root, level):
    out = root / str(level)
    source = root / "src"
    names = [name.split(".")[0] for name in CASES]
    checks = "\n".join(f'if ({name}.run() != 7) throw new AssertionError("{name}");' for name in names)
    write(source / "sample/Tests.java", "package sample;\nclass Tests {public static void main(String[] args) {\n"
          + checks + "\n}}\n")
    sp.run(["javac", "-proc:none", "-Xlint:-options", "-g:none", "--release", str(level), "-d", out,
            *sorted(source.rglob("*.java"))], check=True)
    sp.run(["java", "-cp", out, "sample.Tests"], check=True)
    sp.run(["javadoc", "-quiet", "-private", "-Xdoclint:all,-missing", "-Werror", "--release", str(level),
            "-d", root / f"docs-{level}", *sorted(source.rglob("*.java"))], check=True)
    return {p.relative_to(out): p.read_bytes() for p in out.rglob("*.class")}


def check(root, levels, report):
    expected = dict(line.split("\t") for line in (EDITOR / "imports.tsv").read_text().splitlines())
    assert CASES.keys() == expected.keys()
    project = root / "original"
    create(project)
    create(root / "output")
    mismatches = []
    unstable = []
    changed = 0
    with Lsp(root=project, cache=root / "cache", options={"watchFiles": False, "trusted": False}) as client:
        client.ready()
        for name, code in CASES.items():
            uri = (project / "src/sample" / name).as_uri()
            client.open(uri, code)
            result = organize(client, uri, code)
            if result != code:
                changed += 1
                client.change(uri, result, 2)
                if organize(client, uri, result) != result:
                    unstable.append(name)
            actual = block(result)
            if expected[name] != actual:
                mismatches.append((name, expected[name], actual))
            write(root / "output/src/sample" / name, result)
            client.close(uri)
    print(f"Matched {len(CASES)-len(mismatches)}/{len(CASES)} IntelliJ import lists, "
          f"{changed} edits, {len(unstable)} unstable")
    for item in mismatches:
        print(*item, sep="\t")
    if unstable:
        print("Unstable", unstable)
    for level in levels:
        old, new = (compiled(root / path, level) for path in ["original", "output"])
        assert old == new, [k for k in old if new.get(k) != old[k]]
        print(f"Java {level} ran both versions and generated {len(old)} identical class files")
    if not report:
        assert not mismatches and not unstable


def project_test(base, args):
    from corpus import source_file
    import time
    options = {"trusted": False, "watchFiles": False, "offline": True}
    if args.root:
        source, release, cp = args.root.resolve(), args.release or 21, args.classpath
    else:
        source, jars, _ = inputs(args)
        cp = os.pathsep.join(map(str, jars))
        options["classpath"] = list(map(str, jars))
        release = 8 if args.commons else 17
    # The IDE fixture uses language level 21. Check the original project's
    # target independently with javac even when replaying this configuration.
    options["release"] = args.release or release
    expected = None
    if args.compare:
        expected = dict(row.split("\t", 1) for row in args.compare.read_text().splitlines())
    differences = []
    files = sorted(p.relative_to(source) for p in source.rglob("*.java") if source_file(source, p.relative_to(source)))
    assert files
    changes = []
    unstable = []
    times = []
    with Lsp(root=source, cache=base / "cache", caps={"textDocument": {"diagnostic": {}}}, options=options) as client:
        client.ready()
        for path in files:
            src = source / path
            uri, text = src.as_uri(), src.read_text()
            client.open(uri, text)
            now = time.perf_counter()
            result = organize(client, uri, text)
            times.append(((time.perf_counter()-now)*1000, str(path)))
            if result != text:
                client.change(uri, result, 2)
                if organize(client, uri, result) != result:
                    unstable.append(str(path))
                changes.append(str(path))
            if expected is not None and expected.pop(path.as_posix()) != block(result):
                differences.append(path.as_posix())
            write(base / "output" / path, result)
            client.close(uri)
    print(f"Organized {len(changes)}/{len(files)} files, {len(unstable)} unstable, "
          f"p95 {sorted(times)[int(len(files)*.95)][0]:.1f} ms, peak {client.peak_mb:.0f} MiB")
    if expected is not None:
        assert not expected
        print(f"Matched {len(files) - len(differences)}/{len(files)} IntelliJ import lists")
    if args.work:
        (base / "report.json").write_text(json.dumps({"changed": changes, "unstable": unstable,
                                                      "times": times, "differences": differences}))

    def build(src, name):
        out = base / name
        sp.run(["javac", "-proc:none", "-Xlint:-options", "-g:none", "--release", str(release),
                "-cp", cp or str(out), "-d", out, *[src / p for p in files]], check=True)
        return {p.relative_to(out): p.read_bytes() for p in out.rglob("*.class")}
    old, new = build(source, "before"), build(base / "output", "after")
    assert old == new, [k for k in old if new.get(k) != old[k]][:20]
    print(f"Java {release} generated {len(old)} identical class files")
    assert not unstable, unstable[:10]
    if not args.report:
        assert not differences, differences[:10]


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--idea", type=Path)
    ap.add_argument("--work", type=Path)
    ap.add_argument("--report", action="store_true")
    ap.add_argument("levels", type=int, nargs="*")
    ap.add_argument("--commons", action="store_true")
    ap.add_argument("--spring-core", action="store_true")
    ap.add_argument("--root", type=Path)
    ap.set_defaults(annotations=None)
    ap.add_argument("--release", type=int)
    ap.add_argument("--compare", type=Path, help="Compare project results with observed.tsv from the IDE")
    ap.add_argument("--classpath", default="")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        base = (args.work or Path(tmp)).resolve()
        if args.idea and (args.commons or args.spring_core):
            source, jars, _ = inputs(args)
            run_ide(args.idea.resolve(), base, source=source, classpath=jars)
        elif args.idea:
            run_ide(args.idea.resolve(), base, create, "imports.tsv")
        elif args.root or args.commons or args.spring_core:
            project_test(base, args)
        else:
            check(base, args.levels, args.report)
