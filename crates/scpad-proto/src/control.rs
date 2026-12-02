//! The Windows control interface (docs/DESIGN.md): how `scpad-client` talks to the UMDF2 driver.
//! Defined once here; [`crate::descriptor::c_header`] emits the same values for the C driver,
//! and a test keeps the committed header in sync.
//!
//! One open handle on `\\.\ScpadControl` = at most one pad. Closing the handle (or the process
//! dying) deletes the pad, like unplugging it.
//!
//! | IOCTL        | in                         | out                     | notes                         |
//! |--------------|----------------------------|-------------------------|-------------------------------|
//! | `GET_INFO`   | -                          | [`Info`] (12 or 16 bytes)| used by `probe()`            |
//! | `CREATE_PAD` | [`CreatePad`] (20 bytes)   | -                       | once per handle               |
//! | `SUBMIT`     | one input report (64 bytes)| -                       | report id 1 or 2 only         |
//! | `SUBMIT`     | XInput mode: `XINPUT_GAMEPAD` (12 bytes) | -         | see [`crate::xinput`]         |
//! | `GET_OUTPUT` | -                          | one output report (48)  | pends until the host writes   |

/// Win32 path of the control device. The driver creates `\DosDevices\Global\ScpadControl`.
pub const DEVICE_PATH: &str = r"\\.\ScpadControl";
pub const DEVICE_NAME: &str = "ScpadControl";

const FILE_DEVICE_UNKNOWN: u32 = 0x22;
const METHOD_BUFFERED: u32 = 0;
const FILE_READ_WRITE_ACCESS: u32 = 0x3; // FILE_READ_DATA | FILE_WRITE_DATA

/// `CTL_CODE` from `winioctl.h`.
pub const fn ctl_code(function: u32) -> u32 {
    (FILE_DEVICE_UNKNOWN << 16) | (FILE_READ_WRITE_ACCESS << 14) | (function << 2) | METHOD_BUFFERED
}

pub const IOCTL_GET_INFO: u32 = ctl_code(0x800);
pub const IOCTL_CREATE_PAD: u32 = ctl_code(0x801);
pub const IOCTL_SUBMIT: u32 = ctl_code(0x802);
pub const IOCTL_GET_OUTPUT: u32 = ctl_code(0x803);

/// Pads one driver instance hosts at most (all handles together).
pub const MAX_PADS: u16 = 16;

/// [`Info::features`] bits.
pub mod feature {
    /// The driver serves XInput-mode pads ([`crate::Output::XInput`]).
    pub const XINPUT: u32 = 0x1;
}

/// `GET_INFO` reply. All fields little-endian; bytes 0..4 are the reply's own size.
///
/// Two sizes, so clients from before the feature flags keep working: a client that asks with a
/// 12-byte buffer (every earlier protocol-2 client, whose parser wants size 12 exactly) gets the
/// 12-byte reply; one that asks with [`Info::SIZE`] bytes also gets `features`. A driver from
/// before the flags always answers 12 bytes, which parses as `features == 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub protocol_version: u16,
    pub max_pads: u16,
    pub descriptor_crc32: u32,
    pub features: u32,
}

impl Info {
    /// What a client asks for.
    pub const SIZE: usize = 16;
    /// The reply without `features`.
    pub const BASE_SIZE: usize = 12;

    pub fn parse(b: &[u8]) -> Option<Info> {
        let size = u32::from_le_bytes(b.get(0..4)?.try_into().ok()?) as usize;
        if !(size == Self::BASE_SIZE || size == Self::SIZE) || b.len() < size {
            return None;
        }
        Some(Info {
            protocol_version: u16::from_le_bytes([b[4], b[5]]),
            max_pads: u16::from_le_bytes([b[6], b[7]]),
            descriptor_crc32: u32::from_le_bytes(b[8..12].try_into().ok()?),
            features: match size {
                Self::SIZE => u32::from_le_bytes(b[12..16].try_into().ok()?),
                _ => 0,
            },
        })
    }
}

