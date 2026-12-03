# Design

## One device model, one wire format
- **SInput, as SDL reads it.** The virtual pad speaks the open **SInput** HID protocol, exactly as SDL3's
  `SDL_hidapi_sinput.c` reads it.
  - Input report 0x01 (64 bytes): power, 32 buttons, sticks, triggers, IMU with timestamp, and 2 touchpads.
  - Report 0x02: the features reply. It declares SDL gamepad type STEAM, ±2 g and ±2000 °/s, and 2 touchpads.
  - Output report 0x03: rumble, plus SDL's commands.
- **The golden test.** Values are converted so that SDL's SInput driver gives the same results as SDL's
  native Steam Controller driver for the same controller state. `crates/scpad-proto/tests/sdl_golden.rs`
  ports both SDL parsers and SDL's real mapping strings, and compares them over 20,000 random states.
- **One descriptor.** The HID report descriptor is ours, fixed, and defined once in `scpad-proto`. The
  Windows driver compiles in a generated copy (`driver/windows/scpad_descriptor.h`), and a test keeps the
  two identical.
- **Capacitive touch.** SInput has no field for capacitive stick or grip touch, so it rides in a spare
  scpad byte that SDL ignores.
- **Identity.** Never Valve's VID/PID. Each pad presents one of the ids in `identity::ALLOWED`, and the
  Windows driver refuses any other:
  - **2E8A:10C6, SInput's generic id (default).** SInput's authors offer it to devices that speak SInput,
    and SDL 3.4+ accepts it out of the box, so unpatched SDL games and emulators get the full pad. SDL
    names it after the HID product string: "Virtual Steam Controller" on Linux, VHF's own on Windows.
  - **1209:0001, pid.codes' test id (development only).** Only SDL with `tools/sdl-check`'s patch knows
    it.
  - Later: scpad's own pid.codes PID once SDL lists it.

## Linux: /dev/uhid
- **One `/dev/uhid` fd per pad, on bus USB** (SDL's hidapi skips other bus types). The kernel creates a
  hidraw node for SDL and an evdev gamepad through hid-generic.
- **Hot-unplug for free.** When the fd closes, including on a crash, the kernel removes the pad.
- **A reader thread per pad** answers SDL's FEATURES request (SDL waits about 100 ms) and queues rumble.
- **Permissions:** `driver/linux/70-scpad.rules`.
- **Known gap:** evdev-only games get no rumble, because hid-generic has no force feedback for a
  vendor-defined output report.

## Windows: UMDF2 + VHF
- **The driver** (`driver/windows/scpad.c`) is a root-enumerated, user-mode driver with Microsoft's
  Virtual HID Framework below it. It exposes `\\.\ScpadControl`.
- **One open handle = at most one pad.** `CREATE_PAD` makes a VHF device with the fixed descriptor;
  nothing descriptor-like is accepted from user mode.
- **I/O:** `SUBMIT` sends an input report. `GET_OUTPUT` pends until the host writes an output report.
- **Hot-unplug.** Closing the handle, including when the process dies, deletes the pad.
- **The pad's name.** VHF answers the HID string requests itself and has no setting for them, so programs
  that read the HID product string (SDL does) see Microsoft's generic VHF name. Until 2026-12 a second
  user-mode driver, `scpadpad`, sat on each pad's HID collection and answered with "Virtual Steam
  Controller". It is gone: in repeated plug and unplug tests Windows' UMDF reflector reported that
  driver's host as failed while pads were being removed (System log events 10120 and 10111), even with
  a driver that handled no requests. With it removed, 1,600 rounds of two of the driver tests logged
  no crash. The cause inside Windows is not known.
- **No elevation needed.** The INF lets interactive users open the device, so the app runs without
  admin rights. That is safe, because a caller can only create our fixed gamepad.
- **Signing:** releases are to be signed through the SignPath Foundation's free open-source signing.
  Until then, `install-beta.ps1` signs the package with a certificate made on, and trusted by, that PC
  only, and deletes the certificate's private key right after signing.

## Windows: opt-in XInput mode (experimental)
- **Why:** many PC games read only XInput, so without Steam Input they don't see an SInput pad.
- **How:** a pad created with `output: Output::XInput` gets no HID device. The driver keeps its state
  and answers XInput's own IOCTLs on the XUSB device interface (`GUID_DEVINTERFACE_XUSB`) of the host
  device, like a wireless receiver with 4 slots: `GET_INFORMATION` reports the slots,
  `GET_GAMEPAD_STATE` says per slot whether a pad is connected and returns its state. XInput's rumble
  reaches the app as an ordinary rumble command. No DLL proxy, no injection, no kernel code, no
  Microsoft ids.
- **Off unless used:** the interface is enabled only while at least one XInput-mode pad exists, and a pad
  is never both, so a game never sees the same controller twice.
- **Limits:** XInput has no grips, back buttons, trackpads or gyro; the app maps those. At most 4
  XInput-mode pads. Linux has no XInput mode (games there read the SInput pad).

## Client library
- **API:** `scpad-client`: `probe()` → Available / NotInstalled / NoPermission / Incompatible;
  `Pad::create(PadConfig)`; `send(&PadState)`; `poll_output()`; drop to unplug.
- **No daemon and no D-Bus.**
- **Stable identity.** Each physical controller or puck slot gets a stable serial, so games keep player
  slots, and Windows keeps per-device settings through the instance and container ids.

## One controller in every API
SDL3, the Linux `hid-steam` driver and Steam can all read the real controller too. The app is
responsible for hiding the real controller from games:
- the SDL ignore hints
- taking hidraw ownership on Linux
- an exclusive open on Windows

This is done without any kernel filter driver.

## Not in scope
- **Xbox 360/One emulation** beyond the opt-in XInput mode above (no ViGEm, no Xbox USB ids, no
  Windows.Gaming.Input or GameInput-specific support). scpad is a Steam Controller driver.
