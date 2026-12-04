#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure what each Windows controller API sees of an scpad pad: SDL2, SDL3 3.2 and 3.4 (with
default hints, and with scpad's mapping lines in SDL_GAMECONTROLLERCONFIG), GLFW, DirectInput 8,
XInput, Windows.Gaming.Input (Gamepad and RawGameController) and GameInput. Once for the Steam
pad (SInput, the default 2E8A:10C6) and once for an XInput-mode pad.

    python tools/api-matrix/run.py <probes.json from build.py> <demo_pad>

For every row a fresh `demo_pad hold` pad is created, the probe is started 1 s later (the pad is
then neutral; it takes its pose at 3 s), and the pad is dropped once the probe has printed its
row. Writes target/api-matrix/matrix.md, appends it to $GITHUB_STEP_SUMMARY when set, and fails
only if one of the ASSERT rows below does not hold; everything else is a measurement.
Needs the scpad driver installed (with its GameInput mapping) and no other controllers.
"""
import json
import os
import pathlib
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
OUT = ROOT / "target" / "api-matrix"
PROBE_TIMEOUT = 12  # seconds the probe watches at most

PADS = [("Steam (SInput)", []), ("Xbox (XInput mode)", ["xinput"])]

# (label, probe name in probes.json, extra args, use scpad's SDL mapping, extra environment)
ROWS = [
    ("SDL2 2.32", "sdl2", [], False),
    ("SDL2 2.32 + mapping", "sdl2", [], True),
    # SDL2's WGI backend (on by default) takes over XInput devices; this row shows SDL2 without it.
    ("SDL2 2.32, WGI hint off", "sdl2", [], False, {"SDL_JOYSTICK_WGI": "0"}),
    ("SDL3 3.2", "sdl3.2", [], False),
    ("SDL3 3.2 + mapping", "sdl3.2", [], True),
    ("SDL3 3.4", "sdl3.4", [], False),
    ("SDL3 3.4 + mapping", "sdl3.4", [], True),
    ("GLFW 3.4", "glfw", [], False),
    ("GLFW 3.4 + mapping", "glfw", [], True),
    ("DirectInput 8", "native", ["dinput"], False),
    ("XInput", "native", ["xinput"], False),
    ("WGI", "native", ["wgi"], False),  # prints two rows: Gamepad and RawGameController
    ("GameInput", "native", ["gameinput"], False),
]


def one_gamepad(backend=""):
    def check(row):
        return row["devices"] == 1 and row["type"].lower().startswith("gamepad") and backend in row["type"] and row["pose"] == "ok"

    return check


# What must hold today; (pad, row label, check, what it means).
ASSERT = [
    ("Steam (SInput)", "SDL3 3.4", one_gamepad("[HIDAPI]"), "SDL 3.4 reads the Steam pad as one full gamepad (HIDAPI SInput)"),
    ("Steam (SInput)", "WGI Gamepad", one_gamepad(), "Windows.Gaming.Input lists the Steam pad as one Gamepad with the right reading"),
    ("Steam (SInput)", "GameInput", one_gamepad(), "GameInput lists the Steam pad as one gamepad with the right reading"),
    ("Steam (SInput)", "SDL2 2.32 + mapping", one_gamepad("[DirectInput]"), "SDL2 with scpad's mapping reads the Steam pad as one mapped gamepad"),
    ("Xbox (XInput mode)", "XInput", lambda r: r["devices"] == 1 and r["pose"] == "ok", "XInput reads the XInput-mode pad in one slot"),
]


def parse_rows(text):
    rows = []
    for line in text.splitlines():
        if line.startswith("ROW|"):
            _, label, devices, typ, pose, detail = (line.split("|", 5) + [""] * 6)[:6]
            rows.append({"api": label, "devices": int(devices or 0), "type": typ, "pose": pose, "detail": detail})
    return rows


def measure(probe, args, label, mapping, extra_env, pad_args, demo_pad, sdl_config):
    env = dict(os.environ)
    env.pop("SDL_GAMECONTROLLERCONFIG", None)
    env.update(extra_env)
    if mapping:
        env["SDL_GAMECONTROLLERCONFIG"] = sdl_config
    demo = subprocess.Popen([demo_pad, "hold", *pad_args], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True)
    time.sleep(1.0)
    if demo.poll() is not None:
        out = demo.communicate()[0]
        print(out)
        return [{"api": label, "devices": 0, "type": "-", "pose": "-", "detail": "demo_pad failed to create the pad"}]
    try:
        check = subprocess.run([probe, *args, label, str(PROBE_TIMEOUT)], capture_output=True, text=True, env=env,
                               timeout=PROBE_TIMEOUT + 20)
        out = check.stdout + check.stderr
        if check.returncode:
            out += f"\n(probe exit code {check.returncode})"
    except subprocess.TimeoutExpired:
        out = "(probe hung)"
    demo.stdin.close()  # ends the pose; the pad goes neutral and is dropped
    try:
        demo_out = demo.communicate(timeout=10)[0]
    except subprocess.TimeoutExpired:
        demo.kill()
        demo_out = demo.communicate()[0] + "\n(demo_pad killed)"
    print(f"--- {label}, pad {' '.join(pad_args) or 'sinput'}\n{out.strip()}\n{demo_out.strip()}", flush=True)
    rows = parse_rows(out)
    time.sleep(1.0)  # let Windows remove the pad before the next row
    return rows or [{"api": label, "devices": 0, "type": "-", "pose": "-", "detail": "probe printed no row: " + out.strip()[-200:]}]


def cell(s):
    return s.replace("|", "/") if s else "-"


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    manifest = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
    probes, versions = manifest["probes"], manifest["versions"]
    demo_pad = sys.argv[2]
    sdl_config = subprocess.run([demo_pad, "sdl-config"], capture_output=True, text=True, check=True).stdout.strip()

    results = {}  # (pad, api) -> row
    for pad, pad_args in PADS:
        for label, name, args, mapping, *extra in ROWS:
            for row in measure(probes[name], args, label, mapping, extra[0] if extra else {}, pad_args, demo_pad, sdl_config):
                results[(pad, row["api"])] = row

    failed = []
    for pad, api, check, what in ASSERT:
        row = results.get((pad, api))
        if not row or not check(row):
            failed.append(f"{what} ({pad}, {api}): {row}")

    md = ["## Controller API matrix", "",
          "What each API sees of one scpad pad on a clean Windows runner with the driver and its GameInput "
          "mapping installed. **Devices** is the most controllers the API listed at once (the runner has no "
          "other controllers, so 2 means the pad is listed twice). **Pose**: `ok` = read A, left stick half "
          "right and half up and left trigger half at the right places; `raw` = an unmapped API saw buttons and "
          "axes move; `wrong` = a gamepad reading that does not match; `none` = listed, no input seen. "
          "`+ mapping` = scpad's lines (`demo_pad sdl-config`) in `SDL_GAMECONTROLLERCONFIG`, for GLFW passed to "
          "`glfwUpdateGamepadMappings`.", "",
          "| API | Pad | Seen | Devices | Type | Pose |", "|---|---|---|---|---|---|"]
    for (pad, api), r in results.items():
        md.append(f"| {cell(api)} | {pad} | {'yes' if r['devices'] else 'no'} | {r['devices']} | {cell(r['type'])} | {cell(r['pose'])} |")
    md += ["", "Sources (built from these commits): " + ", ".join(f"{k} {v}" for k, v in versions.items()), "",
           "<details><summary>Details per row</summary>", ""]
    for (pad, api), r in results.items():
        md.append(f"- **{api}**, {pad}: {cell(r['detail'])}")
    md += ["", "</details>", ""]
    md.append("Asserted: " + "; ".join(a[3] for a in ASSERT) + ".")
    if failed:
        md += ["", "**FAILED:**"] + [f"- {f}" for f in failed]
    text = "\n".join(md) + "\n"
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "matrix.md").write_text(text, encoding="utf-8")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    print(text)
    if failed:
        print("API MATRIX: assertions failed")
        sys.exit(1)
    print(f"API MATRIX PASSED ({len(ASSERT)} assertions, {len(results)} rows)")


if __name__ == "__main__":
    main()
