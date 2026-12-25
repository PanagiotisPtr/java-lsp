"""Time Java completions after unsaved keystrokes, including large library receivers."""
import argparse
import json
import os
from collections import defaultdict
from time import perf_counter as clock
from pathlib import Path

from bench import measure, process_tree
from fixtures import get_cp
from lsp import Lsp, at, position


SOURCE = """package demo;
import java.util.*;
import org.apache.spark.sql.*;
class Job<T extends Comparable<T> & CharSequence> {
    Object use(SparkSession spark, Dataset<Row> data, T key, String text,
               List<String> words, String[] names, Optional<Long> number) {
        return %s;
    }
}
"""

# Type through multiple prefixes and switch receivers without closing the file.
CASES = [
    ("text", "substring", "format"),
    ("spark", "sqlContext", "builder"),
    ("data", "selectExpr", "builder"),
    ("functions", "upper", "getClass"),
    ("words", "listIterator", "of"),
    ("java.util.Collections", "emptyList", "toString"),
    ("number", "orElseThrow", "empty"),
    ("key", "compareTo", "toList"),
    ("names", "toList", "finalize"),
    ("words.stream().filter(String::isEmpty)", "findFirst", "of"),
]


def replay(label, count):
    uri = "file:///demo/Job.java"
    start = SOURCE.index("%s")
    samples, repeats = defaultdict(list), defaultdict(list)
    memory = []
    code = SOURCE % "null"
    opts = {"release": 21, "trusted": False, "classpath": get_cp(label).split(os.pathsep)}
    with Lsp(options=opts, caps={"textDocument": {"diagnostic": {}}}) as client:
        client.ready()
        client.open(uri, code)
        for i in range(count):
            receiver, name, wrong = CASES[i // 5 % len(CASES)]
            expr = receiver + "." + name[:1+i%5]
            old = code[start:code.index(";", start)]
            at_key = start + len(os.path.commonprefix([expr, old]))
            change = {"range": {"start": position(code, at_key), "end": position(code, start + len(old))},
                      "text": expr[at_key-start:]}
            code = SOURCE % expr
            params = at(uri, code, start + len(expr))
            then = clock()
            client.send("textDocument/didChange", {"textDocument": {"uri": uri, "version": i+2},
                                                   "contentChanges": [change]})
            items = client.call("textDocument/completion", params)["items"]
            samples[receiver].append((clock() - then) * 1000)
            labels = [r["label"] for r in items]
            assert name in labels and wrong not in labels, (expr, labels)
            then = clock()
            again = client.call("textDocument/completion", params)["items"]
            repeats[receiver].append((clock() - then) * 1000)
            assert items == again
            if (i+1) % (len(CASES)*5) == 0:
                memory.append(process_tree(client.process.pid)[0])

    def stats(values):
        return {"all": measure([ms for batch in values.values() for ms in batch]),
                **{name: measure(ms) for name, ms in values.items()}}
    return {"classpath": label, "edits": stats(samples), "repeated": stats(repeats),
            "rssMiB": memory, "wait4MaxMiB": client.peak_mb}


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--samples", type=int, default=1000)
    cli.add_argument("--label", default="spark-4.0.0-2.13")
    cli.add_argument("--output", type=Path)
    args = cli.parse_args()
    result = replay(args.label, args.samples)
    print(json.dumps(result, indent=2))
    if args.output:
        args.output.write_text(json.dumps(result, indent=2) + "\n")
    for mode in ("edits", "repeated"):
        assert all(r["p95"] < 50 for r in result[mode].values()), mode
    assert result["wait4MaxMiB"] < 2048

