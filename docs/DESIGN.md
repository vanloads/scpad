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
- **Same gamepad items as SInput's reference.** The descriptor's buttons and six axes are byte-identical to
  the reference descriptor in HandHeldLegend's SINPUT-LIB-HID (GP2040-CE carries the same bytes): LX, LY,
  RX, RY, LT, RT have usages X, Y, Z, Rz, Rx, Ry. Readers that number axes by usage (DirectInput,
  Windows.Gaming.Input, evdev) therefore number ours like every reference SInput device: 0 LX, 1 LY,
  2 RX, 3 LT, 4 RT, 5 RY. That is what makes a per-VID/PID mapping on the shared id safe (see Windows
  below). Only the vendor-defined items differ; the mapping does not use them. Earlier builds used X, Y,
  Rx, Ry, Z, Rz. No report byte changed, so GET_INFO keeps reporting the old descriptor's CRC as the
  layout id, and old clients work with new drivers and the reverse.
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
- **Windows.Gaming.Input / GameInput mapping.** Those APIs list a HID pad only as a raw controller unless
  the registry maps it to a `Gamepad`. `install-beta.ps1` writes Microsoft's documented mapping key for
  2E8A:10C6 (`HKLM\SYSTEM\CurrentControlSet\Control\GameInput\Devices\2E8A10C600010005`, `Gamepad` and
  `UINavigation`), and `uninstall.ps1` removes it. A device INF may only write under HKR, so the INF
  can't carry it.
  - Buttons are the SInput bits (A 0, B 1, X 2, Y 3, D-pad 4 to 7, L3 8, R3 9, LB 10, RB 11, Menu 16,
    View 17). Guide, Capture, paddles and trackpad clicks stay raw-only.
  - Axes follow WGI's by-usage numbering (measured): 0 LX, 1 LY, 2 RX, 3 LT, 4 RT, 5 RY, with both Y
    axes inverted (SInput's Y is down-positive).
  - The key applies to every 2E8A:10C6 device. It was checked against SInput's reference descriptor,
    whose buttons and axes are byte-identical to ours, so it is right for reference SInput devices too.
  - An XInput-mode pad has no HID device, so it can't be listed a second time through the mapping.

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
- **Telling games a pad arrived.** No devnode is added, so Windows broadcasts no `WM_DEVICECHANGE`.
  Unreal Engine's XInput code (UE4 and UE5) polls the four XInput slots for *new* pads only at startup
  and when its window gets `WM_DEVICECHANGE`; pads it already has are read every frame. So a pad turned
  on while such a game runs stayed invisible, although XInput itself reported it connected. Seen in
  Clair Obscur: Expedition 33 (UE5); broadcasting `WM_DEVICECHANGE` / `DBT_DEVNODES_CHANGED` by hand
  made the pad appear at once. Games that poll every slot (Rocket League, UE3) never had the problem.
  - **The fix:** `scpad-client` broadcasts `WM_DEVICECHANGE` with `DBT_DEVNODES_CHANGED` (what Windows
    itself sends when a devnode comes or goes) to all top-level windows after an XInput-mode pad is
    created and after it is removed: `SendMessageTimeout(HWND_BROADCAST, ..., SMTO_ABORTIFHUNG, 1 s)`
    on a short-lived thread, 250 ms after the change and again 1 s later. The slot is connected before
    `CREATE_PAD` returns; the delay gives xinput1_4 time to see a freshly enabled XUSB interface, and
    the second notice covers a game that was busy. The receiving games only re-poll four slots.
  - **UIPI limit:** a process can't send `WM_DEVICECHANGE` to a window of a higher integrity level, and
    the broadcast skips such windows silently. An app running without admin rights therefore can't
    reach an elevated game. Run both at the same level, or turn the pad on before starting the game.
    The broadcast also only reaches windows on the app's own desktop and session.
  - **Could the driver send a real PnP notice instead?** Not with today's design. Enabling the XUSB
    interface (`WdfDeviceSetDeviceInterfaceStateEx`) only raises a device-interface arrival
    (`DBT_DEVICEARRIVAL`, `DBT_DEVTYP_DEVICEINTERFACE`) for programs that registered for that interface
    class, which Unreal doesn't do, and it happens only for the first XInput-mode pad. Windows
    broadcasts `DBT_DEVNODES_CHANGED` only when a devnode is added or removed. A UMDF2 driver can't
    enumerate child devnodes of its own; the one it can make is a VHF (HID) child. A short-lived or
    per-pad HID child with a vendor-defined usage page would make Windows send the broadcast from the
    system side, which UIPI doesn't block, but it would be an extra HID device that SDL and other
    raw-HID readers enumerate, against "XInput mode creates no device". A software device
    (`SwDeviceCreate`) needs admin rights, which the app is designed not to need. Neither is done;
    the client-side broadcast covers the common case where the app and the game run at the same level.

## Client library
- **API:** `scpad-client`: `probe()` → Available / NotInstalled / NoPermission / Incompatible;
  `Pad::create(PadConfig)`; `send(&PadState)`; `poll_output()`; `set_tap()` (raw reports, below);
  drop to unplug.
- **No daemon and no D-Bus.**
- **Stable identity.** Each physical controller or puck slot gets a stable serial, so games keep player
  slots, and Windows keeps per-device settings through the instance and container ids.

### Raw tap (diagnostics)
- **What:** `Pad::set_tap(Some(sender))` sends a `Tap` for every raw report that crosses the pad, so an
  app can show or save exactly what games get and send:
  - `ToGame`: every input report submitted to the driver or `/dev/uhid` (SInput or `XINPUT_GAMEPAD`,
    the neutral report on drop, the features reply).
  - `FromGame`: every raw output report (the GET_OUTPUT buffer on Windows, the uhid OUTPUT data on
    Linux), before parsing, with the parsed `HostCommand` when there is one. The features request is
    included even though it is answered inside the client.
  - Each `Tap` carries the pad's output mode and an `Instant`.
- **Cost:** off by default. Without a tap each report costs one atomic load. `set_tap(None)` or
  dropping the receiver stops it.
- **Limit:** the tap shows what scpad hands to the driver. What a game finally reads (through HID,
  SDL, Windows.Gaming.Input or XInput) is the OS's copy of those bytes; the client can't see it.

## One controller in every API
SDL3, the Linux `hid-steam` driver and Steam can all read the real controller too. The app is
responsible for hiding the real controller from games:
- the SDL ignore hints
- taking hidraw ownership on Linux
- an exclusive open on Windows

This is done without any kernel filter driver.

## Not in scope
- **Xbox 360/One emulation** beyond the opt-in XInput mode above (no ViGEm, no Xbox USB ids, no GIP).
  The only Windows.Gaming.Input / GameInput-specific piece is the registry mapping above. scpad is a
  Steam Controller driver.
