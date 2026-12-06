//! Async driver for a network session with the radio: control, CI-V and
//! (optionally) audio streams.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use rand::Rng;
use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::civ::{self, Frame};
use super::packets::*;
use super::stream::{Common, StreamCore, StreamStats};
use crate::capture::{Capture, Dir};
use crate::net::local_ipv4_toward;

pub const DEFAULT_CONTROL_PORT: u16 = 50001;
const TOKEN_RENEWAL: Duration = Duration::from_secs(60);
const CIV_WATCHDOG: Duration = Duration::from_secs(2);
const CIV_OPEN_RETRY: Duration = Duration::from_secs(2);
const STATS_PERIOD: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct RadioConfig {
    pub radio: SocketAddrV4,
    pub username: String,
    pub password: String,
    /// Shown in the radio's "connected" list. At most 16 characters are sent.
    pub client_name: String,
    /// Ask the radio for its receive audio stream too. We don't use the
    /// audio, but RS-BA1 and wfview always ask for it, so this is on by
    /// default in case the radio expects it.
    pub request_audio: bool,
}

impl std::fmt::Debug for RadioConfig {
    /// Never prints the user name or the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RadioConfig")
            .field("radio", &self.radio)
            .field("username", &"<hidden>")
            .field("password", &"<hidden>")
            .field("client_name", &self.client_name)
            .field("request_audio", &self.request_audio)
            .finish()
    }
}

/// What the radio reported about itself in the capabilities packet.
#[derive(Debug, Clone, Serialize)]
pub struct RadioInfo {
    pub name: String,
    pub audio: String,
    pub civ_addr: u8,
    pub id_hex: String,
    pub uses_mac: bool,
    pub rx_sample_bits: u16,
    pub tx_sample_bits: u16,
    pub baud_rate: u32,
}

#[derive(Debug, Clone)]
pub enum RadioEvent {
    /// The radio answered on the control port.
    Reachable,
    LoginOk {
        connection: String,
    },
    LoginFailed(String),
    Info(RadioInfo),
    /// Someone else holds the radio's network session.
    Busy {
        computer: String,
        ip: Ipv4Addr,
    },
    /// The radio handed us its CI-V and audio ports.
    StreamPorts {
        civ: u16,
        audio: u16,
    },
    /// The CI-V stream is open and commands can be sent. The radio only
    /// sends CI-V data in reply to commands (or as transceive broadcasts),
    /// so this fires before any data arrives.
    CivReady,
    /// One CI-V frame addressed to us (or broadcast).
    Civ(Frame),
    Stats {
        control: StreamStats,
        civ: StreamStats,
        audio: StreamStats,
        audio_datagrams: u64,
    },
    Error(String),
    Closed(String),
}

enum Cmd {
    Civ(Vec<u8>),
    Shutdown,
}

pub struct RadioHandle {
    cmd: mpsc::Sender<Cmd>,
    pub events: mpsc::Receiver<RadioEvent>,
    pub civ_addr: u8,
}

impl RadioHandle {
    /// Sends a CI-V command body (command, sub-command, data) to the radio.
    pub async fn send_civ(&self, to: u8, body: &[u8]) -> bool {
        let frame = civ::encode(to, civ::CONTROLLER, body);
        self.cmd.send(Cmd::Civ(frame)).await.is_ok()
    }

    /// Logs out cleanly so the radio frees the session at once.
    pub async fn shutdown(&self) {
        let _ = self.cmd.send(Cmd::Shutdown).await;
    }
}

