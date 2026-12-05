//! scpad-client: the whole interface between an app (for example a controller remapper) and the scpad
//! virtual controller. No daemon: each [`Pad`] is one virtual device owned by this process,
//! and it disappears when the `Pad` is dropped or the process dies.
//!
//! ```no_run
//! use scpad_client::{probe, Pad, PadConfig, Probe};
//! use scpad_proto::PadState;
//! if let Probe::Available { .. } = probe() {
//!     let mut pad = Pad::create(&PadConfig::default()).unwrap();
//!     pad.send(&PadState::default()).unwrap();
//!     while let Some(cmd) = pad.poll_output() {
//!         println!("{cmd:?}"); // rumble for the real controller's haptics
//!     }
//! } // dropped: a neutral report, then the device is removed
//! ```

pub use scpad_proto::Output;
pub use scpad_proto::identity::UsbId;
pub use scpad_proto::sdl_mapping;
pub use scpad_proto::sinput::{GamepadType, HostCommand};
pub use scpad_proto::{Button, Imu, PadState, Power, Touch};

use scpad_proto::{sinput, xinput};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

// Each backend has `probe()` and a `Device`, one virtual pad: `create`, `submit` (one input
// report), `read_output` (the raw bytes of the next output report from the host, or None after a
// short wait) and `wake_reader` (unblocks a pending `read_output`). Dropping the `Device` removes the pad.
#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod backend;
#[cfg(windows)]
#[path = "windows.rs"]
mod backend;
#[cfg(not(any(target_os = "linux", windows)))]
#[path = "unsupported.rs"]
mod backend;

/// Whether this machine can create pads right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Available {
        protocol_version: u16,
        max_pads: u8,
    },
    /// Linux: no `/dev/uhid` (kernel without CONFIG_UHID). Windows: driver not installed.
    NotInstalled,
    /// The device exists but this user may not open it (Linux: install the udev rule).
    NoPermission,
    /// Windows: an scpad driver is installed but speaks another protocol version (or a
    /// different descriptor) than this client. Update one of them.
    Incompatible {
        driver_protocol: u16,
    },
}

impl Probe {
    /// One plain-words sentence for the user.
    pub fn explain(&self) -> &'static str {
        match self {
            Probe::Available { .. } => "Virtual controllers are ready.",
            #[cfg(target_os = "linux")]
            Probe::NotInstalled => {
                "This Linux kernel has no /dev/uhid. Run `sudo modprobe uhid`; if that fails, the kernel \
                 was built without CONFIG_UHID and cannot host virtual controllers."
            }
            #[cfg(target_os = "linux")]
            Probe::NoPermission => {
                "/dev/uhid exists but your user may not open it. Install 70-scpad.rules into \
                 /etc/udev/rules.d/ and scpad-uhid.conf into /etc/modules-load.d/ (both are in \
                 github.com/vanloads/scpad, driver/linux), then restart."
            }
            #[cfg(not(target_os = "linux"))]
            Probe::NotInstalled => "The scpad driver is not installed on this PC yet.",
            #[cfg(not(target_os = "linux"))]
            Probe::NoPermission => "The scpad driver is installed but this account may not use it.",
            Probe::Incompatible { .. } => {
                "The installed scpad driver does not match this version of the app. Update the app and the driver together."
            }
        }
    }
}

/// Pads per process: four puck slots plus a wired and a Bluetooth controller.
pub const MAX_PADS: u8 = 6;

pub fn probe() -> Probe {
    backend::probe()
}

/// Whether creating or removing a pad of this output must be announced with a broadcast
/// WM_DEVICECHANGE (Windows). An XInput-mode pad adds no device node, so Windows announces
/// nothing, and Unreal Engine games look for new XInput pads only at startup and on that message.
/// An SInput pad is a real HID device, so Windows announces it itself.
fn needs_device_change_notice(output: Output) -> bool {
    cfg!(windows) && output == Output::XInput
}

/// Which way a [`Tap`]'s bytes went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapDirection {
    /// A report the app handed to the driver for games to read: every SInput or XInput input
    /// report (the neutral one on drop included) and the features reply.
    ToGame,
    /// A raw output report a game wrote to the pad (rumble, player LED, features request, ...),
    /// exactly as the driver returned it, before parsing.
    FromGame,
}

/// One raw report seen by a pad's tap ([`Pad::set_tap`]). For diagnostics only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tap {
    pub direction: TapDirection,
    /// The pad's output mode: says how to read `bytes` for [`TapDirection::ToGame`] (an SInput
    /// report with its id first, or an `XINPUT_GAMEPAD`).
    pub output: Output,
    /// The raw bytes, as submitted to or returned by the driver (Windows) or `/dev/uhid` (Linux).
    pub bytes: Vec<u8>,
    /// When the bytes were submitted or returned.
    pub at: Instant,
    /// [`TapDirection::FromGame`]: the parsed command, None when the bytes are not one.
    pub command: Option<HostCommand>,
}

