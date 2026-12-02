//! scpad-proto: everything about the virtual Steam Controller that is plain data, the same on
//! every OS and in every backend.
//!
//! - [`identity`]: who the device says it is (the USB IDs a pad may use, never Valve's).
//! - [`state`]: [`PadState`], the controller state an app feeds in, in the controller's own
//!   button order and units.
//! - [`sinput`]: the SInput wire format (input report 0x01, features reply 0x02, output
//!   commands 0x03) as SDL's `SDL_hidapi_sinput.c` reads and writes it.
//! - [`control`]: the Windows driver's IOCTL interface (also emitted into the C header).
//! - [`xinput`]: the opt-in XInput mode (Windows): the XUSB interface the driver answers.
//! - [`sdl_mapping`]: SDL gamepad mapping lines for SDL builds without the SInput driver.
//! - [`descriptor`]: the one fixed HID report descriptor. The Windows driver compiles the same
//!   bytes in; the Linux backend hands them to `/dev/uhid`.
//!
//! Versioning: [`PROTOCOL_VERSION`] changes when the meaning of any byte changes;
//! [`descriptor::DESCRIPTOR_CRC32`] lets a client and a driver check they agree.

pub mod control;
pub mod descriptor;
pub mod identity;
pub mod sdl_mapping;
pub mod sinput;
pub mod state;
pub mod xinput;

pub use state::{Button, Imu, PadState, Power, Touch};

/// scpad's own protocol version (client <-> driver), not SInput's.
/// Additions that old clients can ignore don't change it: XInput mode is a feature flag in
/// [`control::Info`] and a `CREATE_PAD` byte that protocol-2 clients send as 0.
pub const PROTOCOL_VERSION: u16 = 2;

/// What a pad presents to games.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Output {
    /// The SInput HID gamepad: the whole controller (default).
    #[default]
    SInput = 0,
    /// Opt-in, Windows only: an XInput controller instead (no HID device). Sticks, triggers
    /// and the 15 XInput buttons only; see [`xinput`].
    XInput = 1,
}
