//! Golden test: what a game sees through SDL must not depend on whether SDL reads the real
//! controller (its Triton driver) or our virtual pad (its SInput driver).
//!
//! Both sides are line-by-line ports of SDL `main` (2026-11-24):
//! - `triton_view`: `SDL_hidapi_steam_triton.c`, `HandleGenericState` + `HandleState`.
//! - `sinput_view`: `SDL_hidapi_sinput.c`, `HandleStatePacket`, applied to our packed bytes
//!   with the ranges our features reply declares.
//!
//! Buttons are compared by the SDL *gamepad* name a game sees ("a", "back", "paddle4", ...),
//! going through SDL's real mapping strings: [`SINPUT_MAPPING`] is copied verbatim from a live
//! SDL3 run against our pad (tools/sdl-check, 2026-11-24), and [`TRITON_MAPPING`] is SDL's
//! hard-coded Triton mapping (`SDL_gamepad.c`). An earlier version compared via the
//! `SINPUT_BUTTON_IDX_*` defines in `SDL_hidapi_sinput.c`, which SDL never uses for face
//! buttons, and so missed an A/B swap that the real SDL run caught.

use scpad_proto::sinput::{self, Features, GamepadType, pack_features, pack_input};
use scpad_proto::{Button, Imu, PadState, Power, Touch};

const PI: f32 = std::f32::consts::PI;
const G: f32 = 9.80665; // SDL_STANDARD_GRAVITY

/// The joystick-button part of the mapping SDL generated for our pad (live SDL3 3.5.0 run).
const SINPUT_MAPPING: &str = "a:b0,b:b1,x:b2,y:b3,leftstick:b4,rightstick:b5,leftshoulder:b6,rightshoulder:b7,misc3:b8,misc4:b9,paddle2:b10,paddle1:b11,start:b12,back:b13,guide:b14,misc1:b15,paddle4:b16,paddle3:b17,touchpad:b18,misc5:b19";

/// SDL's Triton joystick buttons -> gamepad names: the standard 0..=10 (a b x y back guide start
/// leftstick rightstick leftshoulder rightshoulder) plus `SDL_CreateMappingForHIDAPIGamepad`'s
/// Triton line.
const TRITON_MAPPING: &str = "a:b0,b:b1,x:b2,y:b3,back:b4,guide:b5,start:b6,leftstick:b7,rightstick:b8,leftshoulder:b9,rightshoulder:b10,misc1:b11,paddle1:b12,paddle2:b13,paddle3:b14,paddle4:b15,touchpad:b17,misc2:b16,misc3:b18,misc4:b19";

/// KNOWN GAP (needs the upstream SDL PR): SDL's generic SInput mapping names the second
/// touchpad click "misc5"; its Triton mapping calls the right pad click "misc2".
const KNOWN_RENAMES: [(&str, &str); 1] = [("misc5", "misc2")];

