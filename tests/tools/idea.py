"""Run the pinned IDE against the isolated Java comparison corpus, or compare the LSP."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import xml.etree.ElementTree as ET
from xml.sax.saxutils import escape

from lsp import Lsp, apply_edits

BASE = Path(__file__).resolve().parents[1] / "idea"
SAMPLE = BASE / "src"
BUILD = "252.28539.187"
PROFILE = BASE / "Profile.xml"
INSPECTIONS = {t.get("class") for t in ET.parse(PROFILE).iter("inspection_tool") if t.get("enabled") == "true"}


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data)


def inputs(args):
    matrix = BASE.parents[1] / "target/matrix"
    if args.spring_core:
        name, folder = "spring-core", "spring-framework/spring-core"
    elif args.commons:
        name, folder = "commons", "commons-lang"
    else:
        return SAMPLE, [], {"findings": json.loads((BASE / "expected.json").read_text())}
    source = matrix.parent / "fixtures" / folder / "src/main/java"
    reference = json.loads((BASE / (name + ".json")).read_text())
    digest = hashlib.sha256()
    for path in sorted(source.rglob("*.java")):
        digest.update(path.relative_to(source).as_posix().encode() + b"\0" + path.read_bytes() + b"\0")
    assert digest.hexdigest() == reference["sha256"], "Fetch the pinned checkout with corpus.py"
    cp = []
    if args.spring_core:
        cp = [Path(p).resolve(strict=True) for p in
              (matrix / "spring-modules/spring-core/classpath").read_text().strip().split(os.pathsep)]
    if version := args.annotations:
        jar = matrix / f"repo/org/jetbrains/annotations/{version}/annotations-{version}.jar"
        assert hashlib.sha256(jar.read_bytes()).hexdigest() == reference["annotationsSha256"][version]
        cp.append(jar)
        for file, rows in reference["additional"].items():
            reference["findings"].setdefault(file, []).extend(rows)
    return source, cp, reference


def setup(work, jdk, source=SAMPLE, classpath=()):
    root, config = work / "project", work / "config"
    for path in source.rglob("*.java"):
        write(root / "src" / path.relative_to(source), path.read_text())
    write(root / ".idea" / "modules.xml", """<project version="4">
  <component name="ProjectModuleManager"><modules>
    <module fileurl="file://$PROJECT_DIR$/test.iml" filepath="$PROJECT_DIR$/test.iml"/>
  </modules></component>
</project>""")
    write(root / ".idea" / "misc.xml", """<project version="4">
  <component name="ProjectRootManager" version="2" languageLevel="JDK_21" project-jdk-name="jdk21" project-jdk-type="JavaSDK"/>
</project>""")
    jars = "".join(f'<root url="jar://{escape(str(p))}!/" />' for p in classpath)
    order = (f'<orderEntry type="module-library"><library><CLASSES>{jars}</CLASSES>'
             '<JAVADOC/><SOURCES/></library></orderEntry>') if jars else ""
    write(root / "test.iml", f"""<module type="JAVA_MODULE" version="4">
  <component name="NewModuleRootManager" inherit-compiler-output="true">
    <content url="file://$MODULE_DIR$"><sourceFolder url="file://$MODULE_DIR$/src" isTestSource="false"/></content>
    <orderEntry type="inheritedJdk"/><orderEntry type="sourceFolder" forTests="false"/>{order}
  </component>
</module>""")
    version = sp.check_output([jdk / "bin/java", "--version"], text=True).splitlines()[0]
    assert " 21" in version, version
    modules = "".join(f'<root type="simple" url="jrt://{escape(str(jdk))}!/{mod.stem}"/>'
                      for mod in sorted((jdk / "jmods").glob("*.jmod")))
    write(config / "options" / "jdk.table.xml", f"""<application>
 <component name="ProjectJdkTable"><jdk version="2">
  <name value="jdk21"/><type value="JavaSDK"/><version value="java version &quot;{version.split()[1]}&quot;"/>
  <homePath value="{escape(str(jdk))}"/><roots><classPath><root type="composite">{modules}</root></classPath></roots>
  <additional/>
 </jdk></component>
