//! Windows end-to-end, opt-in XInput mode: create an XInput-mode pad through the scpad driver,
//! then read it through Windows' own XInput DLLs (`xinput1_4.dll` and `xinput9_1_0.dll`, loaded
//! at run time) exactly as a game does: state, capabilities, rumble back to the app, and
//! "not connected" after drop. Logs every step (the XUSB interfaces present, the driver's raw
//! XUSB replies, every user index's result) so one CI run shows what went wrong.
//! Skips (passes with a note) when the installed driver is missing or older.
#![cfg(windows)]

use scpad_client::{Button, HostCommand, Output, Pad, PadConfig, PadState, Probe, probe};
use scpad_proto::xinput::{self, xbtn};
use std::ffi::c_void;
use std::time::{Duration, Instant};

type Handle = *mut c_void;
const INVALID: Handle = -1isize as Handle;
const ERROR_SUCCESS: u32 = 0;
const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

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
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
struct Gamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct State {
    packet: u32,
    gamepad: Gamepad,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct Vibration {
    left: u16,
    right: u16,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct Capabilities {
    kind: u8,
    sub_kind: u8,
    flags: u16,
    gamepad: Gamepad,
    vibration: Vibration,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> *const c_void;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sa: *mut c_void,
        disp: u32,
        flags: u32,
        t: Handle,
    ) -> Handle;
    fn DeviceIoControl(
        h: Handle,
        code: u32,
        inbuf: *const c_void,
        inlen: u32,
        outbuf: *mut c_void,
        outlen: u32,
        returned: *mut u32,
        ov: *mut c_void,
    ) -> i32;
    fn CloseHandle(h: Handle) -> i32;
}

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

fn xusb_guid() -> Guid {
    let (d1, d2, d3, d4) = xinput::INTERFACE_GUID;
    Guid { d1, d2, d3, d4 }
}

/// Paths of every present XUSB interface (ours and any real Xbox controller's).
fn xusb_paths() -> Vec<String> {
    let g = xusb_guid();
    let mut found = Vec::new();
    // SAFETY: plain out-parameter calls; every buffer outlives its call.
    unsafe {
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
            let wide: Vec<u16> = buf[4..]
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|c| *c != 0)
                .collect();
            found.push(String::from_utf16_lossy(&wide));
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    found
}

/// One XUSB IOCTL on an interface path, as XInput sends it. Err = the Win32 error.
fn xusb_ioctl(path: &str, code: u32, input: &[u8], out_len: usize) -> Result<Vec<u8>, String> {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut out = vec![0u8; out_len];
    // SAFETY: NUL-terminated path; buffers outlive the synchronous call; handle closed once.
    unsafe {
        let h = CreateFileW(
            wide.as_ptr(),
            0xC000_0000,
            3,
            std::ptr::null_mut(),
            3,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID {
            return Err(format!("open: {}", std::io::Error::last_os_error()));
        }
        let mut n = 0u32;
        let ok = DeviceIoControl(
            h,
            code,
            input.as_ptr().cast(),
            input.len() as u32,
            out.as_mut_ptr().cast(),
            out.len() as u32,
            &mut n,
            std::ptr::null_mut(),
        );
        let err = std::io::Error::last_os_error();
        CloseHandle(h);
        if ok == 0 {
            return Err(err.to_string());
        }
        out.truncate(n as usize);
    }
    Ok(out)
}

/// Every XUSB interface, and what each answers to GET_INFORMATION and per-slot GET_GAMEPAD_STATE.
fn dump_xusb(when: &str) -> Vec<String> {
    let paths = xusb_paths();
    eprintln!("[{when}] XUSB interfaces present: {}", paths.len());
    for p in &paths {
        eprintln!("  {p}");
        match xusb_ioctl(p, xinput::IOCTL_GET_INFORMATION, &[], 12) {
            Ok(info) => {
                eprintln!("    GET_INFORMATION: {info:02x?}");
                let slots = info.get(2).copied().unwrap_or(0);
                for slot in 0..slots.min(8) {
                    let mut req = xinput::XUSB_VERSION.to_le_bytes().to_vec();
                    req.push(slot);
                    match xusb_ioctl(p, xinput::IOCTL_GET_GAMEPAD_STATE, &req, 29) {
                        Ok(s) => eprintln!("    GET_GAMEPAD_STATE slot {slot}: {s:02x?}"),
                        Err(e) => eprintln!("    GET_GAMEPAD_STATE slot {slot}: error {e}"),
                    }
                }
            }
            Err(e) => eprintln!("    GET_INFORMATION: error {e}"),
        }
    }
    paths
}

type GetState = unsafe extern "system" fn(u32, *mut State) -> u32;
type SetState = unsafe extern "system" fn(u32, *mut Vibration) -> u32;
type GetCaps = unsafe extern "system" fn(u32, u32, *mut Capabilities) -> u32;

struct XInput {
    name: &'static str,
    get_state: GetState,
    set_state: SetState,
    get_caps: GetCaps,
}

impl XInput {
    fn load(name: &'static str) -> XInput {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the module stays loaded for the process; the exports have these signatures
        // (XInput's documented API).
        unsafe {
            let m = LoadLibraryW(wide.as_ptr());
            assert!(
                !m.is_null(),
                "load {name}: {}",
                std::io::Error::last_os_error()
            );
            let f = |sym: &[u8]| {
                let p = GetProcAddress(m, sym.as_ptr());
                assert!(!p.is_null(), "{name} has no {sym:?}");
                p
            };
            XInput {
                name,
                get_state: std::mem::transmute::<*const c_void, GetState>(f(b"XInputGetState\0")),
                set_state: std::mem::transmute::<*const c_void, SetState>(f(b"XInputSetState\0")),
                get_caps: std::mem::transmute::<*const c_void, GetCaps>(f(
                    b"XInputGetCapabilities\0",
                )),
            }
        }
    }

    fn state(&self, i: u32) -> (u32, State) {
        let mut s = State::default();
        // SAFETY: a valid out-pointer.
        (unsafe { (self.get_state)(i, &mut s) }, s)
    }

    fn all(&self) -> [(u32, State); 4] {
        [0, 1, 2, 3].map(|i| self.state(i))
    }

    fn print_all(&self, when: &str) {
        for (i, (rc, s)) in self.all().iter().enumerate() {
            eprintln!(
                "[{when}] {} XInputGetState({i}) = {rc} packet {} {:?}",
                self.name, s.packet, s.gamepad
            );
        }
    }
}

fn wait<T>(secs: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if let Some(v) = f() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
fn xinput_mode_through_windows_xinput() {
    let p = probe();
    if !matches!(p, Probe::Available { .. }) {
        eprintln!("SKIPPED: scpad driver not usable here ({p:?})");
        return;
    }
    let dlls = [
        XInput::load("xinput1_4.dll"),
        XInput::load("xinput9_1_0.dll"),
    ];
    let before = dump_xusb("before");
    for x in &dlls {
        x.print_all("before");
    }

    let cfg = PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x03, 0x01],
        output: Output::XInput,
        ..PadConfig::default()
    };
    let mut pad = match Pad::create(&cfg) {
        Ok(pad) => pad,
        // A driver from before XInput mode: the client refuses rather than make an SInput pad.
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
            eprintln!("SKIPPED: {e}");
            return;
        }
        Err(e) => panic!("create XInput-mode pad: {e}"),
    };
    let mut s = PadState {
        left_stick: [1000, -2000],
        right_stick: [-3000, 4000],
        left_trigger: 32767,
        right_trigger: 16384,
        ..PadState::default()
    };
    s.set(Button::A, true);
    s.set(Button::Lb, true);
    s.set(Button::DpadUp, true);
    s.set(Button::LeftGrip, true); // no XInput equivalent: must not show up
    pad.send(&s).unwrap();
    let want = Gamepad {
        buttons: xbtn::A | xbtn::LEFT_SHOULDER | xbtn::DPAD_UP,
        left_trigger: 255,
        right_trigger: 128,
        lx: 1000,
        ly: -2000,
        rx: -3000,
        ry: 4000,
    };
    let during = dump_xusb("pad created");
    let ours: Vec<&String> = during.iter().filter(|p| !before.contains(p)).collect();
    eprintln!("XUSB interface(s) that appeared with the pad: {ours:?}");

