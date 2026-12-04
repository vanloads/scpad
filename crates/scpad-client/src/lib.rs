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
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;

// Each backend has `probe()` and a `Device`, one virtual pad: `create`, `submit` (one input
// report), `read_command` (the next host command, or None after a short wait) and `wake_reader`
// (unblocks a pending `read_command`). Dropping the `Device` removes the pad.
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
        let (tx, commands) = mpsc::channel();
        let reader = {
            let (dev, stop) = (dev.clone(), stop.clone());
            std::thread::Builder::new()
                .name(format!("scpad-pad{}", cfg.index))
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match dev.read_command() {
                            Ok(Some(HostCommand::FeaturesRequest)) => {
                                let _ = dev.submit(&features);
                            }
                            Ok(Some(cmd)) => {
                                let _ = tx.send(cmd);
                            }
                            Ok(None) => {}
                            Err(_) => return, // cancelled on drop, or the pad is gone
                        }
                    }
                })?
        };
        let mut pad = Pad {
            dev,
            stop,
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
        match self.output {
            Output::SInput => self.dev.submit(&sinput::pack_input(s)),
            Output::XInput => self.dev.submit(&xinput::pack_gamepad(s)),
        }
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
    fn device_change_notice_only_for_xinput_pads_on_windows() {
        assert!(!needs_device_change_notice(Output::SInput));
        assert_eq!(needs_device_change_notice(Output::XInput), cfg!(windows));
    }
}
