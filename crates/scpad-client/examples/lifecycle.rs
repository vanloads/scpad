//! Contributor tool: pad lifecycle checks that need a separate process. Prints progress after
//! every call.
//!
//!   lifecycle hold      create a pad, keep it for 20 s, unplug (time to look at it from outside;
//!                       driver/windows/check-pad.ps1 uses this)
//!   lifecycle exit      create a pad, then exit without dropping it (crash-style cleanup: the
//!                       pad must disappear anyway)
//!   lifecycle identity  (Windows) create, list what Windows calls the pad, unplug, recreate with
//!                       the same serial and list again; fails unless the ids match

use scpad_client::{Pad, PadConfig, probe};
use std::io::Write;
use std::time::{Duration, Instant};

fn say(start: Instant, msg: &str) {
    println!("[{:>6} ms] {msg}", start.elapsed().as_millis());
    let _ = std::io::stdout().flush();
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let t = Instant::now();
    say(t, &format!("{mode}: probe -> {:?}", probe()));
    if mode == "identity" {
        identity(t);
        return;
    }
    if mode != "hold" && mode != "exit" {
        eprintln!("usage: lifecycle hold|exit|identity");
        std::process::exit(2);
    }
    let pad = match Pad::create(&PadConfig::default()) {
        Ok(pad) => pad,
        Err(e) => {
            say(t, &format!("Pad::create failed: {e}"));
            std::process::exit(1);
        }
    };
    say(t, "pad created");
    std::thread::sleep(Duration::from_secs(3));
    if mode == "exit" {
        say(t, "exiting WITHOUT dropping the pad");
        std::process::exit(0);
    }
    std::thread::sleep(Duration::from_secs(17));
    say(t, "held the pad for 20 s, dropping it");
    drop(pad);
    say(t, "pad dropped");
}

/// What Windows calls our devices right now: every present scpad or VHF device, with its
/// container id.
#[cfg(windows)]
fn list_devices(t: Instant, label: &str) -> String {
    let ps = "Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like '*scpad*' -or \
        $_.InstanceId -like '*HID_DEVICE_SYSTEM_VHF*' } | \
        ForEach-Object { $c = (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName \
        DEVPKEY_Device_ContainerId).Data; \"$($_.InstanceId) | container $c | $($_.FriendlyName)\" } | Sort-Object";
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", ps])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    say(t, &format!("devices {label}:\n{out}"));
    out
}

#[cfg(windows)]
fn identity(t: Instant) {
    let cfg = PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x0d, 0x01],
        ..PadConfig::default()
    };
    let mut runs = Vec::new();
    for round in 1..=2 {
        let pad = Pad::create(&cfg).expect("create");
        std::thread::sleep(Duration::from_secs(3));
        runs.push(list_devices(t, &format!("round {round} (pad present)")));
        drop(pad);
        std::thread::sleep(Duration::from_secs(3));
    }
    if runs[0] != runs[1] || runs[0].trim().is_empty() {
        say(t, "IDENTITY CHANGED between rounds (or no pad listed)");
        std::process::exit(1);
    }
    say(t, "IDENTITY STABLE: same ids both rounds");
}

#[cfg(not(windows))]
fn identity(t: Instant) {
    say(t, "identity is Windows-only");
}