    for (n, x) in dlls.iter().enumerate() {
        let found = wait(5, || {
            x.all()
                .iter()
                .position(|(rc, st)| *rc == ERROR_SUCCESS && st.gamepad == want)
        });
        x.print_all("pad created");
        let i = found.unwrap_or_else(|| panic!("{} never reported our state", x.name)) as u32;
        eprintln!("{}: connected at user index {i}", x.name);

        let mut caps = Capabilities::default();
        // SAFETY: a valid out-pointer.
        let rc = unsafe { (x.get_caps)(i, 0, &mut caps) };
        eprintln!("{} XInputGetCapabilities({i}) = {rc} {caps:?}", x.name);
        assert_eq!(rc, ERROR_SUCCESS, "{} capabilities", x.name);
        assert_eq!(caps.kind, 1, "XINPUT_DEVTYPE_GAMEPAD");

        // A new state must reach XInput with a new packet number.
        let (_, old) = x.state(i);
        let mut s2 = s;
        s2.set(Button::B, true);
        pad.send(&s2).unwrap();
        let (rc, new) = x.state(i);
        eprintln!(
            "{} after send: rc {rc} packet {} {:?}",
            x.name, new.packet, new.gamepad
        );
        assert_eq!(new.gamepad.buttons, want.buttons | xbtn::B);
        assert_ne!(new.packet, old.packet, "packet number must change");
        pad.send(&s).unwrap();

        // XInput rumble comes back to the app as plain rumble. Earlier commands (an LED set by
        // XInput, rumble from the other DLL) are skipped.
        let (left, right) = (0x80 + n as u8, 0x40 + n as u8);
        let mut v = Vibration {
            left: (left as u16) << 8,
            right: (right as u16) << 8,
        };
        // SAFETY: a valid in-pointer.
        let rc = unsafe { (x.set_state)(i, &mut v) };
        eprintln!("{} XInputSetState({i}, {v:?}) = {rc}", x.name);
        assert_eq!(rc, ERROR_SUCCESS);
        let got = wait(2, || match pad.poll_output() {
            Some(HostCommand::Rumble { left: l, right: r }) if (l, r) == (left, right) => Some(()),
            Some(other) => {
                eprintln!("  (poll_output: {other:?})");
                None
            }
            None => None,
        });
        assert!(
            got.is_some(),
            "{}: rumble never reached poll_output",
            x.name
        );
        eprintln!("{}: xinput rumble ok", x.name);
    }

