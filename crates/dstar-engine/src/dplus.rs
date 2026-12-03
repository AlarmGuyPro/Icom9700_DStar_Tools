//! DPlus reflector client (REF reflectors, UDP 20001).
//!
//! Packets (from ircDDBGateway's DPlus code):
//!
//! * Before linking, the callsign must be registered with the DPlus
//!   network: a 56-byte login over TCP to `auth.dstargateway.org:20001`.
//!   The answer lists the active REF reflectors and their IPs, which makes
//!   it the most reliable REF host list there is.
//! * connect: `05 00 18 00 01`; the reflector echoes it.
//! * login: 28 bytes, `1C C0 04 00`, callsign (16 bytes, zero padded),
//!   `DV019999`; reply is 8 bytes, `08 C0 04 00` + `OKRW` (accepted) or
//!   `BUSY` (refused).
//! * poll: `03 60 00` every second, both directions.
//! * disconnect: `05 00 18 00 00`.
//! * voice: a two-byte prefix (`3A 80` header, `1D 80` frame, `20 80` last
//!   frame) followed by a DSVT packet as on the radio side.
//!
//! A REF reflector sends traffic for all its modules. Streams are kept only
//! when their header's RPT1 or RPT2 is the linked reflector and module.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket as StdUdp};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::capture::{Capture, Dir};
use crate::dextra::{DExtraEvent, DExtraHandle, TxPacket};
use crate::dstar::Dsvt;
use crate::streams::StreamTracker;
use crate::Callsign;

pub const DPLUS_PORT: u16 = 20001;
pub const AUTH_HOST: &str = "auth.dstargateway.org";
const LINK_RETRY: Duration = Duration::from_secs(2);
const POLL_PERIOD: Duration = Duration::from_secs(1);
const REFLECTOR_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct DPlusConfig {
    /// Your callsign, without module. Must be registered for DPlus.
    pub callsign: String,
    /// Reflector name, such as REF030.
    pub reflector: String,
    /// Reflector module to listen to.
    pub module: char,
    pub server: SocketAddr,
}

pub const CONNECT: [u8; 5] = [0x05, 0x00, 0x18, 0x00, 0x01];
pub const DISCONNECT: [u8; 5] = [0x05, 0x00, 0x18, 0x00, 0x00];
pub const POLL: [u8; 3] = [0x03, 0x60, 0x00];

pub fn login_packet(callsign: &str) -> Vec<u8> {
    let mut p = vec![0x1C, 0xC0, 0x04, 0x00];
    let mut call = [0u8; 16];
    for (i, b) in callsign.trim().bytes().take(16).enumerate() {
        call[i] = b.to_ascii_uppercase();
    }
    p.extend_from_slice(&call);
    p.extend_from_slice(b"DV019999");
    p
}

pub enum Reply<'a> {
    /// The connect packet echoed back.
    Connected,
    Disconnected,
    Accepted,
    Refused(String),
    Poll,
    /// A DSVT packet with its two-byte prefix removed.
    Dv(Dsvt, &'a [u8]),
    Other,
}

pub fn classify(d: &[u8]) -> Reply<'_> {
    if d.len() > 2 && d[2..].starts_with(b"DSVT") {
        return match Dsvt::parse(&d[2..]) {
            Some(p) => Reply::Dv(p, &d[2..]),
            None => Reply::Other,
        };
    }
    match d.len() {
        3 => Reply::Poll,
        // A per-stream status the REF server sends after each transmission
        // (`0A C0 0B 01` + stream id + counters). Nothing to act on.
        10 if d[..4] == [0x0A, 0xC0, 0x0B, 0x01] => Reply::Poll,
        5 if d[4] == 0x01 => Reply::Connected,
        5 => Reply::Disconnected,
        8 if &d[4..8] == b"OKRW" => Reply::Accepted,
        8 => Reply::Refused(String::from_utf8_lossy(&d[4..8]).into_owned()),
        _ => Reply::Other,
    }
}

fn auth_packet(callsign: &str) -> [u8; 56] {
    let mut b = [b' '; 56];
    b[..4].copy_from_slice(&[0x38, 0xC0, 0x01, 0x00]);
    for (i, c) in callsign.trim().bytes().take(8).enumerate() {
        b[4 + i] = c.to_ascii_uppercase();
    }
    b[12..20].copy_from_slice(b"DV019999");
    b[28..32].copy_from_slice(b"W7IB");
    b[32] = b'2';
    b[40..47].copy_from_slice(b"DHS0257");
    b
}

