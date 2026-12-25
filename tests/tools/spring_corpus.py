"""Replay Java calls in pinned Spring modules without executing checkout code.

This test fixture uses the release's version constraints and published modules.
It is intentionally separate from the server's evaluated Gradle import tests.
"""
import argparse
import os
from pathlib import Path
import re
import subprocess as sp
from zipfile import ZipFile

from corpus import project
from fixtures import ROOT, PLUGIN, mvn
from project_bindings import compile_project, replay

BASE = ROOT / "spring-modules"


def dep(key, version="", scope=""):
    group, name = key.split(":")
    if version:
        version = f"<version>{version}</version>"
    return f"<dependency><groupId>{group}</groupId><artifactId>{name}</artifactId>{version}{scope}</dependency>\n"


def prepare(repo, name, folder):
    fixture = (repo / name / (name + ".gradle")).read_text()
    platform = (repo/"framework-platform/framework-platform.gradle").read_text()
    props = dict(line.split("=", 1) for line in (repo/"gradle.properties").read_text().splitlines() if "=" in line)
    version = props["version"]
    assert version == "6.2.3" and props["kotlinVersion"] == "1.9.25"
    keys = r"([\w.-]+:[\w.-]+):([\w.-]+)"
    boms = [dep(k,v,"<type>pom</type><scope>import</scope>") for k,v in
            re.findall(r'api\(platform\("' + keys + r'"', platform)]
    versions = dict(re.findall(r'api\("' + keys + r'"', platform))
    versions["org.reactivestreams:reactive-streams"] = "1.0.4"
    scope = r'^\s*(?:api|optional|compileOnly|implementation)\('
    modules = set(re.findall(scope + r'project\(":(spring-[\w-]+)"', fixture, re.M))
    if name in {"spring-core", "spring-aspects"}:
        modules.add(name)  # Include only binary inputs without Java source.
    deps = [dep("org.springframework:" + mod,version) for mod in sorted(modules)]
    external = set(re.findall(scope + r'"([\w.-]+:[\w.-]+)"', fixture, re.M))
    external.add("com.google.code.findbugs:jsr305")
    for key in sorted(external):
        v = props["kotlinVersion"] if key.startswith("org.jetbrains.kotlin:") else versions.get(key, "")
        if key.startswith("org.jetbrains.kotlinx:kotlinx-serialization-") or key.endswith(":kotlinx-coroutines-core"):
            key += "-jvm"
        deps.append(dep(key,v))
    repositories = ""
    if "io.projectreactor.netty:reactor-netty5-http" in external:
        repositories = """<repositories>
<repository><id>central</id><url>https://repo.maven.apache.org/maven2</url></repository>
<repository><id>spring-milestone</id><url>https://repo.spring.io/milestone</url></repository>
</repositories>"""
    folder.mkdir(exist_ok=True, parents=True)
    (folder/"pom.xml").write_text(f"""<project><modelVersion>4.0.0</modelVersion>
<groupId>fixture</groupId><artifactId>{name}-replay</artifactId><version>1</version>
{repositories}
<dependencyManagement><dependencies>{''.join(boms)}</dependencies></dependencyManagement>
<dependencies>{''.join(deps)}</dependencies></project>
""")
    mvn(folder, PLUGIN + "build-classpath", "-Dmdep.outputFile=resolved")
    paths = []
    for path in (folder/"resolved").read_text().strip().split(os.pathsep):
        if Path(path).name == f"{name}-{version}.jar":
            if name not in {"spring-core", "spring-aspects"}:
                continue
            aspects = {p.stem for p in (repo/name/"src/main").rglob("*.aj")}
            relocated = folder/"binary-inputs.jar"
            with ZipFile(path) as src, ZipFile(relocated, "w") as dst:
                for p in src.namelist():
                    if (p.startswith(("org/springframework/javapoet/", "org/springframework/objenesis/"))
                        or Path(p).stem.split("$")[0] in aspects):
                        dst.writestr(p, src.read(p))
            path = str(relocated)
        paths.append(path)
    (folder/"classpath").write_text(os.pathsep.join(paths))


def suite(options):
    repo, _ = project("spring-framework", options.build)
    modules = {p.parents[2].name: p for p in sorted(repo.glob("spring-*/src/main/java"))
               if next(p.rglob("*.java"), None)}
    failures = []
    for key in options.modules or modules:
        name = key if key.startswith("spring-") else "spring-" + key
        print(name, flush=True)
        root = modules[name]
        folder = BASE/name
        reference = folder/("symbols" if options.symbols else "oracle")
        try:
            if options.build:
                prepare(repo, name, folder)
            cp = (folder/"classpath").read_text()
            if options.build or options.compile:
                reference.unlink(missing_ok=True)
                reference.write_text(compile_project(options.home, root, 17, cp, options.symbols))
        except (RuntimeError, sp.CalledProcessError) as e:
            print("Compiler fixture failed", str(e)[:160], flush=True)
            failures.append(name)
            continue
        if options.prepare_only: continue
        options.output = folder/("symbols.json" if options.symbols else "report.json")
        if replay(options.home, root, 17, cp, reference.read_text(), options):
            failures.append(name)
    if failures:
        print("Review required", ", ".join(failures))
    return bool(failures)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("modules", nargs="*")
    cli.add_argument("--home", type=Path, default=Path(os.environ["JAVA_HOME"]))
    cli.add_argument("--build", action="store_true", help="Download fixtures and run javac")
    cli.add_argument("--compile", action="store_true", help="Rerun javac with local JARs")
    cli.add_argument("--symbols", action="store_true")
    cli.add_argument("--prepare-only", action="store_true")
    cli.add_argument("--show", type=int, default=0)
    cli.set_defaults(discover=False)
    raise SystemExit(suite(cli.parse_args()))

