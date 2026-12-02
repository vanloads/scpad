//! The SInput wire format, exactly as SDL's `src/joystick/hidapi/SDL_hidapi_sinput.c` reads it
//! (offsets, masks and maths checked against SDL `main`, 2026-11-24).
//!
//! - Input report 0x01 (64 bytes): power, 32 buttons, 2 sticks, 2 triggers, IMU, 2 touchpads.
//! - Input report 0x02 (64 bytes): command replies; we only answer FEATURES.
//! - Output report 0x03 (48 bytes): host commands (haptics, features request, player LED, RGB).
//!
//! Conversions are chosen so SDL's SInput driver produces the same SDL values as SDL's native
//! Steam Controller (Triton) driver does for the same controller state; the golden test in
//! `tests/sdl_golden.rs` proves it.
//!
//! scpad extension: byte 47 of report 0x01 (SInput padding, ignored by SDL) carries the
//! capacitive touch sensors that SInput has no field for. Only scpad-aware readers use it.

use crate::state::{
    ACCEL_RANGE_G, Button, GYRO_RANGE_DPS, POLL_INTERVAL_US, PadState, Power, Touch, flip,
};

pub const INPUT_REPORT_SIZE: usize = 64;
pub const COMMAND_REPORT_SIZE: usize = 48;

pub const REPORT_ID_INPUT: u8 = 0x01;
pub const REPORT_ID_INPUT_CMDDAT: u8 = 0x02;
pub const REPORT_ID_OUTPUT_CMDDAT: u8 = 0x03;

pub const CMD_HAPTIC: u8 = 0x01;
pub const CMD_FEATURES: u8 = 0x02;
pub const CMD_PLAYER_LED: u8 = 0x03;
pub const CMD_JOYSTICK_RGB: u8 = 0x04;

/// Byte offsets in input report 0x01 (SDL's `SINPUT_REPORT_IDX_*`).
pub mod idx {
    pub const PLUG_STATUS: usize = 1;
    pub const CHARGE_LEVEL: usize = 2;
    pub const BUTTONS: usize = 3;
    pub const LEFT_X: usize = 7;
    pub const LEFT_Y: usize = 9;
    pub const RIGHT_X: usize = 11;
    pub const RIGHT_Y: usize = 13;
    pub const LEFT_TRIGGER: usize = 15;
    pub const RIGHT_TRIGGER: usize = 17;
    pub const IMU_TIMESTAMP: usize = 19;
    pub const ACCEL_X: usize = 23;
    pub const GYRO_X: usize = 29;
    pub const TOUCH1_X: usize = 35;
    pub const TOUCH2_X: usize = 41;
    /// scpad extension (SInput padding): capacitive touch bits, see [`super::capsense`].
    pub const SCPAD_CAPSENSE: usize = 47;
}

/// Bits of the scpad capsense byte (report 0x01, byte 47).
pub mod capsense {
    pub const LEFT_STICK: u8 = 0x01;
    pub const RIGHT_STICK: u8 = 0x02;
    pub const LEFT_GRIP: u8 = 0x04;
    pub const RIGHT_GRIP: u8 = 0x08;
}

