//! DExtra reflector client (XRF reflectors, and XLX reflectors through their
//! DExtra port, UDP 30001).
//!
//! Packets (from ircDDBGateway and xlxd):
//!
//! * link: 11 bytes, our callsign (8 chars, space padded), our module, the
//!   reflector module, 0x00
//! * reply: 14 bytes, the same 10 bytes + `ACK\0` or `NAK\0`
//! * unlink: like link but with a space for the reflector module
//! * keepalive: 9 bytes, our callsign (8 chars) + 0x00, both directions
//! * voice: DSVT header and frame packets, as on the radio side

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::capture::{Capture, Dir};
use crate::dstar::{Dsvt, DsvtVoice, Header};
use crate::streams::{StreamEvent, StreamTracker};
use crate::Callsign;

pub const DEXTRA_PORT: u16 = 30001;
const LINK_RETRY: Duration = Duration::from_secs(2);
const KEEPALIVE_PERIOD: Duration = Duration::from_secs(5);
const REFLECTOR_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct DExtraConfig {
    /// Your callsign, without module.
    pub callsign: String,
    /// The module letter you appear as (the "repeater" module, B for a 70 cm terminal).
    pub local_module: char,
    /// Reflector name, such as XRF030 or XLX307 (for display and headers).
    pub reflector: String,
    /// Reflector module to link to.
    pub module: char,
    pub server: SocketAddr,
}

#[derive(Debug, Clone)]
pub enum DExtraEvent {
    Linked,
    Refused,
    /// The reflector stopped answering or sent DISCONNECTED.
    Lost(String),
    Stream(StreamEvent),
    Header {
        stream_id: u16,
        raw: Vec<u8>,
    },
    Voice(DsvtVoice),
    Unknown {
        len: usize,
        hex: String,
    },
}

pub fn link_packet(cfg: &DExtraConfig, module: char) -> Vec<u8> {
    let mut p = Callsign::new(&cfg.callsign).0.to_vec();
    p.push(cfg.local_module as u8);
    p.push(module as u8);
    p.push(0x00);
    p
}

pub fn keepalive_packet(cfg: &DExtraConfig) -> Vec<u8> {
    let mut p = Callsign::new(&cfg.callsign).0.to_vec();
    p.push(0x00);
    p
}

pub enum Reply {
    Ack,
    Nak,
    Keepalive,
    Disconnected,
    Dv(Dsvt),
    Other,
}

pub fn classify(d: &[u8]) -> Reply {
    match d.len() {
        14 if &d[10..13] == b"ACK" => Reply::Ack,
        14 if &d[10..13] == b"NAK" => Reply::Nak,
        9 => Reply::Keepalive,
        12 if d == b"DISCONNECTED" => Reply::Disconnected,
        _ => Dsvt::parse(d).map(Reply::Dv).unwrap_or(Reply::Other),
    }
}

pub struct DExtraHandle {
    stop: mpsc::Sender<()>,
    tx: mpsc::Sender<TxPacket>,
    pub events: mpsc::Receiver<DExtraEvent>,
}

/// Something to send to the reflector: your transmission, already
/// addressed to it (see `crate::linker::reflector_header`).
#[derive(Debug, Clone)]
pub enum TxPacket {
    Header { stream_id: u16, header: Header },
    Voice(DsvtVoice),
}

impl DExtraHandle {
    pub(crate) fn new(
        stop: mpsc::Sender<()>,
        tx: mpsc::Sender<TxPacket>,
        events: mpsc::Receiver<DExtraEvent>,
    ) -> Self {
        Self { stop, tx, events }
    }

    /// Queues a packet for the reflector. Dropped if the link is backed up.
    pub fn send(&self, p: TxPacket) {
        let _ = self.tx.try_send(p);
    }

    /// Unlinks and stops.
    pub async fn unlink(&self) {
        let _ = self.stop.send(()).await;
    }
}

/// Binds UDP 30001 locally when it is free, as ircDDBGateway and Pi-Star
/// do (some older XRF servers answer to port 30001 whatever port we sent
/// from), and falls back to any free port.
pub async fn bind_client_socket() -> std::io::Result<UdpSocket> {
    match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DEXTRA_PORT)).await {
        Ok(s) => {
            info!("DExtra using local UDP port {DEXTRA_PORT}");
            Ok(s)
        }
        Err(e) => {
            let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
            warn!(
                "local UDP {DEXTRA_PORT} unavailable ({e}), using port {}",
                s.local_addr()?.port()
            );
            Ok(s)
        }
    }
}

pub async fn link(cfg: DExtraConfig, capture: Capture) -> std::io::Result<DExtraHandle> {
    let sock = bind_client_socket().await?;
    let (stop_tx, stop_rx) = mpsc::channel(1);
    let (tx_tx, tx_rx) = mpsc::channel(256);
    let (ev_tx, ev_rx) = mpsc::channel(1024);
    info!(reflector = %cfg.reflector, module = %cfg.module, server = %cfg.server, "linking (DExtra)");
    tokio::spawn(run(cfg, sock, capture, ev_tx, stop_rx, tx_rx));
    Ok(DExtraHandle::new(stop_tx, tx_tx, ev_rx))
}

