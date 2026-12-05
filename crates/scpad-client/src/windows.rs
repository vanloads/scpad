//! Windows backend: one handle on `\\.\ScpadControl` per pad (docs/DESIGN.md). The UMDF2 driver
//! deletes the pad when the handle closes, including when the process dies.
//!
//! Plain Win32 FFI (kernel32, plus user32 for the device-change notice), no extra crates. The handle is overlapped so the reader
//! thread's pended GET_OUTPUT never blocks SUBMIT on the same handle.

use crate::{PadConfig, Probe};
use scpad_proto::{control, descriptor, sinput};
use std::ffi::c_void;
use std::io;

type Handle = *mut c_void;
const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_ALREADY_EXISTS: i32 = 183;
const ERROR_IO_PENDING: i32 = 997;

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: Handle,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sa: *mut c_void,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn DeviceIoControl(
        h: Handle,
        code: u32,
        inbuf: *const c_void,
        inlen: u32,
        outbuf: *mut c_void,
        outlen: u32,
        returned: *mut u32,
        ov: *mut Overlapped,
    ) -> i32;
    fn GetOverlappedResult(h: Handle, ov: *mut Overlapped, transferred: *mut u32, wait: i32)
    -> i32;
    fn CreateEventW(sa: *mut c_void, manual_reset: i32, initial: i32, name: *const u16) -> Handle;
    fn CancelIoEx(h: Handle, ov: *mut Overlapped) -> i32;
    fn CloseHandle(h: Handle) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SendMessageTimeoutW(
        hwnd: Handle,
        msg: u32,
        wparam: usize,
        lparam: isize,
        flags: u32,
        timeout_ms: u32,
        result: *mut usize,
    ) -> isize;
}

const HWND_BROADCAST: Handle = 0xffff as Handle;
const WM_DEVICECHANGE: u32 = 0x0219;
const DBT_DEVNODES_CHANGED: usize = 0x0007;
const SMTO_ABORTIFHUNG: u32 = 0x0002;

/// When the device-change notice goes out, each delay after the previous one.
///
/// The driver marks the XInput slot connected before CREATE_PAD returns, but the first XInput pad
/// also switches on the XUSB interface, and xinput1_4 may learn about that interface a moment
/// later. A game that re-polls too early would find nothing and wait for the next notice, so the
/// first one waits 250 ms (unnoticeable when switching a pad on). The second, a second later,
/// is insurance for a slow system or a game busy loading; it costs one broadcast and games only
/// re-poll the four slots on it. On removal the same delays let the handle close first. (A
/// process that exits right after dropping its pad may never send the removal notice; games
/// still notice a pad going away, because they poll the pads they already have.)
const NOTICE_DELAYS: [std::time::Duration; 2] = [
    std::time::Duration::from_millis(250),
    std::time::Duration::from_millis(1000),
];

/// Tells every top-level window on this desktop that "devices changed", as Windows does when a
/// devnode comes or goes. An XInput-mode pad adds no devnode, so Windows sends nothing, and games
/// that look for new XInput pads only on this message (Unreal Engine) would never see it
/// (docs/DESIGN.md). Runs on its own short-lived thread, so the caller never waits on a slow
/// window.
pub fn announce_device_change() {
    let spawned = std::thread::Builder::new()
        .name("scpad-devchange".into())
        .spawn(|| {
            for delay in NOTICE_DELAYS {
                std::thread::sleep(delay);
                broadcast_devnodes_changed();
            }
        });
    // Best effort: without the notice the pad still works in games that poll.
    drop(spawned);
}

fn broadcast_devnodes_changed() {
    let mut result = 0usize;
    // SAFETY: no pointers are passed (lparam 0). SMTO_ABORTIFHUNG skips hung windows at once and
    // the 1 s timeout bounds the wait on each responsive one (Windows applies it per window;
    // a game's handler only sets a flag). We are on our own thread, so waiting is harmless. Windows of higher integrity (an elevated game when
    // we are not) are skipped by UIPI; the call still returns.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_DEVICECHANGE,
            DBT_DEVNODES_CHANGED,
            0,
            SMTO_ABORTIFHUNG,
            1000,
            &mut result,
        )
    };
}

/// An owned Win32 handle, shared between the pad and its reader thread.
struct Owned(Handle);
// SAFETY: Win32 handles may be used from any thread; all I/O here is per-call OVERLAPPED.
unsafe impl Send for Owned {}
// SAFETY: as above.
unsafe impl Sync for Owned {}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once.
        unsafe { CloseHandle(self.0) };
    }
}