/// Opens the session and starts the driver task.
pub async fn connect(cfg: RadioConfig, capture: Capture) -> std::io::Result<RadioHandle> {
    let local_ip = local_ipv4_toward(*cfg.radio.ip())?;
    let control = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    let civ_sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    let audio_sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    info!(
        %local_ip,
        control = control.local_addr()?.port(),
        civ = civ_sock.local_addr()?.port(),
        audio = audio_sock.local_addr()?.port(),
        radio = %cfg.radio,
        "opening radio network session"
    );
    let (cmd_tx, cmd_rx) = mpsc::channel(64);
    let (ev_tx, ev_rx) = mpsc::channel(256);
    let now = Instant::now();
    let ip = local_ip.octets();
    let driver = Driver {
        control_core: StreamCore::new("control", ip, control.local_addr()?.port(), now),
        civ_core: StreamCore::new("civ", ip, civ_sock.local_addr()?.port(), now),
        audio_core: StreamCore::new("audio", ip, audio_sock.local_addr()?.port(), now),
        civ_local_port: civ_sock.local_addr()?.port(),
        audio_local_port: audio_sock.local_addr()?.port(),
        control,
        civ_sock,
        audio_sock,
        radio_ip: *cfg.radio.ip(),
        control_peer: SocketAddr::V4(cfg.radio),
        civ_peer: None,
        audio_peer: None,
        tok_request: rand::thread_rng().gen(),
        token: 0,
        auth_seq: 0x30,
        authenticated: false,
        stream_requested: false,
        cap: None,
        last_token: now,
        civ_seq_b: 0,
        civ_flowing: false,
        civ_open_announced: false,
        civ_last_rx: None,
        civ_last_open: None,
        audio_datagrams: 0,
        reachable_sent: false,
        cfg,
        capture,
        events: ev_tx,
    };
    tokio::spawn(driver.run(cmd_rx));
    Ok(RadioHandle {
        cmd: cmd_tx,
        events: ev_rx,
        civ_addr: civ::IC9700_DEFAULT,
    })
}

struct Driver {
    cfg: RadioConfig,
    capture: Capture,
    events: mpsc::Sender<RadioEvent>,
    control: UdpSocket,
    civ_sock: UdpSocket,
    audio_sock: UdpSocket,
    control_core: StreamCore,
    civ_core: StreamCore,
    audio_core: StreamCore,
    civ_local_port: u16,
    audio_local_port: u16,
    radio_ip: Ipv4Addr,
    control_peer: SocketAddr,
    civ_peer: Option<SocketAddr>,
    audio_peer: Option<SocketAddr>,
    tok_request: u16,
    token: u32,
    auth_seq: u16,
    authenticated: bool,
    stream_requested: bool,
    cap: Option<RadioCap>,
    last_token: Instant,
    civ_seq_b: u16,
    civ_flowing: bool,
    civ_open_announced: bool,
    civ_last_rx: Option<Instant>,
    civ_last_open: Option<Instant>,
    audio_datagrams: u64,
    reachable_sent: bool,
}

#[derive(Clone, Copy)]
enum Which {
    Control,
    Civ,
    Audio,
}

impl Driver {
    async fn run(mut self, mut cmds: mpsc::Receiver<Cmd>) {
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        let mut stats =
            tokio::time::interval_at(tokio::time::Instant::now() + STATS_PERIOD, STATS_PERIOD);
        let mut cbuf = vec![0u8; 2048];
        let mut vbuf = vec![0u8; 2048];
        let mut abuf = vec![0u8; 4096];
        loop {
            tokio::select! {
                r = self.control.recv_from(&mut cbuf) => match r {
                    Ok((n, from)) => { let d = cbuf[..n].to_vec(); self.on_control(&d, from).await; }
                    Err(e) => debug!("control recv error: {e}"),
                },
                r = self.civ_sock.recv_from(&mut vbuf) => match r {
                    Ok((n, from)) => { let d = vbuf[..n].to_vec(); self.on_civ(&d, from).await; }
                    Err(e) => debug!("civ recv error: {e}"),
                },
                r = self.audio_sock.recv_from(&mut abuf) => match r {
                    Ok((n, _)) => { let d = abuf[..n].to_vec(); self.on_audio(&d).await; }
                    Err(e) => debug!("audio recv error: {e}"),
                },
                _ = tick.tick() => self.on_tick().await,
                _ = stats.tick() => {
                    let _ = self.events.send(RadioEvent::Stats {
                        control: self.control_core.stats.clone(),
                        civ: self.civ_core.stats.clone(),
                        audio: self.audio_core.stats.clone(),
                        audio_datagrams: self.audio_datagrams,
                    }).await;
                }
                cmd = cmds.recv() => match cmd {
                    Some(Cmd::Civ(frame)) => self.send_civ(&frame).await,
                    Some(Cmd::Shutdown) | None => {
                        self.logout().await;
                        let _ = self.events.send(RadioEvent::Closed("shut down by app".into())).await;
                        self.capture.flush();
                        return;
                    }
                },
            }
        }
    }