/// One reflector or gateway from the DPlus login answer.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthEntry {
    pub name: String,
    pub ip: String,
    pub active: bool,
}

/// Parses the records in the login answer.
pub fn parse_auth_records(data: &[u8]) -> Vec<AuthEntry> {
    let mut out = vec![];
    let mut rest = data;
    while rest.len() >= 2 {
        let len = (rest[1] as usize & 0x0F) * 256 + rest[0] as usize;
        if len < 2 || len > rest.len() || rest[1] & 0xC0 != 0xC0 || rest.get(2) != Some(&0x01) {
            break;
        }
        let pkt = &rest[..len];
        let mut i = 8;
        while i + 25 < len {
            let field = |r: std::ops::Range<usize>| {
                String::from_utf8_lossy(&pkt[r])
                    .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                    .to_string()
            };
            let ip = field(i..i + 16);
            let name = field(i + 16..i + 24);
            if !ip.is_empty() && !name.is_empty() {
                out.push(AuthEntry {
                    name,
                    ip,
                    active: pkt[i + 25] & 0x80 != 0,
                });
            }
            i += 26;
        }
        rest = &rest[len..];
    }
    out
}

/// Registers the callsign with the DPlus network and returns the
/// reflector list from the answer. Blocking; run it off the async runtime.
pub fn authenticate(callsign: &str, timeout: Duration) -> std::io::Result<Vec<AuthEntry>> {
    let addr = (AUTH_HOST, DPLUS_PORT)
        .to_socket_addrs()?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| std::io::Error::other(format!("{AUTH_HOST} has no IPv4 address")))?;
    let mut s = TcpStream::connect_timeout(&addr, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.write_all(&auth_packet(callsign))?;
    let mut data = vec![];
    // The server closes the connection when it has sent the whole list.
    match s.read_to_end(&mut data) {
        Ok(_) => {}
        Err(e) if !data.is_empty() => warn!("DPlus login answer cut short: {e}"),
        Err(e) => return Err(e),
    }
    Ok(parse_auth_records(&data))
}

/// The local UDP socket: port 20001 when free, as ircDDBGateway uses, or
/// any free port.
fn bind() -> std::io::Result<StdUdp> {
    let s = StdUdp::bind(("0.0.0.0", DPLUS_PORT)).or_else(|_| StdUdp::bind(("0.0.0.0", 0)))?;
    s.set_nonblocking(true)?;
    Ok(s)
}

pub async fn link(cfg: DPlusConfig, capture: Capture) -> std::io::Result<DExtraHandle> {
    let sock = UdpSocket::from_std(bind()?)?;
    info!(
        "DPlus using local UDP port {}",
        sock.local_addr().map(|a| a.port()).unwrap_or(0)
    );
    let (stop_tx, stop_rx) = mpsc::channel(1);
    let (tx_tx, tx_rx) = mpsc::channel(256);
    let (ev_tx, ev_rx) = mpsc::channel(1024);
    info!(reflector = %cfg.reflector, module = %cfg.module, server = %cfg.server, "linking (DPlus)");
    tokio::spawn(run(cfg, sock, capture, ev_tx, stop_rx, tx_rx));
    Ok(DExtraHandle::new(stop_tx, tx_tx, ev_rx))
}

/// A DPlus packet for something we transmit: the DSVT packet with a
/// 2-byte length/type prefix, the band bytes REF servers use (00 01 01),
/// and the 3 extra bytes REF servers put on an end frame.
pub fn encode_tx(p: &TxPacket) -> Vec<u8> {
    let (prefix, mut dsvt, end) = match p {
        TxPacket::Header { stream_id, header } => {
            ([0x3A, 0x80], Dsvt::header_packet(*stream_id, header), false)
        }
        TxPacket::Voice(v) if v.last => ([0x20, 0x80], Dsvt::voice_packet(v), true),
        TxPacket::Voice(v) => ([0x1D, 0x80], Dsvt::voice_packet(v), false),
    };
    dsvt[11] = 0x01;
    let mut out = prefix.to_vec();
    out.append(&mut dsvt);
    if end {
        out.extend_from_slice(&[0x55, 0xC8, 0x7A]);
    }
    out
}

