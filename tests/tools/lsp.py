"""A small framed stdio client shared by the differential and performance tests."""
import json
import os
import subprocess
import sys
import time
from pathlib import Path


def position(code, offset):
    prefix = code[:offset]
    return {"line": prefix.count("\n"),
            "character": len(prefix.rsplit("\n", 1)[-1].encode("utf-16-le")) // 2}


def at(uri, code, offset):
    if isinstance(offset, str):
        offset = code.index(offset)
    return {"textDocument": {"uri": uri}, "position": position(code, offset)}


class Lsp:
    def __init__(self, root=None, options=None, caps=None, cache=None, server=None):
        env = os.environ.copy()
        if cache:
            env["XDG_CACHE_HOME"] = str(cache)
        self.start = time.perf_counter()
        self.process = subprocess.Popen([server or os.environ.get("JAVA_LSP", "target/release/java-lsp")],
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
        self.notes = []
        self.pending = {}
        self.seq = 0
        self.caps = self.call("initialize", {
            "rootUri": Path(root).resolve().as_uri() if root else None,
            "capabilities": caps or {}, "initializationOptions": options or {}})["capabilities"]
        self.send("initialized", {})

    def write(self, data):
        raw = json.dumps(data).encode()
        self.process.stdin.write(f"Content-Length: {len(raw)}\r\n\r\n".encode() + raw)
        self.process.stdin.flush()

    def send(self, method, params, request=False):
        data = {"jsonrpc": "2.0", "method": method, "params": params}
        if request:
            self.seq += 1
            data["id"] = self.seq
        self.write(data)
        return self.seq

    def read(self):
        size = None
        while True:
            line = self.process.stdout.readline()
            if not line:
                raise RuntimeError("Server exited")
            if line == b"\r\n":
                break
            if line.lower().startswith(b"content-length:"):
                size = int(line.partition(b":")[2])
        data = json.loads(self.process.stdout.read(size))
        if "id" not in data:
            self.notes.append(data)
        elif "method" in data:
            self.write({"jsonrpc": "2.0", "id": data["id"], "result": None})
        else:
            self.pending[data["id"]] = data
        return data

    def result(self, seq, errors=False):
        while seq not in self.pending:
            self.read()
        answer = self.pending.pop(seq)
        if errors:
            return answer
        assert "error" not in answer, answer
        return answer["result"]

    def call(self, method, params):
        return self.result(self.send(method, params, True))

    def wait(self, method, predicate):
        while True:
            for i, data in enumerate(self.notes):
                if data["method"] == method and predicate(data["params"]):
                    return self.notes.pop(i)["params"]
            self.read()

    def ready(self):
        return self.wait("window/logMessage", lambda p: p["message"].startswith("Indexed "))

    def open(self, uri, text, version=1):
        self.send("textDocument/didOpen", {"textDocument": {"uri": uri, "version": version, "text": text}})

    def change(self, uri, text, version):
        self.send("textDocument/didChange", {"textDocument": {"uri": uri, "version": version},
                  "contentChanges": [{"text": text}] if isinstance(text, str) else text})

    def close(self, uri):
        self.send("textDocument/didClose", {"textDocument": {"uri": uri}})

    def diagnostics(self, uri):
        return self.call("textDocument/diagnostic", {"textDocument": {"uri": uri}})["items"]

    def __enter__(self):
        return self

    def __exit__(self, exc, *_):
        try:
            if exc is None:
                self.call("shutdown", None)
                self.send("exit", None)
                _, status, usage = os.wait4(self.process.pid, 0)
                self.process.returncode = os.waitstatus_to_exitcode(status)
                assert not self.process.returncode
                self.peak_mb = usage.ru_maxrss / (1024**2 if sys.platform == "darwin" else 1024)
        finally:
            if self.process.poll() is None:
                self.process.kill()
                self.process.wait()
            self.process.stdin.close()
            self.process.stdout.close()


def index_at(text, p):
    lines = text.splitlines(keepends=True)
    if p["line"] == len(lines) and p["character"] == 0:
        return len(text)
    line = lines[p["line"]].rstrip("\r\n")
    offset = p["character"] * 2
    utf16 = line.encode("utf-16-le")
    assert offset <= len(utf16), p
    return sum(map(len, lines[:p["line"]])) + len(utf16[:offset].decode("utf-16-le"))


def apply_edits(text, edits):
    items = sorted((index_at(text, e["range"]["start"]), index_at(text, e["range"]["end"]),
                    e["newText"]) for e in edits)
    end = len(text)
    for start, stop, replacement in reversed(items):
        assert start <= stop <= end, edits
        text = text[:start] + replacement + text[stop:]
        end = start
    return text


TRANSACTIONAL = {"workspace": {"workspaceEdit": {
    "documentChanges": True, "resourceOperations": ["rename"], "failureHandling": "transactional"}}}


class Buffers:
    """An atomic client for unsaved buffers. Validate versions before notifying the server."""
    def __init__(self, client, sources):
        self.client = client
        self.docs = dict(sources)
        self.versions = {uri: 1 for uri in self.docs}
        for uri, code in self.docs.items():
            client.open(uri, code)

    def apply(self, workspace_edit):
        next_docs = self.docs.copy()
        for change in workspace_edit["documentChanges"]:
            if change.get("kind") == "create":
                assert change["options"] == {"overwrite":False,"ignoreIfExists":False}
                assert change["uri"] not in next_docs
                next_docs[change["uri"]] = ""
            elif change.get("kind") == "rename":
                assert change["newUri"] not in next_docs
                next_docs[change["newUri"]] = next_docs.pop(change["oldUri"])
            else:
                uri = change["textDocument"]["uri"]
                assert change["textDocument"]["version"] == self.versions.get(uri)
                next_docs[uri] = apply_edits(next_docs[uri], change["edits"])
        for uri in self.docs.keys() - next_docs.keys():
            self.client.close(uri)
            self.versions.pop(uri)
        for uri, code in next_docs.items():
            if uri not in self.docs:
                self.versions[uri] = 1
                self.client.open(uri, code)
            elif code != self.docs[uri]:
                self.versions[uri] += 1
                self.client.change(uri, code, self.versions[uri])
        self.docs = next_docs

    def refactor(self, method, uri, needle, **params):
        args = at(uri, self.docs[uri], needle)
        self.apply(self.client.call(method, {**args, **params}))