fn name_of(mapping: &'static str, joystick_button: u32) -> &'static str {
    let want = format!("b{joystick_button}");
    mapping
        .split(',')
        .find_map(|kv| {
            kv.split_once(':')
                .filter(|(_, b)| *b == want)
                .map(|(n, _)| n)
        })
        .unwrap_or_else(|| panic!("b{joystick_button} not in mapping"))
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Finger {
    down: bool,
    x: f32,
    y: f32,
    p: f32,
}

#[derive(Debug, Default)]
struct View {
    buttons: Vec<&'static str>,
    hat: u8, // SDL_HAT_UP 1, RIGHT 2, DOWN 4, LEFT 8
    // LEFTX, LEFTY, RIGHTX, RIGHTY, LEFT_TRIGGER, RIGHT_TRIGGER
    axes: [i16; 6],
    gyro: [f32; 3],
    accel: [f32; 3],
    touch: [Finger; 2],
    power: Option<(u8, i32)>, // (SDL_PowerState, percent)
}

/// SDL_SendJoystickAxis takes Sint16: an int argument is truncated, as C would.
fn sdl_axis(v: i32) -> i16 {
    v as i16
}

fn triton_view(s: &PadState) -> View {
    let mut v = View::default();
    let p = |b| s.pressed(b);
    // SDL_hidapi_steam_triton.c: controller bit -> SDL joystick button. SDL calls bit 14
    // TRITON_LBUTTON_MENU (-> BACK) and bit 6 TRITON_LBUTTON_VIEW (-> START); our names
    // for those bits are View (14) and Menu (6).
    for (b, joy) in [
        (Button::A, 0),
        (Button::B, 1),
        (Button::X, 2),
        (Button::Y, 3),
        (Button::View, 4),
        (Button::Steam, 5),
        (Button::Menu, 6),
        (Button::L3, 7),
        (Button::R3, 8),
        (Button::Lb, 9),
        (Button::Rb, 10),
        (Button::Qam, 11),
        (Button::R4, 12),
        (Button::L4, 13),
        (Button::R5, 14),
        (Button::L5, 15),
        (Button::RightPadClick, 16),
        (Button::LeftPadClick, 17),
        (Button::LeftTriggerClick, 18),
        (Button::RightTriggerClick, 19),
    ] {
        if p(b) {
            v.buttons.push(name_of(TRITON_MAPPING, joy));
        }
    }
    v.buttons.sort();
    if p(Button::DpadUp) {
        v.hat |= 1;
    }
    if p(Button::DpadDown) {
        v.hat |= 4;
    }
    if p(Button::DpadLeft) {
        v.hat |= 8;
    }
    if p(Button::DpadRight) {
        v.hat |= 2;
    }
    v.axes = [
        s.left_stick[0],
        sdl_axis(-(s.left_stick[1] as i32)),
        s.right_stick[0],
        sdl_axis(-(s.right_stick[1] as i32)),
        sdl_axis(s.left_trigger as i32 * 2 - 32768),
        sdl_axis(s.right_trigger as i32 * 2 - 32768),
    ];
    let gs = |x: i16| (x as f32 / 32768.0) * (2000.0 * (PI / 180.0));
    let a_s = |x: i16| (x as f32 / 32768.0) * 2.0 * G;
    let (g, a) = (s.imu.gyro, s.imu.accel);
    v.gyro = [
        gs(g[0]),
        gs(g[2]),
        -(g[1] as f32) / 32768.0 * (2000.0 * (PI / 180.0)),
    ];
    v.accel = [a_s(a[0]), a_s(a[2]), -(a[1] as f32) / 32768.0 * 2.0 * G];
    for (i, (t, touch)) in [
        (&s.left_pad, Button::LeftPadTouch),
        (&s.right_pad, Button::RightPadTouch),
    ]
    .into_iter()
    .enumerate()
    {
        if p(touch) {
            v.touch[i] = Finger {
                down: true,
                x: t.x as f32 / 65536.0 + 0.5,
                y: -(t.y as f32) / 65536.0 + 0.5,
                p: t.pressure as f32 / 32768.0,
            };
        }
    }
    // Triton reports battery in a separate message; map its states the same way.
    v.power = match s.power {
        Power::OnBattery(pc) => Some((1, pc as i32)),
        Power::Charging(pc) => Some((3, pc as i32)),
        Power::Charged => Some((4, 100)),
        Power::NoBattery => Some((2, 0)),
        Power::Unknown => None,
    };
    v
}

fn i16_at(d: &[u8], i: usize) -> i16 {
    i16::from_le_bytes([d[i], d[i + 1]])
}

fn u16_at(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}

fn sinput_view(data: &[u8; 64], features: &[u8; 64]) -> View {
    let f = &features[2..];
    let accel_range = u16_at(f, 8) as f32;
    let gyro_range = u16_at(f, 10) as f32;
    let gyro_scale = PI / 180.0 / (32768.0 / gyro_range); // CalculateGyroScale
    let accel_scale = G / (32768.0 / accel_range); // CalculateAccelScale

    let mut v = View::default();
    let bits = u32::from_le_bytes([data[3], data[4], data[5], data[6]]);
    let masks = u32::from_le_bytes([f[12], f[13], f[14], f[15]]);
    // SDL: walk the 32 bits, numbering joystick buttons contiguously over the usage masks,
    // with the 4 d-pad bits removed from the mask (they become the hat).
    let masks = masks & !0xF0;
    let mut joy = 0;
    for bit in 0..32 {
        if masks & (1 << bit) != 0 {
            if bits & (1 << bit) != 0 {
                let n = name_of(SINPUT_MAPPING, joy);
                let n = KNOWN_RENAMES
                    .iter()
                    .find(|(a, _)| *a == n)
                    .map_or(n, |(_, b)| *b);
                v.buttons.push(n);
            }
            joy += 1;
        }
    }
    v.buttons.sort();
    if bits & (1 << 4) != 0 {
        v.hat |= 1;
    }
    if bits & (1 << 5) != 0 {
        v.hat |= 4;
    }
    if bits & (1 << 6) != 0 {
        v.hat |= 8;
    }
    if bits & (1 << 7) != 0 {
        v.hat |= 2;
    }
    for (k, at) in [7, 9, 11, 13, 15, 17].into_iter().enumerate() {
        v.axes[k] = i16_at(data, at);
    }
    v.power = match data[1] {
        1 => Some((2, 0)),
        2 => Some((3, data[2].min(100) as i32)),
        3 => Some((4, 100)),
        4 => Some((1, data[2].min(100) as i32)),
        _ => None,
    };
    v.gyro = [
        -(i16_at(data, 29) as f32) * gyro_scale,
        i16_at(data, 33) as f32 * gyro_scale,
        -(i16_at(data, 31) as f32) * gyro_scale,
    ];
    v.accel = [
        -(i16_at(data, 23) as f32) * accel_scale,
        i16_at(data, 27) as f32 * accel_scale,
        -(i16_at(data, 25) as f32) * accel_scale,
    ];
    for (i, at) in [35usize, 41].into_iter().enumerate() {
        let p = u16_at(data, at + 4);
        if p > 0 {
            v.touch[i] = Finger {
                down: true,
                x: i16_at(data, at) as f32 / 65536.0 + 0.5,
                y: i16_at(data, at + 2) as f32 / 65536.0 + 0.5,
                p: p as f32 / 32768.0,
            };
        }
    }
    v
}

fn close(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

/// One LSB of each sensor, the most `flip(-32768) = 32767` can move a value.
const GYRO_LSB: f32 = 2000.0 * (PI / 180.0) / 32768.0 * 1.01;
const ACCEL_LSB: f32 = 2.0 * G / 32768.0 * 1.01;

fn assert_same(s: &PadState) {
    let features = pack_features(&Features {
        gamepad_type: GamepadType::Steam,
        serial: [0; 6],
    });
    let t = triton_view(s);
    let si = sinput_view(&pack_input(s), &features);
    assert_eq!(si.buttons, t.buttons, "buttons, state {s:?}");
    assert_eq!(si.hat, t.hat, "hat");
    for k in 0..6 {
        // SDL's Triton driver negates Y in int and truncates: -(-32768) becomes -32768 there.
        // We saturate to 32767 instead (the physically right answer); allow that one case.
        let triton_wraps =
            k == 1 && s.left_stick[1] == i16::MIN || k == 3 && s.right_stick[1] == i16::MIN;
        if triton_wraps {
            assert_eq!(si.axes[k], i16::MAX);
        } else {
            assert_eq!(si.axes[k], t.axes[k], "axis {k}, state {s:?}");
        }
    }
    if s.imu != Imu::default() {
        for k in 0..3 {
            assert!(
                close(si.gyro[k], t.gyro[k], GYRO_LSB),
                "gyro {k}: {} vs {}",
                si.gyro[k],
                t.gyro[k]
            );
            assert!(
                close(si.accel[k], t.accel[k], ACCEL_LSB),
                "accel {k}: {} vs {}",
                si.accel[k],
                t.accel[k]
            );
        }
    }
    for k in 0..2 {
        let (a, b) = (si.touch[k], t.touch[k]);
        assert_eq!(a.down, b.down, "touch {k} down");
        if b.down {
            let y_tol = 1.0 / 65536.0 + f32::EPSILON; // flip(-32768) again
            assert!(
                close(a.x, b.x, 1e-6) && close(a.y, b.y, y_tol),
                "touch {k} xy {a:?} vs {b:?}"
            );
            // We send pressure >= 1 while touched (SInput's "down" is p > 0).
            assert!(
                close(a.p, b.p, 1.0 / 32768.0 + 1e-7),
                "touch {k} p {a:?} vs {b:?}"
            );
        }
    }
    assert_eq!(si.power, t.power, "power");
}

/// xorshift32: deterministic, no dependencies.
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    fn i16(&mut self) -> i16 {
        self.next() as i16
    }
}

#[test]
fn every_single_button() {
    for b in Button::ALL {
        let mut s = PadState::default();
        s.set(b, true);
        assert_same(&s);
    }
}

#[test]
fn edges() {
    for v in [i16::MIN, -1, 0, 1, i16::MAX] {
        let mut s = PadState {
            left_stick: [v, v],
            ..PadState::default()
        };
        s.right_stick = [v, v];
        s.left_trigger = v.max(0);
        s.right_trigger = v.max(0);
        s.imu = Imu {
            timestamp_us: 1,
            accel: [v; 3],
            gyro: [v; 3],
        };
        s.left_pad = Touch {
            x: v,
            y: v,
            pressure: v.max(0) as u16,
        };
        s.right_pad = Touch {
            x: v,
            y: v,
            pressure: 0,
        };
        s.set(Button::LeftPadTouch, true);
        s.set(Button::RightPadTouch, true);
        assert_same(&s);
    }
}

#[test]
fn power_states() {
    for p in [
        Power::Unknown,
        Power::NoBattery,
        Power::Charging(42),
        Power::Charged,
        Power::OnBattery(7),
    ] {
        assert_same(&PadState {
            power: p,
            ..PadState::default()
        });
    }
}

#[test]
fn random_states() {
    let mut r = Rng(0x5C9A_D001);
    for _ in 0..20_000 {
        let s = PadState {
            buttons: r.next() & ((1 << 30) - 1),
            left_stick: [r.i16(), r.i16()],
            right_stick: [r.i16(), r.i16()],
            left_trigger: (r.next() % 32768) as i16,
            right_trigger: (r.next() % 32768) as i16,
            left_pad: Touch {
                x: r.i16(),
                y: r.i16(),
                pressure: (r.next() % 32768) as u16,
            },
            right_pad: Touch {
                x: r.i16(),
                y: r.i16(),
                pressure: (r.next() % 32768) as u16,
            },
            imu: Imu {
                timestamp_us: r.next() | 1,
                accel: [r.i16(), r.i16(), r.i16()],
                gyro: [r.i16(), r.i16(), r.i16()],
            },
            power: Power::OnBattery((r.next() % 101) as u8),
        };
        assert_same(&s);
    }
}

#[test]
fn rumble_round_trip_matches_sdl_packing() {
    // SDL RumbleJoystick: low freq -> left, high -> right, amplitude = value >> 8, type 2.
    let (low, high) = (0xC812u16, 0x3400u16);
    let mut report = [0u8; sinput::COMMAND_REPORT_SIZE];
    report[0] = sinput::REPORT_ID_OUTPUT_CMDDAT;
    report[1] = sinput::CMD_HAPTIC;
    report[2] = 2;
    report[3] = (low >> 8) as u8;
    report[4] = 0;
    report[5] = (high >> 8) as u8;
    report[6] = 0;
    assert_eq!(
        sinput::parse_output(&report),
        Some(sinput::HostCommand::Rumble {
            left: 0xC8,
            right: 0x34
        })
    );
}