/// SInput button indices (bit i of the 32-bit field at byte 3).
///
/// Face buttons follow what games actually get: SDL's generated SInput mapping
/// (`SDL_SInputStylesMapExtraction`) assigns the first four buttons to a, b, x, y, i.e.
/// South, East, West, North. The `SINPUT_BUTTON_IDX_EAST = 0, SOUTH = 1, ...` defines in
/// `SDL_hidapi_sinput.c` disagree but are not used for face buttons. Verified with a real SDL3
/// run (tools/sdl-check, 2026-11-24): with the defines' order, pressing A showed up as "b".
pub mod sbtn {
    pub const SOUTH: u32 = 0;
    pub const EAST: u32 = 1;
    pub const WEST: u32 = 2;
    pub const NORTH: u32 = 3;
    pub const DPAD_UP: u32 = 4;
    pub const DPAD_DOWN: u32 = 5;
    pub const DPAD_LEFT: u32 = 6;
    pub const DPAD_RIGHT: u32 = 7;
    pub const LEFT_STICK: u32 = 8;
    pub const RIGHT_STICK: u32 = 9;
    pub const LEFT_BUMPER: u32 = 10;
    pub const RIGHT_BUMPER: u32 = 11;
    pub const LEFT_TRIGGER: u32 = 12;
    pub const RIGHT_TRIGGER: u32 = 13;
    pub const LEFT_PADDLE1: u32 = 14;
    pub const RIGHT_PADDLE1: u32 = 15;
    pub const START: u32 = 16;
    pub const BACK: u32 = 17;
    pub const GUIDE: u32 = 18;
    pub const CAPTURE: u32 = 19;
    pub const LEFT_PADDLE2: u32 = 20;
    pub const RIGHT_PADDLE2: u32 = 21;
    pub const TOUCHPAD1: u32 = 22;
    pub const TOUCHPAD2: u32 = 23;
}

/// Where each controller button goes in SInput; None = not an SInput button (capsense).
/// Pad touch is not a button in SInput: it is "pressure > 0" on the touchpad.
pub const fn sinput_bit(b: Button) -> Option<u32> {
    use Button::*;
    Some(match b {
        A => sbtn::SOUTH,
        B => sbtn::EAST,
        X => sbtn::WEST,
        Y => sbtn::NORTH,
        DpadUp => sbtn::DPAD_UP,
        DpadDown => sbtn::DPAD_DOWN,
        DpadLeft => sbtn::DPAD_LEFT,
        DpadRight => sbtn::DPAD_RIGHT,
        L3 => sbtn::LEFT_STICK,
        R3 => sbtn::RIGHT_STICK,
        Lb => sbtn::LEFT_BUMPER,
        Rb => sbtn::RIGHT_BUMPER,
        LeftTriggerClick => sbtn::LEFT_TRIGGER,
        RightTriggerClick => sbtn::RIGHT_TRIGGER,
        L4 => sbtn::LEFT_PADDLE1,
        R4 => sbtn::RIGHT_PADDLE1,
        L5 => sbtn::LEFT_PADDLE2,
        R5 => sbtn::RIGHT_PADDLE2,
        Menu => sbtn::START,
        View => sbtn::BACK,
        Steam => sbtn::GUIDE,
        Qam => sbtn::CAPTURE,
        LeftPadClick => sbtn::TOUCHPAD1,
        RightPadClick => sbtn::TOUCHPAD2,
        LeftStickTouch | RightStickTouch | LeftPadTouch | RightPadTouch | LeftGrip | RightGrip => {
            return None;
        }
    })
}

/// The usage masks we declare: every button in bytes 0..=2 (24 buttons), none of POWER/MISC.
pub const USAGE_MASKS: [u8; 4] = [0xFF, 0xFF, 0xFF, 0x00];

