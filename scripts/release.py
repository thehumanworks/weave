#!/usr/bin/env python3
"""Build local bundles from a Git worktree with Python 3.12+ and Cargo.

Run scripts/release.py NOTICES after configuring Cargo for TARGETS below
(including C cross-compilers for bundled SQLite). Remap home paths with
--remap-path-prefix in target rustflags. NOTICES contains rust-VERSION/,
musl-COPYRIGHT.txt and NAME-VERSION/ for crates missing license files
(block2, dispatch2, objc2, objc2-encode). These can be copied from the
third-party/ trees of prior bundles when their versions still match.
"""
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
TARGETS = {
    "macos-arm64": "aarch64-apple-darwin",
    "linux-arm64": "aarch64-unknown-linux-musl",
    "linux-x86_64": "x86_64-unknown-linux-musl",
}
# Include the guide even before it is staged. Never collect arbitrary untracked files.
GUIDE = ["docs/index.html", "docs/guide.css", "docs/guide.js", "docs/editor.md"]


def snapshot(folder):
    names = subprocess.check_output(["git", "ls-files", "-z", "--",
        ".gitignore", "Cargo.toml", "Cargo.lock", "flake.nix", "flake.lock",
        "README.md", "benchmarks", "docs", "examples", "formal", "schema",
        "scripts", "src", "tests"], cwd=ROOT).decode().rstrip("\0").split("\0")
    files = set(names + GUIDE + ["scripts/release.py"])
    for doc in GUIDE:
        images = re.findall(r"images/[\w.-]+\.(?:png|webp|jpg|svg)", (ROOT / doc).read_text())
        files.update(f"docs/{image}" for image in images)
    for name in sorted(files):
        path = ROOT / name
        if path.resolve() != path or not path.is_file():
            raise ValueError(f"Expected regular source file: {name}")
        (folder / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(path, folder / name)


def notices(source, target, extra, dest):
    def cargo(*args):
        return subprocess.check_output(["cargo", *args, "--locked"], cwd=source, text=True)

    packages = json.loads(cargo("metadata", "--format-version=1", "--filter-platform", target))
    tree = cargo("tree", "--target", target, "--prefix", "none", "-e", "normal,build")
    keys = {tuple(line.split()[:2]) for line in tree.splitlines()}
    rust = subprocess.check_output(["rustc", "--version"], text=True).split()[1]
    shutil.copytree(extra / f"rust-{rust}", dest / f"rust-{rust}")
    about = [f"Target {target}", f"Rust standard library {rust}. See rust-{rust}/COPYRIGHT-library.html.",
             "SQLite is in the public domain. See https://sqlite.org/copyright.html."]
    if target.endswith("-musl"):
        shutil.copy(extra / "musl-COPYRIGHT.txt", dest)
        about.append("The statically linked musl notices are in musl-COPYRIGHT.txt.")
    entries = []
    for package in packages["packages"]:
        name, version = package["name"], package["version"]
        key = name, f"v{version}"
        if key not in keys:
            continue
        keys.remove(key)
        if name == "weave":
            about.insert(0, f"Dependency notices for Weave {version}")
            continue
        ident = f"{name}-{version}"
        entries.append(f"{ident}  {package['license']}  https://crates.io/crates/{name}/{version}")
        files = [p for p in Path(package["manifest_path"]).parent.iterdir()
                 if p.is_file() and re.match("licen[cs]e|copying|notice|copyright", p.name, re.I)]
        if files:
            (dest / ident).mkdir()
            for file in files:
                shutil.copy(file, dest / ident)
        else:
            shutil.copytree(extra / ident, dest / ident)
    if keys:
        raise ValueError(f"Missing notices for {keys}")
    (dest / "README.txt").write_text("\n".join(
        about + ["", "Cargo dependencies including build dependencies", ""] + sorted(entries)) + "\n")


def bundle(folder, path):
    def normalize(member):
        member.uid = member.gid = member.mtime = 0
        member.uname = member.gname = "root"
        member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
        return member

    with gzip.GzipFile(path, "wb", mtime=0) as stream:
        with tarfile.open(fileobj=stream, mode="w", format=tarfile.GNU_FORMAT) as archive:
            archive.add(folder, "weave", filter=normalize)
    extracted = path.parent.parent / path.stem
    with tarfile.open(path) as archive:
        archive.extractall(extracted, filter="data")
    root = extracted / "weave"
    for file in folder.rglob("*"):
        if file.is_file():
            copy = root / file.relative_to(folder)
            if copy.read_bytes() != file.read_bytes() or os.access(file, os.X_OK) != os.access(copy, os.X_OK):
                raise ValueError(f"{path.name}: mismatch for {copy}")
    print(f"Verified {path.name}", flush=True)
    return root


def smoke(root):
    def weave(*args):
        return subprocess.check_output(["./bin/weave", *args], cwd=root, timeout=30)
    for example in sorted((root / "examples").glob("*.json")):
        weave("validate", example)
    schedule, hook = json.loads(weave("triggers", "examples/triggers.json", "--json"))["triggers"]
    if len(schedule["next_utc"]) != 3 or hook["route"] != "/hooks/inbox":
        raise ValueError("Unexpected trigger preview")
    report = json.loads(weave("run", "examples/local.json", "--ephemeral", "--json"))
    result = json.loads(report["nodes"]["combine"]["output"])
    if not report["success"] or result != {"heading": "# STAGED CHANGES\n", "words": 2}:
        raise ValueError(report)
    if weave("run", "examples/repeat.json", "--ephemeral") != b"DRAFT\n" * 3:
        raise ValueError("Unexpected repeat output")
    print("Verified examples, local.json and repeat.json")
    subprocess.run(
        [sys.executable, "-B", "tests/mcp_stdio.py", "--weave", "bin/weave", "--smoke"],
        cwd=root, timeout=30, check=True,
    )
    subprocess.run(
        [sys.executable, "-B", "tests/trigger_start.py", "--weave", "bin/weave"],
        cwd=root, timeout=30, check=True,
    )


def release(work, extra):
    stage = work / "dist"
    stage.mkdir()
    snapshot(work / "snapshot")
    source = bundle(work / "snapshot", stage / "weave-source.tar.gz")
    build = ROOT / "target/bundles"
    args = ["--release", "--locked", "--target-dir", build]
    for target in TARGETS.values():
        args.extend(["--target", target])
    # Archive mtimes are fixed, so Cargo cannot detect changes by timestamp.
    # Rebuild Weave on each run, keeping the compiled dependencies.
    subprocess.run(["cargo", "clean", "-p", "weave", *args], cwd=source, check=True)
    subprocess.run(["cargo", "build", *args],
                   cwd=source, check=True, env={**os.environ, "CARGO_PROFILE_RELEASE_STRIP": "symbols"})
    host = subprocess.check_output(["rustc", "-vV"], text=True)
    for name, target in TARGETS.items():
        binary = build / target / "release/weave"
        data = binary.read_bytes()
        if any(value in data for value in [os.fsencode(Path.home()), b"WEAVE_TEST_DECISIONS_PORT",
                                           b"weave-test-key"]):
            raise ValueError(f"Private path or test transport in {binary}")
        folder = work / name
        shutil.copytree(source, folder)
        (folder / "bin").mkdir()
        shutil.copy(binary, folder / "bin/weave")
        notices(source, target, extra, folder / "third-party")
        root = bundle(folder, stage / f"weave-{name}.tar.gz")
        if f"host: {target}" in host:
            smoke(root)
        if name == "macos-arm64":
            shutil.copy(root / "bin/weave", stage / "weave")

    # Keep relative links intact, including the editor's engineering references.
    for name in ["docs", "examples", "schema", "benchmarks", "formal", "scripts", "src", "tests"]:
        shutil.copytree(source / name, stage / name)
    shutil.copy(source / "README.md", stage)
    index = stage / "docs/index.html"
    html = index.read_text()
    if sorted(re.findall('data-archive="([^"]+)"', html)) != sorted(p.name for p in stage.glob("*.tar.gz")):
        raise ValueError("Guide links must match the release archives")
    index.write_text(html.replace('data-archive="', 'download href="../'))

    # Keep the existing recordings and historical verification record covered.
    files = [stage / "weave", *sorted(stage.glob("*.tar.gz"))]
    for pattern in ["*.cast", "*.mp4", "verification.txt"]:
        files.extend(sorted(DIST.glob(pattern)))
    (stage / "SHA256SUMS").write_text("".join(
        f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in files))
    for path in stage.iterdir():
        dest = DIST / path.name
        if dest.is_dir():
            dest.rename(work / f"old-{path.name}")
        path.replace(dest)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    DIST.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=DIST) as temp:
        release(Path(temp), Path(sys.argv[1]).resolve())
