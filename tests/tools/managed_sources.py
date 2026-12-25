"""Verify managed source lookups using generated artifacts without embedded Maven metadata."""
import functools
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import tempfile
import threading
from urllib.parse import unquote, urlparse
import zipfile

from discovery import write, model, imported, library
from fixtures import ROOT
from lsp import Lsp, at

GAV = "<groupId>dev.fixture</groupId><artifactId>widgets</artifactId><version>1.0</version>"
MODULE = "dev.fixture:widgets:1.0"


def publish(repo):
    stage = repo / "dev/fixture/widgets/1.0"
    write(stage / "widgets-1.0.pom", f"<project><modelVersion>4.0.0</modelVersion>{GAV}</project>")
    sources = {}
    for name, classifier, src in [("Tool", "", "sources"), ("Probe", "-tests", "test-sources")]:
        member = "public static int value(int input) {return input;}"
        library(stage / f"widgets-1.0{classifier}.jar", name, member)
        sources[name] = f"package dep;\n// source for {name} via build\npublic class {name} {{\n    {member}\n}}\n"
        with zipfile.ZipFile(stage / f"widgets-1.0-{src}.jar", "w") as archive:
            archive.writestr(f"dep/{name}.java", sources[name])
    return sources


def maven(root, repo):
    # Use only the local plugin mirror prepared by maven_builds.py.
    write(root.parent / "isolated.xml", f"""<settings>
        <mirrors><mirror><id>local-fixtures</id><mirrorOf>external:*</mirrorOf>
            <url>{(ROOT / "repo").as_uri()}</url></mirror></mirrors></settings>""")
    # Keep the repository outside all standard directory layouts.
    write(root / "mvnw", """#!/bin/sh
echo call >> ../calls
exec mvn -s ../isolated.xml "-Dmaven.repo.local=$PWD/../artifacts" "$@"
""")
    write(root / "pom.xml", """<project><modelVersion>4.0.0</modelVersion>
       <groupId>app</groupId><artifactId>parent</artifactId><version>1</version><packaging>pom</packaging>
       <modules><module>sub</module></modules></project>""")
    write(root / "sub/pom.xml", f"""<project><modelVersion>4.0.0</modelVersion>
       <groupId>app</groupId><artifactId>demo</artifactId><version>1</version>
       <repositories><repository><id>company-only</id><url>{repo.as_uri()}</url></repository></repositories>
       <dependencies><dependency>{GAV}</dependency>
       <dependency>{GAV}<type>test-jar</type><scope>test</scope></dependency></dependencies></project>""")


def gradle(root, url):
    write(root / "settings.gradle", "rootProject.name='shop'\ninclude 'sub'\n")
    write(root / "gradle.properties", "org.gradle.daemon=false\n")
    write(root / "sub/build.gradle", f"""plugins {{ id 'java' }}
repositories {{ maven {{ url = uri('{url}'); allowInsecureProtocol = true }} }}
dependencies {{
    implementation '{MODULE}'
    testImplementation '{MODULE}:tests'
}}
""")


def verify(root, sources, offline=False):
    app = write(root / "sub/src/main/java/app/Use.java", "package app; class Use { int v = dep.Tool.value(1); }")
    test = write(root / "sub/src/test/java/app/Check.java", "package app; class Check { int v = dep.Probe.value(2); }")
    for first in True, False:
        options = {"trusted": first, "offline": offline or not first, "watchFiles": False}
        with Lsp(root=root, cache=root.parent / "cache", options=options) as client:
            if first:
                imported(client, "Imported 2 ")
            else:
                assert "2 cached" in client.ready()["message"]
            assert not model(client, app, "dep.Probe")["origin"]
            for path, name in [(app, "Tool"), (test, "Probe")]:
                m = model(client, path, "dep." + name)
                assert m["coordinates"] == MODULE and not m["incomplete"], m
                pos = at(path.as_uri(), path.read_text(), "value")
                loc = client.call("textDocument/definition", pos)
                if isinstance(loc, list):
                    loc, = loc
                dest = Path(unquote(urlparse(loc["uri"]).path))
                assert dest.read_text() == sources[name] and not dest.stat().st_mode & 0o222, dest
                assert loc["range"]["start"] == at("", sources[name], "value")["position"], loc
    print(f"{root.name} production and test sources passed on first jump and offline restart")


def run(base):
    repo = base / "company"
    sources = publish(repo)
    os.environ["GRADLE_USER_HOME"] = str(base / "gradle-home")
    maven(base / "maven", repo)
    verify(base / "maven", sources)
    assert (base / "calls").read_text().count("call") == 4  # Two import steps and two source requests.
    gradle(base / "files", repo.as_uri())
    verify(base / "files", sources, offline=True)

    requests = []

    class Mirror(SimpleHTTPRequestHandler):
        def log_message(self, *_):
            requests.append(self.path)

    with ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Mirror, directory=str(repo))) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            gradle(base / "loopback", f"http://127.0.0.1:{server.server_port}")
            verify(base / "loopback", sources)
        finally:
            server.shutdown()
    requested = sorted(Path(p).name for p in requests if p.endswith("-sources.jar"))
    assert requested == ["widgets-1.0-sources.jar", "widgets-1.0-test-sources.jar"], requested


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        run(Path(work).resolve())