fn put_i16(r: &mut [u8], at: usize, v: i16) {
    r[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

/// Controller trigger 0..=32767 to SInput's signed axis (SDL's Triton driver: `v * 2 - 32768`).
pub fn trigger_axis(v: i16) -> i16 {
    let v = v.max(0) as i32;
    (v * 2 - 32768) as i16
}

/// Controller IMU axes to SInput raw axes: (-x, y, z). SDL's SInput driver then applies
/// (-X, Z, -Y), giving (x, z, -y): the same as its Triton driver.
pub fn imu_axes(v: [i16; 3]) -> [i16; 3] {
    [flip(v[0]), v[1], v[2]]
}

/// One trackpad: x as is, y flipped (SInput is down-positive), and pressure at least 1 while
/// touched because SDL treats pressure > 0 as "finger down". Untouched: all zero.
pub fn touch_fields(t: &Touch, touched: bool) -> (i16, i16, u16) {
    if touched {
        (t.x, flip(t.y), t.pressure.clamp(1, 32767))
    } else {
        (0, 0, 0)
    }
}

/// SInput plug status and charge level.
pub fn power_fields(p: Power) -> (u8, u8) {
    match p {
        Power::Unknown => (0, 0),
        Power::NoBattery => (1, 0),
        Power::Charging(pc) => (2, pc.min(100)),
        Power::Charged => (3, 100),
        Power::OnBattery(pc) => (4, pc.min(100)),
    }
}

/// The 32-bit SInput button field for a state.
pub fn button_field(s: &PadState) -> u32 {
    Button::ALL
        .iter()
        .filter(|b| s.pressed(**b))
        .filter_map(|b| sinput_bit(*b))
        .fold(0, |acc, bit| acc | (1 << bit))
}

/// Input report 0x01 for a state.
pub fn pack_input(s: &PadState) -> [u8; INPUT_REPORT_SIZE] {
    let mut r = [0u8; INPUT_REPORT_SIZE];
    r[0] = REPORT_ID_INPUT;
    let (plug, charge) = power_fields(s.power);
    r[idx::PLUG_STATUS] = plug;
    r[idx::CHARGE_LEVEL] = charge;
    r[idx::BUTTONS..idx::BUTTONS + 4].copy_from_slice(&button_field(s).to_le_bytes());

    put_i16(&mut r, idx::LEFT_X, s.left_stick[0]);
    put_i16(&mut r, idx::LEFT_Y, flip(s.left_stick[1]));
    put_i16(&mut r, idx::RIGHT_X, s.right_stick[0]);
    put_i16(&mut r, idx::RIGHT_Y, flip(s.right_stick[1]));
    put_i16(&mut r, idx::LEFT_TRIGGER, trigger_axis(s.left_trigger));
    put_i16(&mut r, idx::RIGHT_TRIGGER, trigger_axis(s.right_trigger));

    r[idx::IMU_TIMESTAMP..idx::IMU_TIMESTAMP + 4]
        .copy_from_slice(&s.imu.timestamp_us.to_le_bytes());
    for (i, v) in imu_axes(s.imu.accel).into_iter().enumerate() {
        put_i16(&mut r, idx::ACCEL_X + 2 * i, v);
    }
    for (i, v) in imu_axes(s.imu.gyro).into_iter().enumerate() {
        put_i16(&mut r, idx::GYRO_X + 2 * i, v);
    }

    let pads = [
        (idx::TOUCH1_X, &s.left_pad, s.pressed(Button::LeftPadTouch)),
        (
            idx::TOUCH2_X,
            &s.right_pad,
            s.pressed(Button::RightPadTouch),
        ),
    ];
    for (at, t, touched) in pads {
        let (x, y, p) = touch_fields(t, touched);
        put_i16(&mut r, at, x);
        put_i16(&mut r, at + 2, y);
        put_i16(&mut r, at + 4, p as i16); // 0..=32767
    }

    let mut cs = 0;
    for (b, bit) in [
        (Button::LeftStickTouch, capsense::LEFT_STICK),
        (Button::RightStickTouch, capsense::RIGHT_STICK),
        (Button::LeftGrip, capsense::LEFT_GRIP),
        (Button::RightGrip, capsense::RIGHT_GRIP),
    ] {
        if s.pressed(b) {
            cs |= bit;
        }
    }
    r[idx::SCPAD_CAPSENSE] = cs;
    r
}

/// SDL's gamepad type for the features reply (`SDL_GamepadType` in SDL3's `SDL_gamepad.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum GamepadType {
    Standard = 1,
    Xbox360 = 2,
    XboxOne = 3,
    Ps4 = 5,
    Ps5 = 6,
    SwitchPro = 7,
    #[default]
    Steam = 12,
}

/// What the device declares about itself in the features reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    pub gamepad_type: GamepadType,
    /// Shown by SDL as the serial ("aa-bb-cc-dd-ee-ff"); keeps player slots stable.
    pub serial: [u8; 6],
}