    async fn send(&self, which: Which, pkts: Vec<Vec<u8>>) {
        let (sock, peer, link) = match which {
            Which::Control => (&self.control, Some(self.control_peer), "icom-control"),
            Which::Civ => (&self.civ_sock, self.civ_peer, "icom-civ"),
            Which::Audio => (&self.audio_sock, self.audio_peer, "icom-audio"),
        };
        let Some(peer) = peer else { return };
        for p in pkts {
            if matches!(which, Which::Control) && p.len() == LOGIN_SIZE {
                // Keep the user name and password out of capture files.
                let mut redacted = p.clone();
                redacted[0x40..0x60].fill(0);
                self.capture.record(link, Dir::Tx, peer, &redacted);
            } else if matches!(which, Which::Control) && p.len() == CONNINFO_SIZE {
                // This one repeats the (scrambled) user name.
                let mut redacted = p.clone();
                redacted[0x60..0x70].fill(0);
                self.capture.record(link, Dir::Tx, peer, &redacted);
            } else if !matches!(which, Which::Audio) {
                self.capture.record(link, Dir::Tx, peer, &p);
            }
            if let Err(e) = sock.send_to(&p, peer).await {
                debug!("{link} send error: {e}");
            }
        }
    }

    async fn emit(&self, ev: RadioEvent) {
        let _ = self.events.send(ev).await;
    }

    async fn on_tick(&mut self) {
        let now = Instant::now();
        let mut out = vec![];
        self.control_core.tick(now, &mut out);
        self.send(Which::Control, out).await;

        if self.authenticated && now.duration_since(self.last_token) >= TOKEN_RENEWAL {
            self.last_token = now;
            let p = self.token_packet(TOKEN_RENEW);
            let p = self.control_core.track(p, now);
            self.send(Which::Control, vec![p]).await;
        }

        if self.civ_peer.is_some() {
            let mut out = vec![];
            self.civ_core.tick(now, &mut out);
            self.send(Which::Civ, out).await;
            // If replies stop (or never start), ask the radio to open CI-V again.
            let stale = self
                .civ_last_rx
                .is_none_or(|t| now.duration_since(t) > CIV_WATCHDOG);
            let due = self
                .civ_last_open
                .is_some_and(|t| now.duration_since(t) >= CIV_OPEN_RETRY);
            if self.civ_core.here && stale && due {
                if self.civ_flowing {
                    warn!("no CI-V data for 2 s, asking the radio to restart it");
                    self.civ_flowing = false;
                }
                self.send_open_close(true).await;
            }
        }
        if self.audio_peer.is_some() {
            let mut out = vec![];
            self.audio_core.tick(now, &mut out);
            self.send(Which::Audio, out).await;
        }
    }

    // ---------------------------------------------------------------- control

    async fn on_control(&mut self, d: &[u8], from: SocketAddr) {
        self.capture.record("icom-control", Dir::Rx, from, d);
        let now = Instant::now();
        let mut out = vec![];
        let what = self.control_core.on_datagram(d, now, &mut out);
        self.send(Which::Control, out).await;
        match what {
            Common::IAmHere => {
                if !self.reachable_sent {
                    self.reachable_sent = true;
                    self.emit(RadioEvent::Reachable).await;
                }
            }
            Common::IAmReady => {
                info!("radio ready, logging in");
                let p = self.login_packet();
                let p = self.control_core.track(p, now);
                self.send(Which::Control, vec![p]).await;
            }
            Common::Disconnected => {
                self.emit(RadioEvent::Closed(
                    "radio closed the control session".into(),
                ))
                .await;
            }
            Common::Payload => self.on_control_payload(d, now).await,
            Common::Handled => {}
        }
    }