    let dropped = Instant::now();
    drop(pad);
    for x in &dlls {
        let gone = wait(5, || {
            x.all()
                .iter()
                .all(|(rc, _)| *rc == ERROR_DEVICE_NOT_CONNECTED)
                .then_some(())
        });
        x.print_all("pad dropped");
        assert!(gone.is_some(), "{} still reports a pad after drop", x.name);
    }
    eprintln!("xinput pad removed {:?} after drop", dropped.elapsed());
    let after = dump_xusb("pad dropped");
    assert!(
        ours.iter().all(|p| !after.contains(p)),
        "our XUSB interface should be disabled again with no XInput-mode pad"
    );
    assert!(
        !ours.is_empty(),
        "no new XUSB interface appeared with the pad"
    );
}

/// An SInput pad (the default) must not expose anything to XInput.
#[test]
fn sinput_pad_is_invisible_to_xinput() {
    let p = probe();
    if !matches!(p, Probe::Available { .. }) {
        eprintln!("SKIPPED: scpad driver not usable here ({p:?})");
        return;
    }
    let before = xusb_paths();
    let pad = Pad::create(&PadConfig {
        serial: [0x02, 0x5c, 0x9a, 0xd0, 0x03, 0x02],
        ..PadConfig::default()
    })
    .expect("create SInput pad");
    std::thread::sleep(Duration::from_millis(500));
    let during = xusb_paths();
    drop(pad);
    eprintln!("XUSB interfaces with an SInput pad: {during:?} (before: {before:?})");
    assert_eq!(during, before, "an SInput pad changed the XUSB interfaces");
    eprintln!("sinput pad invisible to xinput");
}