/// SInput's own protocol version we speak (features reply bytes 0..2).
pub const SINPUT_PROTOCOL_VERSION: u16 = 1;

/// Feature flag bits, features reply byte 2 (SDL `ProcessSDLFeaturesResponse`).
pub mod feat {
    pub const RUMBLE: u8 = 0x01;
    pub const PLAYER_LEDS: u8 = 0x02;
    pub const ACCEL: u8 = 0x04;
    pub const GYRO: u8 = 0x08;
    pub const LEFT_STICK: u8 = 0x10;
    pub const RIGHT_STICK: u8 = 0x20;
    pub const LEFT_TRIGGER: u8 = 0x40;
    pub const RIGHT_TRIGGER: u8 = 0x80;
    // byte 3
    pub const TOUCHPAD: u8 = 0x01;
    pub const RGB: u8 = 0x02;
    pub const HANDHELD: u8 = 0x04;
}

/// Input report 0x02 answering the FEATURES command.
/// No player LEDs or RGB: the controller has neither, so we don't claim them.
pub fn pack_features(f: &Features) -> [u8; INPUT_REPORT_SIZE] {
    let mut r = [0u8; INPUT_REPORT_SIZE];
    r[0] = REPORT_ID_INPUT_CMDDAT;
    r[1] = CMD_FEATURES;
    let b = &mut r[2..];
    b[0..2].copy_from_slice(&SINPUT_PROTOCOL_VERSION.to_le_bytes());
    b[2] = feat::RUMBLE
        | feat::ACCEL
        | feat::GYRO
        | feat::LEFT_STICK
        | feat::RIGHT_STICK
        | feat::LEFT_TRIGGER
        | feat::RIGHT_TRIGGER;
    b[3] = feat::TOUCHPAD;
    b[4] = f.gamepad_type as u8;
    b[5] = 0; // face style 0 (SDL default) and sub-product 0
    b[6..8].copy_from_slice(&POLL_INTERVAL_US.to_le_bytes());
    b[8..10].copy_from_slice(&ACCEL_RANGE_G.to_le_bytes());
    b[10..12].copy_from_slice(&GYRO_RANGE_DPS.to_le_bytes());
    b[12..16].copy_from_slice(&USAGE_MASKS);
    b[16] = 2; // touchpads
    b[17] = 1; // fingers per touchpad
    b[18..24].copy_from_slice(&f.serial);
    r
}

/// A command the host sent in output report 0x03.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostCommand {
    /// Answer with [`pack_features`] (input report 0x02).
    FeaturesRequest,
    /// Classic rumble (SInput haptic type 2): motor amplitudes 0..=255.
    Rumble {
        left: u8,
        right: u8,
    },
    /// SInput haptic type 1: two frequency/amplitude pairs per side.
    Precise {
        left: [(u16, u16); 2],
        right: [(u16, u16); 2],
    },
    /// SDL's player number (1-based; 0 = none).
    PlayerLed(u8),
    Rgb([u8; 3]),
}

