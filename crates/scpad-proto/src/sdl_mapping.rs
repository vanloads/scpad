//! SDL gamepad mappings for apps whose SDL can't read a pad natively: SDL2 games, and SDL3 builds
//! older than 3.4 (no SInput driver). Those see the pad through a generic backend (DirectInput on
//! Windows, evdev on Linux) as an "unknown joystick". With one of these lines in the
//! `SDL_GAMECONTROLLERCONFIG` environment variable they treat it as a gamepad with the right
//! layout: buttons, sticks, triggers, D-pad, paddles and Guide. Gyro and trackpads still need
//! SDL's SInput driver (SDL 3.4+).
//!
//! The generic backends number buttons by HID usage, which is the SInput bit
//! ([`crate::sinput::sbtn`]), and axes by usage, X, Y, Z, Rx, Ry, Rz. The descriptor uses
//! SInput's reference usages ([`crate::descriptor::AXIS_USAGES`]), so that is left stick a0/a1,
//! right stick X a2, left trigger a3, right trigger a4, right stick Y a5. Linux's hid-input
//! gives the same order (ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ). Windows drivers built
//! before that change number the axes a0 LX, a1 LY, a2 LT, a3 RX, a4 RY, a5 RT: update the
//! driver together with the app. SDL 3.4+ opens the pad through its HIDAPI driver under a
//! different GUID, so these lines never override that.

use crate::identity::{DEVICE_VERSION, UsbId};
use crate::sinput::sbtn;

/// Which generic backend a mapping line is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// DirectInput: SDL puts version 0 in the GUID.
    Windows,
    /// evdev: the GUID carries the device version.
    Linux,
}

/// SDL's joystick GUID with the name CRC zeroed (matches any name): bus, crc, vid, 0, pid, 0,
/// version, 0 as little-endian u16s, in hex.
pub fn guid(id: UsbId, platform: Platform) -> String {
    let version = match platform {
        Platform::Windows => 0,
        Platform::Linux => DEVICE_VERSION,
    };
    let fields: [u16; 8] = [0x0003, 0, id.vendor, 0, id.product, 0, version, 0];
    fields
        .iter()
        .flat_map(|f| f.to_le_bytes())
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One mapping line for `id` on `platform`.
pub fn mapping(id: UsbId, platform: Platform) -> String {
    let buttons: [(&str, u32); 20] = [
        ("a", sbtn::SOUTH),
        ("b", sbtn::EAST),
        ("x", sbtn::WEST),
        ("y", sbtn::NORTH),
        ("dpup", sbtn::DPAD_UP),
        ("dpdown", sbtn::DPAD_DOWN),
        ("dpleft", sbtn::DPAD_LEFT),
        ("dpright", sbtn::DPAD_RIGHT),
        ("leftstick", sbtn::LEFT_STICK),
        ("rightstick", sbtn::RIGHT_STICK),
        ("leftshoulder", sbtn::LEFT_BUMPER),
        ("rightshoulder", sbtn::RIGHT_BUMPER),
        // SDL's paddles: 1 upper right, 2 upper left, 3 lower right, 4 lower left.
        ("paddle1", sbtn::RIGHT_PADDLE1),
        ("paddle2", sbtn::LEFT_PADDLE1),
        ("paddle3", sbtn::RIGHT_PADDLE2),
        ("paddle4", sbtn::LEFT_PADDLE2),
        ("start", sbtn::START),
        ("back", sbtn::BACK),
        ("guide", sbtn::GUIDE),
        ("misc1", sbtn::CAPTURE),
    ];
    let mut s = format!("{},{},", guid(id, platform), crate::identity::PRODUCT_NAME);
    for (name, bit) in buttons {
        s.push_str(&format!("{name}:b{bit},"));
    }
    s.push_str("leftx:a0,lefty:a1,rightx:a2,righty:a5,lefttrigger:a3,righttrigger:a4,");
    s.push_str(match platform {
        Platform::Windows => "platform:Windows,",
        Platform::Linux => "platform:Linux,",
    });
    s
}

/// The value for `SDL_GAMECONTROLLERCONFIG` on this OS: one line per allowed id. An app setting
/// it should append to any value the user already has (lines are separated by `\n`).
pub fn gamecontrollerconfig(platform: Platform) -> String {
    crate::identity::ALLOWED
        .iter()
        .map(|&id| mapping(id, platform))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{SCPAD_TEST, SINPUT_GENERIC};

    #[test]
    fn guids() {
        assert_eq!(
            guid(SINPUT_GENERIC, Platform::Windows),
            "030000008a2e0000c610000000000000"
        );
        assert_eq!(
            guid(SINPUT_GENERIC, Platform::Linux),
            "030000008a2e0000c610000000010000"
        );
        assert_eq!(
            guid(SCPAD_TEST, Platform::Windows),
            "03000000091200000100000000000000"
        );
    }

    /// The buttons are the line tested by hand against SDL3 DirectInput on 2026-11-24; the axes
    /// follow SInput's reference usages (checked by `tools/sdl-check/run.py --generic` in CI).
    #[test]
    fn windows_line_is_the_tested_one() {
        assert_eq!(
            mapping(SCPAD_TEST, Platform::Windows),
            "03000000091200000100000000000000,Virtual Steam Controller,a:b0,b:b1,x:b2,y:b3,\
             dpup:b4,dpdown:b5,dpleft:b6,dpright:b7,leftstick:b8,rightstick:b9,leftshoulder:b10,\
             rightshoulder:b11,paddle1:b15,paddle2:b14,paddle3:b21,paddle4:b20,start:b16,back:b17,\
             guide:b18,misc1:b19,leftx:a0,lefty:a1,rightx:a2,righty:a5,lefttrigger:a3,\
             righttrigger:a4,platform:Windows,"
        );
    }

    #[test]
    fn one_line_per_id() {
        let c = gamecontrollerconfig(Platform::Linux);
        assert_eq!(c.lines().count(), crate::identity::ALLOWED.len());
        assert!(c.lines().all(|l| l.ends_with("platform:Linux,")));
    }
}
