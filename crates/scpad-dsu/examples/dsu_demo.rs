//! Serve a scripted pad on 127.0.0.1:26760 for 60 s, to check an emulator's DSU setup by hand:
//! the controller slowly tilts left and right (gyro and accel), a finger circles on the right
//! trackpad (touch 1), and A is pressed once a second.
//!
//!     cargo run -p scpad-dsu --example dsu_demo

use scpad_dsu::Server;
use scpad_proto::{Button, PadState, Touch};
use std::time::{Duration, Instant};

fn main() {
    let mut dsu =
        Server::bind_default().expect("bind 127.0.0.1:26760 (is another DSU server running?)");
    dsu.set_connected(0, [0x02, 0x5c, 0x9a, 0xd0, 0x00, 0x01]);
    println!(
        "DSU server on {}, slot 0, for 60 s",
        dsu.local_addr().unwrap()
    );
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        let t = start.elapsed().as_secs_f32();
        let mut s = PadState::default();
        // Roll back and forth: about ±90 °/s around the controller's long axis.
        let rate = (t * std::f32::consts::PI / 2.0).cos();
        s.imu.gyro = [0, (rate * 1475.0) as i16, 0];
        s.imu.accel = [0, 0, 16384]; // lying flat
        s.imu.timestamp_us = start.elapsed().as_micros() as u32;
        s.set(Button::RightPadTouch, true);
        s.right_pad = Touch {
            x: ((t * 2.0).cos() * 20000.0) as i16,
            y: ((t * 2.0).sin() * 20000.0) as i16,
            pressure: 8000,
        };
        s.set(Button::A, t.fract() < 0.2);
        dsu.update(0, &s).expect("dsu");
        if s.imu.timestamp_us / 1_000_000 != (s.imu.timestamp_us.saturating_sub(4032)) / 1_000_000 {
            println!("{:>4.0} s: {} client(s)", t, dsu.client_count());
        }
        std::thread::sleep(Duration::from_micros(4032));
    }
}
