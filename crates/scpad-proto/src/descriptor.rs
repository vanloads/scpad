//! The one fixed HID report descriptor.
//!
//! Report 0x01 (input, 63 bytes after the id) uses real usages where a generic HID reader can
//! use them, so hid-generic on Linux and DirectInput on Windows see a plain gamepad (32
//! buttons, 6 axes) even without SDL's SInput driver. Everything else is vendor-defined bytes
//! at SInput's offsets:
//!
//! | bytes  | contents                              | usage                    |
//! |--------|---------------------------------------|--------------------------|
//! | 1..3   | plug status, charge level             | vendor 0xFF00:0x01       |
//! | 3..7   | 32 buttons                            | Button 1..=32            |
//! | 7..19  | LX, LY, RX, RY, LT, RT (i16)          | GD X, Y, Z, Rz, Rx, Ry   |
//! | 19..64 | IMU timestamp, IMU, touch, scpad byte | vendor 0xFF00:0x02       |
//!
//! Report 0x02 (input, 63 bytes) and 0x03 (output, 47 bytes) are vendor-defined.
//!
//! The collection header and the Generic Desktop and Button items (the button block and
//! the six axes) are byte-identical to SInput's reference descriptor (HandHeldLegend's
//! SINPUT-LIB-HID, also copied by GP2040-CE), which other devices on the shared id 2E8A:10C6
//! use. Readers that number axes by usage (DirectInput, Windows.Gaming.Input, evdev) therefore
//! number ours like theirs: 0 LX, 1 LY, 2 RX, 3 LT, 4 RT, 5 RY. The Windows.Gaming.Input /
//! GameInput mapping that `install-beta.ps1` writes for 2E8A:10C6 relies on that. Only the
//! vendor items differ: the reference declares a logical maximum of -1 for some of them
//! (`25 FF`, `26 FF FF`) and splits the IMU bytes into more items; ours keep a valid range and
//! one byte array, as in earlier scpad releases.

#[rustfmt::skip]
pub const REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,             // Usage Page (Generic Desktop)
    0x09, 0x05,             // Usage (Game Pad)
    0xA1, 0x01,             // Collection (Application)

    0x85, 0x01,             //   Report ID (1)
    0x06, 0x00, 0xFF,       //   Usage Page (Vendor 0xFF00)
    0x09, 0x01,             //   Usage (0x01): plug status, charge level
    0x15, 0x00,             //   Logical Minimum (0)
    0x26, 0xFF, 0x00,       //   Logical Maximum (255)
    0x75, 0x08,             //   Report Size (8)
    0x95, 0x02,             //   Report Count (2)
    0x81, 0x02,             //   Input (Data, Var, Abs)

    0x05, 0x09,             //   Usage Page (Button)
    0x19, 0x01,             //   Usage Minimum (1)
    0x29, 0x20,             //   Usage Maximum (32)
    0x15, 0x00,             //   Logical Minimum (0)
    0x25, 0x01,             //   Logical Maximum (1)
    0x75, 0x01,             //   Report Size (1)
    0x95, 0x20,             //   Report Count (32)
    0x81, 0x02,             //   Input (Data, Var, Abs)

    0x05, 0x01,             //   Usage Page (Generic Desktop)
    0x09, 0x30,             //   Usage (X)   left stick X
    0x09, 0x31,             //   Usage (Y)   left stick Y
    0x09, 0x32,             //   Usage (Z)   right stick X
    0x09, 0x35,             //   Usage (Rz)  right stick Y
    0x09, 0x33,             //   Usage (Rx)  left trigger
    0x09, 0x34,             //   Usage (Ry)  right trigger
    0x16, 0x00, 0x80,       //   Logical Minimum (-32768)
    0x26, 0xFF, 0x7F,       //   Logical Maximum (32767)
    0x75, 0x10,             //   Report Size (16)
    0x95, 0x06,             //   Report Count (6)
    0x81, 0x02,             //   Input (Data, Var, Abs)

    0x06, 0x00, 0xFF,       //   Usage Page (Vendor 0xFF00)
    0x09, 0x02,             //   Usage (0x02): IMU, touchpads, scpad extension, padding
    0x15, 0x00,             //   Logical Minimum (0)
    0x26, 0xFF, 0x00,       //   Logical Maximum (255)
    0x75, 0x08,             //   Report Size (8)
    0x95, 0x2D,             //   Report Count (45)
    0x81, 0x02,             //   Input (Data, Var, Abs)

    0x85, 0x02,             //   Report ID (2)
    0x09, 0x03,             //   Usage (0x03): command replies
    0x95, 0x3F,             //   Report Count (63)
    0x81, 0x02,             //   Input (Data, Var, Abs)

    0x85, 0x03,             //   Report ID (3)
    0x09, 0x04,             //   Usage (0x04): host commands
    0x95, 0x2F,             //   Report Count (47)
    0x91, 0x02,             //   Output (Data, Var, Abs)

    0xC0,                   // End Collection
];

