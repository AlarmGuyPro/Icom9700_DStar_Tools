//! The Terminal Mode gateway endpoint ("G3" in xlxd).
//!
//! With Terminal Mode and Internal Gateway set up, the radio talks to a
//! gateway server over UDP:
//!
//! * **12346, presence.** The radio registers: 32 bytes holding its
//!   callsign, owner and terminal id at offsets 8, 16 and 24. We echo it with
//!   byte 2 = 0x80 (response), byte 3 = 0x00 (ok) and our IPv4 address
//!   appended (36 bytes).
//! * **12345, config.** When you key up, the radio asks where the call in UR
//!   lives: 16 bytes, flags at byte 2 (0x10 = a repeater/reflector call),
//!   callsign at 8. We answer with byte 2 |= 0x80, byte 3 = 0 ok / 1 reject,
//!   then UR, RPT1 and RPT2 (8 bytes each) and the address to send voice to.
//! * **40000, voice.** DSVT header and voice packets in both directions.
//!
//! Byte layouts are from xlxd's `cg3protocol.cpp` (GPLv3+, YO2LOJ).

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::{mpsc, Mutex};
use tracing::{debug, info, warn};

use crate::capture::{Capture, Dir};
use crate::dstar::{Dsvt, DsvtVoice};
use crate::streams::{StreamEvent, StreamTracker};
use crate::Callsign;

pub const CONFIG_PORT: u16 = 12345;
pub const PRESENCE_PORT: u16 = 12346;
pub const DV_PORT: u16 = 40000;
const KEEPALIVE_PERIOD: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct G3Config {
    /// Address to listen on. 0.0.0.0 listens on every interface.
    pub bind_ip: Ipv4Addr,
    /// Our LAN address as the radio should see it. Sent in every reply.
    pub advertise_ip: Ipv4Addr,
    /// Callsign used for the gateway fields in config replies.
    pub gateway_call: String,
    /// Only answer this radio, if set.
    pub radio_ip: Option<Ipv4Addr>,
    /// Extra UDP ports to listen on and log anything that arrives, from
    /// anyone. Diagnostic only: helps spot a radio using other ports.
    pub sniff_ports: Vec<u16>,
}

#[derive(Debug, Clone)]
pub enum G3Event {
    Presence {
        from: SocketAddr,
        callsign: Callsign,
        owner: Callsign,
        terminal: Callsign,
    },
    ConfigRequest {
        from: SocketAddr,
        requested: Callsign,
        repeater_call: bool,
        reply_ur: Callsign,
        reply_rpt1: Callsign,
        reply_rpt2: Callsign,
    },
    Stream(StreamEvent),
    /// One voice frame from the radio, for forwarding.
    Voice(DsvtVoice),
    /// A header from the radio, for forwarding.
    Header {
        stream_id: u16,
        raw: Vec<u8>,
    },
    Unknown {
        port: u16,
        from: SocketAddr,
        len: usize,
        hex: String,
    },
    Ignored {
        port: u16,
        from: SocketAddr,
    },
}

/// Handle to the running endpoint.
#[derive(Clone)]
pub struct G3Handle {
    dv: Arc<UdpSocket>,
    radio: Arc<Mutex<Option<Ipv4Addr>>>,
    only: Arc<std::sync::Mutex<Option<Ipv4Addr>>>,
    capture: Capture,
}

impl G3Handle {
    /// Sends a DSVT packet to the radio, if it has registered.
    pub async fn send_to_radio(&self, pkt: &[u8]) -> bool {
        let Some(ip) = *self.radio.lock().await else {
            return false;
        };
        let to = SocketAddr::V4(SocketAddrV4::new(ip, DV_PORT));
        self.capture.record("g3-dv", Dir::Tx, to, pkt);
        self.dv.send_to(pkt, to).await.is_ok()
    }

    pub async fn radio(&self) -> Option<Ipv4Addr> {
        *self.radio.lock().await
    }

    /// Sets the radio to send to before it has registered.
    pub async fn set_radio(&self, ip: Ipv4Addr) {
        *self.radio.lock().await = Some(ip);
    }

    /// Accepts packets from this radio only, from now on. Anything else
    /// on the network is ignored, so no one else can talk through the
    /// gateway with your callsign.
    pub fn allow_only(&self, ip: Ipv4Addr) {
        *self.only.lock().unwrap() = Some(ip);
    }
}

