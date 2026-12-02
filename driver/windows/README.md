# Windows driver

Two user-mode (UMDF2) drivers, written in C: `scpad` hosts the pads on Microsoft's Virtual HID Framework
(VHF), and `scpadpad` gives each pad its name. See `docs/DESIGN.md`. They need Windows 10 version 2004 or
later.

| File | What |
|---|---|
| `scpad.c` | The pad host. It exposes `\\.\ScpadControl`; each open handle can create one pad (GET_INFO, CREATE_PAD, SUBMIT, GET_OUTPUT). Closing the handle unplugs the pad. In the opt-in XInput mode it also answers XInput's IOCTLs on the XUSB interface (see `docs/DESIGN.md`). |
| `scpad.inf` | Installs the Root\scpad device (System class) with VHF. Interactive users may open it, so apps don't need admin rights. |
| `scpadpad.c` | The pad driver. It sits on each pad's HID collection, answers the HID string requests (an empty manufacturer, product "Virtual Steam Controller", the pad's serial) and passes every other request to the HID class driver unchanged. |
| `scpadpad.inf` | Installs `scpadpad` (HIDClass) on `HID\SCPAD_SINPUT_PAD`, the hardware id only scpad's pads have. |
| `scpad_descriptor.h` | **Generated** by `scpad-proto`: the HID descriptor, the IOCTL codes, the structs, the names and the ids. Regenerate with `SCPAD_BLESS=1 cargo test -p scpad-proto`; a test fails if it is out of date. |
| `build.ps1` | Developers: builds both drivers, their INFs and **unsigned** catalogs into `target\driver\package`, with the scripts from `install\`. |
| `check-pad.ps1` | Developers: a test that creates a pad and checks the device stack Windows built for it (see Tests). |
| `install\install-beta.ps1` | Users: installs the package. It signs both catalogs with a certificate made on this PC only, then deletes the certificate's private key. |
| `install\uninstall.ps1` | Users: removes the devices, both drivers, the certificate, the registry names and the staged files. |

## The pad's name
VHF answers the HID string requests itself ("Microsoft HID VHF Driver") and has no setting for them, and
programs such as SDL name a controller after its HID product string. So:
1. `scpad.c` gives each pad's VHF device its own first hardware id, `VHF\SCPAD_SINPUT_PAD`, and keeps VHF's
   id second, so the inbox HID stack still runs the pad. VHF also makes that id the device id, which
   Plug and Play accepts only in the form `ENUMERATOR\NAME` (exactly one backslash).
2. The HID class driver derives the pad's collection id from it: `HID\SCPAD_SINPUT_PAD`.
3. `scpadpad.inf` matches that id, so Windows puts `scpadpad` on the collection, and nowhere else.

`scpadpad` adds no service and no process of its own, and needs admin rights only to install.

## Build
Needs Visual Studio 2022 or later with the C++ desktop workload. The WDK is **not** installed: the first
build downloads Microsoft's official WDK NuGet package into `target\wdk`.
```powershell
powershell -ExecutionPolicy Bypass -File driver\windows\build.ps1
```

## Install (beta)
The user scripts live in `install\`. `build.ps1` copies them into the package folder next to the
drivers, and every CI run uploads that unsigned package (scripts included) as the artifact
`scpad-driver-unsigned-x64`. From an **Administrator** PowerShell in the repository folder:
```powershell
powershell -ExecutionPolicy Bypass -File target\driver\package\install-beta.ps1
```
The package folder is self-contained, so it can be copied to another PC and installed from there the same
way.

Remove everything again:
```powershell
powershell -ExecutionPolicy Bypass -File target\driver\package\uninstall.ps1
```

Signed releases will not need the beta certificate step.

## Tests
After installing:
```powershell
cargo test -p scpad-client --test windows_roundtrip -- --nocapture --test-threads=1
```
It talks to the pad through SetupAPI and HID the way SDL does: the HID strings and report layout, the
features handshake, a state report, rumble, the read latency, two pads at once, and unplugging.

```powershell
cargo build -p scpad-client --example lifecycle
powershell -ExecutionPolicy Bypass -File driver\windows\check-pad.ps1
```
This one creates a pad for 20 seconds and checks its device stack: the VHF device has our hardware id and
the inbox HID stack, the HID collection lists `HID\SCPAD_SINPUT_PAD`, and its driver is `scpadpad`.

```powershell
cargo test -p scpad-client --test windows_xinput -- --nocapture --test-threads=1
```
The XInput mode: an XInput-mode pad read through Windows' `xinput1_4.dll` and `xinput9_1_0.dll` (state,
capabilities, rumble back to the app, "not connected" after drop), and an SInput pad that XInput must not
see.

CI runs all of these on a fresh runner for every push, plus `lifecycle exit` (a process that dies without
unplugging its pad: the pad must still go away), `lifecycle identity` (the same serial gets the same
Windows ids), `tools/sdl-check`, and an uninstall that must leave nothing behind.
