//! scpad-dsu: a DSU ("cemuhook" UDP) server for scpad pads.
//!
//! Emulators that read motion and touch over DSU (Eden and the yuzu family, Dolphin, Azahar/Citra,
//! Cemu, Ryujinx) can use it next to the virtual pad. It matters for **touch** in Eden, Dolphin and
//! Azahar, which read trackpads only from DSU, and for motion in apps whose SDL has no SInput
//! driver. It opens a local network port, so apps should run it only when their user turns it on.
//! Up to 4 slots. Touch 1 is the right trackpad (Dolphin and Azahar read only touch 1),
//! touch 2 the left.
//!
//! No thread and no dependencies: call [`Server::update`] whenever a slot has a new state (each
//! controller report, ~250 Hz). It answers pending requests and sends pad data to every client
//! subscribed to that slot. Clients that stop asking for 5 s are dropped.
//!
//! ```no_run
//! use scpad_dsu::Server;
//! let mut dsu = Server::bind_default().unwrap(); // 127.0.0.1:26760
//! dsu.set_connected(0, [0x02, 0x5c, 0x9a, 0xd0, 0x00, 0x01]);
//! # let state = scpad_proto::PadState::default();
//! dsu.update(0, &state).unwrap(); // per new controller state
//! dsu.set_disconnected(0);
//! ```

pub mod packet;

use packet::{Dynamic, Request, SLOTS, SlotInfo};
use scpad_proto::{Button, PadState};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// Clients that sent no request for this long are dropped (DS4Windows, BetterJoy, joycond).
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

struct Client {
    addr: SocketAddr,
    all: bool,
    slots: [bool; SLOTS],
    seen: Instant,
}

/// Requests handled per [`Server::poll`], and clients served at once.
const MAX_PER_POLL: usize = 64;
const MAX_CLIENTS: usize = 16;

#[derive(Default)]
struct Slot {
    connected: bool,
    mac: [u8; 6],
    dynamic: Dynamic,
    last_imu_us: Option<u32>,
    battery: u8,
    touching: [bool; 2],
}

pub struct Server {
    sock: UdpSocket,
    sender: u32,
    clients: Vec<Client>,
    slots: [Slot; SLOTS],
}

impl Server {
    /// Listen on `addr`. Use a loopback address unless other machines should see the pad.
    pub fn bind(addr: SocketAddr) -> io::Result<Server> {
        let sock = UdpSocket::bind(addr)?;
        sock.set_nonblocking(true)?;
        let sender = std::process::id() ^ 0x5c9a_0000;
        Ok(Server {
            sock,
            sender,
            clients: Vec::new(),
            slots: Default::default(),
        })
    }

