//! Opt-in XInput mode (Windows only): what the scpad driver answers on the XUSB device
//! interface, the one XInput (`xinput1_4.dll`, `xinput9_1_0.dll`, `xinput1_3.dll`) reads.
//!
//! An XInput-mode pad has no HID device. The app sends [`pack_gamepad`] (the 12-byte
//! `XINPUT_GAMEPAD`) with `SUBMIT`; the driver keeps it and serves XInput's IOCTLs:
//!
//! - The host device registers the XUSB interface once and reports itself as a bus with
//!   [`SLOTS`] slots, as a wireless receiver does. XInput asks `GET_INFORMATION` for the slot
//!   count, then `GET_GAMEPAD_STATE` per slot, and takes a slot as a controller while its status
//!   byte is 1. The interface is enabled only while at least one XInput-mode pad exists.
//! - XInput rumble (`SET_GAMEPAD_STATE`) comes back to the app as an ordinary SInput rumble
//!   command, so `Pad::poll_output` is the same in both modes.
//!
//! Layouts follow the reverse-engineered XUSB protocol (OpenXinput, SharpXusb); we report
//! version 0x0101, which every XInput DLL speaks.

use crate::{Button, PadState};

/// `GUID_DEVINTERFACE_XUSB` {EC87F1E3-C13B-4100-B5F7-8B84D54260CB}.
pub const INTERFACE_GUID: (u32, u16, u16, [u8; 8]) = (
    0xEC87_F1E3,
    0xC13B,
    0x4100,
    [0xB5, 0xF7, 0x8B, 0x84, 0xD5, 0x42, 0x60, 0xCB],
);

const FILE_DEVICE_XUSB: u32 = 0x8000;
const FILE_READ_ACCESS: u32 = 1;
const FILE_WRITE_ACCESS: u32 = 2;

const fn xusb_ctl(function: u32, access: u32) -> u32 {
    (FILE_DEVICE_XUSB << 16) | (access << 14) | (function << 2)
}

pub const IOCTL_GET_INFORMATION: u32 = xusb_ctl(0x800, FILE_READ_ACCESS);
pub const IOCTL_GET_CAPABILITIES: u32 = xusb_ctl(0x801, FILE_READ_ACCESS | FILE_WRITE_ACCESS);
pub const IOCTL_GET_LED_STATE: u32 = xusb_ctl(0x802, FILE_READ_ACCESS | FILE_WRITE_ACCESS);
pub const IOCTL_GET_GAMEPAD_STATE: u32 = xusb_ctl(0x803, FILE_READ_ACCESS | FILE_WRITE_ACCESS);
pub const IOCTL_SET_GAMEPAD_STATE: u32 = xusb_ctl(0x804, FILE_WRITE_ACCESS);
pub const IOCTL_POWER_DOWN: u32 = xusb_ctl(0x807, FILE_WRITE_ACCESS);

/// The XUSB protocol version the driver reports and answers in.
pub const XUSB_VERSION: u16 = 0x0101;

/// XInput-mode pads at once (XInput itself has four user slots).
pub const SLOTS: u8 = 4;

/// `XINPUT_GAMEPAD`: buttons u16, left/right trigger u8, LX, LY, RX, RY i16, little-endian.
pub const GAMEPAD_SIZE: usize = 12;

