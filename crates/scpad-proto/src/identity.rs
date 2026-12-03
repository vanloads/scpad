//! The device's identity, in one place. Never Valve's (0x28DE) or Microsoft's (0x045E) ids.
//!
//! A pad presents one of the [`UsbId`]s in [`ALLOWED`]; the Windows driver refuses any other.
//!
//! - [`SINPUT_GENERIC`] (default): the shared ID that SInput's authors (Hand Held Legend) offer
//!   to devices that speak SInput: "You may use USB Device ID 0x10C6 along with Vendor ID 0x2E8A
//!   if you wish to use the fallback mapping and have a generic input function within SDL."
//!   SDL 3.4 and later accept it out of the box, so games and emulators get the full pad (gyro,
//!   both trackpads, back buttons, rumble) without any patch. SDL names it after the HID product
//!   string.
//! - [`SCPAD_TEST`]: pid.codes' shared test ID. Development only; only SDL builds with
//!   `tools/sdl-check`'s patch know it. To be replaced by scpad's own pid.codes PID once SDL
//!   lists it.

/// A USB vendor and product id pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UsbId {
    pub vendor: u16,
    pub product: u16,
}

/// SInput's generic ID (VID 0x2E8A, PID 0x10C6). The default.
pub const SINPUT_GENERIC: UsbId = UsbId {
    vendor: 0x2E8A,
    product: 0x10C6,
};

/// pid.codes' test ID (VID 0x1209, PID 0x0001). Development only.
pub const SCPAD_TEST: UsbId = UsbId {
    vendor: 0x1209,
    product: 0x0001,
};

/// Every ID a pad may use. The first is the default.
pub const ALLOWED: [UsbId; 2] = [SINPUT_GENERIC, SCPAD_TEST];

/// bcdDevice-style version of the virtual device (1.00).
pub const DEVICE_VERSION: u16 = 0x0100;

/// The pad's name: its HID product string on Linux, and what joy.cpl shows on Windows. On Windows VHF
/// answers the HID string requests itself, with its own generic name.
pub const PRODUCT_NAME: &str = "Virtual Steam Controller";

/// The HID manufacturer string: empty, as on a USB device without one. SDL (and Steam through it)
/// names a pad "<manufacturer> <product>" when both are set, so any text here would come before
/// [`PRODUCT_NAME`]. Linux's uhid has no manufacturer field either.
pub const MANUFACTURER: &str = "";

/// Windows: the first hardware id of each pad's VHF device. hidclass derives the pad's HID
/// collection id from it (`HID\SCPAD_SINPUT_PAD`), which tells scpad's pads from other VHF
/// devices.
pub const WINDOWS_PAD_HWID: &str = "SCPAD_SINPUT_PAD";

/// Windows: every pad's container id is `{5C9AD000-5C9A-4000-80ii-ssssssssssss}` (`ii` = pad
/// index, `s` = serial). Fields 1 to 3 and the first byte of field 4:
pub const WINDOWS_CONTAINER_PREFIX: (u32, u16, u16, u8) = (0x5C9A_D000, 0x5C9A, 0x4000, 0x80);

/// The HID serial-number string of a pad: the serial as dashed lower-case hex, the same text as
/// Linux's `uniq`.
pub fn serial_string(serial: [u8; 6]) -> String {
    let s = serial;
    format!(
        "{:02x}-{:02x}-{:02x}-{:02x}-{:02x}-{:02x}",
        s[0], s[1], s[2], s[3], s[4], s[5]
    )
}

/// Linux `phys` prefix; the pad index is appended.
pub const PHYS_PREFIX: &str = "scpad/pad";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_valve_or_microsoft() {
        for id in ALLOWED {
            assert!(
                ![0x28DE, 0x045E].contains(&id.vendor),
                "never Valve's or Microsoft's ids"
            );
        }
        assert_eq!(ALLOWED[0], SINPUT_GENERIC, "the default comes first");
        assert!(PRODUCT_NAME.len() < 128, "fits uhid's name field");
        assert_eq!(
            serial_string([2, 0x5c, 0x9a, 0xd0, 0, 7]),
            "02-5c-9a-d0-00-07"
        );
        // The C driver builds wide strings and an INF id from these.
        for s in [PRODUCT_NAME, MANUFACTURER, WINDOWS_PAD_HWID] {
            assert!(s.is_ascii() && !s.contains(['"', '\\']));
        }
        assert!(
            WINDOWS_PAD_HWID
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b == b'_')
        );
    }
}
