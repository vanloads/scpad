//! Platforms without an scpad backend (anything other than Linux and Windows).

use crate::{HostCommand, PadConfig, Probe};
use std::io;

/// Windows only: no XInput mode here.
pub fn announce_device_change() {}

pub fn probe() -> Probe {
    Probe::NotInstalled
}

/// Never created, so the methods below cannot run.
pub enum Device {}

impl Device {
    pub fn create(_cfg: &PadConfig) -> io::Result<Device> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "scpad driver not available on this OS yet",
        ))
    }

    pub fn submit(&self, _report: &[u8]) -> io::Result<()> {
        match *self {}
    }

    pub fn read_command(&self) -> io::Result<Option<HostCommand>> {
        match *self {}
    }

    pub fn wake_reader(&self) {
        match *self {}
    }
}
