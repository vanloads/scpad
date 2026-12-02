#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Fetch SDL3 at a pinned commit, add our test VID/PID to its SInput allow-list (one line, until
the upstream PR), and build sdl_check. Same steps on Windows and Linux.

    python tools/sdl-check/build.py            # prints the path of the built sdl_check
"""
import pathlib
import shutil
import subprocess
import sys

# SDL main, pinned so every run builds the same SDL.
SDL_COMMIT = "3dc6fca54b0f79a2a141b4005e573c641251e4ca"
SDL_REPO = "https://github.com/libsdl-org/SDL"
HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
SRC = ROOT / "target" / "sdl-src"
BUILD = ROOT / "target" / "sdl-check-build"

PATCH_ANCHOR = "bool SDL_IsJoystickSInputController(Uint16 vendor_id, Uint16 product_id)\n{\n"
PATCH_LINES = (
    "    if (vendor_id == 0x1209 && product_id == 0x0001) { // scpad local test (pid.codes test PID)\n"
    "        return true;\n"
    "    }\n"
)


def run(*cmd, cwd=None):
    print("+", " ".join(str(c) for c in cmd), flush=True)
    subprocess.run([str(c) for c in cmd], cwd=cwd, check=True)


def fetch():
    if (SRC / ".git").exists():
        head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=SRC, capture_output=True, text=True).stdout.strip()
        if head == SDL_COMMIT:
            return
        shutil.rmtree(SRC)
    SRC.mkdir(parents=True, exist_ok=True)
    run("git", "init", "-q", cwd=SRC)
    run("git", "fetch", "-q", "--depth", "1", SDL_REPO, SDL_COMMIT, cwd=SRC)
    run("git", "checkout", "-q", "FETCH_HEAD", cwd=SRC)


# Name our PID, as SDL does for the other SInput devices it lists (the name then no longer depends
# on the HID product string).
NAME_ANCHOR = "    switch (device->product_id) {\n    case USB_PRODUCT_HANDHELDLEGEND_GCULTIMATE:"
NAME_LINES = (
    "    if (device->vendor_id == 0x1209 && device->product_id == 0x0001) { // scpad local test\n"
    '        HIDAPI_SetDeviceName(device, "Virtual Steam Controller");\n'
    "    } else\n"
)


def patch_file(rel, anchor, lines, what, before):
    """Insert `lines` before or after `anchor`, once."""
    p = SRC / rel
    s = p.read_text(encoding="utf-8")
    if lines in s:
        return
    if anchor not in s:
        sys.exit(f"{what} not found in {rel}: update SDL_COMMIT or the patch")
    p.write_text(s.replace(anchor, lines + anchor if before else anchor + lines, 1), encoding="utf-8")


def patch():
    patch_file("src/joystick/SDL_joystick.c", PATCH_ANCHOR, PATCH_LINES, "SDL_IsJoystickSInputController", False)
    patch_file("src/joystick/hidapi/SDL_hidapi_sinput.c", NAME_ANCHOR, NAME_LINES, "the SInput device-name switch", True)


def build():
    run("cmake", "-S", HERE, "-B", BUILD, f"-DSDL_SOURCE_DIR={SRC}", "-DCMAKE_BUILD_TYPE=Release")
    run("cmake", "--build", BUILD, "--config", "Release", "--target", "sdl_check", "--parallel")
    for cand in [BUILD / "sdl_check", BUILD / "Release" / "sdl_check.exe", BUILD / "sdl_check.exe"]:
        if cand.exists():
            return cand
    sys.exit("sdl_check binary not found after build")


if __name__ == "__main__":
    fetch()
    patch()
    print(build())
