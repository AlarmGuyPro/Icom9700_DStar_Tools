//! Throws random and truncated bytes at every parser that reads data from
//! the network (the radio, reflectors, list servers). None of them may
//! panic: a malformed or hostile packet must be ignored, not crash the app.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use dstar_engine::dstar::{Dsvt, Header};
use dstar_engine::icom::{civ, packets, stream::StreamCore};
use dstar_engine::playout::Playout;
use dstar_engine::streams::StreamTracker;
use dstar_engine::{dextra, dplus, g3, guide, hosts, lookup};

/// A small, repeatable random source (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = (self.next() as usize) % (max + 1);
        (0..n).map(|_| self.next() as u8).collect()
    }
    /// Random bytes that start like a real packet, so the deeper parsing
    /// code is reached too.
    fn like(&mut self, prefix: &[u8], max: usize) -> Vec<u8> {
        let mut b = prefix.to_vec();
        b.extend(self.bytes(max));
        b
    }
    fn text(&mut self, max: usize) -> String {
        const PIECES: &[&str] = &[
            "REF001 ",
            "XRF030\t",
            "1.2.3.4",
            "\n",
            "#",
            "<reflector>",
            "</reflector>",
            "<name>",
            "</name>",
            "<country>",
            "<lastcontact>",
            "<tr>",
            "<td>",
            "</td>",
            "</tr>",
            "Monday",
            "20:00",
            "UTC",
            "é",
            "😀",
            "\0",
            ";",
            "/",
            " ",
            "C",
            "9999999999999999999999",
        ];
        let n = (self.next() as usize) % (max + 1);
        (0..n)
            .map(|_| PIECES[(self.next() as usize) % PIECES.len()])
            .collect()
    }
}

const ROUNDS: usize = 20_000;

#[test]
fn packet_parsers_never_panic() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let mut tracker = StreamTracker::new();
    let now = Instant::now();
    for i in 0..ROUNDS {
        let any = r.bytes(120);
        let dsvt = r.like(b"DSVT", 60);
        let _ = Dsvt::parse(&any);
        if let Some(p) = Dsvt::parse(&dsvt) {
            let _ = tracker.on_packet(&p, now + Duration::from_millis(i as u64));
        }
        let _ = Header::parse(&any);
        let _ = dplus::classify(&any);
        let _ = dplus::classify(&r.like(&[0x3A, 0x80, b'D', b'S', b'V', b'T'], 60));
        let _ = dplus::parse_auth_records(&any);
        let _ = dextra::classify(&any);
        for f in civ::split_frames(&r.like(&[0xFE, 0xFE, 0xE0, 0xA2], 30)) {
            let _ = civ::interpret(&f.body);
        }
        let _ = civ::interpret(&any);
        let _ = packets::head(&any);
        let _ = packets::RadioCap::parse(&any);
        let _ = packets::parse_capabilities(&any);
        let _ = packets::cstr(&any);
        let _ = packets::passcode(&String::from_utf8_lossy(&any));
    }
    let _ = tracker.tick(now + Duration::from_secs(60));
}

#[test]
fn gateway_replies_never_panic() {
    let mut r = Rng(42);
    for _ in 0..ROUNDS {
        let mut p = r.bytes(32);
        p.resize(32, 0);
        let _ = g3::presence_reply(&p, Ipv4Addr::new(192, 168, 1, 2));
        let mut c = r.bytes(16);
        c.resize(16, 0);
        let _ = g3::config_reply(&c, &r.text(3), Ipv4Addr::new(192, 168, 1, 2));
    }
}

#[test]
fn radio_link_never_panics_on_garbage() {
    let mut r = Rng(7);
    let t0 = Instant::now();
    let mut core = StreamCore::new("test", [192, 168, 1, 2], 50001, t0);
    let mut out = vec![];
    for i in 0..ROUNDS {
        let now = t0 + Duration::from_millis(i as u64);
        let mut d = r.bytes(200);
        if d.len() >= 16 && i % 2 == 0 {
            // A plausible header: length field and a known type.
            let len = d.len() as u32;
            d[..4].copy_from_slice(&len.to_le_bytes());
            d[4..6].copy_from_slice(&[(r.next() % 9) as u8, 0]);
        }
        let _ = core.on_datagram(&d, now, &mut out);
        if i % 50 == 0 {
            core.tick(now, &mut out);
        }
        out.clear();
    }
}

#[test]
fn playout_never_panics_on_odd_streams() {
    let mut r = Rng(99);
    let t0 = Instant::now();
    let mut p = Playout::new();
    let h = Header::parse(&{
        let mut b = vec![0u8; 41];
        b[3..11].copy_from_slice(b"REF030 C");
        b
    })
    .map(|h| h.0);
    for i in 0..ROUNDS {
        let now = t0 + Duration::from_millis(i as u64 * 3);
        let id = (r.next() % 4) as u16;
        if r.next() % 30 == 0 {
            if let Some(h) = &h {
                p.header(id, h, now);
            }
        }
        if let Some(Dsvt::Voice { voice, .. }) = Dsvt::parse(&{
            let mut b = r.like(b"DSVT", 0);
            b.resize(27, 0);
            b[4] = 0x20;
            b[8] = 0x20;
            b[12..14].copy_from_slice(&id.to_le_bytes());
            b[14] = (r.next() % 256) as u8;
            b
        }) {
            p.voice(voice, now);
        }
        let _ = p.poll(now);
    }
}

#[test]
fn list_parsers_never_panic() {
    let mut r = Rng(1234);
    for _ in 0..2_000 {
        let t = r.text(80);
        let _ = hosts::HostBook::parse(&t);
        let _ = guide::parse_xlx_list(&t);
        let _ = guide::parse_dstarinfo_nets(&t);
        let _ = lookup::base_call(&t);
        let _ = lookup::country_for(&t);
        let _ = dstar_engine::geo::parse_location(&t);
        let _ = dstar_engine::geo::parse_gps_line(&t);
        let _ = dstar_engine::geo::parse_gps_line(&format!("$GPRMC,{t}"));
        let _ = dstar_engine::geo::parse_gps_line(&format!("$$CRC0000,A>B:!{t}"));
        let _ = dstar_engine::geo::parse_gps_line(&format!("A>B:@{t}"));
        let _ = dstar_engine::geo::grid_to_position(&t);
    }
}
