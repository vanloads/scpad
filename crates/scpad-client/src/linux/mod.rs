//! Linux backend: one `/dev/uhid` fd per pad (docs/DESIGN.md). The kernel removes the device when
//! the fd closes, including on a crash, so no cleanup service is needed.

mod uhid;

use crate::{MAX_PADS, PadConfig, Probe};
use scpad_proto::identity;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

fn open_uhid() -> io::Result<OwnedFd> {
    // SAFETY: a valid NUL-terminated path; the returned fd is checked before use.
    let fd = unsafe { libc::open(c"/dev/uhid".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd was just opened and is owned by nobody else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Windows only: no XInput mode here.
pub fn announce_device_change() {}

pub fn probe() -> Probe {
    match open_uhid() {
        Ok(_) => Probe::Available {
            protocol_version: scpad_proto::PROTOCOL_VERSION,
            max_pads: MAX_PADS,
        },
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Probe::NoPermission,
        Err(_) => Probe::NotInstalled,
    }
}

pub struct Device(OwnedFd);

impl Device {
    pub fn create(cfg: &PadConfig) -> io::Result<Device> {
        let dev = Device(open_uhid()?);
        let name = cfg.name.as_deref().unwrap_or(identity::PRODUCT_NAME);
        let phys = format!("{}{}", identity::PHYS_PREFIX, cfg.index);
        let uniq = identity::serial_string(cfg.serial);
        dev.write(&uhid::create2(name, &phys, &uniq, cfg.usb_id)[..])?;
        Ok(dev)
    }

    /// uhid takes one whole event per write; a short write never happens for a valid event.
    fn write(&self, e: &[u8]) -> io::Result<()> {
        // SAFETY: e is a live buffer of e.len() bytes.
        if unsafe { libc::write(self.0.as_raw_fd(), e.as_ptr().cast(), e.len()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn submit(&self, report: &[u8]) -> io::Result<()> {
        self.write(&uhid::input2(report)[..])
    }

    /// Waits up to 50 ms for a kernel event and returns the raw bytes of an output report (report
    /// id first); answers report requests itself.
    pub fn read_output(&self) -> io::Result<Option<Vec<u8>>> {
        let fd = self.0.as_raw_fd();
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut pfd, 1, 50) } <= 0 {
            return Ok(None);
        }
        let mut buf = [0u8; uhid::EVENT_SIZE];
        // SAFETY: buf is a live buffer of buf.len() bytes.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        Ok(match uhid::parse(&buf[..n.max(0) as usize]) {
            Some(uhid::FromKernel::Output(data)) => Some(data.to_vec()),
            // We have no feature reports; answer at once so nobody waits for the kernel timeout.
            Some(uhid::FromKernel::ReportRequest { reply, id }) => {
                let _ = self.write(&uhid::report_reply(reply, id)[..]);
                None
            }
            None => None,
        })
    }

    /// Nothing to do: `read_output` returns every 50 ms.
    pub fn wake_reader(&self) {}
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.write(&uhid::destroy()[..]);
    }
}
