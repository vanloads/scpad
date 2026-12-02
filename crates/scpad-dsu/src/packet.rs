//! DSU wire format (pure data). All little-endian. Layout and conventions were read from the
//! protocol description (github.com/v1993/cemuhook-protocol), from servers (DS4Windows, BetterJoy,
//! joycond-cemuhook) and from clients (Eden, Azahar, Dolphin). Every packet:
//!
//! | offset | field                                                              |
//! |--------|--------------------------------------------------------------------|
//! | 0      | magic `DSUS` (server) / `DSUC` (client)                            |
//! | 4      | u16 protocol version 1001                                          |
//! | 6      | u16 length = packet size - 16 (includes the message type)          |
//! | 8      | u32 CRC-32 (zlib) of the whole packet with this field zeroed       |
//! | 12     | u32 sender id                                                      |
//! | 16     | u32 message type                                                   |

use scpad_proto::descriptor::crc32;
use scpad_proto::{Button, PadState, Power, Touch};

pub const PORT: u16 = 26760;
pub const VERSION: u16 = 1001;
pub const SLOTS: usize = 4;

pub const MSG_VERSION: u32 = 0x10_0000;
pub const MSG_PORT_INFO: u32 = 0x10_0001;
pub const MSG_PAD_DATA: u32 = 0x10_0002;

pub const PAD_DATA_SIZE: usize = 100;
pub const PORT_INFO_SIZE: usize = 32;
pub const VERSION_SIZE: usize = 22;

/// What a slot says about itself (port info, and the first bytes of pad data).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotInfo {
    pub slot: u8,
    pub connected: bool,
    pub mac: [u8; 6],
    pub battery: u8,
}

/// A request from a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Version,
    /// Port info for these slots.
    PortInfo(Vec<u8>),
    /// Pad data subscription: all slots, one slot, or the slot with this MAC.
    PadData {
        all: bool,
        slot: Option<u8>,
        mac: Option<[u8; 6]>,
    },
}

fn header(buf: &mut [u8], sender: u32, msg: u32) {
    buf[0..4].copy_from_slice(b"DSUS");
    buf[4..6].copy_from_slice(&VERSION.to_le_bytes());
    let len = (buf.len() - 16) as u16;
    buf[6..8].copy_from_slice(&len.to_le_bytes());
    buf[12..16].copy_from_slice(&sender.to_le_bytes());
    buf[16..20].copy_from_slice(&msg.to_le_bytes());
}

fn seal(buf: &mut [u8]) {
    buf[8..12].fill(0);
    let crc = crc32(buf);
    buf[8..12].copy_from_slice(&crc.to_le_bytes());
}

/// Checks magic, version, length and CRC; returns the message type.
pub fn check(buf: &[u8], magic: &[u8; 4]) -> Option<u32> {
    if buf.len() < 20 || &buf[0..4] != magic {
        return None;
    }
    if u16::from_le_bytes([buf[4], buf[5]]) != VERSION
        || u16::from_le_bytes([buf[6], buf[7]]) as usize != buf.len() - 16
    {
        return None;
    }
    let mut copy = buf.to_vec();
    copy[8..12].fill(0);
    if crc32(&copy) != u32::from_le_bytes(buf[8..12].try_into().ok()?) {
        return None;
    }
    Some(u32::from_le_bytes(buf[16..20].try_into().ok()?))
}

pub fn parse_request(buf: &[u8]) -> Option<Request> {
    match check(buf, b"DSUC")? {
        MSG_VERSION => Some(Request::Version),
        MSG_PORT_INFO if buf.len() >= 24 => {
            let n =
                i32::from_le_bytes(buf[20..24].try_into().ok()?).clamp(0, SLOTS as i32) as usize;
            let slots = buf
                .get(24..24 + n)?
                .iter()
                .copied()
                .filter(|&s| (s as usize) < SLOTS);
            Some(Request::PortInfo(slots.collect()))
        }
        MSG_PAD_DATA if buf.len() >= 28 => {
            let flags = buf[20];
            Some(Request::PadData {
                all: flags == 0,
                slot: (flags & 1 != 0).then_some(buf[21]),
                mac: (flags & 2 != 0).then(|| buf[22..28].try_into().unwrap()),
            })
        }
        _ => None,
    }
}

