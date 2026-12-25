"""Compare public JVM descriptors with javac for every selected Java release."""
from pathlib import Path
from subprocess import check_output, run
import argparse
import json
import os
import tempfile

TYPES = """
java.lang.Object java.lang.String java.lang.Math java.lang.Integer java.lang.Class
java.lang.Thread java.lang.Record java.lang.Runnable java.lang.AutoCloseable java.lang.StringBuilder
java.util.Optional java.util.List java.util.Map java.util.Map$Entry java.util.SequencedCollection
java.util.ArrayList java.util.HashMap java.util.Arrays java.util.stream.Stream java.util.stream.IntStream
java.util.stream.Collectors java.util.concurrent.Future java.time.Duration java.math.BigDecimal
java.nio.file.Files java.net.http.HttpClient java.lang.foreign.MemorySegment java.lang.ScopedValue
""".split()


def compare(home, releases, server):
    with tempfile.TemporaryDirectory() as work:
        run([home / "bin/javac", "-cp", home / "lib/tools.jar", "-d", work, "tests/compiler/Platform.java"], check=True)
        args = [home / "bin/java", "-cp", os.pathsep.join([work, str(home / "lib/tools.jar")]),
                "Platform", ",".join(releases), *TYPES]
        expected = {}
        for line in check_output(args, text=True).splitlines():
            release, name, *members = line.split("\t")
            expected.setdefault((release, name), set()).update(members)
        failed = 0
        for release in releases:
            args = [server, "--inspect", work, "--jdk", home]
            if release != "native":
                args.extend(["--release", release])
            for name in TYPES:
                args.extend(["--class", name])
            result = json.loads(check_output(args))
            bad = total = 0
            for name, members in result["methods"].items():
                oracle = expected.get((release, name))
                if (oracle is None) != (members is None):
                    print(name, "class availability differs", bool(members), bool(oracle))
                    bad += 1
                elif oracle is not None:
                    found = {m["name"] + "(" + ",".join(m["args"]) + "):" + m["returnType"] for m in members}
                    total += len(oracle)
                    if found != oracle:
                        print(name, "missing", sorted(oracle - found)[:3], "extra", sorted(found - oracle)[:3])
                        bad += len(found ^ oracle)
            print(f'Java {result["release"]}, {total} public methods, {bad} differences')
            failed += bad
        return failed


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--home", type=Path, default=Path(os.environ.get("JAVA_HOME", "")))
    cli.add_argument("--releases", default="native", help="native, a single release or a range like 8-25")
    cli.add_argument("--server", default="target/release/java-lsp")
    opts = cli.parse_args()
    versions = [opts.releases]
    if "-" in opts.releases:
        first, last = map(int, opts.releases.split("-"))
        versions = list(map(str, range(first, last + 1)))
    raise SystemExit(bool(compare(opts.home.resolve(), versions, opts.server)))
