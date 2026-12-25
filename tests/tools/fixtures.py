"""Opt-in Maven fixtures. All compiler and Spark artifacts live under target."""
from pathlib import Path
import argparse
import os
import subprocess as sp

ROOT = Path(__file__).resolve().parents[2] / "target" / "matrix"
SPARK = [("3.5.6", "2.12"), ("3.5.6", "2.13"), ("4.0.0", "2.13")]
KOTLIN = ["2.0.21", "2.1.21", "2.2.21", "2.3.21", "2.4.0"]
SCALA = ["2.12.20", "2.13.18", "3.3.6", "3.7.3"]
PLUGIN = "org.apache.maven.plugins:maven-dependency-plugin:3.7.0:"


def get_cp(label):
    return (ROOT / label / "classpath").read_text().strip()


def mvn(project, *args):
    with (project / "maven.log").open("a") as log:
        rc = sp.call(["mvn", "-B", "--no-transfer-progress", "-C", f"-Dmaven.repo.local={ROOT / 'repo'}", *args],
                     cwd=project, stdout=log, stderr=sp.STDOUT)
    if rc:
        raise RuntimeError(f"Maven failed. See {project / 'maven.log'}")


def prepare(label, *dependencies):
    folder = ROOT / label
    folder.mkdir(exist_ok=True, parents=True)
    deps = "".join(f"<dependency><groupId>{g}</groupId><artifactId>{a}</artifactId><version>{v}</version></dependency>"
                   for g, a, v in dependencies)
    (folder / "pom.xml").write_text(f"""<project><modelVersion>4.0.0</modelVersion>
<groupId>fixture</groupId><artifactId>{label}</artifactId><version>1</version>
<dependencies>{deps}</dependencies></project>
""")
    mvn(folder, PLUGIN + "build-classpath", "-Dmdep.outputFile=classpath")
    files = get_cp(label).split(os.pathsep)
    assert files and all(Path(f).is_file() for f in files)
    print(label, len(files), "artifacts", flush=True)
    return folder


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("suites", nargs="*", default=["spark", "scala", "kotlin", "lombok", "spring", "annotations"])
    opts = cli.parse_args()
    if "spark" in opts.suites:
        for version, binary in SPARK:
            module = f"spark-sql_{binary}"
            project = prepare(f"spark-{version}-{binary}", ("org.apache.spark", module, version))
            for jar in get_cp(project.name).split(os.pathsep):
                if Path(jar).name.startswith(("spark-sql_", "spark-sql-api_")):
                    mvn(project, PLUGIN + "get", "-Dtransitive=false",
                        f"-Dartifact=org.apache.spark:{Path(jar).parent.parent.name}:{version}:jar:sources")
    if "scala" in opts.suites:
        for version in SCALA:
            artifact = "scala3-compiler_3" if version.startswith("3") else "scala-compiler"
            prepare("scala-" + version, ("org.scala-lang", artifact, version))
    if "kotlin" in opts.suites:
        for version in KOTLIN:
            group = "org.jetbrains.kotlin"
            prepare("kotlin-" + version, (group, "kotlin-compiler-embeddable", version),
                    (group, "kotlin-stdlib", version))
    if "sources" in opts.suites:
        for kind, version, group, library in [
            ("scala", SCALA[1], "org.scala-lang", "scala-library"),
            ("kotlin", KOTLIN[-1], "org.jetbrains.kotlin", "kotlin-stdlib")
        ]:
            mvn(ROOT / (kind + "-" + version), PLUGIN + "get", "-Dtransitive=false",
                f"-Dartifact={group}:{library}:{version}:jar:sources")
    if "annotations" in opts.suites:
        for version in ("13.0", "23.0.0"):
            prepare("annotations-" + version, ("org.jetbrains", "annotations", version))
    if "lombok" in opts.suites:
        prepare("lombok", ("org.projectlombok", "lombok", "1.18.48"))
    if "spring" in opts.suites:
        prepare("spring", ("org.springframework", "spring-context", "6.2.3"),
                ("jakarta.inject", "jakarta.inject-api", "2.0.1"),
                ("jakarta.annotation", "jakarta.annotation-api", "2.1.1"))