    /// 127.0.0.1:26760, the port emulators use by default.
    pub fn bind_default() -> io::Result<Server> {
        Server::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, packet::PORT)))
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.sock.local_addr()
    }

    /// Clients that asked for pad data in the last [`CLIENT_TIMEOUT`] (emulators connected now).
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    /// Mark `slot` (0..4) as a connected pad. `mac` should be stable for that pad (for example
    /// from its serial) and non-zero.
    pub fn set_connected(&mut self, slot: usize, mac: [u8; 6]) {
        if let Some(s) = self.slots.get_mut(slot) {
            *s = Slot {
                connected: true,
                mac,
                // Keep the counter rising across reconnects: clients drop repeats.
                dynamic: Dynamic {
                    counter: s.dynamic.counter,
                    ..Dynamic::default()
                },
                ..Slot::default()
            };
        }
    }

    pub fn set_disconnected(&mut self, slot: usize) {
        if let Some(s) = self.slots.get_mut(slot) {
            s.connected = false;
        }
    }

    /// Answer pending requests without sending pad data. [`Server::update`] calls this itself.
    pub fn poll(&mut self) -> io::Result<()> {
        let mut buf = [0u8; 128];
        // Bounded, so a program flooding the port can't hold up the caller's controller loop.
        for _ in 0..MAX_PER_POLL {
            let (n, from) = match self.sock.recv_from(&mut buf) {
                Ok(r) => r,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                // Windows reports an ICMP "port unreachable" from an earlier send this way.
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                // Windows: a datagram longer than `buf` (WSAEMSGSIZE). Not a DSU request; skip it.
                Err(e) if cfg!(windows) && e.raw_os_error() == Some(10040) => continue,
                Err(e) => return Err(e),
            };
            match packet::parse_request(&buf[..n]) {
                Some(Request::Version) => {
                    self.send_to(&packet::version_response(self.sender), from);
                }
                Some(Request::PortInfo(slots)) => {
                    for slot in slots {
                        let info = self.info(slot as usize);
                        self.send_to(&packet::port_info_response(self.sender, &info), from);
                    }
                }
                Some(Request::PadData { all, slot, mac }) => {
                    let by_mac =
                        mac.and_then(|m| self.slots.iter().position(|s| s.connected && s.mac == m));
                    let wanted = slot.map(|s| s as usize).filter(|&s| s < SLOTS).or(by_mac);
                    let c = match self.clients.iter().position(|c| c.addr == from) {
                        Some(i) => &mut self.clients[i],
                        None if self.clients.len() >= MAX_CLIENTS => continue,
                        None => {
                            self.clients.push(Client {
                                addr: from,
                                all: false,
                                slots: [false; SLOTS],
                                seen: Instant::now(),
                            });
                            self.clients.last_mut().unwrap()
                        }
                    };
                    c.seen = Instant::now();
                    c.all |= all;
                    if let Some(s) = wanted {
                        c.slots[s] = true;
                    }
                }
                None => {}
            }
        }
        self.clients.retain(|c| c.seen.elapsed() < CLIENT_TIMEOUT);
        Ok(())
    }

    /// Send `state` for `slot` to every subscribed client. Call once per new controller state.
    pub fn update(&mut self, slot: usize, state: &PadState) -> io::Result<()> {
        self.poll()?;
        if slot >= SLOTS || !self.slots[slot].connected {
            return Ok(());
        }
        self.slots[slot].battery = packet::battery(state.power);
        let info = self.info(slot);
        let s = &mut self.slots[slot];
        s.dynamic.counter = s.dynamic.counter.wrapping_add(1);
        // 64-bit µs timestamp from the pad's wrapping 32-bit IMU clock.
        let now = state.imu.timestamp_us;
        if let Some(prev) = s.last_imu_us {
            s.dynamic.timestamp_us += now.wrapping_sub(prev) as u64;
        }
        s.last_imu_us = Some(now);
        // A new touch id on each new touch, so Dolphin restarts its delta tracking.
        for (i, b) in [Button::RightPadTouch, Button::LeftPadTouch]
            .into_iter()
            .enumerate()
        {
            let down = state.pressed(b);
            if down && !s.touching[i] {
                s.dynamic.touch_ids[i] = s.dynamic.touch_ids[i].wrapping_add(1);
            }
            s.touching[i] = down;
        }
        let pkt = packet::pad_data(self.sender, &info, &s.dynamic, state);
        let targets: Vec<SocketAddr> = self
            .clients
            .iter()
            .filter(|c| c.all || c.slots[slot])
            .map(|c| c.addr)
            .collect();
        for to in targets {
            self.send_to(&pkt, to);
        }
        Ok(())
    }

    fn info(&self, slot: usize) -> SlotInfo {
        match self.slots.get(slot) {
            Some(s) if s.connected => SlotInfo {
                slot: slot as u8,
                connected: true,
                mac: s.mac,
                battery: s.battery,
            },
            _ => SlotInfo {
                slot: slot.min(SLOTS - 1) as u8,
                connected: false,
                mac: [0; 6],
                battery: 0,
            },
        }
    }

    fn send_to(&self, pkt: &[u8], to: SocketAddr) {
        // UDP: a full buffer or a vanished client is not an error for the pad.
        let _ = self.sock.send_to(pkt, to);
    }
}