    async fn on_control_payload(&mut self, d: &[u8], now: Instant) {
        let Some(h) = head(d) else { return };
        if h.typ == T_RETRANSMIT {
            return;
        }
        match d.len() {
            LOGIN_RESPONSE_SIZE => {
                let error = le32(d, 0x30);
                let connection = cstr(&d[0x40..0x50]);
                if error == LOGIN_BAD_CREDENTIALS {
                    self.emit(RadioEvent::LoginFailed(
                        "invalid user name or password".into(),
                    ))
                    .await;
                } else if !self.authenticated {
                    if le16(d, 0x1a) == self.tok_request {
                        self.token = le32(d, 0x1c);
                        self.authenticated = true;
                        self.last_token = now;
                        let p = self.token_packet(TOKEN_CONFIRM);
                        let p = self.control_core.track(p, now);
                        self.send(Which::Control, vec![p]).await;
                        self.emit(RadioEvent::LoginOk { connection }).await;
                    } else {
                        warn!("login response token did not match our request");
                    }
                }
            }
            TOKEN_SIZE => {
                let (reply, kind, response) = (d[0x14], d[0x15], le32(d, 0x30));
                if kind == TOKEN_RENEW && reply == 0x02 {
                    if response == 0 {
                        debug!("token renewed");
                        if !self.stream_requested && self.cap.is_some() {
                            self.request_streams(now).await;
                        }
                    } else if response == 0xFFFF_FFFF {
                        warn!("radio rejected token renewal, requesting streams again");
                        self.control_core.remote_id = h.sent_id;
                        self.tok_request = le16(d, 0x1a);
                        self.token = le32(d, 0x1c);
                        self.request_streams(now).await;
                    }
                }
            }
            STATUS_SIZE => {
                let error = le32(d, 0x30);
                let disc = d[0x40];
                if error == 0xFFFF_FFFF && self.civ_peer.is_none() {
                    self.emit(RadioEvent::Error(
                        "radio refused the connection; wait a few minutes or power-cycle the radio"
                            .into(),
                    ))
                    .await;
                } else if error == 0 && disc == 0x01 {
                    self.civ_peer = None;
                    self.audio_peer = None;
                    self.civ_flowing = false;
                    self.stream_requested = false;
                    self.emit(RadioEvent::Error(
                        "radio closed the CI-V and audio streams".into(),
                    ))
                    .await;
                } else {
                    let civ_port = be16(d, 0x42);
                    let audio_port = be16(d, 0x46);
                    if self.civ_peer.is_none() && civ_port != 0 {
                        self.civ_peer =
                            Some(SocketAddr::V4(SocketAddrV4::new(self.radio_ip, civ_port)));
                        if self.cfg.request_audio && audio_port != 0 {
                            self.audio_peer =
                                Some(SocketAddr::V4(SocketAddrV4::new(self.radio_ip, audio_port)));
                        }
                        self.emit(RadioEvent::StreamPorts {
                            civ: civ_port,
                            audio: audio_port,
                        })
                        .await;
                    }
                }
            }
            CONNINFO_SIZE => {
                let busy = le32(d, 0x60) != 0;
                let computer = cstr(&d[0x64..0x74]);
                let ip = Ipv4Addr::new(d[0x84], d[0x85], d[0x86], d[0x87]);
                info!(busy, %computer, %ip, "radio connection status");
                if !self.stream_requested && self.cap.is_some() {
                    let ours = computer == self.client_name();
                    if busy && !ip.is_unspecified() && !ours {
                        self.emit(RadioEvent::Busy { computer, ip }).await;
                        let idle = self.control_core.control(T_IDLE, h.seq);
                        self.send(Which::Control, vec![idle]).await;
                    } else {
                        self.request_streams(now).await;
                    }
                }
            }
            n if n > CAPABILITIES_SIZE => {
                if let Some(caps) = parse_capabilities(d) {
                    if let Some(c) = caps.into_iter().next() {
                        let info = RadioInfo {
                            name: c.name.clone(),
                            audio: c.audio.clone(),
                            civ_addr: c.civ_addr,
                            id_hex: hex::encode(c.guid),
                            uses_mac: c.uses_mac(),
                            rx_sample_bits: c.rx_sample,
                            tx_sample_bits: c.tx_sample,
                            baud_rate: c.baud_rate,
                        };
                        self.cap = Some(c);
                        self.emit(RadioEvent::Info(info)).await;
                    }
                }
            }
            _ => {}
        }
    }

