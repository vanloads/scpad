#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run demo_pad and sdl_check together and ASSERT what a real SDL3 game sees. Same on Windows
and Linux, so the two platforms are tested the same way (CI runs both in parallel).

    python tools/sdl-check/run.py <sdl_check> <demo_pad>            # SDL's SInput driver
    python tools/sdl-check/run.py <sdl_check> <demo_pad> --generic  # what SDL2 / SDL < 3.4 see

--generic turns SDL's HIDAPI drivers off, so SDL reads the pad through DirectInput (Windows) or
evdev (Linux), as SDL builds without the SInput driver do, and sets SDL_GAMECONTROLLERCONFIG to
scpad's mapping lines (scpad_proto::sdl_mapping). It checks the layout: buttons, sticks and
triggers. Gyro, trackpads and rumble need the SInput driver and aren't checked there.

Linux needs rw on /dev/uhid and the new hidraw/evdev nodes (root in CI); Windows needs the driver.
"""
import os
import re
import subprocess
import sys
import time

# The pad uses SInput's generic id, which stock SDL 3.4+ accepts, so this checks what an
# unpatched SDL game sees. SDL names that id after the HID product string: uhid's name on Linux. On
# Windows VHF answers with its own generic strings, so name and serial are checked on Linux only.
NAME = "Virtual Steam Controller"

COMMON = [
    ("exactly one gamepad", r"^gamepads visible: 1$"),
    ("identity", r"^vid:pid 2e8a:10c6  serial: "),
    ("pose buttons (A, View, L5)", r"^buttons down: a back paddle4$"),
    ("pose axes", r"^axes: leftx=16384 lefty=-16384 rightx=0 righty=0 lefttrigger=16383 righttrigger=0$"),
    ("released after pose", r"^buttons down:$"),
    ("axes back at rest after pose", r"^axes: leftx=0 lefty=0 rightx=0 righty=0 lefttrigger=0 righttrigger=0$"),
]

SINPUT = COMMON + [
    ("SDL type steam", r"^type: steam \(12\)"),
    ("capabilities", r"^joystick: 20 buttons, 6 axes, 1 hats; touchpads: 2; gyro: 1; accel: 1$"),
    ("gyro 100 dps on x", r"^gyro rad/s: 1\.745 0\.000 -?0\.000$"),
    ("accel 0.5 g on y", r"^accel m/s2: -?0\.000 4\.903 -?0\.000$"),
    ("right touchpad", r"^touchpad 1: down=1 x=0\.750 y=0\.250 p=0\.250$"),
    ("rumble on", r"host command: Rumble \{ left: 200, right: 52 \}"),
    ("rumble off after 500 ms", r"host command: Rumble \{ left: 0, right: 0 \}"),
]

if sys.platform != "win32":
    SINPUT += [
        ("name", rf"^name: {NAME}$"),
        ("serial", r"^vid:pid 2e8a:10c6  serial: 02-5c-9a-d0-00-07$"),
    ]

GENERIC = COMMON + [
    ("scpad's mapping in use", r"^mapping: [0-9a-f]{32},Virtual Steam Controller,"),
]


def main():
    args = [a for a in sys.argv[1:] if a != "--generic"]
    generic = "--generic" in sys.argv[1:]
    if len(args) != 2:
        sys.exit(__doc__)
    sdl_check, demo_pad = args
    env = dict(os.environ, SDL_VIDEODRIVER="dummy")
    expect = SINPUT
    if generic:
        config = subprocess.run([demo_pad, "sdl-config"], capture_output=True, text=True, check=True)
        # sdl_check enables the SInput driver by hint; environment variables win over hints, and the
        # per-driver hint wins over SDL_JOYSTICK_HIDAPI, so both are turned off here.
        env.update(
            SDL_JOYSTICK_HIDAPI="0",
            SDL_JOYSTICK_HIDAPI_SINPUT="0",
            SDL_GAMECONTROLLERCONFIG=config.stdout.strip(),
        )
        expect = GENERIC
    demo = subprocess.Popen([demo_pad], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    time.sleep(0.3)
    check = subprocess.run([sdl_check], capture_output=True, text=True, env=env, timeout=30)
    demo_out, _ = demo.communicate(timeout=30)
    out = check.stdout + check.stderr + "\n" + demo_out
    print(out)
    lines = out.splitlines()
    failed = [name for name, pat in expect if not any(re.search(pat, l) for l in lines)]
    mode = "generic" if generic else "SInput"
    if check.returncode != 0 or demo.returncode != 0 or failed:
        print(f"SDL CHECK ({mode}) FAILED: sdl_check={check.returncode} demo_pad={demo.returncode} missing={failed}")
        sys.exit(1)
    print(f"SDL CHECK ({mode}) PASSED ({len(expect)} expectations)")


if __name__ == "__main__":
    main()
