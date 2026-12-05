//! Shared by the end-to-end tests: what SDL's hidapi driver does with a pad, over any HID handle.

use scpad_client::{Button, HostCommand, Pad, PadConfig, PadState, Tap, TapDirection};
use scpad_proto::sinput;
use std::time::{Duration, Instant};

pub fn wait_for<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(secs),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// SDL's features handshake, a state report that must arrive byte-exact, and rumble that must
/// reach the client. `write` sends one output report; `read` returns the next 64-byte input
/// report, or None. A tap set on the pad must see all of it, raw.
pub fn talk_like_sdl(
    pad: &mut Pad,
    cfg: &PadConfig,
    write: impl Fn(&[u8]),
    mut read: impl FnMut() -> Option<[u8; 64]>,
) {
    let (tap_tx, taps) = std::sync::mpsc::channel::<Tap>();
    pad.set_tap(Some(tap_tx));

    // 1. Features: SDL gives up after about 100 ms.
    let mut cmd = [0u8; sinput::COMMAND_REPORT_SIZE];
    cmd[0] = sinput::REPORT_ID_OUTPUT_CMDDAT;
    cmd[1] = sinput::CMD_FEATURES;
    let asked = Instant::now();
    write(&cmd);
    let reply = wait_for("features reply", 2, || {
        read().filter(|r| r[0] == sinput::REPORT_ID_INPUT_CMDDAT && r[1] == sinput::CMD_FEATURES)
    });
    eprintln!(
        "features reply after {:?}: {:02x?}",
        asked.elapsed(),
        &reply[..26]
    );
    assert!(
        asked.elapsed() < Duration::from_millis(100),
        "slower than SDL's 100 ms"
    );
    assert_eq!(reply[2 + 4], 12, "gamepad type STEAM");
    assert_eq!(&reply[2 + 18..2 + 24], &cfg.serial);

    // 2. A state report.
    let mut s = PadState::default();
    s.set(Button::A, true);
    s.set(Button::L5, true);
    s.left_stick = [12000, -8000];
    s.right_trigger = 30000;
    pad.send(&s).unwrap();
    let want = sinput::pack_input(&s);
    wait_for("state report", 2, || read().filter(|r| *r == want));

    // 3. Rumble, as SDL packs it.
    cmd = [0u8; sinput::COMMAND_REPORT_SIZE];
    cmd[0..7].copy_from_slice(&[0x03, sinput::CMD_HAPTIC, 2, 0xC8, 0, 0x34, 0]);
    write(&cmd);
    let rumble = wait_for("rumble", 2, || pad.poll_output());
    let want_rumble = HostCommand::Rumble {
        left: 0xC8,
        right: 0x34,
    };
    assert_eq!(rumble, want_rumble);

    // 4. The tap saw every report both ways, raw (output reports may be padded by the OS).
    pad.set_tap(None);
    let seen: Vec<Tap> = taps.try_iter().collect();
    let from_game = |c: HostCommand| {
        seen.iter()
            .any(|t| t.direction == TapDirection::FromGame && t.command == Some(c))
    };
    assert!(from_game(HostCommand::FeaturesRequest), "features request");
    assert!(from_game(want_rumble), "rumble");
    let rumble_raw = seen
        .iter()
        .find(|t| t.command == Some(want_rumble))
        .unwrap();
    assert!(rumble_raw.bytes.starts_with(&cmd[..7]), "raw rumble bytes");
    let to_game = |bytes: &[u8]| {
        seen.iter()
            .any(|t| t.direction == TapDirection::ToGame && t.bytes == bytes)
    };
    assert!(to_game(&want), "state report");
    assert!(
        seen.iter().any(|t| t.direction == TapDirection::ToGame
            && t.bytes[..2] == [sinput::REPORT_ID_INPUT_CMDDAT, sinput::CMD_FEATURES]),
        "features reply"
    );
}