fn open_control() -> io::Result<Owned> {
    let path: Vec<u16> = control::DEVICE_PATH.encode_utf16().chain([0]).collect();
    // SAFETY: valid NUL-terminated path; the result is checked.
    let h = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(Owned(h))
}

/// One DeviceIoControl, waiting for completion (pended requests included).
fn ioctl(h: &Owned, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
    // SAFETY: an unnamed manual-reset event; checked below and closed by Owned.
    let event = Owned(unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) });
    if event.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut ov = Overlapped {
        internal: 0,
        internal_high: 0,
        offset: 0,
        offset_high: 0,
        event: event.0,
    };
    let mut n = 0u32;
    // SAFETY: buffers outlive the call; GetOverlappedResult waits before they go out of scope.
    let ok = unsafe {
        DeviceIoControl(
            h.0,
            code,
            input.as_ptr().cast(),
            input.len() as u32,
            output.as_mut_ptr().cast(),
            output.len() as u32,
            &mut n,
            &mut ov,
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_IO_PENDING) {
            return Err(e);
        }
        // SAFETY: same handle and OVERLAPPED as the pending call; waits for completion.
        if unsafe { GetOverlappedResult(h.0, &mut ov, &mut n, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(n as usize)
}

/// The driver's GET_INFO reply, if it speaks our protocol and descriptor; else the probe result.
fn check_driver(h: &Owned) -> Result<control::Info, Probe> {
    let mut out = [0u8; control::Info::SIZE];
    let info = ioctl(h, control::IOCTL_GET_INFO, &[], &mut out)
        .ok()
        .and_then(|n| control::Info::parse(&out[..n]))
        .ok_or(Probe::NotInstalled)?;
    if info.protocol_version != scpad_proto::PROTOCOL_VERSION
        || info.descriptor_crc32 != descriptor::DESCRIPTOR_CRC32
    {
        return Err(Probe::Incompatible {
            driver_protocol: info.protocol_version,
        });
    }
    Ok(info)
}

pub fn probe() -> Probe {
    let h = match open_control() {
        Ok(h) => h,
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => return Probe::NoPermission,
        Err(_) => return Probe::NotInstalled,
    };
    match check_driver(&h) {
        Ok(i) => Probe::Available {
            protocol_version: i.protocol_version,
            max_pads: i.max_pads.min(u8::MAX as u16) as u8,
        },
        Err(p) => p,
    }
}

pub struct Device(Owned);

impl Device {
    pub fn create(cfg: &PadConfig) -> io::Result<Device> {
        let h = open_control()?;
        let info = check_driver(&h)
            .map_err(|p| io::Error::new(io::ErrorKind::Unsupported, p.explain()))?;
        // An older driver ignores the output byte and would make an SInput pad instead.
        if cfg.output == crate::Output::XInput && info.features & control::feature::XINPUT == 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the installed scpad driver is too old for XInput mode; update the driver",
            ));
        }
        let req = control::CreatePad {
            index: cfg.index,
            output: cfg.output,
            serial: cfg.serial,
            usb_id: cfg.usb_id,
        };
        // The driver refuses a serial that is in use. A pad closed a moment ago may still be
        // unplugging, so give it a second.
        let start = std::time::Instant::now();
        loop {
            match ioctl(&h, control::IOCTL_CREATE_PAD, &req.to_bytes(), &mut []) {
                Ok(_) => return Ok(Device(h)),
                Err(e) if e.raw_os_error() != Some(ERROR_ALREADY_EXISTS) => return Err(e),
                Err(_) if start.elapsed() > std::time::Duration::from_secs(1) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "another program already has a virtual controller with this serial",
                    ));
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
    }

    pub fn submit(&self, report: &[u8]) -> io::Result<()> {
        ioctl(&self.0, control::IOCTL_SUBMIT, report, &mut []).map(drop)
    }

    /// Pends until the host writes an output report, then returns its raw bytes (the whole
    /// GET_OUTPUT buffer); fails once cancelled or the pad is gone.
    pub fn read_output(&self) -> io::Result<Option<Vec<u8>>> {
        let mut buf = [0u8; sinput::COMMAND_REPORT_SIZE];
        let n = ioctl(&self.0, control::IOCTL_GET_OUTPUT, &[], &mut buf)?;
        Ok(Some(buf[..n].to_vec()))
    }

    pub fn wake_reader(&self) {
        // SAFETY: cancels every pending I/O on our handle (the reader's GET_OUTPUT).
        unsafe { CancelIoEx(self.0.0, std::ptr::null_mut()) };
    }
}
