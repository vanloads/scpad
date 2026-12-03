//! Windows end-to-end: create a pad through the scpad driver, then talk to the resulting HID
//! device exactly as SDL's hidapi does on Windows (SetupAPI enumeration, WriteFile for the
//! features command and rumble, ReadFile for reports), and check it disappears on drop. Also
//! checks the pad's HID strings (its name) and report layout, and measures the read latency.
//! Skips (passes with a note) when the driver is not installed. Run in CI after installing it.
#![cfg(windows)]

mod common;

use common::{talk_like_sdl, wait_for};
use scpad_client::{Button, Pad, PadConfig, PadState, Probe, probe};
use scpad_proto::{identity, sinput};
use std::ffi::c_void;
use std::time::Instant;

type Handle = *mut c_void;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

#[repr(C)]
struct InterfaceData {
    size: u32,
    class: Guid,
    flags: u32,
    reserved: usize,
}

#[repr(C)]
struct Attributes {
    size: u32,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: Handle,
}

#[link(name = "hid")]
unsafe extern "system" {
    fn HidD_GetHidGuid(g: *mut Guid);
    fn HidD_GetAttributes(h: Handle, a: *mut Attributes) -> u8;
    fn HidD_GetManufacturerString(h: Handle, buf: *mut u16, bytes: u32) -> u8;
    fn HidD_GetProductString(h: Handle, buf: *mut u16, bytes: u32) -> u8;
    fn HidD_GetSerialNumberString(h: Handle, buf: *mut u16, bytes: u32) -> u8;
    fn HidD_GetPreparsedData(h: Handle, data: *mut Handle) -> u8;
    fn HidD_FreePreparsedData(data: Handle) -> u8;
    fn HidP_GetCaps(data: Handle, caps: *mut Caps) -> i32;
}

/// HIDP_CAPS: the top-level collection's usage and report sizes, then counts we don't read.
#[repr(C)]
#[derive(Default)]
struct Caps {
    usage: u16,
    usage_page: u16,
    input_len: u16,
    output_len: u16,
    feature_len: u16,
    rest: [u16; 27],
}

const HIDP_STATUS_SUCCESS: i32 = 0x0011_0000;

#[link(name = "setupapi")]
unsafe extern "system" {
    fn SetupDiGetClassDevsW(g: *const Guid, e: *const u16, w: Handle, flags: u32) -> Handle;
    fn SetupDiEnumDeviceInterfaces(
        set: Handle,
        info: *mut c_void,
        g: *const Guid,
        i: u32,
        d: *mut InterfaceData,
    ) -> i32;
    fn SetupDiGetDeviceInterfaceDetailW(
        set: Handle,
        d: *mut InterfaceData,
        detail: *mut u8,
        size: u32,
        req: *mut u32,
        info: *mut c_void,
    ) -> i32;
    fn SetupDiDestroyDeviceInfoList(set: Handle) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sa: *mut c_void,
        disp: u32,
        flags: u32,
        t: Handle,
    ) -> Handle;
    fn ReadFile(h: Handle, buf: *mut u8, len: u32, n: *mut u32, ov: *mut Overlapped) -> i32;
    fn WriteFile(h: Handle, buf: *const u8, len: u32, n: *mut u32, ov: *mut Overlapped) -> i32;
    fn GetOverlappedResultEx(
        h: Handle,
        ov: *mut Overlapped,
        n: *mut u32,
        ms: u32,
        alertable: i32,
    ) -> i32;
    fn CancelIoEx(h: Handle, ov: *mut Overlapped) -> i32;
    fn CreateEventW(sa: *mut c_void, manual: i32, initial: i32, name: *const u16) -> Handle;
    fn CloseHandle(h: Handle) -> i32;
}

const INVALID: Handle = -1isize as Handle;