/// Binds the three ports and starts serving.
pub async fn start(
    cfg: G3Config,
    capture: Capture,
) -> std::io::Result<(G3Handle, mpsc::Receiver<G3Event>)> {
    let bind = |port| async move {
        UdpSocket::bind((cfg.bind_ip, port)).await.map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("cannot listen on UDP {port} ({e}); is another gateway program running?"),
            )
        })
    };
    let presence = bind(PRESENCE_PORT).await?;
    let config = bind(CONFIG_PORT).await?;
    let dv = Arc::new(bind(DV_PORT).await?);
    info!(bind = %cfg.bind_ip, advertise = %cfg.advertise_ip, "terminal endpoint listening on UDP 12345, 12346, 40000");

    let (tx, rx) = mpsc::channel(1024);
    for &port in &cfg.sniff_ports {
        match UdpSocket::bind((cfg.bind_ip, port)).await {
            Ok(sock) => {
                info!("also listening on UDP {port} to log anything that arrives");
                tokio::spawn(sniff(sock, port, capture.clone(), tx.clone()));
            }
            Err(e) => warn!("could not listen on extra UDP port {port}: {e}"),
        }
    }
    let handle = G3Handle {
        dv: dv.clone(),
        radio: Arc::new(Mutex::new(cfg.radio_ip)),
        only: Arc::new(std::sync::Mutex::new(cfg.radio_ip)),
        capture: capture.clone(),
    };
    let server = Server {
        cfg,
        capture,
        events: tx,
        radio: handle.radio.clone(),
        only: handle.only.clone(),
    };
    tokio::spawn(server.run(presence, config, dv));
    Ok((handle, rx))
}

async fn sniff(sock: UdpSocket, port: u16, capture: Capture, events: mpsc::Sender<G3Event>) {
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf).await else {
            continue;
        };
        capture.record(&format!("sniff-{port}"), Dir::Rx, from, &buf[..n]);
        let _ = events
            .send(G3Event::Unknown {
                port,
                from,
                len: n,
                hex: hex::encode(&buf[..n.min(64)]),
            })
            .await;
    }
}

struct Server {
    cfg: G3Config,
    capture: Capture,
    events: mpsc::Sender<G3Event>,
    radio: Arc<Mutex<Option<Ipv4Addr>>>,
    only: Arc<std::sync::Mutex<Option<Ipv4Addr>>>,
}

impl Server {
    async fn run(self, presence: UdpSocket, config: UdpSocket, dv: Arc<UdpSocket>) {
        let mut tracker = StreamTracker::new();
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        let mut keepalive = tokio::time::interval(KEEPALIVE_PERIOD);
        let (mut pbuf, mut cbuf, mut dbuf) = ([0u8; 512], [0u8; 512], [0u8; 2048]);
        loop {
            tokio::select! {
                Ok((n, from)) = presence.recv_from(&mut pbuf) => {
                    self.capture.record("g3-presence", Dir::Rx, from, &pbuf[..n]);
                    if let Some(reply) = self.on_presence(&pbuf[..n], from).await {
                        self.capture.record("g3-presence", Dir::Tx, from, &reply);
                        let _ = presence.send_to(&reply, from).await;
                    }
                }
                Ok((n, from)) = config.recv_from(&mut cbuf) => {
                    self.capture.record("g3-config", Dir::Rx, from, &cbuf[..n]);
                    if let Some(reply) = self.on_config(&cbuf[..n], from).await {
                        self.capture.record("g3-config", Dir::Tx, from, &reply);
                        let _ = config.send_to(&reply, from).await;
                    }
                }
                Ok((n, from)) = dv.recv_from(&mut dbuf) => {
                    self.capture.record("g3-dv", Dir::Rx, from, &dbuf[..n]);
                    self.on_dv(&dbuf[..n], from, &mut tracker).await;
                }
                _ = tick.tick() => {
                    for ev in tracker.tick(Instant::now()) {
                        let _ = self.events.send(G3Event::Stream(ev)).await;
                    }
                }
                _ = keepalive.tick() => {
                    // xlxd pings G3 terminals on the voice port while idle.
                    if let Some(ip) = *self.radio.lock().await {
                        if tracker.active_count() == 0 {
                            let to = SocketAddr::V4(SocketAddrV4::new(ip, DV_PORT));
                            self.capture.record("g3-dv", Dir::Tx, to, b"PING");
                            let _ = dv.send_to(b"PING", to).await;
                        }
                    }
                }
            }
        }
    }

    fn allowed(&self, from: SocketAddr) -> bool {
        match (*self.only.lock().unwrap(), from) {
            (Some(want), SocketAddr::V4(f)) => *f.ip() == want,
            (Some(_), _) => false,
            (None, _) => true,
        }
    }