async fn run(
    cfg: DPlusConfig,
    sock: UdpSocket,
    capture: Capture,
    events: mpsc::Sender<DExtraEvent>,
    mut stop: mpsc::Receiver<()>,
    mut tx: mpsc::Receiver<TxPacket>,
) {
    let send = |p: Vec<u8>| {
        capture.record("dplus", Dir::Tx, cfg.server, &p);
        let sock = &sock;
        let to = cfg.server;
        async move {
            if let Err(e) = sock.send_to(&p, to).await {
                warn!("dplus send error: {e}");
            }
        }
    };
    let ours = Callsign::with_module(&cfg.reflector, cfg.module);
    let mut linked = false;
    let mut last_try: Option<Instant> = None;
    let mut last_poll = Instant::now();
    let mut last_heard = Instant::now();
    let mut tracker = StreamTracker::new();
    let mut wanted: HashSet<u16> = HashSet::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut buf = [0u8; 2048];

    loop {
        tokio::select! {
            r = sock.recv_from(&mut buf) => {
                let Ok((n, from)) = r else { continue };
                let d = &buf[..n];
                capture.record("dplus", Dir::Rx, from, d);
                if from.ip() != cfg.server.ip() {
                    continue;
                }
                last_heard = Instant::now();
                match classify(d) {
                    Reply::Connected => send(login_packet(&cfg.callsign)).await,
                    Reply::Accepted => {
                        if !linked {
                            linked = true;
                            let _ = events.send(DExtraEvent::Linked).await;
                        }
                    }
                    Reply::Refused(why) => {
                        warn!("DPlus login refused ({why}); is the callsign registered for DPlus?");
                        send(DISCONNECT.to_vec()).await;
                        let _ = events.send(DExtraEvent::Refused).await;
                        return;
                    }
                    Reply::Disconnected => {
                        linked = false;
                        let _ = events.send(DExtraEvent::Lost("reflector disconnected us".into())).await;
                    }
                    Reply::Poll => {}
                    Reply::Dv(pkt, raw) => {
                        let id = pkt.stream_id();
                        if let Dsvt::Header { header, .. } = &pkt {
                            if header.rpt1 == ours || header.rpt2 == ours {
                                wanted.insert(id);
                            } else {
                                wanted.remove(&id);
                            }
                        }
                        if !wanted.contains(&id) {
                            continue;
                        }
                        for ev in tracker.on_packet(&pkt, Instant::now()) {
                            let _ = events.send(DExtraEvent::Stream(ev)).await;
                        }
                        let ev = match pkt {
                            Dsvt::Header { stream_id, .. } => DExtraEvent::Header { stream_id, raw: raw.to_vec() },
                            Dsvt::Voice { voice, .. } => {
                                if voice.last {
                                    wanted.remove(&id);
                                }
                                DExtraEvent::Voice(voice)
                            }
                        };
                        let _ = events.send(ev).await;
                    }
                    Reply::Other => {
                        let _ = events.send(DExtraEvent::Unknown { len: n, hex: hex::encode(&d[..n.min(64)]) }).await;
                    }
                }
            }
            _ = tick.tick() => {
                let now = Instant::now();
                for ev in tracker.tick(now) {
                    let _ = events.send(DExtraEvent::Stream(ev)).await;
                }
                if !linked && last_try.is_none_or(|t| now.duration_since(t) >= LINK_RETRY) {
                    last_try = Some(now);
                    send(CONNECT.to_vec()).await;
                }
                if linked && now.duration_since(last_poll) >= POLL_PERIOD {
                    last_poll = now;
                    send(POLL.to_vec()).await;
                }
                if linked && now.duration_since(last_heard) > REFLECTOR_TIMEOUT {
                    linked = false;
                    let _ = events.send(DExtraEvent::Lost("no packets from the reflector for 30 s, relinking".into())).await;
                }
            }
            Some(p) = tx.recv() => {
                if linked {
                    send(encode_tx(&p)).await;
                }
            }
            _ = stop.recv() => {
                send(DISCONNECT.to_vec()).await;
                send(DISCONNECT.to_vec()).await;
                capture.flush();
                info!("unlinked");
                return;
            }
        }
    }
}