/// Where a pad's raw reports go while someone listens. Shared with the reader thread. Off
/// (no sender) it costs one atomic load per report.
#[derive(Default)]
struct TapSlot {
    on: AtomicBool,
    tx: Mutex<Option<Sender<Tap>>>,
}

impl TapSlot {
    fn set(&self, tx: Option<Sender<Tap>>) {
        let mut slot = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        self.on.store(tx.is_some(), Ordering::Release);
        *slot = tx;
    }

    fn emit(
        &self,
        output: Output,
        direction: TapDirection,
        bytes: &[u8],
        command: Option<HostCommand>,
    ) {
        if !self.on.load(Ordering::Acquire) {
            return;
        }
        let mut slot = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tx) = slot.as_ref() else { return };
        let tap = Tap {
            direction,
            output,
            bytes: bytes.to_vec(),
            at: Instant::now(),
            command,
        };
        // The listener went away: stop tapping.
        if tx.send(tap).is_err() {
            *slot = None;
            self.on.store(false, Ordering::Release);
        }
    }
}

/// The input report for a state, as the driver takes it for this output.
fn pack(output: Output, s: &PadState) -> Vec<u8> {
    match output {
        Output::SInput => sinput::pack_input(s).to_vec(),
        Output::XInput => xinput::pack_gamepad(s).to_vec(),
    }
}

/// How a new pad presents itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PadConfig {
    /// Stable per physical controller or puck slot, so SDL keeps player slots across
    /// reconnects. Shown by SDL as "aa-bb-cc-dd-ee-ff".
    pub serial: [u8; 6],
    /// Pad number, used in the Linux `phys` string ("scpad/pad0").
    pub index: u8,
    /// None: [`scpad_proto::identity::PRODUCT_NAME`]. Linux only: a Windows pad always has that
    /// name.
    pub name: Option<String>,
    /// What SDL should treat the pad as (glyphs, layout). Default: Steam.
    pub gamepad_type: GamepadType,
    /// The USB id the pad presents; one of [`scpad_proto::identity::ALLOWED`]. Default:
    /// [`scpad_proto::identity::SINPUT_GENERIC`], which SDL 3.4+ games and emulators recognise
    /// without any patch.
    pub usb_id: UsbId,
    /// [`Output::SInput`] (default): the full SInput gamepad. [`Output::XInput`] (opt-in,
    /// Windows only, for games that read only XInput): an XInput controller instead, with no
    /// HID device, so a game never sees the pad twice. It carries sticks, triggers and the 15
    /// XInput buttons ([`scpad_proto::xinput::xinput_bit`]); grips, back buttons, trackpads and
    /// gyro are dropped, so map them in the app. XInput rumble arrives through
    /// [`Pad::poll_output`] as [`HostCommand::Rumble`]. At most four XInput pads at once.
    pub output: Output,
}

impl Default for PadConfig {
    fn default() -> Self {
        PadConfig {
            serial: [0x02, 0, 0, 0, 0, 0],
            index: 0,
            name: None,
            gamepad_type: GamepadType::Steam,
            usb_id: scpad_proto::identity::SINPUT_GENERIC,
            output: Output::SInput,
        }
    }
}

/// One virtual controller. Dropping it sends a neutral report and removes the device.
///
/// A small reader thread per pad answers SDL's features request at once (SDL waits about
/// 100 ms) and queues every other host command for [`Pad::poll_output`].
pub struct Pad {
    dev: Arc<backend::Device>,
    stop: Arc<AtomicBool>,
    tap: Arc<TapSlot>,
    reader: Option<JoinHandle<()>>,
    commands: Receiver<HostCommand>,
    last: PadState,
    output: Output,
}