/// `CREATE_PAD` input. Byte 7 is the [`crate::Output`]; protocol-2 clients from before XInput
/// mode send 0 there, which is SInput. The driver derives the device instance id and container id from
/// `serial`, so Windows keeps per-controller settings across reconnects. `usb_id` must be one
/// of [`crate::identity::ALLOWED`]; the driver refuses any other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreatePad {
    pub index: u8,
    pub output: crate::Output,
    pub serial: [u8; 6],
    pub usb_id: crate::identity::UsbId,
}

impl CreatePad {
    pub const SIZE: usize = 20;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&(Self::SIZE as u32).to_le_bytes());
        b[4..6].copy_from_slice(&crate::PROTOCOL_VERSION.to_le_bytes());
        b[6] = self.index;
        b[7] = self.output as u8;
        b[8..14].copy_from_slice(&self.serial);
        // b[14..16] reserved
        b[16..18].copy_from_slice(&self.usb_id.vendor.to_le_bytes());
        b[18..20].copy_from_slice(&self.usb_id.product.to_le_bytes());
        b
    }
}

/// The C declarations for the header (see [`crate::descriptor::c_header`]).
pub(crate) fn c_declarations() -> String {
    format!(
        r#"#define SCPAD_DEVICE_NAME L"{name}"
#define SCPAD_MAX_PADS {max}

#define SCPAD_IOCTL_GET_INFO   0x{info:08X}u
#define SCPAD_IOCTL_CREATE_PAD 0x{create:08X}u
#define SCPAD_IOCTL_SUBMIT     0x{submit:08X}u
#define SCPAD_IOCTL_GET_OUTPUT 0x{output:08X}u

#define SCPAD_INPUT_REPORT_SIZE  {input}
#define SCPAD_OUTPUT_REPORT_SIZE {output_size}

#pragma pack(push, 1)
typedef struct _SCPAD_INFO {{        /* {info_size} bytes; {info_base} without Features */
    unsigned int   Size;
    unsigned short ProtocolVersion;
    unsigned short MaxPads;
    unsigned int   DescriptorCrc32;
    unsigned int   Features;         /* SCPAD_FEATURE_* */
}} SCPAD_INFO;
#define SCPAD_INFO_BASE_SIZE {info_base}
#define SCPAD_FEATURE_XINPUT 0x{fx:X}u

typedef struct _SCPAD_CREATE_PAD {{  /* {create_size} bytes */
    unsigned int   Size;
    unsigned short ProtocolVersion;
    unsigned char  Index;
    unsigned char  Output;          /* SCPAD_OUTPUT_* */
    unsigned char  Serial[6];
    unsigned char  Reserved1[2];
    unsigned short VendorId;
    unsigned short ProductId;
}} SCPAD_CREATE_PAD;
#pragma pack(pop)

{xinput}"#,
        name = DEVICE_NAME,
        max = MAX_PADS,
        info = IOCTL_GET_INFO,
        create = IOCTL_CREATE_PAD,
        submit = IOCTL_SUBMIT,
        output = IOCTL_GET_OUTPUT,
        input = crate::sinput::INPUT_REPORT_SIZE,
        output_size = crate::sinput::COMMAND_REPORT_SIZE,
        info_size = Info::SIZE,
        info_base = Info::BASE_SIZE,
        fx = feature::XINPUT,
        create_size = CreatePad::SIZE,
        xinput = crate::xinput::c_declarations(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_codes_match_ctl_code() {
        // CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800, METHOD_BUFFERED, FILE_READ_DATA | FILE_WRITE_DATA)
        assert_eq!(IOCTL_GET_INFO, 0x0022_E000);
        assert_eq!(IOCTL_GET_OUTPUT, 0x0022_E00C);
    }

    #[test]
    fn layouts() {
        let b = CreatePad {
            index: 3,
            output: crate::Output::XInput,
            serial: [1, 2, 3, 4, 5, 6],
            usb_id: crate::identity::SINPUT_GENERIC,
        }
        .to_bytes();
        assert_eq!(&b[0..4], &20u32.to_le_bytes());
        assert_eq!(&b[16..20], &[0x8A, 0x2E, 0xC6, 0x10]);
        assert_eq!(b[6], 3);
        assert_eq!(b[7], 1);
        assert_eq!(&b[8..14], &[1, 2, 3, 4, 5, 6]);
        let mut i = [0u8; 16];
        i[0] = 16;
        i[4] = 2;
        i[6] = 16;
        i[8..12].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        i[12] = 1;
        assert_eq!(
            Info::parse(&i),
            Some(Info {
                protocol_version: 2,
                max_pads: 16,
                descriptor_crc32: 0xDEAD_BEEF,
                features: feature::XINPUT,
            })
        );
        assert_eq!(Info::parse(&i[..12]), None, "says 16 bytes, has 12");
        assert_eq!(Info::parse(&i[..3]), None);
    }

    /// The protocol-2 client of commit 2aebc59, verbatim, against today's formats.
    mod protocol2 {
        use super::*;

        /// 2aebc59's `Info::parse`: the size must be exactly 12.
        fn old_parse(b: &[u8]) -> Option<(u16, u16, u32)> {
            if b.len() < 12 || u32::from_le_bytes(b[0..4].try_into().ok()?) as usize != 12 {
                return None;
            }
            Some((
                u16::from_le_bytes([b[4], b[5]]),
                u16::from_le_bytes([b[6], b[7]]),
                u32::from_le_bytes(b[8..12].try_into().ok()?),
            ))
        }

        /// 2aebc59's `CreatePad::to_bytes` (byte 7 reserved, so 0).
        fn old_create(index: u8, serial: [u8; 6], id: crate::identity::UsbId) -> [u8; 20] {
            let mut b = [0u8; 20];
            b[0..4].copy_from_slice(&20u32.to_le_bytes());
            b[4..6].copy_from_slice(&2u16.to_le_bytes());
            b[6] = index;
            b[8..14].copy_from_slice(&serial);
            b[16..18].copy_from_slice(&id.vendor.to_le_bytes());
            b[18..20].copy_from_slice(&id.product.to_le_bytes());
            b
        }

        /// What the driver writes into a buffer of `len` bytes (mirrors scpad.c's GetInfo).
        fn driver_reply(len: usize) -> Vec<u8> {
            let size = if len >= Info::SIZE {
                Info::SIZE
            } else {
                Info::BASE_SIZE
            };
            let mut b = vec![0u8; size];
            b[0..4].copy_from_slice(&(size as u32).to_le_bytes());
            b[4..6].copy_from_slice(&crate::PROTOCOL_VERSION.to_le_bytes());
            b[6..8].copy_from_slice(&MAX_PADS.to_le_bytes());
            b[8..12].copy_from_slice(&crate::descriptor::DESCRIPTOR_CRC32.to_le_bytes());
            if size == Info::SIZE {
                b[12..16].copy_from_slice(&feature::XINPUT.to_le_bytes());
            }
            b
        }

        #[test]
        fn protocol_version_unchanged() {
            assert_eq!(crate::PROTOCOL_VERSION, 2);
        }

        #[test]
        fn old_client_reads_the_new_driver() {
            assert_eq!(
                old_parse(&driver_reply(12)),
                Some((2, MAX_PADS, crate::descriptor::DESCRIPTOR_CRC32))
            );
        }

        #[test]
        fn new_client_reads_old_and_new_drivers() {
            let old = Info::parse(&driver_reply(12)).unwrap();
            let new = Info::parse(&driver_reply(16)).unwrap();
            assert_eq!(old.features, 0, "a 12-byte reply means no XInput mode");
            assert_eq!(new.features, feature::XINPUT);
            assert_eq!(
                (old.protocol_version, old.max_pads, old.descriptor_crc32),
                (new.protocol_version, new.max_pads, new.descriptor_crc32)
            );
        }

        #[test]
        fn old_create_pad_is_an_sinput_create_pad() {
            let (index, serial, id) = (3, [1, 2, 3, 4, 5, 6], crate::identity::SINPUT_GENERIC);
            let new = CreatePad {
                index,
                output: crate::Output::SInput,
                serial,
                usb_id: id,
            };
            assert_eq!(old_create(index, serial, id), new.to_bytes());
        }
    }
}