/// Device paths of present HID interfaces with our VID/PID.
fn our_hid_paths() -> Vec<Vec<u16>> {
    let mut found = Vec::new();
    let mut g = Guid::default();
    // SAFETY: plain out-parameter calls; every buffer outlives its call.
    unsafe {
        HidD_GetHidGuid(&mut g);
        let set = SetupDiGetClassDevsW(&g, std::ptr::null(), std::ptr::null_mut(), 0x12); // PRESENT | DEVICEINTERFACE
        if set == INVALID {
            return found;
        }
        for i in 0.. {
            let mut d = InterfaceData {
                size: size_of::<InterfaceData>() as u32,
                class: Guid::default(),
                flags: 0,
                reserved: 0,
            };
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null_mut(), &g, i, &mut d) == 0 {
                break;
            }
            let mut buf = vec![0u8; 1024];
            buf[0..4].copy_from_slice(&8u32.to_le_bytes()); // cbSize of SP_DEVICE_INTERFACE_DETAIL_DATA_W on x64
            if SetupDiGetDeviceInterfaceDetailW(
                set,
                &mut d,
                buf.as_mut_ptr(),
                1024,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
            {
                continue;
            }
            let path: Vec<u16> = buf[4..]
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|c| *c != 0)
                .chain([0])
                .collect();
            let h = CreateFileW(
                path.as_ptr(),
                0,
                3,
                std::ptr::null_mut(),
                3,
                0,
                std::ptr::null_mut(),
            );
            if h == INVALID {
                continue;
            }
            let mut a = Attributes {
                size: size_of::<Attributes>() as u32,
                vendor: 0,
                product: 0,
                version: 0,
            };
            let ours = HidD_GetAttributes(h, &mut a) != 0
                && a.vendor == PadConfig::default().usb_id.vendor
                && a.product == PadConfig::default().usb_id.product;
            CloseHandle(h);
            if ours {
                found.push(path);
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    found
}

/// A device's HID product string, or None while it can't be opened (e.g. mid-restart).
fn product_name(path: &[u16]) -> Option<String> {
    let mut buf = [0u16; 126];
    // SAFETY: NUL-terminated path; the 252-byte buffer outlives the call; handle closed once.
    unsafe {
        let h = CreateFileW(
            path.as_ptr(),
            0,
            3,
            std::ptr::null_mut(),
            3,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID {
            return None;
        }
        let ok = HidD_GetProductString(h, buf.as_mut_ptr(), 252) != 0;
        CloseHandle(h);
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        ok.then(|| String::from_utf16_lossy(&buf[..len]))
    }
}

/// An overlapped HID handle with timed reads and writes, as hidapi uses.
struct Hid(Handle);
impl Drop for Hid {
    fn drop(&mut self) {
        // SAFETY: owned handle, closed once.
        unsafe { CloseHandle(self.0) };
    }
}
impl Hid {
    fn open(path: &[u16]) -> Hid {
        // SAFETY: NUL-terminated path; result checked.
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                0xC000_0000,
                3,
                std::ptr::null_mut(),
                3,
                0x4000_0000,
                std::ptr::null_mut(),
            )
        };
        assert!(
            h != INVALID,
            "open HID device: {}",
            std::io::Error::last_os_error()
        );
        Hid(h)
    }

    fn io(&self, write: Option<&[u8]>, read: &mut [u8], ms: u32) -> Option<usize> {
        // SAFETY: the event and buffers live until the operation completes or is cancelled
        // and drained below.
        unsafe {
            let ev = CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null());
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: ev,
            };
            let mut n = 0u32;
            let ok = match write {
                Some(w) => WriteFile(self.0, w.as_ptr(), w.len() as u32, &mut n, &mut ov),
                None => ReadFile(
                    self.0,
                    read.as_mut_ptr(),
                    read.len() as u32,
                    &mut n,
                    &mut ov,
                ),
            };
            let done = ok != 0 || GetOverlappedResultEx(self.0, &mut ov, &mut n, ms, 0) != 0;
            if !done {
                CancelIoEx(self.0, &mut ov);
                GetOverlappedResultEx(self.0, &mut ov, &mut n, u32::MAX, 0);
            }
            CloseHandle(ev);
            done.then_some(n as usize)
        }
    }

    fn write(&self, report: &[u8]) {
        assert_eq!(
            self.io(Some(report), &mut [], 1000),
            Some(report.len()),
            "HID write"
        );
    }

    fn read(&self, ms: u32) -> Option<[u8; 64]> {
        let mut b = [0u8; 64];
        (self.io(None, &mut b, ms)? == 64).then_some(b)
    }

    /// One of the HID strings, as hidapi (and so SDL) reads it.
    fn string(&self, get: unsafe extern "system" fn(Handle, *mut u16, u32) -> u8) -> String {
        let mut buf = [0u16; 126];
        // SAFETY: the buffer is 252 bytes long, as stated.
        let ok = unsafe { get(self.0, buf.as_mut_ptr(), 252) };
        assert!(ok != 0, "HID string: {}", std::io::Error::last_os_error());
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    /// The report layout Windows parsed from the descriptor (HidD_GetPreparsedData): every HID
    /// program asks for it before anything else.
    fn caps(&self) -> Caps {
        let mut caps = Caps::default();
        let mut data: Handle = std::ptr::null_mut();
        // SAFETY: out-parameters that outlive the calls; the preparsed data is freed once.
        unsafe {
            assert!(
                HidD_GetPreparsedData(self.0, &mut data) != 0,
                "HidD_GetPreparsedData: {}",
                std::io::Error::last_os_error()
            );
            assert_eq!(HidP_GetCaps(data, &mut caps), HIDP_STATUS_SUCCESS);
            HidD_FreePreparsedData(data);
        }
        caps
    }
}

