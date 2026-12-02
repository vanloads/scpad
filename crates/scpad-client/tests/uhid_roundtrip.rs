//! Linux end-to-end: create a pad through /dev/uhid, then talk to it through its hidraw node
//! exactly as SDL's hidapi does (features command, state report, rumble), and check it
//! disappears on drop. Skips (passes with a note) where /dev/uhid is unavailable.
//!
//! Needs rw on /dev/uhid and on the new /dev/hidrawN (root or the scpad udev rule):
//! `cargo test -p scpad-client --test uhid_roundtrip -- --nocapture`
#![cfg(target_os = "linux")]

mod common;

use common::{talk_like_sdl, wait_for};
use scpad_client::{Pad, PadConfig, Probe, probe};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Instant;

/// /sys/class/hidraw/hidrawN/device/uevent has HID_ID=0003:00002E8A:000010C6 and HID_UNIQ.
fn find_hidraw(uniq: &str) -> Option<PathBuf> {
    let id = PadConfig::default().usb_id;
    let want_id = format!("HID_ID=0003:{:08X}:{:08X}", id.vendor, id.product);
    for e in fs::read_dir("/sys/class/hidraw").ok()?.flatten() {
        let uevent = fs::read_to_string(e.path().join("device/uevent")).unwrap_or_default();
        if uevent.lines().any(|l| l.eq_ignore_ascii_case(&want_id))
            && uevent.contains(&format!("HID_UNIQ={uniq}"))
        {
            return Some(PathBuf::from("/dev").join(e.file_name()));
        }
    }
    None
}

fn usable() -> bool {
    let p = probe();
    if !matches!(p, Probe::Available { .. }) {
        eprintln!("SKIPPED: /dev/uhid not usable here ({p:?})");
    }
    matches!(p, Probe::Available { .. })
}

#[test]
fn pad_round_trip_through_hidraw() {
    if !usable() {
        return;
    }
    let cfg = PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x00, 0x01],
        ..PadConfig::default()
    };
    let created = Instant::now();
    let mut pad = Pad::create(&cfg).expect("create pad");
    let node = wait_for("hidraw node", 3, || find_hidraw("02-5c-9a-d0-00-01"));
    eprintln!(
        "pad visible as {} after {:?}",
        node.display(),
        created.elapsed()
    );

    let hid: File = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&node)
        .expect("open hidraw (permissions?)");
    talk_like_sdl(
        &mut pad,
        &cfg,
        |r| (&hid).write_all(r).expect("write"),
        || {
            let mut buf = [0u8; 64];
            ((&hid).read(&mut buf).expect("read") == 64).then_some(buf)
        },
    );

    drop(hid);
    let dropped = Instant::now();
    drop(pad);
    wait_for("node removal", 3, || (!node.exists()).then_some(()));
    eprintln!("pad removed {:?} after drop", dropped.elapsed());
}

/// Two pads at once (two puck slots): two distinct hidraw nodes, both gone after drop.
#[test]
fn two_pads_at_once() {
    if !usable() {
        return;
    }
    let mk = |i: u8| PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x01, i],
        index: i,
        ..PadConfig::default()
    };
    let a = Pad::create(&mk(0)).expect("pad 0");
    let b = Pad::create(&mk(1)).expect("pad 1");
    let na = wait_for("pad 0 node", 3, || find_hidraw("02-5c-9a-d0-01-00"));
    let nb = wait_for("pad 1 node", 3, || find_hidraw("02-5c-9a-d0-01-01"));
    assert_ne!(na, nb);
    eprintln!("two pads: {} and {}", na.display(), nb.display());
    drop(a);
    drop(b);
    wait_for("both removed", 3, || {
        (!na.exists() && !nb.exists()).then_some(())
    });
    eprintln!("two pads removed");
}