/// `XINPUT_GAMEPAD_*` button bits.
pub mod xbtn {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_THUMB: u16 = 0x0040;
    pub const RIGHT_THUMB: u16 = 0x0080;
    pub const LEFT_SHOULDER: u16 = 0x0100;
    pub const RIGHT_SHOULDER: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

/// Where each controller button goes in XInput; None = no XInput equivalent (grips, back
/// buttons, trackpads, QAM, touch sensors: the app maps those itself).
pub const fn xinput_bit(b: Button) -> Option<u16> {
    use Button::*;
    Some(match b {
        A => xbtn::A,
        B => xbtn::B,
        X => xbtn::X,
        Y => xbtn::Y,
        DpadUp => xbtn::DPAD_UP,
        DpadDown => xbtn::DPAD_DOWN,
        DpadLeft => xbtn::DPAD_LEFT,
        DpadRight => xbtn::DPAD_RIGHT,
        Menu => xbtn::START,
        View => xbtn::BACK,
        L3 => xbtn::LEFT_THUMB,
        R3 => xbtn::RIGHT_THUMB,
        Lb => xbtn::LEFT_SHOULDER,
        Rb => xbtn::RIGHT_SHOULDER,
        Steam => xbtn::GUIDE,
        _ => return None,
    })
}

/// 0..=32767 to XInput's 0..=255.
pub fn trigger_byte(v: i16) -> u8 {
    (v.max(0) >> 7) as u8
}

/// The `XINPUT_GAMEPAD` for a state. Sticks keep the controller's +Y-up convention, which is
/// XInput's too.
pub fn pack_gamepad(s: &PadState) -> [u8; GAMEPAD_SIZE] {
    let buttons = Button::ALL
        .iter()
        .filter(|b| s.pressed(**b))
        .filter_map(|b| xinput_bit(*b))
        .fold(0u16, |acc, bit| acc | bit);
    let mut g = [0u8; GAMEPAD_SIZE];
    g[0..2].copy_from_slice(&buttons.to_le_bytes());
    g[2] = trigger_byte(s.left_trigger);
    g[3] = trigger_byte(s.right_trigger);
    for (i, v) in [s.left_stick, s.right_stick]
        .concat()
        .into_iter()
        .enumerate()
    {
        g[4 + 2 * i..6 + 2 * i].copy_from_slice(&v.to_le_bytes());
    }
    g
}

/// The C declarations for the header (see [`crate::descriptor::c_header`]).
pub(crate) fn c_declarations() -> String {
    let (d1, d2, d3, d4) = INTERFACE_GUID;
    let d4: Vec<String> = d4.iter().map(|b| format!("0x{b:02X}")).collect();
    format!(
        r#"/* XInput mode (scpad-proto xinput.rs) */
#define SCPAD_OUTPUT_SINPUT 0
#define SCPAD_OUTPUT_XINPUT 1
#define SCPAD_XUSB_SLOTS {slots}
#define SCPAD_XUSB_VERSION 0x{ver:04X}
#define SCPAD_XUSB_GAMEPAD_SIZE {gsize}
#define SCPAD_XUSB_GUID_INIT {{ 0x{d1:08X}, 0x{d2:04X}, 0x{d3:04X}, {{ {d4} }} }}
#define SCPAD_IOCTL_XUSB_GET_INFORMATION   0x{info:08X}u
#define SCPAD_IOCTL_XUSB_GET_CAPABILITIES  0x{caps:08X}u
#define SCPAD_IOCTL_XUSB_GET_LED_STATE     0x{led:08X}u
#define SCPAD_IOCTL_XUSB_GET_GAMEPAD_STATE 0x{get:08X}u
#define SCPAD_IOCTL_XUSB_SET_GAMEPAD_STATE 0x{set:08X}u
#define SCPAD_IOCTL_XUSB_POWER_DOWN        0x{power:08X}u
/* XInput rumble is handed to the app as this SInput output report (sinput::parse_output):
 * {{ ID, HAPTIC, RUMBLE, left, 0, right, 0, ... }} */
#define SCPAD_SINPUT_OUTPUT_ID   0x{out_id:02X}
#define SCPAD_SINPUT_CMD_HAPTIC  0x{haptic:02X}
#define SCPAD_SINPUT_HAPTIC_RUMBLE 2
"#,
        slots = SLOTS,
        ver = XUSB_VERSION,
        gsize = GAMEPAD_SIZE,
        d4 = d4.join(", "),
        info = IOCTL_GET_INFORMATION,
        caps = IOCTL_GET_CAPABILITIES,
        led = IOCTL_GET_LED_STATE,
        get = IOCTL_GET_GAMEPAD_STATE,
        set = IOCTL_SET_GAMEPAD_STATE,
        power = IOCTL_POWER_DOWN,
        out_id = crate::sinput::REPORT_ID_OUTPUT_CMDDAT,
        haptic = crate::sinput::CMD_HAPTIC,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sinput::{HostCommand, parse_output};

    #[test]
    fn ioctl_codes_match_xinput() {
        assert_eq!(IOCTL_GET_INFORMATION, 0x8000_6000);
        assert_eq!(IOCTL_GET_CAPABILITIES, 0x8000_E004);
        assert_eq!(IOCTL_GET_LED_STATE, 0x8000_E008);
        assert_eq!(IOCTL_GET_GAMEPAD_STATE, 0x8000_E00C);
        assert_eq!(IOCTL_SET_GAMEPAD_STATE, 0x8000_A010);
        assert_eq!(IOCTL_POWER_DOWN, 0x8000_A01C);
    }

    #[test]
    fn gamepad_layout() {
        let mut s = PadState {
            left_stick: [-32768, 32767],
            right_stick: [100, -100],
            left_trigger: 32767,
            right_trigger: 128,
            ..PadState::default()
        };
        s.set(Button::A, true);
        s.set(Button::Menu, true);
        s.set(Button::Steam, true);
        s.set(Button::LeftGrip, true); // no XInput equivalent: dropped
        let g = pack_gamepad(&s);
        assert_eq!(
            u16::from_le_bytes([g[0], g[1]]),
            xbtn::A | xbtn::START | xbtn::GUIDE
        );
        assert_eq!((g[2], g[3]), (255, 1));
        assert_eq!(i16::from_le_bytes([g[4], g[5]]), -32768);
        assert_eq!(i16::from_le_bytes([g[6], g[7]]), 32767);
        assert_eq!(i16::from_le_bytes([g[8], g[9]]), 100);
        assert_eq!(i16::from_le_bytes([g[10], g[11]]), -100);
        assert_eq!(pack_gamepad(&PadState::default()), [0; GAMEPAD_SIZE]);
        assert_eq!(trigger_byte(-1), 0);
    }

    #[test]
    fn every_xinput_button_once() {
        let bits: Vec<u16> = Button::ALL.iter().filter_map(|b| xinput_bit(*b)).collect();
        assert_eq!(bits.len(), 15);
        assert_eq!(bits.iter().fold(0, |a, b| a | b), 0xF7FF);
    }

    /// The report the driver builds for XInput rumble parses as plain rumble.
    #[test]
    fn driver_rumble_report_parses() {
        let mut r = [0u8; crate::sinput::COMMAND_REPORT_SIZE];
        r[..7].copy_from_slice(&[
            crate::sinput::REPORT_ID_OUTPUT_CMDDAT,
            crate::sinput::CMD_HAPTIC,
            2,
            0x80,
            0,
            0x40,
            0,
        ]);
        assert_eq!(
            parse_output(&r),
            Some(HostCommand::Rumble {
                left: 0x80,
                right: 0x40
            })
        );
    }
}