/// Parse an output report 0x03 (with its report id at byte 0). None for anything else.
pub fn parse_output(r: &[u8]) -> Option<HostCommand> {
    if r.len() < 3 || r[0] != REPORT_ID_OUTPUT_CMDDAT {
        return None;
    }
    let u16_at = |i: usize| r.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    Some(match r[1] {
        CMD_FEATURES => HostCommand::FeaturesRequest,
        CMD_HAPTIC => match r[2] {
            2 if r.len() >= 7 => HostCommand::Rumble {
                left: r[3],
                right: r[5],
            },
            1 if r.len() >= 19 => {
                let pair = |i| (u16_at(i).unwrap(), u16_at(i + 2).unwrap());
                HostCommand::Precise {
                    left: [pair(3), pair(7)],
                    right: [pair(11), pair(15)],
                }
            }
            _ => return None,
        },
        CMD_PLAYER_LED => HostCommand::PlayerLed(r[2]),
        CMD_JOYSTICK_RGB if r.len() >= 5 => HostCommand::Rgb([r[2], r[3], r[4]]),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_real_button_has_a_distinct_bit_inside_the_mask() {
        let mask = u32::from_le_bytes(USAGE_MASKS);
        let bits: Vec<u32> = Button::ALL.iter().filter_map(|b| sinput_bit(*b)).collect();
        assert_eq!(bits.len(), 24);
        assert_eq!(bits.iter().collect::<HashSet<_>>().len(), 24);
        for b in bits {
            assert!(mask & (1 << b) != 0);
        }
    }

    #[test]
    fn neutral_report() {
        let r = pack_input(&PadState::default());
        assert_eq!(r[0], 1);
        assert_eq!(&r[3..7], &[0, 0, 0, 0]);
        assert_eq!(
            i16::from_le_bytes([r[15], r[16]]),
            -32768,
            "released trigger"
        );
        assert!(r[19..].iter().all(|b| *b == 0));
    }

    #[test]
    fn triggers_and_extremes() {
        assert_eq!(trigger_axis(0), -32768);
        assert_eq!(trigger_axis(32767), 32766);
        assert_eq!(trigger_axis(-5), -32768);
        let s = PadState {
            left_stick: [i16::MIN, i16::MIN],
            ..PadState::default()
        };
        let r = pack_input(&s);
        assert_eq!(i16::from_le_bytes([r[7], r[8]]), i16::MIN);
        assert_eq!(
            i16::from_le_bytes([r[9], r[10]]),
            i16::MAX,
            "flip saturates"
        );
    }

    #[test]
    fn capsense_goes_to_the_scpad_byte_only() {
        let mut s = PadState::default();
        s.set(Button::LeftGrip, true);
        s.set(Button::RightStickTouch, true);
        let r = pack_input(&s);
        assert_eq!(&r[3..7], &[0, 0, 0, 0]);
        assert_eq!(
            r[idx::SCPAD_CAPSENSE],
            capsense::LEFT_GRIP | capsense::RIGHT_STICK
        );
    }

    #[test]
    fn features_reply_layout() {
        let r = pack_features(&Features {
            gamepad_type: GamepadType::Steam,
            serial: [1, 2, 3, 4, 5, 6],
        });
        assert_eq!((r[0], r[1]), (0x02, 0x02));
        let b = &r[2..];
        assert_eq!(b[2], 0xFD);
        assert_eq!(b[3], 0x01);
        assert_eq!(b[4], 12);
        assert_eq!(u16::from_le_bytes([b[6], b[7]]), 4032);
        assert_eq!(u16::from_le_bytes([b[8], b[9]]), 2);
        assert_eq!(u16::from_le_bytes([b[10], b[11]]), 2000);
        assert_eq!(&b[12..16], &[0xFF, 0xFF, 0xFF, 0x00]);
        assert_eq!((b[16], b[17]), (2, 1));
        assert_eq!(&b[18..24], &[1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn output_commands() {
        let mut r = [0u8; COMMAND_REPORT_SIZE];
        r[0] = 3;
        r[1] = CMD_FEATURES;
        assert_eq!(parse_output(&r), Some(HostCommand::FeaturesRequest));
        r[1] = CMD_HAPTIC;
        r[2..7].copy_from_slice(&[2, 200, 0, 50, 1]);
        assert_eq!(
            parse_output(&r),
            Some(HostCommand::Rumble {
                left: 200,
                right: 50
            })
        );
        r[1] = CMD_PLAYER_LED;
        r[2] = 3;
        assert_eq!(parse_output(&r), Some(HostCommand::PlayerLed(3)));
        r[0] = 1;
        assert_eq!(parse_output(&r), None);
        assert_eq!(parse_output(&[3]), None);
    }
}
