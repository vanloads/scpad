# Windows driver

A user-mode (UMDF2) driver, written in C: `scpad` hosts the pads on Microsoft's Virtual HID Framework
(VHF). See `docs/DESIGN.md`. It needs Windows 10 version 2004 or later.

| File | What |
|---|---|
| `scpad.c` | The pad host. It exposes `\\.\ScpadControl`; each open handle can create one pad (GET_INFO, CREATE_PAD, SUBMIT, GET_OUTPUT). Closing the handle unplugs the pad. In the opt-in XInput mode it also answers XInput's IOCTLs on the XUSB interface (see `docs/DESIGN.md`). |
| `scpad.inf` | Installs the Root\scpad device (System class) with VHF. Interactive users may open it, so apps don't need admin rights. |
| `scpad_descriptor.h` | **Generated** by `scpad-proto`: the HID descriptor, the IOCTL codes, the structs, the names and the ids. Regenerate with `SCPAD_BLESS=1 cargo test -p scpad-proto`; a test fails if it is out of date. |
| `build.ps1` | Developers: builds the driver, its INF and its **unsigned** catalog into `target\driver\package`, with the scripts from `install\`. |
| `check-pad.ps1` | Developers: a test that creates a pad and checks the device stack Windows built for it (see Tests). |
| `install\install-beta.ps1` | Users: installs the package. It signs the catalog with a certificate made on this PC only, then deletes the certificate's private key. |
| `install\uninstall.ps1` | Users: removes the devices, the driver, the certificate, the registry names and the staged files. |

## The pad's name
VHF answers the HID string requests itself and has no setting for them, so programs that read the HID
product string see its generic name. joy.cpl shows "Virtual Steam Controller", from a registry entry the
installer adds. Earlier betas had a second driver, `scpadpad`, for the name; `docs/DESIGN.md` says why it
was removed, and `install-beta.ps1` removes it from PCs that have it.

`scpad.c` gives each pad's VHF device its own first hardware id, `VHF\SCPAD_SINPUT_PAD`, and keeps VHF's id
second, so the inbox HID stack still runs the pad. VHF also makes that id the device id, which Plug and
Play accepts only in the form `ENUMERATOR\NAME` (exactly one backslash). The HID class driver derives the
pad's collection id from it: `HID\SCPAD_SINPUT_PAD`.

## Build
Needs Visual Studio 2022 or later with the C++ desktop workload. The WDK is **not** installed: the first
build downloads Microsoft's official WDK NuGet package into `target\wdk`.
```powershell
powershell -ExecutionPolicy Bypass -File driver\windows\build.ps1
```

## Install (beta)
The user scripts live in `install\`. `build.ps1` copies them into the package folder next to the
driver, and every CI run uploads that unsigned package (scripts included) as the artifact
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
It talks to the pad through SetupAPI and HID the way SDL does: the report layout, the
features handshake, a state report, rumble, the read latency, two pads at once, and unplugging.

```powershell
cargo build -p scpad-client --example lifecycle
powershell -ExecutionPolicy Bypass -File driver\windows\check-pad.ps1
```
This one creates a pad for 20 seconds and checks its device stack: the VHF device has our hardware id and
the inbox HID stack, the HID collection lists `HID\SCPAD_SINPUT_PAD`, and no extra driver is on it.

```powershell
cargo test -p scpad-client --test windows_xinput -- --nocapture --test-threads=1
```
The XInput mode: an XInput-mode pad read through Windows' `xinput1_4.dll` and `xinput9_1_0.dll` (state,
capabilities, rumble back to the app, "not connected" after drop), and an SInput pad that XInput must not
see.

CI runs all of these on a fresh runner for every push, plus `lifecycle exit` (a process that dies without
unplugging its pad: the pad must still go away), `lifecycle identity` (the same serial gets the same
Windows ids), `tools/sdl-check`, and an uninstall that must leave nothing behind.