    fn client_name(&self) -> String {
        self.cfg.client_name.chars().take(16).collect()
    }

    fn next_auth_seq(&mut self) -> u16 {
        let s = self.auth_seq;
        self.auth_seq = self.auth_seq.wrapping_add(1);
        s
    }

    fn auth_common(&mut self, size: usize, reply: u8, kind: u8) -> Vec<u8> {
        let mut p = self.control_core.blank(size);
        p[0x10..0x14].copy_from_slice(&((size - 0x10) as u32).to_be_bytes());
        p[0x14] = reply;
        p[0x15] = kind;
        let seq = self.next_auth_seq();
        p[0x16..0x18].copy_from_slice(&seq.to_be_bytes());
        p[0x1a..0x1c].copy_from_slice(&self.tok_request.to_le_bytes());
        p
    }

    fn login_packet(&mut self) -> Vec<u8> {
        let mut p = self.auth_common(LOGIN_SIZE, 0x01, 0x00);
        let user = passcode(&self.cfg.username);
        let pass = passcode(&self.cfg.password);
        p[0x40..0x40 + user.len()].copy_from_slice(&user);
        p[0x50..0x50 + pass.len()].copy_from_slice(&pass);
        let name = self.client_name();
        p[0x60..0x60 + name.len()].copy_from_slice(name.as_bytes());
        p
    }

    fn token_packet(&mut self, kind: u8) -> Vec<u8> {
        let mut p = self.auth_common(TOKEN_SIZE, 0x01, kind);
        p[0x1c..0x20].copy_from_slice(&self.token.to_le_bytes());
        p[0x24..0x26].copy_from_slice(&0x0798u16.to_be_bytes());
        p
    }

    async fn request_streams(&mut self, now: Instant) {
        let Some(cap) = self.cap.clone() else { return };
        let mut p = self.auth_common(CONNINFO_SIZE, 0x01, 0x03);
        p[0x1c..0x20].copy_from_slice(&self.token.to_le_bytes());
        cap.write_id(&mut p);
        let name = cap.name.as_bytes();
        let n = name.len().min(32);
        p[0x40..0x40 + n].copy_from_slice(&name[..n]);
        let user = passcode(&self.cfg.username);
        p[0x60..0x60 + user.len()].copy_from_slice(&user);
        p[0x70] = 1; // rx enable
        p[0x71] = 0; // tx enable: the app never sends audio to the radio
        p[0x72] = 0x01; // rx codec: 8-bit uLaw, mono (smallest stream)
        p[0x73] = 0x00;
        p[0x74..0x78].copy_from_slice(&8000u32.to_be_bytes());
        p[0x78..0x7c].copy_from_slice(&0u32.to_be_bytes());
        p[0x7c..0x80].copy_from_slice(&(self.civ_local_port as u32).to_be_bytes());
        p[0x80..0x84].copy_from_slice(&(self.audio_local_port as u32).to_be_bytes());
        p[0x84..0x88].copy_from_slice(&150u32.to_be_bytes());
        p[0x88] = 1;
        info!(radio = %cap.name, "requesting CI-V and audio streams");
        let p = self.control_core.track(p, now);
        self.stream_requested = true;
        self.send(Which::Control, vec![p]).await;
    }

    // -------------------------------------------------------------------- civ

