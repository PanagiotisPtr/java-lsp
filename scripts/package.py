"""Build versioned local release archives. Native by default, or pass Rust targets."""
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile


def output(*args):
    return sp.check_output(args, text=True).strip()


def checksum(name, data):
    return f"{hashlib.sha256(data).hexdigest()}  {name}\n".encode()


def notices(packages):
    texts = {}
    manifest = ["Third-party crates and source downloads\n"]
    for p in packages:
        if not p["source"]:
            continue
        name, version = p["name"], p["version"]
        url = f"https://crates.io/api/v1/crates/{name}/{version}/download"
        manifest.append(f"{name} {version}   {p['license']}   {url}")
        for path in sorted(Path(p["manifest_path"]).parent.iterdir()):
            if path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")) and path.is_file():
                texts.setdefault(path.read_text().strip(), []).append(name)
    for text, crates in texts.items():
        manifest.extend(["", ", ".join(crates), text])
    return ("\n".join(manifest) + "\n").encode()


def package(target, host):
    native = target == host
    env = os.environ.copy()
    if target.endswith("-linux-musl") and not native:
        suffix = target.replace("-", "_")
        arch = target.split("-")[0]
        if host.endswith("darwin") and "CFLAGS_" + suffix not in env:
            # Use Zig's musl headers when compiling the TLS provider with Clang.
            zig = Path(shutil.which("zig")).resolve()
            include = zig.parents[1] / "lib/zig/libc/include"
            if not include.is_dir():
                include = zig.parent / "lib/libc/include"
            paths = [arch + "-linux-musl", "generic-musl", arch + "-linux-any", "any-linux-any"]
            env["CFLAGS_" + suffix] = " ".join(f"-isystem {include / p}" for p in paths)
        local = host.startswith(arch + "-") and host.endswith("linux-gnu")
        env.setdefault("CC_" + suffix, "musl-gcc" if local else "clang")
        env.setdefault("AR_" + suffix, "ar" if host.endswith("linux-gnu") else "zig ar")
        env.setdefault("CARGO_TARGET_" + suffix.upper() + "_LINKER", "rust-lld")
    cargo = ["cargo", "build", "--release", "--locked"]
    sp.run(cargo if native else cargo + ["--target", target], check=True, env=env)
    meta = json.loads(output("cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", target))
    version = next(p["version"] for p in meta["packages"] if p["id"] == meta["resolve"]["root"])
    directory = Path(meta["target_directory"])
    binary = (directory if native else directory / target) / "release" / "java-lsp"
    dest = directory / "dist"
    dest.mkdir(exist_ok=True)
    name = f"java-lsp-{version}-{target}"
    with tempfile.TemporaryDirectory() as stage:
        exe = Path(stage) / "java-lsp"
        exe.write_bytes(binary.read_bytes())
        exe.chmod(0o755)
        if target.endswith("darwin"):
            sp.run(["codesign", "--force", "--sign", "-", "--timestamp=none", exe], check=True)
            sp.run(["codesign", "--verify", exe], check=True)
        if native:
            assert output(exe, "--version") == f"java-lsp {version}"
        files = {"java-lsp": exe.read_bytes(), "install.sh": Path("scripts/install.sh").read_bytes(),
                 "THIRD-PARTY.txt": notices(meta["packages"])}
        for path in [Path("README.md"), Path("ROADMAP.md"), Path("tests/README.md"),
                     *sorted(Path("docs").glob("*.md")), *sorted(Path("editors/neovim").rglob("*"))]:
            if path.is_file() and path.suffix in (".lua", ".md"):
                files[path.as_posix()] = path.read_bytes()
    files["SHA256SUMS"] = checksum("java-lsp", files["java-lsp"])
    archive = dest / (name + ".tar.gz")
    with archive.open("wb") as file, gzip.GzipFile(filename="", fileobj=file, mode="wb", mtime=0) as stream:
        with tarfile.open(fileobj=stream, mode="w") as tar:
            for filename, data in files.items():
                entry = tarfile.TarInfo(f"{name}/{filename}")
                entry.size = len(data)
                entry.mode = 0o755 if filename in ("java-lsp", "install.sh") else 0o644
                tar.addfile(entry, io.BytesIO(data))
    digest = checksum(archive.name, archive.read_bytes())
    (dest / (archive.name + ".sha256")).write_bytes(digest)
    print(digest.decode().strip())


if __name__ == "__main__":
    os.chdir(Path(__file__).resolve().parents[1])
    machine = next(line.split()[1] for line in output("rustc", "-vV").splitlines() if line.startswith("host:"))
    for triple in sys.argv[1:] or [machine]:
        package(triple, machine)