pub fn version_response(sender: u32) -> [u8; VERSION_SIZE] {
    let mut b = [0u8; VERSION_SIZE];
    header(&mut b, sender, MSG_VERSION);
    b[20..22].copy_from_slice(&VERSION.to_le_bytes());
    seal(&mut b);
    b
}

fn slot_fields(b: &mut [u8], s: &SlotInfo) {
    b[20] = s.slot;
    if s.connected {
        b[21] = 2; // connected
        b[22] = 2; // full gyro
        b[23] = 1; // USB
        b[24..30].copy_from_slice(&s.mac);
        b[30] = s.battery;
    }
}

pub fn port_info_response(sender: u32, s: &SlotInfo) -> [u8; PORT_INFO_SIZE] {
    let mut b = [0u8; PORT_INFO_SIZE];
    header(&mut b, sender, MSG_PORT_INFO);
    slot_fields(&mut b, s);
    seal(&mut b);
    b
}

/// DSU battery byte: 0 n/a, 1..=5 levels, 0xEE charging, 0xEF charged.
pub fn battery(p: Power) -> u8 {
    match p {
        Power::Unknown | Power::NoBattery => 0,
        Power::Charging(_) => 0xEE,
        Power::Charged => 0xEF,
        Power::OnBattery(pct) => 1 + (pct.min(100) as u16 * 4 / 100) as u8,
    }
}

/// Stick axis -32768..=32767 (+Y up) to DSU's 0..=255, 128 centre, larger = right / up.
pub fn stick(v: i16) -> u8 {
    ((v as i32 + 32768) >> 8) as u8
}

/// Trigger 0..=32767 to 0..=255.
pub fn trigger(v: i16) -> u8 {
    (v.max(0) >> 7) as u8
}

/// One trackpad to DSU touch coordinates: DS4's 0..=1919 x right, 0..=941 y down.
pub fn touch_xy(t: &Touch) -> (u16, u16) {
    let x = (t.x as i32 + 32768) as u32 * 1919 / 65535;
    let y = (32767 - t.y as i32) as u32 * 941 / 65535;
    (x as u16, y as u16)
}

/// Controller IMU (scpad's `Imu`, controller axes, ±2 g and ±2000 °/s over ±32768) to DSU accel
/// (g) and gyro (pitch, yaw, roll in °/s).
///
/// SDL's gamepad convention is (x, z, -y) of the controller axes (what scpad's SInput output
/// gives SDL). DSU is accel = -SDL accel in g, and gyro = (+pitch, -yaw, -roll) of SDL's gyro
/// (DS4Windows, Eden and Dolphin agree). Flat and face up reads accel (0, -1, 0).
pub fn motion(accel: [i16; 3], gyro: [i16; 3]) -> ([f32; 3], [f32; 3]) {
    let g = |v: i16| v as f32 / 16384.0;
    let dps = |v: i16| v as f32 * 2000.0 / 32768.0;
    let [ax, ay, az] = accel;
    let [gx, gy, gz] = gyro;
    ([-g(ax), -g(az), g(ay)], [dps(gx), -dps(gz), dps(gy)])
}

/// Per-slot values that change from packet to packet.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dynamic {
    pub counter: u32,
    pub timestamp_us: u64,
    /// DSU touch ids; a new id per new touch (Dolphin tracks deltas per id).
    pub touch_ids: [u8; 2],
}

const fn bit(s: &PadState, b: Button) -> bool {
    s.buttons & (1 << b as u32) != 0
}