    async fn on_civ(&mut self, d: &[u8], from: SocketAddr) {
        self.capture.record("icom-civ", Dir::Rx, from, d);
        let now = Instant::now();
        let mut out = vec![];
        let what = self.civ_core.on_datagram(d, now, &mut out);
        self.send(Which::Civ, out).await;
        match what {
            Common::IAmReady => {
                self.send_open_close(true).await;
                if !self.civ_open_announced {
                    self.civ_open_announced = true;
                    self.emit(RadioEvent::CivReady).await;
                }
            }
            Common::Disconnected => {
                self.civ_flowing = false;
                self.emit(RadioEvent::Error("radio closed the CI-V stream".into()))
                    .await;
            }
            Common::Payload => {
                let Some(h) = head(d) else { return };
                if h.typ == T_RETRANSMIT || d.len() <= CIV_HEADER_SIZE {
                    return;
                }
                let datalen = le16(d, 0x11) as usize;
                if datalen + CIV_HEADER_SIZE != d.len() {
                    return;
                }
                self.civ_last_rx = Some(now);
                self.civ_flowing = true;
                for f in civ::split_frames(&d[CIV_HEADER_SIZE..]) {
                    if f.to == civ::CONTROLLER || f.to == 0x00 {
                        self.emit(RadioEvent::Civ(f)).await;
                    }
                }
            }
            _ => {}
        }
    }

    async fn send_open_close(&mut self, open: bool) {
        let now = Instant::now();
        let mut p = self.civ_core.blank(OPENCLOSE_SIZE);
        p[0x10..0x12].copy_from_slice(&0x01c0u16.to_le_bytes());
        p[0x13..0x15].copy_from_slice(&self.civ_seq_b.to_be_bytes());
        p[0x15] = if open { 0x04 } else { 0x00 };
        self.civ_seq_b = self.civ_seq_b.wrapping_add(1);
        let p = self.civ_core.track(p, now);
        self.civ_last_open = Some(now);
        self.send(Which::Civ, vec![p]).await;
    }

    async fn send_civ(&mut self, frame: &[u8]) {
        if self.civ_peer.is_none() || !self.civ_core.here {
            warn!(
                "CI-V stream not open yet, dropping command {}",
                hex::encode(frame)
            );
            return;
        }
        let now = Instant::now();
        let mut p = self.civ_core.blank(CIV_HEADER_SIZE);
        p[0..4].copy_from_slice(&((CIV_HEADER_SIZE + frame.len()) as u32).to_le_bytes());
        p[0x10] = 0xC1;
        p[0x11..0x13].copy_from_slice(&(frame.len() as u16).to_le_bytes());
        p[0x13..0x15].copy_from_slice(&self.civ_seq_b.to_be_bytes());
        p.extend_from_slice(frame);
        self.civ_seq_b = self.civ_seq_b.wrapping_add(1);
        let p = self.civ_core.track(p, now);
        self.send(Which::Civ, vec![p]).await;
    }

    // ------------------------------------------------------------------ audio

    async fn on_audio(&mut self, d: &[u8]) {
        let now = Instant::now();
        let mut out = vec![];
        if self.audio_core.on_datagram(d, now, &mut out) == Common::Payload {
            self.audio_datagrams += 1;
        }
        self.send(Which::Audio, out).await;
    }

    // ----------------------------------------------------------------- logout

    async fn logout(&mut self) {
        if self.civ_peer.is_some() {
            self.send_open_close(false).await;
            let p = self.civ_core.disconnect_packet();
            self.send(Which::Civ, vec![p]).await;
        }
        if self.audio_peer.is_some() {
            let p = self.audio_core.disconnect_packet();
            self.send(Which::Audio, vec![p]).await;
        }
        if self.authenticated {
            let now = Instant::now();
            let p = self.token_packet(TOKEN_REMOVE);
            let p = self.control_core.track(p, now);
            self.send(Which::Control, vec![p]).await;
        }
        let p = self.control_core.disconnect_packet();
        self.send(Which::Control, vec![p]).await;
        info!("logged out of the radio");
    }
}
