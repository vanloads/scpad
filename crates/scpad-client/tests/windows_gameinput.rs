//! Windows end-to-end, SInput mode through Windows.Gaming.Input (WGI): with the registry mapping
//! that `install-beta.ps1` writes for SInput's id (2E8A:10C6), the HID pad is a WGI `Gamepad`
//! (GameInput reads the same mapping). It must be listed once, and its `GamepadReading` must put
//! every control where an Xbox pad has it: A, left stick up = +Y, triggers 0..1, the right stick
//! on its own axes. An XInput-mode pad must not be listed twice (it has no HID device, so the mapping
//! can't add it; WGI does not list it at all in this revision).
//!
//! WGI enumerates asynchronously, so every check waits with a timeout. Skips (passes with a note)
//! when the installed driver is missing or the mapping is not installed.
#![cfg(windows)]

use scpad_client::{Button, Output, Pad, PadConfig, PadState, Probe, probe};
use std::time::{Duration, Instant};
use windows::Gaming::Input::{Gamepad, GamepadButtons, GamepadReading, RawGameController};

const MAPPING_KEY: &str =
    r"HKLM\SYSTEM\CurrentControlSet\Control\GameInput\Devices\2E8A10C600010005";

fn mapping_installed() -> bool {
    std::process::Command::new("reg")
        .args(["query", MAPPING_KEY, "/v", "Description"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn init_wgi() {
    // SAFETY: initialises WinRT (MTA) for this thread; a repeat call only adds a reference.
    let _ = unsafe {
        windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        )
    };
    if let Err(e) = Gamepad::Gamepads() {
        panic!("Windows.Gaming.Input is not usable here: {e}");
    }
    // Subscribing starts WGI's device watchers at once instead of on the first list call.
    let _ = Gamepad::GamepadAdded(&windows::Foundation::EventHandler::new(|_, _| Ok(())));
    let _ = Gamepad::GamepadRemoved(&windows::Foundation::EventHandler::new(|_, _| Ok(())));
}

fn gamepads() -> Vec<Gamepad> {
    Gamepad::Gamepads()
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

fn describe(g: &Gamepad) -> String {
    let raw = RawGameController::FromGameController(g).ok();
    let name = raw
        .as_ref()
        .and_then(|r| r.DisplayName().ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let (vid, pid) = raw
        .as_ref()
        .map(|r| {
            (
                r.HardwareVendorId().unwrap_or(0),
                r.HardwareProductId().unwrap_or(0),
            )
        })
        .unwrap_or((0, 0));
    format!("\"{name}\" {vid:04x}:{pid:04x}")
}

fn show(r: &GamepadReading) -> String {
    format!(
        "buttons {:#06x} LT {:.3} RT {:.3} LX {:.3} LY {:.3} RX {:.3} RY {:.3}",
        r.Buttons.0,
        r.LeftTrigger,
        r.RightTrigger,
        r.LeftThumbstickX,
        r.LeftThumbstickY,
        r.RightThumbstickX,
        r.RightThumbstickY
    )
}

fn wait<T>(secs: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if let Some(v) = f() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// Waits for WGI's first enumeration to settle, so "before" really lists what is there.
fn settle() -> Vec<Gamepad> {
    let start = Instant::now();
    let mut last = gamepads().len();
    let mut stable = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && stable.elapsed() < Duration::from_millis(1500)
    {
        std::thread::sleep(Duration::from_millis(100));
        let n = gamepads().len();
        if n != last {
            last = n;
            stable = Instant::now();
        }
    }
    gamepads()
}

/// The gamepads that appeared since `before`, once their number has stopped changing for 2 s
/// (so a second, late entry for the same pad would be counted).
fn new_gamepads(before: &[Gamepad]) -> Vec<Gamepad> {
    let fresh = || -> Vec<Gamepad> {
        gamepads()
            .into_iter()
            .filter(|g| !before.contains(g))
            .collect()
    };
    let _ = wait(10, || (!fresh().is_empty()).then_some(()));
    let mut last = fresh();
    let mut stable = Instant::now();
    let start = Instant::now();
    while stable.elapsed() < Duration::from_secs(2) && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
        let now = fresh();
        if now.len() != last.len() {
            stable = Instant::now();
        }
        last = now;
    }
    for g in &last {
        eprintln!("  new gamepad {}", describe(g));
    }
    last
}

fn skip_reason() -> Option<String> {
    let p = probe();
    if !matches!(p, Probe::Available { .. }) {
        return Some(format!("scpad driver not usable here ({p:?})"));
    }
    if !mapping_installed() {
        return Some(format!(
            "no Windows.Gaming.Input mapping at {MAPPING_KEY} (install-beta.ps1 writes it)"
        ));
    }
    None
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn sinput_pad_is_a_wgi_gamepad() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    init_wgi();
    let before = settle();
    let mut pad = Pad::create(&PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x04, 0x03],
        index: 4,
        ..PadConfig::default()
    })
    .expect("create SInput pad");
    let mut s = PadState::default();
    s.set(Button::A, true);
    s.left_stick = [0, 16384]; // up (controller convention: +Y up)
    pad.send(&s).unwrap();

    let new = new_gamepads(&before);
    assert_eq!(
        new.len(),
        1,
        "the SInput pad must be listed exactly once in Gamepad.Gamepads"
    );
    let ours = new[0].clone();
    let raw = RawGameController::FromGameController(&ours).unwrap();
    assert_eq!(
        (
            raw.HardwareVendorId().unwrap(),
            raw.HardwareProductId().unwrap()
        ),
        (0x2E8A, 0x10C6)
    );
    eprintln!("sinput pad listed once: {}", describe(&ours));

    // Sends `st`, then waits until the reading satisfies `ok`; panics with the last reading.
    let mut check = |what: &str, st: PadState, ok: &dyn Fn(&GamepadReading) -> bool| {
        pad.send(&st).unwrap();
        let got = wait(5, || {
            let r = ours.GetCurrentReading().ok()?;
            ok(&r).then_some(r)
        });
        let now = ours.GetCurrentReading().unwrap();
        eprintln!("{what}: {}", show(&now));
        assert!(got.is_some(), "{what}: wrong reading {}", show(&now));
    };

    check("A + left stick up", s, &|r| {
        r.Buttons == GamepadButtons::A
            && near(r.LeftThumbstickY, 0.5)
            && near(r.LeftThumbstickX, 0.0)
            && near(r.LeftTrigger, 0.0)
            && near(r.RightTrigger, 0.0)
    });
    eprintln!("gameinput reading ok: A + LY up");

    let at_rest = |r: &GamepadReading| {
        near(r.LeftThumbstickX, 0.0)
            && near(r.LeftThumbstickY, 0.0)
            && near(r.RightThumbstickY, 0.0)
    };
    check(
        "left trigger half",
        PadState {
            left_trigger: 16384,
            ..PadState::default()
        },
        &|r| near(r.LeftTrigger, 0.5) && near(r.RightTrigger, 0.0) && at_rest(r),
    );
    check(
        "left trigger full",
        PadState {
            left_trigger: 32767,
            ..PadState::default()
        },
        &|r| r.LeftTrigger > 0.99 && r.LeftTrigger <= 1.0 && near(r.RightThumbstickX, 0.0),
    );
    check("left trigger released", PadState::default(), &|r| {
        near(r.LeftTrigger, 0.0) && r.LeftTrigger >= 0.0
    });
    eprintln!("gameinput trigger 0..1 ok");

    check(
        "right stick X only",
        PadState {
            right_stick: [16384, 0],
            ..PadState::default()
        },
        &|r| {
            near(r.RightThumbstickX, 0.5)
                && at_rest(r)
                && near(r.LeftTrigger, 0.0)
                && near(r.RightTrigger, 0.0)
                && r.Buttons == GamepadButtons::None
        },
    );
    check(
        "right stick up, right trigger full, B, D-pad left, Menu",
        {
            let mut p = PadState {
                right_stick: [0, 16384],
                right_trigger: 32767,
                ..PadState::default()
            };
            p.set(Button::B, true);
            p.set(Button::DpadLeft, true);
            p.set(Button::Menu, true);
            p
        },
        &|r| {
            near(r.RightThumbstickY, 0.5)
                && near(r.RightThumbstickX, 0.0)
                && r.RightTrigger > 0.99
                && near(r.LeftTrigger, 0.0)
                && r.Buttons == GamepadButtons::B | GamepadButtons::DPadLeft | GamepadButtons::Menu
        },
    );
    eprintln!("gameinput sticks ok: RX alone, RY up");

    drop(pad);
    let gone = wait(10, || (!gamepads().contains(&ours)).then_some(()));
    assert!(gone.is_some(), "WGI still lists the SInput pad after drop");
    eprintln!("gameinput pad removed");
}

/// With the mapping installed, an XInput-mode pad is not two Gamepads. (This driver does not answer
/// WGI's own XUSB requests, so WGI lists it zero times; the point is that it is never doubled.)
#[test]
fn xinput_pad_is_not_doubled() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    init_wgi();
    let before = settle();
    let mut pad = match Pad::create(&PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x04, 0x04],
        index: 4,
        output: Output::XInput,
        ..PadConfig::default()
    }) {
        Ok(pad) => pad,
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
            eprintln!("SKIPPED: {e}");
            return;
        }
        Err(e) => panic!("create XInput-mode pad: {e}"),
    };
    let mut s = PadState::default();
    s.set(Button::A, true);
    pad.send(&s).unwrap();
    let new = new_gamepads(&before);
    drop(pad);
    assert!(
        new.len() <= 1,
        "the XInput-mode pad must not be listed twice in Gamepad.Gamepads ({} new)",
        new.len()
    );
    eprintln!("xinput pad not doubled ({} new gamepads)", new.len());
}