/// The descriptor id that GET_INFO reports and a client checks: it names the report *byte
/// layout* a client writes. It is the CRC-32 of the first protocol-2 descriptor, whose six axis
/// usages were X, Y, Rx, Ry, Z, Rz ([`LEGACY_AXIS_USAGES`]). Moving to SInput's reference
/// usages changed no report byte, so the id stays: clients built before the change keep
/// working with this driver, and this client with older drivers.
pub const DESCRIPTOR_CRC32: u32 = 0x0707_2E5A;

/// The six axis usages (Generic Desktop) of the first protocol-2 descriptor, in report order.
pub const LEGACY_AXIS_USAGES: [u8; 6] = [0x30, 0x31, 0x33, 0x34, 0x32, 0x35];

/// The six axis usages now, in report order (LX, LY, RX, RY, LT, RT): SInput's reference.
pub const AXIS_USAGES: [u8; 6] = [0x30, 0x31, 0x32, 0x35, 0x33, 0x34];

/// CRC-32/ISO-HDLC, the zlib one.
pub const fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    let mut i = 0;
    while i < data.len() {
        crc ^= data[i] as u32;
        let mut k = 0;
        while k < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            k += 1;
        }
        i += 1;
    }
    !crc
}

/// The descriptor as a C header, for the Windows driver (`driver/windows/`). A test checks the
/// committed header equals this, so the two can never drift.
pub fn c_header() -> String {
    use crate::identity::{ALLOWED, DEVICE_VERSION, WINDOWS_PAD_HWID};
    let ids: Vec<String> = ALLOWED
        .iter()
        .map(|id| format!("{{ 0x{:04X}, 0x{:04X} }}", id.vendor, id.product))
        .collect();
    let (d1, d2, d3, d4) = crate::identity::WINDOWS_CONTAINER_PREFIX;
    let bytes: String = REPORT_DESCRIPTOR
        .chunks(12)
        .map(|row| {
            row.iter()
                .map(|b| format!(" 0x{b:02X},"))
                .collect::<String>()
        })
        .map(|row| {
            format!(
                "
   {row}"
            )
        })
        .collect();
    format!(
        r#"/* GENERATED by scpad-proto (descriptor::c_header). Do not edit. */
/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#define SCPAD_ALLOWED_ID_COUNT {n}
static const unsigned short SCPAD_ALLOWED_IDS[{n}][2] = {{ {ids} }};
#define SCPAD_DEVICE_VERSION 0x{DEVICE_VERSION:04X}
#define SCPAD_PROTOCOL_VERSION {proto}
#define SCPAD_DESCRIPTOR_CRC32 0x{DESCRIPTOR_CRC32:08X}u

#define SCPAD_PAD_HWID_W L"{WINDOWS_PAD_HWID}"
#define SCPAD_CONTAINER_DATA1 0x{d1:08X}u
#define SCPAD_CONTAINER_DATA2 0x{d2:04X}
#define SCPAD_CONTAINER_DATA3 0x{d3:04X}
#define SCPAD_CONTAINER_DATA4_0 0x{d4:02X}

{decls}
static const unsigned char SCPAD_REPORT_DESCRIPTOR[] = {{{bytes}
}};
"#,
        n = ids.len(),
        ids = ids.join(", "),
        proto = crate::PROTOCOL_VERSION,
        decls = crate::control::c_declarations(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sinput::{COMMAND_REPORT_SIZE, INPUT_REPORT_SIZE};

    /// A minimal HID descriptor walk: sums the bits of each report id's main items.
    fn report_bits() -> [(u32, u32); 4] {
        // [id] -> (input bits, output bits)
        let mut out = [(0u32, 0u32); 4];
        let (mut size, mut count, mut id) = (0u32, 0u32, 0usize);
        let d = REPORT_DESCRIPTOR;
        let mut i = 0;
        while i < d.len() {
            let prefix = d[i];
            let len = match prefix & 0x03 {
                3 => 4,
                n => n as usize,
            };
            let mut v = 0u32;
            for k in 0..len {
                v |= (d[i + 1 + k] as u32) << (8 * k);
            }
            match prefix & 0xFC {
                0x74 => size = v,
                0x94 => count = v,
                0x84 => id = v as usize,
                0x80 => out[id].0 += size * count,
                0x90 => out[id].1 += size * count,
                _ => {}
            }
            i += 1 + len;
        }
        out
    }

    #[test]
    fn report_sizes_match_sinput() {
        let bits = report_bits();
        assert_eq!(bits[1], ((INPUT_REPORT_SIZE as u32 - 1) * 8, 0));
        assert_eq!(bits[2], ((INPUT_REPORT_SIZE as u32 - 1) * 8, 0));
        assert_eq!(bits[3], (0, (COMMAND_REPORT_SIZE as u32 - 1) * 8));
    }

    /// Where the six `09 uu` axis usage items start in [`REPORT_DESCRIPTOR`].
    const AXIS_USAGES_AT: usize = 42;

    #[test]
    fn axis_usages_are_where_we_say() {
        let d = REPORT_DESCRIPTOR;
        for (i, u) in AXIS_USAGES.iter().enumerate() {
            assert_eq!(&d[AXIS_USAGES_AT + 2 * i..][..2], &[0x09, *u]);
        }
    }

    /// The descriptor id is the CRC of this descriptor with the legacy axis usages: the report
    /// bytes did not change, only the usages, so old and new clients and drivers agree.
    #[test]
    fn descriptor_id_is_the_legacy_layout() {
        let mut legacy = REPORT_DESCRIPTOR.to_vec();
        for (i, u) in LEGACY_AXIS_USAGES.iter().enumerate() {
            legacy[AXIS_USAGES_AT + 2 * i + 1] = *u;
        }
        assert_eq!(crc32(&legacy), DESCRIPTOR_CRC32);
    }

    /// SInput's reference descriptor (SINPUT-LIB-HID `k_sinput_hid_report_descriptor`, identical
    /// in GP2040-CE): its gamepad part (Generic Desktop + Button items) must equal ours, because
    /// the Windows.Gaming.Input mapping for the shared id indexes those items.
    #[test]
    fn gamepad_items_match_the_sinput_reference() {
        #[rustfmt::skip]
        const REFERENCE: [u8; 139] = [
            0x05, 0x01, 0x09, 0x05, 0xA1, 0x01, 0x85, 0x01, 0x06, 0x00, 0xFF, 0x09, 0x01, 0x15,
            0x00, 0x25, 0xFF, 0x75, 0x08, 0x95, 0x02, 0x81, 0x02, 0x05, 0x09, 0x19, 0x01, 0x29,
            0x20, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x20, 0x81, 0x02, 0x05, 0x01, 0x09,
            0x30, 0x09, 0x31, 0x09, 0x32, 0x09, 0x35, 0x09, 0x33, 0x09, 0x34, 0x16, 0x00, 0x80,
            0x26, 0xFF, 0x7F, 0x75, 0x10, 0x95, 0x06, 0x81, 0x02, 0x06, 0x00, 0xFF, 0x09, 0x20,
            0x15, 0x00, 0x26, 0xFF, 0xFF, 0x75, 0x20, 0x95, 0x01, 0x81, 0x02, 0x09, 0x21, 0x16,
            0x00, 0x80, 0x26, 0xFF, 0x7F, 0x75, 0x10, 0x95, 0x06, 0x81, 0x02, 0x09, 0x22, 0x15,
            0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95, 0x1D, 0x81, 0x02, 0x85, 0x02, 0x09, 0x23,
            0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95, 0x3F, 0x81, 0x02, 0x85, 0x03, 0x09,
            0x24, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95, 0x2F, 0x91, 0x02, 0xC0,
        ];
        // Header up to the first vendor item, then the button and axis blocks.
        assert_eq!(REPORT_DESCRIPTOR[..8], REFERENCE[..8]);
        let ours = &REPORT_DESCRIPTOR[24..];
        let theirs = &REFERENCE[23..];
        let gamepad_len = 42; // 05 09 .. 81 02 (buttons), 05 01 .. 81 02 (axes)
        assert_eq!(ours[..gamepad_len], theirs[..gamepad_len]);
        assert_eq!(
            ours[gamepad_len..][..3],
            [0x06, 0x00, 0xFF],
            "vendor items follow"
        );
    }

    #[test]
    fn crc_is_zlibs() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn committed_c_header_is_current() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../driver/windows/scpad_descriptor.h"
        );
        let want = c_header();
        if std::env::var_os("SCPAD_BLESS").is_some() {
            std::fs::write(path, &want).unwrap();
        }
        let have = std::fs::read_to_string(path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert_eq!(
            have, want,
            "run with SCPAD_BLESS=1 to regenerate driver/windows/scpad_descriptor.h"
        );
    }
}