fn usable() -> bool {
    let p = probe();
    if !matches!(p, Probe::Available { .. }) {
        eprintln!("SKIPPED: scpad driver not usable here ({p:?})");
    }
    matches!(p, Probe::Available { .. })
}

#[test]
fn pad_round_trip_through_hid() {
    if !usable() {
        return;
    }
    assert!(
        our_hid_paths().is_empty(),
        "a stale scpad pad is already present"
    );
    let cfg = PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x00, 0x02],
        ..PadConfig::default()
    };
    let created = Instant::now();
    let mut pad = Pad::create(&cfg).expect("create pad");
    wait_for("HID device", 10, || our_hid_paths().into_iter().next());
    eprintln!("pad visible as HID after {:?}", created.elapsed());
    // The very first pad on a machine can show VHF's own name ("HID VHF Driver") for a few
    // seconds while Windows installs scpadpad on that device id for the first time; after that,
    // every pad has its name from the start. Wait for it, and say how long it took.
    let path = wait_for("pad named by scpadpad", 60, || {
        our_hid_paths()
            .into_iter()
            .find(|p| product_name(p).as_deref() == Some(identity::PRODUCT_NAME))
    });
    eprintln!("pad named after {:?}", created.elapsed());
    let hid = Hid::open(&path);

    // 0. What the pad is called, and its report layout. The strings come from the scpadpad
    //    driver; the layout must pass through it untouched.
    let product = hid.string(HidD_GetProductString);
    let manufacturer = hid.string(HidD_GetManufacturerString);
    let serial = hid.string(HidD_GetSerialNumberString);
    eprintln!("HID strings: product {product:?}, manufacturer {manufacturer:?}, serial {serial:?}");
    let caps = hid.caps();
    eprintln!(
        "HID caps: usage {:04x}:{:04x}, input {} bytes, output {} bytes",
        caps.usage_page, caps.usage, caps.input_len, caps.output_len
    );
    assert_eq!(product, identity::PRODUCT_NAME);
    assert_eq!(manufacturer, identity::MANUFACTURER);
    assert_eq!(serial, identity::serial_string(cfg.serial));
    assert_eq!((caps.usage_page, caps.usage), (0x01, 0x05), "a gamepad");
    assert_eq!(caps.input_len as usize, sinput::INPUT_REPORT_SIZE);
    assert_eq!(caps.output_len as usize, sinput::COMMAND_REPORT_SIZE);

    talk_like_sdl(&mut pad, &cfg, |r| hid.write(r), || hid.read(200));

    drop(hid);
    let dropped = Instant::now();
    drop(pad);
    wait_for("device removal", 10, || {
        our_hid_paths().is_empty().then_some(())
    });
    eprintln!("pad removed {:?} after drop", dropped.elapsed());
}

