"""Replay Kotlin/JVM standard-library references checked by the K2 front end."""
import argparse
from collections import defaultdict
from functools import lru_cache
from pathlib import Path
import re
import subprocess as sp
import tempfile

from corpus import project
from fixtures import ROOT, get_cp
from mixed_project import arguments, array_suffix, replay

WORK = ROOT/"kotlin-corpus"


def compiler(root):
    cp = get_cp("kotlin-2.4.0")
    command = ["java", "-Xmx4g", "-cp", cp, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
               "-no-reflect", "-no-stdlib"]
    with tempfile.TemporaryDirectory() as tmp:
        plugin = Path(tmp)/"plugin"
        service = plugin/"META-INF/services/org.jetbrains.kotlin.compiler.plugin.CompilerPluginRegistrar"
        service.parent.mkdir(parents=True)
        service.write_text("oracle.KotlinBindings\n")
        sp.run([*command, "-classpath", cp, "-d", plugin, "tests/compiler/KotlinBindings.kt"], check=True)
        jar = Path(tmp)/"compiler-probe.jar"
        sp.run(["jar", "cf", jar, "-C", plugin, "."], check=True)
        files = sorted(str(f) for f in root.rglob("*") if f.suffix in (".kt", ".java"))
        common = ",".join(p for p in files if "/commonMain/" in p)
        # Rebuild the library itself. Including its distribution JAR here
        # would introduce competing expect/actual and built-in declarations.
        output = sp.check_output([
            *command, f"-Xplugin={jar}", "-module-name", "kotlin-stdlib", "-jvm-target", "1.8",
            "-Xmulti-platform", "-Xstdlib-compilation", "-Xallow-kotlin-package", "-Xexpect-actual-classes",
            "-XXLanguage:+UnnamedLocalVariables", "-Xreturn-value-checker=full", f"-Xcommon-sources={common}",
            "-opt-in=kotlin.contracts.ExperimentalContracts", "-opt-in=kotlin.ExperimentalMultiplatform",
            "-nowarn", "-d", Path(tmp)/"compiled", *files], text=True)
        assert len(output.splitlines()) > 40000
        (WORK/"oracle.tsv").write_text(output)


# Compare the JVM type arguments, primitive specializations and nullability.
# Mapped collection interfaces share one JVM class, regardless of mutability.
NAMES = {"kotlin.Any":"java.lang.Object", "kotlin.Unit":"void", "kotlin.Comparator":"java.util.Comparator",
         "kotlin.text.StringBuilder":"java.lang.StringBuilder", "kotlin.text.Appendable":"java.lang.Appendable",
         "kotlin.Annotation":"java.lang.annotation.Annotation"}
for name in "Int Long Short Double Byte Boolean Char Float".split():
    wrapper = "java.lang." + {"Char":"Character", "Int":"Integer"}.get(name, name)
    NAMES[wrapper] = NAMES["kotlin."+name] = name.lower()
    NAMES["kotlin."+name+"Array"] = name.lower()+"[]"
for name in ("CharSequence String Number Enum Comparable Throwable ClassCastException Error AssertionError Exception "
             "IllegalArgumentException IllegalStateException RuntimeException UnsupportedOperationException "
             "IndexOutOfBoundsException NullPointerException ArithmeticException NumberFormatException").split():
    NAMES["kotlin."+name] = "java.lang."+name
for name in "List Map Collection Iterator ListIterator Set Iterable".split():
    for prefix in ("", "Mutable"):
        NAMES["kotlin.collections."+prefix+name] = ("java.lang." if name == "Iterable" else "java.util.")+name
for name in "List Set HashMap LinkedHashMap LinkedHashSet HashSet ArrayList Map.Entry RandomAccess".split():
    NAMES["kotlin.collections."+name] = "java.util."+name
NAMES["kotlin.collections.MutableMap.MutableEntry"] = "java.util.Map.Entry"
for name in "NoSuchElementException ConcurrentModificationException".split():
    NAMES["kotlin."+name] = "java.util."+name


@lru_cache(maxsize=16384)
def normalized(ty):
    if not ty: return ty
    ty = ty.replace("$", ".").replace("? extends ", "").replace("? super ", "").replace(" ", "")
    ty = re.sub(r"\b(?:kotlin.Function|kotlin.coroutines.SuspendFunction)(\d+)", r"kotlin.jvm.functions.Function\1",ty)
    ty = re.sub(r"[\w.]+", lambda m: NAMES.get(m[0],m[0]), ty)
    return array_suffix(ty, "kotlin.Array").replace("*", "?")


def run(opts):
    root, options = project("kotlin",False)
    WORK.mkdir(exist_ok=True)
    if opts.build:
        compiler(root)
    files = defaultdict(dict)
    for line in (WORK/"oracle.tsv").read_text().splitlines():
        file, tag, offset, owner, word, result, target, expanded = line.split("\t")
        if opts.expanded:
            result = expanded
        path = Path(file)
        rows = files[path]
        # An implicit iterator() call can share a span with the explicit
        # loop input. The declaration under the caret is the local variable.
        if offset not in rows or tag == "local":
            rows[offset] = [tag, offset, owner, word, result, target]
    for path in root.rglob("*.kt"):
        files.setdefault(path, {})
    if opts.check_navigation and not opts.file:
        assert len(files) == 380
        assert sum(len(items) for items in files.values()) == 47068
        assert sum(row[-1] != "-" for items in files.values() for row in items.values()) == 40245
    return replay("kotlin", opts, root, options, WORK, {p:f.values() for p,f in files.items()}, normalized)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    arguments(cli)
    cli.add_argument("--expanded", action="store_true", help="Compare against compiler-expanded type aliases")
    opts = cli.parse_args()
    fails = run(opts)
    raise SystemExit(opts.check and fails > 0)