    async fn on_presence(&self, d: &[u8], from: SocketAddr) -> Option<Vec<u8>> {
        if !self.allowed(from) {
            let _ = self
                .events
                .send(G3Event::Ignored {
                    port: PRESENCE_PORT,
                    from,
                })
                .await;
            return None;
        }
        if d.len() != 32 {
            self.unknown(PRESENCE_PORT, from, d).await;
            return None;
        }
        let ev = G3Event::Presence {
            from,
            callsign: Callsign::from_slice(&d[8..16]),
            owner: Callsign::from_slice(&d[16..24]),
            terminal: Callsign::from_slice(&d[24..32]),
        };
        if let SocketAddr::V4(v4) = from {
            *self.radio.lock().await = Some(*v4.ip());
        }
        let _ = self.events.send(ev).await;
        Some(presence_reply(d, self.cfg.advertise_ip))
    }

    async fn on_config(&self, d: &[u8], from: SocketAddr) -> Option<Vec<u8>> {
        if !self.allowed(from) {
            let _ = self
                .events
                .send(G3Event::Ignored {
                    port: CONFIG_PORT,
                    from,
                })
                .await;
            return None;
        }
        if d.len() != 16 {
            self.unknown(CONFIG_PORT, from, d).await;
            return None;
        }
        let reply = config_reply(d, &self.cfg.gateway_call, self.cfg.advertise_ip);
        let _ = self
            .events
            .send(G3Event::ConfigRequest {
                from,
                requested: Callsign::from_slice(&d[8..16]),
                repeater_call: d[2] & 0x10 != 0,
                reply_ur: Callsign::from_slice(&reply[8..16]),
                reply_rpt1: Callsign::from_slice(&reply[16..24]),
                reply_rpt2: Callsign::from_slice(&reply[24..32]),
            })
            .await;
        Some(reply)
    }

    async fn on_dv(&self, d: &[u8], from: SocketAddr, tracker: &mut StreamTracker) {
        if !self.allowed(from) {
            let _ = self
                .events
                .send(G3Event::Ignored {
                    port: DV_PORT,
                    from,
                })
                .await;
            return;
        }
        let Some(pkt) = Dsvt::parse(d) else {
            self.unknown(DV_PORT, from, d).await;
            return;
        };
        for ev in tracker.on_packet(&pkt, Instant::now()) {
            let _ = self.events.send(G3Event::Stream(ev)).await;
        }
        let ev = match pkt {
            Dsvt::Header { stream_id, .. } => G3Event::Header {
                stream_id,
                raw: d.to_vec(),
            },
            Dsvt::Voice { voice, .. } => G3Event::Voice(voice),
        };
        let _ = self.events.send(ev).await;
    }

    async fn unknown(&self, port: u16, from: SocketAddr, d: &[u8]) {
        debug!(port, %from, len = d.len(), "unrecognised packet");
        let _ = self
            .events
            .send(G3Event::Unknown {
                port,
                from,
                len: d.len(),
                hex: hex::encode(&d[..d.len().min(64)]),
            })
            .await;
    }
}

/// The reply to a 32-byte presence packet.
pub fn presence_reply(req: &[u8], advertise: Ipv4Addr) -> Vec<u8> {
    let mut out = req.to_vec();
    out[2] = 0x80;
    out[3] = 0x00;
    out.extend_from_slice(&advertise.octets());
    out
}

