# sdl-check: what a real SDL3 game sees of an scpad pad

Builds SDL3 at a pinned commit, then `sdl_check`, a tiny SDL3 program that opens the pad like a game
would. `demo_pad` uses the default id, SInput's generic 2E8A:10C6, which stock SDL accepts, so this checks
what an unpatched SDL game sees. The build also adds pid.codes' test id 1209:0001 to SDL's SInput
allow-list (one line), for pads created with that id.
`run.py` plays `demo_pad` alongside and **asserts** 15 results:
- exactly one gamepad
- the identity and SDL type `steam`
- the capabilities (20 buttons, 6 axes, a hat, 2 touchpads, gyro and accelerometer)
- the buttons, axes, gyro, accel and touchpad values for a fixed pose
- buttons and axes back at rest after the pose
- rumble, both ways

```sh
python tools/sdl-check/build.py                      # prints the sdl_check path
cargo build -p scpad-client --example demo_pad
python tools/sdl-check/run.py <sdl_check> target/debug/examples/demo_pad
```

`run.py ... --generic` checks what SDL2 games and SDL3 older than 3.4 see instead: SDL's HIDAPI drivers
off, so the pad arrives through DirectInput or evdev, with scpad's mapping lines in
`SDL_GAMECONTROLLERCONFIG` (`demo_pad sdl-config` prints them). It asserts the layout: buttons, sticks
and triggers.

- **Requirements:** CMake and a C compiler. On Linux, also the libudev headers, plus read/write on
  `/dev/uhid` and the new hidraw node (root, or `driver/linux/70-scpad.rules`). On Windows, the driver
  must be installed.
- **CI** runs it on both OSes.

## Known gaps
- The right trackpad click arrives as `misc5` through SDL's generic SInput mapping. SDL's native Steam
  Controller mapping calls it `misc2`.

## Games with an older SDL
Games and emulators with SDL 3.4 or later need nothing. For an SDL3 game with an older SDL, `build.py`'s
SDL3 library can replace the game's own copy, even one bundled inside it, through the
`SDL3_DYNAMIC_API` environment variable:

```sh
# Linux
SDL3_DYNAMIC_API=$PWD/target/sdl-check-build/sdl/libSDL3.so.0 ./the-game
```
```powershell
# Windows
# SDL3.dll is in target\sdl-check-build\sdl (sdl\Release with the Visual Studio generator)
$env:SDL3_DYNAMIC_API = "$PWD\target\sdl-check-build\sdl\SDL3.dll"; & 'C:\path\to\game.exe'
```

- **SDL2 games:** they can use the same library through `sdl2-compat` (SDL2 on top of SDL3).
- **Steam Input** uses its own SDL and can't be redirected.