</application>""")
    write(work / "custom.properties", "".join(f"idea.{folder}.path={work / folder}\n"
                                               for folder in ("config", "system", "plugins", "log")))
    return root


def inspect(idea, work, source, classpath):
    data = json.loads((idea / "product-info.json").read_text())
    assert data["buildNumber"] == BUILD and data["productCode"] == "IC"
    root = setup(work, Path(os.environ["JAVA_HOME"]).resolve(), source, classpath)
    env = dict(os.environ, IDEA_PROPERTIES=str(work / "custom.properties"),
               XDG_CONFIG_HOME=str(work / "cfg"), XDG_CACHE_HOME=str(work / "cache"),
               XDG_DATA_HOME=str(work / "data"))
    result = work / "report"
    # The headless inspector asks the module to resolve java.lang.Object
    # immediately. Finish indexing the SDK before that check.
    sp.run([idea / "bin/idea.sh", "warmup", f"--project-dir={root}"],
           check=True, env=env, cwd=work, timeout=300)
    sp.run([idea / "bin/inspect.sh", root, PROFILE, result, "-v2", "-d", root / "src"],
           check=True, env=env, cwd=work, timeout=300)
    results = {}
    for report in sorted(result.glob("*.xml")):
        if report.stem not in INSPECTIONS:
            continue
        for issue in ET.parse(report).iter("problem"):
            name = issue.findtext("file", "").split("/src/")[-1]
            assert (source / name).is_file(), name
            key = Path(name).stem if source == SAMPLE else name
            results.setdefault(key, []).append([
                int(issue.findtext("line")), int(issue.findtext("offset")), int(issue.findtext("length")),
                report.stem, issue.find("problem_class").get("severity")])
    assert any(results.values()), "No inspection findings. Check the IDE log and SDK."
    return {name: sorted(rows) for name, rows in results.items()}


def preferred(server, path, diagnostics):
    edits = []
    count = 0
    for warning in diagnostics:
        actions = server.call("textDocument/codeAction", {
            "textDocument": {"uri": path.as_uri()}, "range": warning["range"],
            "context": {"diagnostics": [warning], "only": ["quickfix"]}})
        for action in actions:
            if warning in action.get("diagnostics", []) and action.get("isPreferred"):
                count += 1
                # Multiple @Serial fixes can propose the same import.
                for edit in action["edit"]["changes"][path.as_uri()]:
                    if edit not in edits:
                        edits.append(edit)
    return edits, count


def fixes(server, path, source, diagnostics):
    edits, count = preferred(server, path, diagnostics)
    code = apply_edits(source, edits)
    server.change(path.as_uri(), code, 2)
    remaining = server.diagnostics(path.as_uri())
    expected = {"Bounds": (3, 3), "Checks": (8, 4), "Flow": (15, 4), "Guards": (16, 3), "Leaks": (8, 2), "Calls": (41, 53),
                "Boxing": (45, 3), "Ends": (22, 22), "Loops": (20, 6),
                "Patterns": (18, 0), "Serialization": (17, 0)}
    assert (count, len(remaining)) == expected[path.stem], (path, edits, remaining)
    assert all(d["severity"] != 1 for d in remaining), remaining
    return code, count


def compare(source, classpath, expected_edits):
    findings = {}
    total = 0
    with tempfile.TemporaryDirectory() as work, Lsp(
            source, {"release": 21, "trusted": False, "watchFiles": False, "classpath": list(map(str, classpath))},
            {"textDocument": {"diagnostic": {}}}) as server:
        server.ready()
        files = sorted((source / "sample").glob("*.java") if source == SAMPLE else source.rglob("*.java"))
        for path in files:
            server.open(path.as_uri(), path.read_text())
            diagnostics = server.diagnostics(path.as_uri())
            rows = []
            for d in diagnostics:
                assert d["severity"] != 1, (path, d)
                if d["code"] in INSPECTIONS:
                    start, end = d["range"]["start"], d["range"]["end"]
                    assert start["line"] == end["line"]
                    rows.append([start["line"] + 1, start["character"], end["character"] - start["character"],
                                 d["code"], {2: "WARNING", 3: "WEAK WARNING"}[d["severity"]]])
            if source != SAMPLE:
                if rows:
                    findings[path.relative_to(source).as_posix()] = sorted(rows)
                edits, count = preferred(server, path, diagnostics)
                total += count
                changed = apply_edits(path.read_text(), edits)
                write(Path(work) / path.relative_to(source), changed)
                if edits:
                    server.change(path.as_uri(), changed, 2)
                    left = server.diagnostics(path.as_uri())
                    assert not any(d["severity"] == 1 for d in left), (path, left)
                    assert len(left) <= len(diagnostics) - count, (path, left)
                server.close(path.as_uri())
                continue
            findings[path.stem] = sorted(rows)
            code, count = fixes(server, path, path.read_text(), diagnostics)
            total += count
            (Path(work) / path.name).write_text(code)
        if source != SAMPLE:
            assert total == expected_edits, (total, expected_edits)
            sp.run(["javac", "-proc:none", "--release", "21", "-cp", os.pathsep.join(map(str, classpath)) or work,
                    "-d", work, *sorted(Path(work).rglob("*.java"))], check=True)
            print(f"Compiled {total} preferred edits across {len(files)} production files")
            return findings
        annotations = sorted((BASE / "src/org").rglob("*.java"))
        drivers = ("PatternChecks", "BoxingChecks", "EndChecks", "LoopChecks")
        javac = ["javac", "--release", "21", "-proc:none", "-d", work, *annotations,
                 BASE / "Run.java", *(BASE / f"{name}.java" for name in drivers)]
        sp.run([*javac, *files], check=True)
        def check_examples():
            for driver in drivers:
                sp.run(["java", "-ea", "-cp", work, "sample." + driver], check=True)

        check_examples()
        sp.run(["java", "-ea", "-cp", work, "sample.Run", "before"], check=True)
        sp.run([*javac, *sorted(Path(work).glob("*.java"))], check=True)
        check_examples()
        assert sp.check_output(["java", "-ea", "-cp", work, "sample.Run"], text=True).strip() == "OK"
        print(f"{total} edits compiled and passed runtime assertions")
    return findings


def run_variants(work, release, sample, driver_name, programs):
    """Compile the original, every individual change and the combined edit in separate packages."""
    driver = (BASE / f"{driver_name}.java").read_text() if driver_name != sample else None
    checks = []
    for i, program in enumerate(programs):
        package = f"case{i}"
        checks.append(f"{package}.{driver_name}.main(args);")
        for name, body in ((sample, program), (driver_name, driver)):
            if body is not None:
                write(work / package / f"{name}.java", body.replace("package sample;", f"package {package};"))
    write(work / "Main.java", "class Main { public static void main(String[] args) throws Exception {" + "".join(checks) + "}}")
    sp.run(["javac", "-proc:none", "--release", str(release), "-d", work, *sorted(work.rglob("*.java"))], check=True)
    sp.run(["java", "-ea", "-cp", work, "Main"], check=True)


def compiled_edits(work, project, inspection, *, level=None, partial=False):
    source, jars, reference = inputs(argparse.Namespace(commons=project == "commons", spring_core=project == "spring-core",
                                                annotations=None))
    level = level or (21 if project == "commons" else 17)
    files = sorted(p.relative_to(source) for p in source.rglob("*.java"))
    options = {"release": level, "trusted": False, "watchFiles": False, "classpath": list(map(str, jars))}
    total = 0
    with Lsp(source, options, {"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        for path in files:
            src = source / path
            code = src.read_text()
            expected = [r[0] for r in reference["findings"].get(path.as_posix(), []) if r[3] == inspection]
            if expected:
                client.open(src.as_uri(), code)
                issues = [d for d in client.diagnostics(src.as_uri()) if d["code"] == inspection]
                assert sorted(d["range"]["start"]["line"] + 1 for d in issues) == sorted(expected), path
                changes, count = preferred(client, src, issues)
                assert partial or count == len(issues), path
                total += count
                code = apply_edits(code, changes)
                client.close(src.as_uri())
            write(work / "changed" / path, code)
    assert total, inspection

    def build(root, out):
        sp.run(["javac", "-g:none", "-proc:none", "--release", str(level), "-d", out, "-cp",
                os.pathsep.join(map(str, jars)) or str(out), *[root / f for f in files]], check=True)
        return {p.relative_to(out): p.read_bytes() for p in out.rglob("*.class")}

    old, new = build(source, work / "before"), build(work / "changed", work / "after")
    return total, old, new


def run_production(work, project, code, expected, driver, *, java_args=()):
    count, old, new = compiled_edits(work, project, code, level=21, partial=True)
    assert count == expected and old.keys() == new.keys()
    jars = inputs(argparse.Namespace(commons=project == "commons", spring_core=project == "spring-core",
                                    annotations=None))[1]
    src = work / "Replay.java"
    src.write_text(driver)
    for build in ("before", "after"):
        classes = work / build
        cp = os.pathsep.join(map(str, [classes, *jars]))
        sp.run(["javac", "-proc:none", "--release", "21", "-d", classes, "-cp", cp, src], check=True)
        sp.run(["java", *java_args, "-ea", "-cp", cp, "Replay"], check=True)
    print(f"{project} ran before and after {count} fixes across {len(old)} compiled classes")


def findings(data):
    return {(name, *r) for name, rows in data.items() for r in rows}


def verify(cases, expected, sample, strict):
    delta = (findings(expected.get("missing", {})), findings(expected.get("extra", {})))
    if sample:
        # Keep the IDE observations intact. The server follows two returns to
        # their callers and flags additional paths which can leak on normal exit.
        def leaks(rows):
            return {("Leaks", row, col, width, "AutoCloseableResource", "WARNING")
                    for row, col, width in rows}
        delta = (leaks([(27, 21, 5), (47, 30, 14)]),
                 leaks([(61, 23, 14), (73, 31, 14), (78, 31, 14), (90, 36, 14), (108, 27, 7)]))
        # javac -Xlint:serial rejects these as effective callbacks.
        for row, col, width in ((39, 28, 11), (42, 30, 11), (76, 23, 11)):
            delta[0].add(("Serialization", row, col, width, "MissingSerialAnnotation", "WARNING"))
        # Reboxing to Object/Integer, passing through a generic or varargs
        # parameter, and concatenation can remove a null check. Other sites
        # infer a different local type or leave an invalid statement.
        for row, col, width in ((21, 47, 8), (22, 51, 8), (44, 21, 8), (49, 63, 11),
                                (49, 80, 8), (51, 53, 8), (77, 22, 8), (81, 14, 8), (90, 65, 8)):
            delta[0].add(("Boxing", row, col, width, "UnnecessaryUnboxing", "WARNING"))
        # Collapsing the repeated receiver loses a call. A user-defined
        # getFirst() can do something different from get(0).
        for row, col in ((85, 38), (113, 69)):
            delta[0].add(("Ends", row, col, 3, "SequencedCollectionMethodCanBeUsed", "WARNING"))
        # sample.Run reproduces the NPE after modify() writes the field.
        delta[1].add(("Guards", 87, 21, 6, "DataFlowIssue", "WARNING"))
    if strict:
        delta = (set(), set())
    reference, actual = findings(expected["findings"]), findings(cases)
    assert sum(map(len, cases.values())) == len(actual), "Duplicate warnings"
    diff = (reference - actual, actual - reference)
    print(f"{len(reference & actual)} matches, {len(diff[0])} reference only, {len(diff[1])} extra")
    assert diff == delta, {"reference only": sorted(diff[0]), "extra": sorted(diff[1])}


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--idea", type=Path, help="IntelliJ IDEA Community installation")
    cli.add_argument("--work", type=Path, help="new directory for retained IDE reports")
    project = cli.add_mutually_exclusive_group()
    project.add_argument("--commons", action="store_true", help="check the pinned Commons Lang production sources")
    project.add_argument("--spring-core", action="store_true", help="check the pinned Spring Core sources and dependencies")
    cli.add_argument("--annotations", nargs="?", const="13.0", choices=["13.0", "23.0.0"],
                     help="include JetBrains annotations with --commons")
    cli.add_argument("--strict", action="store_true", help="fail on any difference from IntelliJ")
    cli.add_argument("--identical", choices=sorted(INSPECTIONS), help="compile a single inspection's production fixes and compare class bytes")
    args = cli.parse_args()
    if args.identical:
        if not (args.commons or args.spring_core) or args.annotations or args.idea:
            cli.error("--identical requires a production project without --idea or --annotations")
        with tempfile.TemporaryDirectory() as tmp:
            total, old, new = compiled_edits(Path(tmp), "commons" if args.commons else "spring-core", args.identical)
            assert old == new, [p for p in old.keys() | new.keys() if old.get(p) != new.get(p)]
            print(f"{total} fixes, {len(old)} identical class files")
        raise SystemExit
    if args.annotations and not args.commons:
        cli.error("--annotations requires --commons")
    source, cp, expected = inputs(args)
    with tempfile.TemporaryDirectory() as tmp:
        if args.work:
            args.work.mkdir()
        if args.idea:
            cases = inspect(args.idea.resolve(), (args.work or Path(tmp)).resolve(), source, cp)
        else:
            cases = compare(source, cp, 115 if args.spring_core else 298 if args.annotations else 271)
    verify(cases, expected, source == SAMPLE, args.strict or bool(args.idea))