/// The reply to a 16-byte config request. We always accept: the app is the
/// gateway for everything the radio sends, and the reflector is chosen in
/// the app, not by the radio's UR field.
///
/// For a repeater/reflector call (flag 0x10, TO set to `/XRF030C`), the
/// reply names that repeater as its own gateway, exactly as xlxd does:
/// UR = `XRF030 C`, RPT1 = `XRF030 G`, RPT2 = `XRF030 C`. An earlier
/// version put our own callsign in RPT1/RPT2; a real IC-9700 accepted the
/// route but never sent voice.
pub fn config_reply(req: &[u8], gateway_call: &str, advertise: Ipv4Addr) -> Vec<u8> {
    let requested = Callsign::from_slice(&req[8..16]);
    let repeater_call = req[2] & 0x10 != 0;
    let module = match requested.module() {
        c if c.is_ascii_alphabetic() => c,
        _ => 'A',
    };
    let (ur, rpt1, rpt2) = if requested.is_blank() {
        let base = gateway_call;
        (
            Callsign::with_module(base, module),
            Callsign::with_module(base, 'G'),
            Callsign::with_module(base, module),
        )
    } else if repeater_call {
        let base = requested.base();
        (
            requested,
            Callsign::with_module(&base, 'G'),
            Callsign::with_module(&base, module),
        )
    } else {
        // A route to a person's callsign: xlxd refuses these. We accept and
        // name our own gateway, with no module, as xlxd's routed form does.
        (
            requested,
            Callsign::with_module(gateway_call, 'G'),
            Callsign::with_module(gateway_call, ' '),
        )
    };

    let mut out = req[..8].to_vec();
    out[2] |= 0x80;
    out[3] = 0x00;
    out.extend_from_slice(&ur.0);
    out.extend_from_slice(&rpt1.0);
    out.extend_from_slice(&rpt2.0);
    out.extend_from_slice(&advertise.octets());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_reply_layout() {
        let mut req = vec![0u8; 32];
        req[8..16].copy_from_slice(b"KQ4WLR  ");
        let r = presence_reply(&req, Ipv4Addr::new(192, 168, 1, 20));
        assert_eq!(r.len(), 36);
        assert_eq!((r[2], r[3]), (0x80, 0x00));
        assert_eq!(&r[32..], &[192, 168, 1, 20]);
        assert_eq!(&r[8..16], b"KQ4WLR  ");
    }

    #[test]
    fn config_reply_layout() {
        let mut req = vec![0u8; 16];
        req[2] = 0x10;
        req[8..16].copy_from_slice(b"XRF030 C");
        let r = config_reply(&req, "KQ4WLR", Ipv4Addr::new(10, 0, 0, 5));
        assert_eq!(r.len(), 36);
        assert_eq!((r[2], r[3]), (0x90, 0x00));
        assert_eq!(&r[8..16], b"XRF030 C");
        // Same as xlxd: the requested repeater is its own gateway.
        assert_eq!(&r[16..24], b"XRF030 G");
        assert_eq!(&r[24..32], b"XRF030 C");
        assert_eq!(&r[32..], &[10, 0, 0, 5]);
    }

    #[test]
    fn replies_to_bytes_captured_from_an_ic9700() {
        // Morgan's IC-9700, firmware 1.50, TO = /XRF030C.
        let presence =
            hex::decode("00040000000000004b5134574c5220204b5134574c5220204b5134574c522054")
                .unwrap();
        let config = hex::decode("00041000000000005852463033302043").unwrap();
        let ip = Ipv4Addr::new(192, 168, 50, 60);
        assert_eq!(
            hex::encode(presence_reply(&presence, ip)),
            "00048000000000004b5134574c5220204b5134574c5220204b5134574c522054c0a8323c"
        );
        // xlxd's answer for its own module: UR, RPT1 = base + G, RPT2 = base + module.
        assert_eq!(
            config_reply(&config, "KQ4WLR", ip),
            [
                &[0x00, 0x04, 0x90, 0x00, 0, 0, 0, 0][..],
                b"XRF030 C",
                b"XRF030 G",
                b"XRF030 C",
                &[192, 168, 50, 60],
            ]
            .concat()
        );
    }

    #[tokio::test]
    async fn serves_a_simulated_radio() {
        // Uses the real ports, so skip quietly if something already holds them.
        let cfg = G3Config {
            bind_ip: Ipv4Addr::LOCALHOST,
            advertise_ip: Ipv4Addr::LOCALHOST,
            gateway_call: "KQ4WLR".into(),
            radio_ip: None,
            sniff_ports: vec![],
        };
        let Ok((h, mut events)) = start(cfg, Capture::disabled()).await else {
            eprintln!("ports busy, skipping");
            return;
        };
        let radio = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut req = vec![0u8; 32];
        req[8..16].copy_from_slice(b"KQ4WLR  ");
        radio
            .send_to(&req, ("127.0.0.1", PRESENCE_PORT))
            .await
            .unwrap();
        let mut buf = [0u8; 64];
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), radio.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 36);
        assert!(matches!(
            events.recv().await,
            Some(G3Event::Presence { .. })
        ));

        // Once the radio's address is set, nobody else is listened to.
        h.allow_only(Ipv4Addr::new(127, 0, 0, 9));
        let mut dsvt = b"DSVT".to_vec();
        dsvt.resize(56, 0);
        radio.send_to(&dsvt, ("127.0.0.1", DV_PORT)).await.unwrap();
        radio
            .send_to(&req, ("127.0.0.1", PRESENCE_PORT))
            .await
            .unwrap();
        for _ in 0..2 {
            let ev = tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap();
            assert!(matches!(ev, Some(G3Event::Ignored { .. })), "{ev:?}");
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(300), radio.recv_from(&mut buf))
                .await
                .is_err(),
            "no reply to a stranger"
        );
    }
}
