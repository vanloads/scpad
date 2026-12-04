#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the api-matrix probes (Windows): SDL2, SDL3 3.2 and 3.4 and GLFW from source at pinned
release commits, plus probe_native (DirectInput, XInput, Windows.Gaming.Input, GameInput), which
needs only the Windows SDK. Writes target/api-matrix/probes.json for run.py and prints its path.

    python tools/api-matrix/build.py

Each source is fetched by commit hash and the checkout is checked against it, so a moved tag
can't change what is built.
"""
import json
import pathlib
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT = ROOT / "target" / "api-matrix"

# name: (repository, release tag, commit of that tag, probe kind)
LIBS = {
    "sdl2": ("https://github.com/libsdl-org/SDL", "release-2.32.10", "5d249570393f7a37e037abf22cd6012a4cc56a71", "sdl2"),
    "sdl3.2": ("https://github.com/libsdl-org/SDL", "release-3.2.28", "7f3ae3d57459e59943a4ecfefc8f6277ec6bf540", "sdl3"),
    "sdl3.4": ("https://github.com/libsdl-org/SDL", "release-3.4.22", "4efb4a0d95e8187a77f2574d197e6843e483c5bf", "sdl3"),
    "glfw": ("https://github.com/glfw/glfw", "3.4", "7b6aead9fb88b3623e3b3725ebb42670cbe4c579", "glfw"),
}


def run(*cmd, cwd=None):
    # Build output goes to stderr, so the log shows it and stdout's last line stays the manifest path.
    print("+", " ".join(str(c) for c in cmd), file=sys.stderr, flush=True)
    subprocess.run([str(c) for c in cmd], cwd=cwd, check=True, stdout=sys.stderr)


def head(src):
    return subprocess.run(["git", "rev-parse", "HEAD"], cwd=src, capture_output=True, text=True).stdout.strip()


def fetch(name, repo, commit):
    src = OUT / "src" / name
    if (src / ".git").exists() and head(src) == commit:
        return src
    shutil.rmtree(src, ignore_errors=True)
    src.mkdir(parents=True)
    run("git", "init", "-q", cwd=src)
    run("git", "fetch", "-q", "--depth", "1", repo, commit, cwd=src)
    run("git", "checkout", "-q", "FETCH_HEAD", cwd=src)
    if head(src) != commit:
        sys.exit(f"{name}: checked out {head(src)}, expected {commit}")
    return src


def build(name, probe, src=None):
    bdir = OUT / "build" / name
    cmd = ["cmake", "-S", HERE, "-B", bdir, f"-DPROBE={probe}", "-DCMAKE_BUILD_TYPE=Release"]
    if src:
        cmd.append(f"-DLIB_SOURCE_DIR={src}")
    run(*cmd)
    target = f"probe_{probe}"
    run("cmake", "--build", bdir, "--config", "Release", "--target", target, "--parallel")
    for cand in [bdir / "Release" / f"{target}.exe", bdir / f"{target}.exe"]:
        if cand.exists():
            return str(cand)
    sys.exit(f"{target} not found after build")


if __name__ == "__main__":
    if sys.platform != "win32":
        sys.exit("the api-matrix probes are Windows only")
    probes = {"native": build("native", "native")}
    versions = {}
    for name, (repo, tag, commit, probe) in LIBS.items():
        probes[name] = build(name, probe, fetch(name, repo, commit))
        versions[name] = f"{tag} ({commit[:10]})"
    manifest = OUT / "probes.json"
    manifest.write_text(json.dumps({"probes": probes, "versions": versions}, indent=2), encoding="utf-8")
    print(manifest)
