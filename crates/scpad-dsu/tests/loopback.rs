//! A DSU client on loopback, doing what Eden and Dolphin do: ask for port info, subscribe to pad
//! data, and read packets.

use scpad_dsu::Server;
use scpad_dsu::packet::{self, MSG_PAD_DATA, MSG_PORT_INFO, VERSION};
use scpad_proto::{Button, PadState, descriptor::crc32};
use std::net::UdpSocket;
use std::time::Duration;

fn request(msg: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 20 + body.len()];
    b[0..4].copy_from_slice(b"DSUC");
    b[4..6].copy_from_slice(&VERSION.to_le_bytes());
    let len = (b.len() - 16) as u16;
    b[6..8].copy_from_slice(&len.to_le_bytes());
    b[16..20].copy_from_slice(&msg.to_le_bytes());
    b[20..].copy_from_slice(body);
    let crc = crc32(&b);
    b[8..12].copy_from_slice(&crc.to_le_bytes());
    b
}

fn recv(c: &UdpSocket, dsu: &mut Server) -> Vec<u8> {
    let mut buf = [0u8; 256];
    for _ in 0..100 {
        dsu.poll().unwrap();
        if let Ok(n) = c.recv(&mut buf) {
            return buf[..n].to_vec();
        }
    }
    panic!("no packet from the server");
}

#[test]
fn port_info_and_pad_data() {
    let mut dsu = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client.connect(dsu.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    dsu.set_connected(0, [0x02, 0x5c, 0x9a, 0xd0, 0x00, 0x01]);

    // Port info for all four slots, as Eden and Dolphin ask: one reply per slot.
    client
        .send(&request(MSG_PORT_INFO, &[4, 0, 0, 0, 0, 1, 2, 3]))
        .unwrap();
    let mut states = Vec::new();
    for _ in 0..4 {
        let p = recv(&client, &mut dsu);
        assert_eq!(packet::check(&p, b"DSUS"), Some(MSG_PORT_INFO));
        states.push((p[20], p[21]));
    }
    assert_eq!(states, vec![(0, 2), (1, 0), (2, 0), (3, 0)]);

    // Subscribe to everything (Eden's flags 0), then two updates.
    client.send(&request(MSG_PAD_DATA, &[0; 8])).unwrap();
    dsu.poll().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    dsu.poll().unwrap();
    let mut s = PadState::default();
    s.set(Button::B, true);
    dsu.update(0, &s).unwrap();
    let first = recv(&client, &mut dsu);
    dsu.update(0, &s).unwrap();
    let second = recv(&client, &mut dsu);
    for p in [&first, &second] {
        assert_eq!(p.len(), 100);
        assert_eq!(packet::check(p, b"DSUS"), Some(MSG_PAD_DATA));
        assert_eq!(p[31], 1, "connected");
        assert_eq!(p[37], 0x20, "B = Circle");
    }
    let counter = |p: &[u8]| u32::from_le_bytes(p[32..36].try_into().unwrap());
    assert_eq!(
        counter(&second),
        counter(&first) + 1,
        "Eden drops repeated counters"
    );

    // A disconnected slot sends nothing.
    dsu.update(1, &s).unwrap();
    dsu.poll().unwrap();
    let mut buf = [0u8; 256];
    assert!(client.recv(&mut buf).is_err());
}

/// A datagram longer than any request is skipped (Windows reports it as an error), and the number
/// of clients is capped.
#[test]
fn oversized_datagrams_and_many_clients() {
    let mut dsu = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let to = dsu.local_addr().unwrap();
    let clients: Vec<UdpSocket> = (0..40)
        .map(|_| UdpSocket::bind("127.0.0.1:0").unwrap())
        .collect();
    clients[0].send_to(&[0u8; 2000], to).unwrap();
    for c in &clients {
        c.send_to(&request(MSG_PAD_DATA, &[0; 8]), to).unwrap();
    }
    std::thread::sleep(Duration::from_millis(50));
    dsu.poll().unwrap();
    assert_eq!(dsu.client_count(), 16);
}
