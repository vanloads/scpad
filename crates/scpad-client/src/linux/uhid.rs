//! The `/dev/uhid` kernel ABI (`include/uapi/linux/uhid.h`), encoded by hand into byte buffers
//! so no packed structs or unsafe casts are needed. `struct uhid_event` is packed: a u32 type,
//! then a union whose largest member is `uhid_create2_req` (4372 bytes).

use scpad_proto::{descriptor::REPORT_DESCRIPTOR, identity, identity::UsbId};

pub const EVENT_SIZE: usize = 4 + 4372;
const DATA_MAX: usize = 4096;

// enum uhid_event_type
const DESTROY: u32 = 1;
const OUTPUT: u32 = 6;
const GET_REPORT: u32 = 9;
const GET_REPORT_REPLY: u32 = 10;
const CREATE2: u32 = 11;
const INPUT2: u32 = 12;
const SET_REPORT: u32 = 13;
const SET_REPORT_REPLY: u32 = 14;

const BUS_USB: u16 = 0x03;
const EIO: u16 = 5;

pub type Event = Box<[u8; EVENT_SIZE]>;

fn event(kind: u32) -> Event {
    let mut e: Event = Box::new([0u8; EVENT_SIZE]);
    e[0..4].copy_from_slice(&kind.to_ne_bytes());
    e
}

fn put_str(e: &mut [u8], at: usize, cap: usize, s: &str) {
    let b = s.as_bytes();
    let n = b.len().min(cap - 1); // keep the NUL
    e[at..at + n].copy_from_slice(&b[..n]);
}

/// struct uhid_create2_req { name[128]; phys[64]; uniq[64]; u16 rd_size; u16 bus;
/// u32 vendor; u32 product; u32 version; u32 country; u8 rd_data[4096]; }
pub fn create2(name: &str, phys: &str, uniq: &str, id: UsbId) -> Event {
    let mut e = event(CREATE2);
    let p = 4;
    put_str(&mut e[..], p, 128, name);
    put_str(&mut e[..], p + 128, 64, phys);
    put_str(&mut e[..], p + 192, 64, uniq);
    e[p + 256..p + 258].copy_from_slice(&(REPORT_DESCRIPTOR.len() as u16).to_ne_bytes());
    e[p + 258..p + 260].copy_from_slice(&BUS_USB.to_ne_bytes());
    e[p + 260..p + 264].copy_from_slice(&(id.vendor as u32).to_ne_bytes());
    e[p + 264..p + 268].copy_from_slice(&(id.product as u32).to_ne_bytes());
    e[p + 268..p + 272].copy_from_slice(&(identity::DEVICE_VERSION as u32).to_ne_bytes());
    // country stays 0
    e[p + 276..p + 276 + REPORT_DESCRIPTOR.len()].copy_from_slice(REPORT_DESCRIPTOR);
    e
}

/// struct uhid_input2_req { u16 size; u8 data[4096]; }
pub fn input2(report: &[u8]) -> Event {
    let mut e = event(INPUT2);
    e[4..6].copy_from_slice(&(report.len() as u16).to_ne_bytes());
    e[6..6 + report.len()].copy_from_slice(report);
    e
}

pub fn destroy() -> Event {
    event(DESTROY)
}

/// An EIO reply to a GET_REPORT or SET_REPORT request. Both reply structs start with
/// `u32 id; u16 err;` (`uhid_get_report_reply_req` then has size 0 and no data).
pub fn report_reply(kind: u32, id: u32) -> Event {
    let mut e = event(kind);
    e[4..8].copy_from_slice(&id.to_ne_bytes());
    e[8..10].copy_from_slice(&EIO.to_ne_bytes());
    e
}

/// The kernel events we act on; the rest (start, stop, open, close) need no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum FromKernel<'a> {
    /// struct uhid_output_req { u8 data[4096]; u16 size; u8 rtype; }
    Output(&'a [u8]),
    /// GET_REPORT or SET_REPORT (both start with `u32 id`), to answer with a `reply` event.
    ReportRequest { reply: u32, id: u32 },
}

pub fn parse(e: &[u8]) -> Option<FromKernel<'_>> {
    let u32_at = |i: usize| {
        e.get(i..i + 4)
            .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
    };
    let reply = match u32_at(0)? {
        OUTPUT => {
            let size = u16::from_ne_bytes([*e.get(4 + DATA_MAX)?, *e.get(5 + DATA_MAX)?]) as usize;
            return Some(FromKernel::Output(e.get(4..4 + size.min(DATA_MAX))?));
        }
        GET_REPORT => GET_REPORT_REPLY,
        SET_REPORT => SET_REPORT_REPLY,
        _ => return None,
    };
    Some(FromKernel::ReportRequest {
        reply,
        id: u32_at(4)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create2_layout() {
        let e = create2("pad", "scpad/pad0", "02-00", identity::SCPAD_TEST);
        assert_eq!(EVENT_SIZE, 4376);
        assert_eq!(u32::from_ne_bytes(e[0..4].try_into().unwrap()), CREATE2);
        assert_eq!(&e[4..8], b"pad\0");
        assert_eq!(&e[132..142], b"scpad/pad0");
        let rd_size = u16::from_ne_bytes([e[260], e[261]]) as usize;
        assert_eq!(rd_size, REPORT_DESCRIPTOR.len());
        assert_eq!(u16::from_ne_bytes([e[262], e[263]]), BUS_USB);
        assert_eq!(u32::from_ne_bytes(e[264..268].try_into().unwrap()), 0x1209);
        assert_eq!(
            &e[280..280 + rd_size],
            REPORT_DESCRIPTOR,
            "rd_data at 4 + 276"
        );
    }

    #[test]
    fn parse_events() {
        let mut e = [0u8; EVENT_SIZE];
        e[0..4].copy_from_slice(&OUTPUT.to_ne_bytes());
        e[4..7].copy_from_slice(&[3, 2, 0]);
        e[4 + DATA_MAX..6 + DATA_MAX].copy_from_slice(&48u16.to_ne_bytes());
        match parse(&e).unwrap() {
            FromKernel::Output(data) => assert_eq!((data.len(), &data[..2]), (48, &[3, 2][..])),
            other => panic!("{other:?}"),
        }
        e[0..4].copy_from_slice(&SET_REPORT.to_ne_bytes());
        e[4..8].copy_from_slice(&7u32.to_ne_bytes());
        let want = FromKernel::ReportRequest {
            reply: SET_REPORT_REPLY,
            id: 7,
        };
        assert_eq!(parse(&e), Some(want));
        e[0..4].copy_from_slice(&2u32.to_ne_bytes()); // START
        assert_eq!(parse(&e), None);
    }
}