impl Pad {
    pub fn create(cfg: &PadConfig) -> io::Result<Pad> {
        if cfg.index >= MAX_PADS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pad index out of range",
            ));
        }
        if !scpad_proto::identity::ALLOWED.contains(&cfg.usb_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usb_id is not one scpad may use",
            ));
        }
        if cfg.output == Output::XInput && !cfg!(windows) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "XInput mode is Windows-only; on Linux games read the SInput pad",
            ));
        }
        let dev = Arc::new(backend::Device::create(cfg)?);
        let features = sinput::pack_features(&sinput::Features {
            gamepad_type: cfg.gamepad_type,
            serial: cfg.serial,
        });
        let stop = Arc::new(AtomicBool::new(false));
        let tap = Arc::new(TapSlot::default());
        let output = cfg.output;
        let (tx, commands) = mpsc::channel();
        let reader = {
            let (dev, stop, tap) = (dev.clone(), stop.clone(), tap.clone());
            std::thread::Builder::new()
                .name(format!("scpad-pad{}", cfg.index))
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let raw = match dev.read_output() {
                            Ok(Some(raw)) => raw,
                            Ok(None) => continue,
                            Err(_) => return, // cancelled on drop, or the pad is gone
                        };
                        // The raw bytes are kept until the tap has them.
                        let cmd = sinput::parse_output(&raw);
                        tap.emit(output, TapDirection::FromGame, &raw, cmd);
                        match cmd {
                            Some(HostCommand::FeaturesRequest) => {
                                let _ = dev.submit(&features);
                                tap.emit(output, TapDirection::ToGame, &features, None);
                            }
                            Some(cmd) => {
                                let _ = tx.send(cmd);
                            }
                            None => {}
                        }
                    }
                })?
        };
        let mut pad = Pad {
            dev,
            stop,
            tap,
            reader: Some(reader),
            commands,
            last: PadState::default(),
            output: cfg.output,
        };
        pad.send(&PadState::default())?;
        if needs_device_change_notice(cfg.output) {
            backend::announce_device_change();
        }
        Ok(pad)
    }

    /// Report a new state. Never blocks on the game; call at up to 1 kHz.
    pub fn send(&mut self, s: &PadState) -> io::Result<()> {
        self.last = *s;
        self.submit(s)
    }

    fn submit(&self, s: &PadState) -> io::Result<()> {
        let report = pack(self.output, s);
        let r = self.dev.submit(&report);
        self.tap
            .emit(self.output, TapDirection::ToGame, &report, None);
        r
    }

    /// Diagnostics: send a copy of every raw report to `tx` ([`Tap`]): each input report
    /// submitted for games (`send`, the features reply, the neutral report on drop) and each raw
    /// output report games wrote, before it is parsed. `None` stops it. Off by default; while
    /// off it costs one atomic load per report. A dropped receiver also stops it.
    pub fn set_tap(&self, tx: Option<Sender<Tap>>) {
        self.tap.set(tx);
    }

    /// The next command from the host (rumble, player LED, ...), if any. Features requests are
    /// answered internally and never show up here.
    pub fn poll_output(&mut self) -> Option<HostCommand> {
        self.commands.try_recv().ok()
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        let _ = self.submit(&self.last.neutral());
        self.stop.store(true, Ordering::Relaxed);
        if let Some(r) = self.reader.take() {
            // Woken until it ends: a single wake is lost if the reader was between two reads.
            while !r.is_finished() {
                self.dev.wake_reader();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let _ = r.join();
        }
        // The reader's Arc is gone, so the device is removed with ours, right after this
        // returns and well before the first notice goes out.
        if needs_device_change_notice(self.output) {
            backend::announce_device_change();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_off_sends_nothing_and_on_sends_the_raw_bytes() {
        let slot = TapSlot::default();
        slot.emit(Output::SInput, TapDirection::ToGame, &[1, 2, 3], None);
        let (tx, rx) = mpsc::channel();
        slot.set(Some(tx));
        let report = pack(Output::SInput, &PadState::default());
        slot.emit(Output::SInput, TapDirection::ToGame, &report, None);
        let rumble = [
            sinput::REPORT_ID_OUTPUT_CMDDAT,
            sinput::CMD_HAPTIC,
            2,
            9,
            0,
            7,
            0,
        ];
        let cmd = sinput::parse_output(&rumble);
        slot.emit(Output::SInput, TapDirection::FromGame, &rumble, cmd);
        let got: Vec<Tap> = rx.try_iter().collect();
        assert_eq!(got.len(), 2, "nothing from before the tap was set");
        assert_eq!(
            (got[0].direction, &got[0].bytes[..]),
            (TapDirection::ToGame, &report[..])
        );
        assert_eq!(got[1].direction, TapDirection::FromGame);
        assert_eq!(got[1].bytes, rumble);
        assert_eq!(
            got[1].command,
            Some(HostCommand::Rumble { left: 9, right: 7 })
        );
        assert!(got[0].at <= got[1].at);
        slot.set(None);
        slot.emit(Output::SInput, TapDirection::ToGame, &report, None);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn tap_stops_when_the_listener_is_gone() {
        let slot = TapSlot::default();
        let (tx, rx) = mpsc::channel();
        slot.set(Some(tx));
        drop(rx);
        slot.emit(Output::XInput, TapDirection::ToGame, &[0; 12], None);
        assert!(!slot.on.load(Ordering::Acquire));
    }

    #[test]
    fn packed_reports_match_the_wire_formats() {
        let s = PadState {
            left_trigger: 32767,
            ..Default::default()
        };
        assert_eq!(pack(Output::SInput, &s), sinput::pack_input(&s).to_vec());
        assert_eq!(pack(Output::XInput, &s), xinput::pack_gamepad(&s).to_vec());
    }

    #[test]
    fn device_change_notice_only_for_xinput_pads_on_windows() {
        assert!(!needs_device_change_notice(Output::SInput));
        assert_eq!(needs_device_change_notice(Output::XInput), cfg!(windows));
    }
}