pub fn pad_data(sender: u32, info: &SlotInfo, d: &Dynamic, s: &PadState) -> [u8; PAD_DATA_SIZE] {
    let mut b = [0u8; PAD_DATA_SIZE];
    header(&mut b, sender, MSG_PAD_DATA);
    slot_fields(&mut b, info);
    b[31] = info.connected as u8;
    b[32..36].copy_from_slice(&d.counter.to_le_bytes());

    let on = |x: Button| bit(s, x);
    let l2 = on(Button::LeftTriggerClick) || s.left_trigger > 16384;
    let r2 = on(Button::RightTriggerClick) || s.right_trigger > 16384;
    let mut b1 = 0u8;
    for (btn, mask) in [
        (Button::DpadLeft, 0x80),
        (Button::DpadDown, 0x40),
        (Button::DpadRight, 0x20),
        (Button::DpadUp, 0x10),
        (Button::Menu, 0x08),
        (Button::R3, 0x04),
        (Button::L3, 0x02),
        (Button::View, 0x01),
    ] {
        if on(btn) {
            b1 |= mask;
        }
    }
    // DS4 positions: Square = west (X), Cross = south (A), Circle = east (B), Triangle = north (Y).
    let mut b2 = (l2 as u8) | (r2 as u8) << 1;
    for (btn, mask) in [
        (Button::X, 0x80),
        (Button::A, 0x40),
        (Button::B, 0x20),
        (Button::Y, 0x10),
        (Button::Rb, 0x08),
        (Button::Lb, 0x04),
    ] {
        if on(btn) {
            b2 |= mask;
        }
    }
    b[36] = b1;
    b[37] = b2;
    b[38] = on(Button::Steam) as u8;
    b[39] = (on(Button::RightPadClick) || on(Button::LeftPadClick)) as u8;
    b[40] = stick(s.left_stick[0]);
    b[41] = stick(s.left_stick[1]);
    b[42] = stick(s.right_stick[0]);
    b[43] = stick(s.right_stick[1]);
    let full = |x: bool| if x { 255 } else { 0 };
    let analog = [
        full(on(Button::DpadLeft)),
        full(on(Button::DpadDown)),
        full(on(Button::DpadRight)),
        full(on(Button::DpadUp)),
        full(on(Button::X)),
        full(on(Button::A)),
        full(on(Button::B)),
        full(on(Button::Y)),
        full(on(Button::Rb)),
        full(on(Button::Lb)),
        trigger(s.right_trigger),
        trigger(s.left_trigger),
    ];
    b[44..56].copy_from_slice(&analog);

    // Touch 1 = right trackpad (Dolphin and Azahar read only this one), touch 2 = left.
    for (i, (pad, touched)) in [
        (&s.right_pad, on(Button::RightPadTouch)),
        (&s.left_pad, on(Button::LeftPadTouch)),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 56 + 6 * i;
        if touched {
            let (x, y) = touch_xy(pad);
            b[at] = 1;
            b[at + 1] = d.touch_ids[i];
            b[at + 2..at + 4].copy_from_slice(&x.to_le_bytes());
            b[at + 4..at + 6].copy_from_slice(&y.to_le_bytes());
        }
    }

    b[68..76].copy_from_slice(&d.timestamp_us.to_le_bytes());
    let (accel, gyro) = motion(s.imu.accel, s.imu.gyro);
    for (i, v) in accel.into_iter().chain(gyro).enumerate() {
        b[76 + 4 * i..80 + 4 * i].copy_from_slice(&v.to_le_bytes());
    }
    seal(&mut b);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32_at(b: &[u8], at: usize) -> f32 {
        f32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn sizes_lengths_and_crc() {
        let info = SlotInfo {
            slot: 1,
            connected: true,
            mac: [2, 0, 0, 0, 0, 1],
            battery: 5,
        };
        let p = pad_data(7, &info, &Dynamic::default(), &PadState::default());
        assert_eq!(u16::from_le_bytes([p[6], p[7]]), 84);
        assert_eq!(check(&p, b"DSUS"), Some(MSG_PAD_DATA));
        let pi = port_info_response(7, &info);
        assert_eq!(u16::from_le_bytes([pi[6], pi[7]]), 16);
        assert_eq!(check(&pi, b"DSUS"), Some(MSG_PORT_INFO));
        assert_eq!(&pi[20..24], &[1, 2, 2, 1]);
        let v = version_response(7);
        assert_eq!(u16::from_le_bytes([v[6], v[7]]), 6, "Eden wants exactly 6");
        let mut bad = p;
        bad[50] ^= 1;
        assert_eq!(check(&bad, b"DSUS"), None);
    }

    #[test]
    fn requests() {
        let mut r = [0u8; 28];
        r[0..4].copy_from_slice(b"DSUC");
        r[4..6].copy_from_slice(&VERSION.to_le_bytes());
        r[6..8].copy_from_slice(&12u16.to_le_bytes());
        r[16..20].copy_from_slice(&MSG_PAD_DATA.to_le_bytes());
        r[20] = 1;
        r[21] = 2;
        seal(&mut r);
        assert_eq!(
            parse_request(&r),
            Some(Request::PadData {
                all: false,
                slot: Some(2),
                mac: None
            })
        );
        r[16..20].copy_from_slice(&MSG_PORT_INFO.to_le_bytes());
        r[20..24].copy_from_slice(&4i32.to_le_bytes());
        r[24..28].copy_from_slice(&[0, 1, 2, 3]);
        seal(&mut r);
        assert_eq!(parse_request(&r), Some(Request::PortInfo(vec![0, 1, 2, 3])));
    }

    #[test]
    fn buttons_sticks_touch() {
        let mut s = PadState::default();
        s.set(Button::A, true);
        s.set(Button::View, true);
        s.set(Button::Steam, true);
        s.set(Button::RightPadTouch, true);
        s.left_stick = [32767, -32768];
        s.right_trigger = 32767;
        s.right_pad = Touch {
            x: 32767,
            y: 32767,
            pressure: 1,
        };
        let info = SlotInfo {
            slot: 0,
            connected: true,
            mac: [2, 0, 0, 0, 0, 1],
            battery: 0,
        };
        let d = Dynamic {
            touch_ids: [9, 0],
            ..Dynamic::default()
        };
        let p = pad_data(0, &info, &d, &s);
        assert_eq!(p[36], 0x01, "View = Share");
        assert_eq!(p[37], 0x40 | 0x02, "A = Cross, R2 from the trigger");
        assert_eq!(p[38], 1, "Steam = Home");
        assert_eq!((p[40], p[41]), (255, 0), "right, and down = small");
        assert_eq!((p[42], p[43]), (128, 128));
        assert_eq!(p[54], 255, "analog R2");
        assert_eq!(&p[56..58], &[1, 9], "touch 1 = right pad, active, id");
        assert_eq!(u16::from_le_bytes([p[58], p[59]]), 1919, "far right");
        assert_eq!(u16::from_le_bytes([p[60], p[61]]), 0, "top");
        assert_eq!(p[62], 0, "left pad not touched");
    }

    #[test]
    fn motion_matches_sdl() {
        // Flat, face up: SDL reads +1 g on +Y, from the controller's +Z. DSU reads -1 g on Y.
        let (a, _) = motion([0, 0, 16384], [0; 3]);
        assert_eq!(a, [0.0, -1.0, 0.0]);
        // Controller +X rotation at 100 °/s: SDL gyro +X (pitch) = DSU +pitch.
        let (_, g) = motion([0; 3], [1638, 0, 0]);
        assert!((g[0] - 99.98).abs() < 0.01 && g[1] == 0.0 && g[2] == 0.0);
        // Controller +Z rotation: SDL +Y (yaw, since SDL y = controller z), so DSU yaw is -.
        let (_, g) = motion([0; 3], [0, 0, 1638]);
        assert!(g[1] < 0.0);
        let p = pad_data(
            0,
            &SlotInfo {
                slot: 0,
                connected: true,
                mac: [0; 6],
                battery: 0,
            },
            &Dynamic::default(),
            &PadState {
                imu: scpad_proto::Imu {
                    timestamp_us: 0,
                    accel: [0, 0, 16384],
                    gyro: [0; 3],
                },
                ..PadState::default()
            },
        );
        assert_eq!(f32_at(&p, 80), -1.0);
    }

    #[test]
    fn battery_levels() {
        assert_eq!(battery(Power::OnBattery(0)), 1);
        assert_eq!(battery(Power::OnBattery(100)), 5);
        assert_eq!(battery(Power::Charging(50)), 0xEE);
        assert_eq!(battery(Power::Unknown), 0);
    }
}