/// A DExtra packet for something we transmit.
pub fn encode_tx(p: &TxPacket) -> Vec<u8> {
    match p {
        TxPacket::Header { stream_id, header } => Dsvt::header_packet(*stream_id, header),
        TxPacket::Voice(v) => Dsvt::voice_packet(v),
    }
}

async fn run(
    cfg: DExtraConfig,
    sock: UdpSocket,
    capture: Capture,
    events: mpsc::Sender<DExtraEvent>,
    mut stop: mpsc::Receiver<()>,
    mut tx: mpsc::Receiver<TxPacket>,
) {
    let send = |p: Vec<u8>| {
        capture.record("dextra", Dir::Tx, cfg.server, &p);
        let sock = &sock;
        let to = cfg.server;
        async move {
            if let Err(e) = sock.send_to(&p, to).await {
                warn!("dextra send error: {e}");
            }
        }
    };
    let mut linked = false;
    let mut last_link_try: Option<Instant> = None;
    let mut last_keepalive = Instant::now();
    let mut last_heard = Instant::now();
    let mut tracker = StreamTracker::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut buf = [0u8; 2048];

    loop {
        tokio::select! {
            r = sock.recv_from(&mut buf) => {
                let Ok((n, from)) = r else { continue };
                let d = &buf[..n];
                capture.record("dextra", Dir::Rx, from, d);
                if from.ip() != cfg.server.ip() {
                    continue;
                }
                last_heard = Instant::now();
                match classify(d) {
                    Reply::Ack => {
                        if !linked {
                            linked = true;
                            let _ = events.send(DExtraEvent::Linked).await;
                        }
                    }
                    Reply::Nak => {
                        let _ = events.send(DExtraEvent::Refused).await;
                        return;
                    }
                    Reply::Keepalive => {}
                    Reply::Disconnected => {
                        linked = false;
                        let _ = events.send(DExtraEvent::Lost("reflector sent DISCONNECTED".into())).await;
                    }
                    Reply::Dv(pkt) => {
                        for ev in tracker.on_packet(&pkt, Instant::now()) {
                            let _ = events.send(DExtraEvent::Stream(ev)).await;
                        }
                        let ev = match pkt {
                            Dsvt::Header { stream_id, .. } => DExtraEvent::Header { stream_id, raw: d.to_vec() },
                            Dsvt::Voice { voice, .. } => DExtraEvent::Voice(voice),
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
                if !linked && last_link_try.is_none_or(|t| now.duration_since(t) >= LINK_RETRY) {
                    last_link_try = Some(now);
                    send(link_packet(&cfg, cfg.module)).await;
                }
                if now.duration_since(last_keepalive) >= KEEPALIVE_PERIOD {
                    last_keepalive = now;
                    send(keepalive_packet(&cfg)).await;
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
                send(link_packet(&cfg, ' ')).await;
                capture.flush();
                info!("unlinked");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> DExtraConfig {
        DExtraConfig {
            callsign: "N0CALL".into(),
            local_module: 'B',
            reflector: "XRF030".into(),
            module: 'C',
            server: "127.0.0.1:30001".parse().unwrap(),
        }
    }

    #[test]
    fn link_and_unlink_layout() {
        assert_eq!(link_packet(&cfg(), 'C'), b"N0CALL  BC\0".to_vec());
        assert_eq!(link_packet(&cfg(), ' '), b"N0CALL  B \0".to_vec());
        assert_eq!(keepalive_packet(&cfg()), b"N0CALL  \0".to_vec());
    }

    #[test]
    fn classifies_replies() {
        assert!(matches!(classify(b"N0CALL  BCACK\0"), Reply::Ack));
        assert!(matches!(classify(b"N0CALL  BCNAK\0"), Reply::Nak));
        assert!(matches!(classify(b"XRF030  \0"), Reply::Keepalive));
        assert!(matches!(classify(b"DISCONNECTED"), Reply::Disconnected));
    }

    #[tokio::test]
    async fn links_to_a_fake_reflector() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut c = cfg();
        c.server = server.local_addr().unwrap();
        let mut h = link(c, Capture::disabled()).await.unwrap();
        let mut buf = [0u8; 64];
        let (n, from) = server.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"N0CALL  BC\0");
        let mut ack = buf[..10].to_vec(); // callsign, our module, reflector module
        ack.extend_from_slice(b"ACK\0");
        server.send_to(&ack, from).await.unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(2), h.events.recv())
            .await
            .unwrap();
        assert!(matches!(ev, Some(DExtraEvent::Linked)));
        h.unlink().await;
    }
}