/// True when the address looks like an IPv4 literal (the login answer can
/// carry other text in the address field).
pub fn is_ipv4(s: &str) -> bool {
    matches!(s.parse::<IpAddr>(), Ok(IpAddr::V4(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_layout() {
        let p = login_packet("kq4wlr");
        assert_eq!(p.len(), 28);
        assert_eq!(&p[..4], &[0x1C, 0xC0, 0x04, 0x00]);
        assert_eq!(&p[4..10], b"KQ4WLR");
        assert_eq!(p[10], 0);
        assert_eq!(&p[20..], b"DV019999");
        let a = auth_packet("KQ4WLR");
        assert_eq!(&a[4..12], b"KQ4WLR  ");
        assert_eq!(&a[12..20], b"DV019999");
    }

    #[test]
    fn classifies_replies() {
        assert!(matches!(classify(&CONNECT), Reply::Connected));
        assert!(matches!(classify(&DISCONNECT), Reply::Disconnected));
        assert!(matches!(classify(b"\x08\xc0\x04\x00OKRW"), Reply::Accepted));
        assert!(matches!(
            classify(b"\x08\xc0\x04\x00BUSY"),
            Reply::Refused(_)
        ));
        assert!(matches!(classify(&POLL), Reply::Poll));
        let end = hex::decode("20804453565420000000200002016c97409e8d3288261a3f61e855555555c87a")
            .unwrap();
        match classify(&end) {
            Reply::Dv(Dsvt::Voice { voice, .. }, _) => assert!(voice.last),
            _ => panic!("end frame not recognised"),
        }
        let status = hex::decode("0ac00b016c97b5020000").unwrap();
        assert!(matches!(classify(&status), Reply::Poll));
    }

    #[test]
    fn parses_auth_answer() {
        let mut rec = vec![0u8; 8 + 26 * 2];
        rec[0] = rec.len() as u8;
        rec[1] = 0xC0;
        rec[2] = 0x01;
        let put = |rec: &mut Vec<u8>, i: usize, ip: &str, name: &str, active: bool| {
            rec[i..i + ip.len()].copy_from_slice(ip.as_bytes());
            rec[i + 16..i + 16 + name.len()].copy_from_slice(name.as_bytes());
            rec[i + 25] = if active { 0x80 } else { 0 };
        };
        put(&mut rec, 8, "1.2.3.4", "REF030", true);
        put(&mut rec, 34, "5.6.7.8", "REF001", false);
        let e = parse_auth_records(&rec);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].name, "REF030");
        assert_eq!(e[0].ip, "1.2.3.4");
        assert!(e[0].active);
        assert!(!e[1].active);
    }
}

#[cfg(test)]
mod tx_tests {
    use super::*;
    use crate::dstar::{DsvtVoice, Header};

    #[test]
    fn tx_packets_match_what_ref_servers_send() {
        let h = Header {
            flags: [0; 3],
            rpt1: Callsign::new("KQ4WLR B"),
            rpt2: Callsign::new("REF030 C"),
            ur: Callsign::CQCQCQ,
            my: Callsign::new("KQ4WLR"),
            suffix: *b"9700",
        };
        let p = encode_tx(&TxPacket::Header {
            stream_id: 0x1234,
            header: h,
        });
        assert_eq!(p.len(), 58);
        assert_eq!(&p[..2], &[0x3A, 0x80]);
        assert_eq!(&p[2..6], b"DSVT");
        assert_eq!(&p[10..14], &[0x20, 0x00, 0x01, 0x01]);
        assert!(matches!(classify(&p), Reply::Dv(Dsvt::Header { .. }, _)));
        let mut v = DsvtVoice {
            stream_id: 0x1234,
            seq: 3,
            last: false,
            ambe: [1; 9],
            slow_data: [2; 3],
        };
        let p = encode_tx(&TxPacket::Voice(v.clone()));
        assert_eq!(p.len(), 29);
        assert_eq!(&p[..2], &[0x1D, 0x80]);
        v.last = true;
        let p = encode_tx(&TxPacket::Voice(v));
        assert_eq!(p.len(), 32);
        assert_eq!(&p[..2], &[0x20, 0x80]);
        assert_eq!(p[16], 0x43);
        assert!(matches!(classify(&p), Reply::Dv(Dsvt::Voice { .. }, _)));
    }
}