/// How long a report takes from `send` to a finished `ReadFile`, as a game's read loop sees it.
/// Reads cross the scpadpad driver, so this includes what that driver costs. Prints the
/// distribution.
#[test]
fn submit_to_read_latency() {
    if !usable() {
        return;
    }
    let cfg = PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x02, 0x10],
        ..PadConfig::default()
    };
    let mut pad = Pad::create(&cfg).expect("create pad");
    let path = wait_for("HID device", 10, || our_hid_paths().into_iter().next());
    let hid = Hid::open(&path);

    const WARM_UP: usize = 100;
    const SAMPLES: usize = 2000;
    let mut micros = Vec::with_capacity(SAMPLES);
    let mut s = PadState::default();
    for i in 0..WARM_UP + SAMPLES {
        s.left_stick = [(i as i16) * 13 + 1, -(i as i16) - 1];
        s.set(Button::A, i % 2 == 0);
        let want = sinput::pack_input(&s);
        let sent = Instant::now();
        pad.send(&s).unwrap();
        wait_for("latency report", 2, || hid.read(200).filter(|r| *r == want));
        if i >= WARM_UP {
            micros.push(sent.elapsed().as_micros() as u64);
        }
    }
    micros.sort_unstable();
    let at = |p: usize| micros[(SAMPLES * p / 100).min(SAMPLES - 1)];
    eprintln!(
        "latency us: n={SAMPLES} p50={} p90={} p99={} max={}",
        at(50),
        at(90),
        at(99),
        micros[SAMPLES - 1]
    );
    drop(hid);
    drop(pad);
    wait_for("device removal", 10, || {
        our_hid_paths().is_empty().then_some(())
    });
}

/// A second live pad with the same serial is refused; once the first is gone it works again, also
/// right after the drop.
#[test]
fn same_serial_twice_is_refused() {
    if !usable() {
        return;
    }
    let cfg = PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x03, 0x01],
        ..PadConfig::default()
    };
    let first = Pad::create(&cfg).expect("first pad");
    let err = Pad::create(&cfg)
        .err()
        .expect("second pad with that serial");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "{err}");
    drop(first);
    drop(Pad::create(&cfg).expect("the serial is free again"));
    wait_for("device removal", 10, || {
        our_hid_paths().is_empty().then_some(())
    });
    eprintln!("same serial refused");
}

/// Two pads at once (two puck slots): two HID devices, both gone after drop. Run with
/// --test-threads=1 (CI does): it counts all scpad devices.
#[test]
fn two_pads_at_once() {
    if !usable() {
        return;
    }
    let mk = |i: u8| PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x01, i],
        index: i,
        ..PadConfig::default()
    };
    let a = Pad::create(&mk(0)).expect("pad 0");
    let b = Pad::create(&mk(1)).expect("pad 1");
    let paths = wait_for("two HID devices", 10, || {
        let p = our_hid_paths();
        (p.len() == 2).then_some(p)
    });
    for p in &paths {
        eprintln!("pad path: {}", String::from_utf16_lossy(&p[..p.len() - 1]));
    }
    drop(a);
    drop(b);
    wait_for("both removed", 10, || {
        our_hid_paths().is_empty().then_some(())
    });
    eprintln!("two pads removed");
}
