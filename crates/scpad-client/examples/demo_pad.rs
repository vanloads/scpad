//! Creates one virtual pad and plays a fixed script, printing any host commands (rumble).
//! Used with `tools/sdl-check` to see what a real SDL3 game sees.
//!
//! Script (seconds after start): 0-1 neutral; 1-3 "pose": A + L5 + View held, left stick
//! right/up, left trigger half, right pad touched top-right with pressure, gyro/accel set,
//! left grip touched (scpad capsense only); 3-6 neutral; then exit. The neutral part is long because
//! sdl_check reads its last state about 3.4 s after it opens the pad, and an unplugged pad reads
//! differently: SDL then puts an axis that jumped to the middle first back there, not at rest.
//!
//! `demo_pad hold [xinput]` (used by `tools/api-matrix`): neutral for 3 s, then the same pose held
//! until stdin closes (or 30 s), then neutral for 0.3 s and drop. `xinput` makes an XInput-mode pad.

use scpad_client::{Button, Imu, Output, Pad, PadConfig, PadState, Probe, Touch, probe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn main() {
    // `demo_pad sdl-config`: print the SDL_GAMECONTROLLERCONFIG value for this OS and exit.
    if std::env::args().nth(1).as_deref() == Some("sdl-config") {
        use scpad_client::sdl_mapping::{Platform, gamecontrollerconfig};
        let platform = if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        };
        println!("{}", gamecontrollerconfig(platform));
        return;
    }
    let p = probe();
    println!("probe: {p:?} - {}", p.explain());
    if !matches!(p, Probe::Available { .. }) {
        std::process::exit(1);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let hold = args.first().map(String::as_str) == Some("hold");
    let cfg = PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x00, 0x07],
        output: if hold && args.iter().any(|a| a == "xinput") {
            Output::XInput
        } else {
            Output::SInput
        },
        ..PadConfig::default()
    };
    let mut pad = Pad::create(&cfg).expect("create pad");
    println!("pad created");

    let mut pose = PadState::default();
    pose.set(Button::A, true);
    pose.set(Button::L5, true);
    pose.set(Button::View, true);
    pose.set(Button::RightPadTouch, true);
    pose.set(Button::LeftGrip, true);
    pose.left_stick = [16384, 16384]; // right and up
    pose.left_trigger = 16384; // half
    pose.right_pad = Touch {
        x: 16384,
        y: 16384,
        pressure: 8192,
    }; // top-right quarter
    pose.imu.accel = [0, 0, 8192]; // controller z = +0.5 g
    pose.imu.gyro = [1638, 0, 0]; // controller x = +100 dps

    // In hold mode, stdin closing ends the pose; the pad then goes neutral and is dropped.
    let stop = Arc::new(AtomicBool::new(false));
    if hold {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            stop.store(true, Ordering::Relaxed);
        });
    }
    let (pose_from, mut pose_until, mut end) = if hold {
        (3.0, 30.0, 30.3)
    } else {
        (1.0, 3.0, 6.0)
    };

    let start = Instant::now();
    let mut ts = 0u32;
    while start.elapsed().as_secs_f32() < end {
        let t = start.elapsed().as_secs_f32();
        if hold && pose_until > t && stop.load(Ordering::Relaxed) {
            pose_until = t;
            end = t + 0.3;
        }
        let mut s = if (pose_from..pose_until).contains(&t) {
            pose
        } else {
            PadState::default()
        };
        ts = ts.wrapping_add(4032);
        s.imu = Imu {
            timestamp_us: ts,
            ..s.imu
        };
        pad.send(&s).expect("send");
        while let Some(cmd) = pad.poll_output() {
            println!("{t:.2}s host command: {cmd:?}");
        }
        std::thread::sleep(Duration::from_micros(4032));
    }
    println!("done, dropping pad");
}
