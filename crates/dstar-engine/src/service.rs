//! The long-running service behind the desktop app: the radio link, the
//! Terminal Mode gateway, one reflector link and the playout to the radio,
//! driven by commands and reporting through events.
//!
//! The app sends [`Command`]s and gets back [`ServiceEvent`]s: a
//! [`Status`] snapshot whenever something changes (and once a second), and
//! a [`Heard`] entry each time a station starts talking, sends its text
//! message or stops.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::capture::Capture;
use crate::dextra::{DExtraEvent, DExtraHandle};
use crate::directory::Protocol;
use crate::dstar::{Dsvt, Header};
use crate::g3::{self, G3Config, G3Event, G3Handle};
use crate::icom::civ::{self, Reply};
use crate::icom::radio::{self, RadioConfig, RadioEvent, RadioHandle};
use crate::linker::{self, LinkRequest};
use crate::net::local_ipv4_toward;
use crate::playout::{Playout, PlayoutStats};
use crate::streams::StreamEvent;

const POLL_PERIOD: Duration = Duration::from_secs(2);
const HEARD_KEEP: usize = 200;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub struct RadioSettings {
    pub ip: Ipv4Addr,
    pub user: String,
    pub password: String,
    /// Your callsign, used as the gateway callsign in route replies.
    pub callsign: String,
    /// Switch the radio to DV when connecting.
    pub set_dv: bool,
    /// The mode to put back on disconnect, if an earlier session changed
    /// it and never restored it (the app crashed or lost power).
    pub restore_mode: Option<RadioMode>,
}

/// A CI-V operating mode and filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct RadioMode {
    pub mode: u8,
    pub filter: Option<u8>,
}

#[derive(Debug)]
pub enum Command {
    ConnectRadio(RadioSettings),
    DisconnectRadio,
    /// Link a reflector. Any current link is dropped first.
    Link(LinkRequest),
    Unlink,
    /// Unlink, put the radio back, log out and stop. The sender, if any,
    /// is told when that is done.
    Shutdown(Option<tokio::sync::oneshot::Sender<()>>),
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RadioStatus {
    /// off, connecting, connected, failed
    pub state: String,
    pub detail: Option<String>,
    pub ip: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub frequency_hz: Option<u64>,
    pub transmitting: Option<bool>,
    pub civ_ready: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct GatewayStatus {
    pub listening: bool,
    pub advertise_ip: Option<String>,
    pub error: Option<String>,
    /// The radio has contacted the gateway (it does when you key up).
    pub radio_registered: bool,
    pub radio_call: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ReflectorStatus {
    /// unlinked, linking, linked, failed
    pub state: String,
    pub name: Option<String>,
    pub module: Option<char>,
    pub protocol: Option<Protocol>,
    pub address: Option<String>,
    pub host: Option<String>,
    pub detail: Option<String>,
    pub linked_since_unix: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub radio: RadioStatus,
    pub gateway: GatewayStatus,
    pub reflector: ReflectorStatus,
    pub playout: PlayoutStats,
    pub frames_to_radio: u64,
}

/// One transmission heard, from the reflector or from your own radio.
#[derive(Debug, Clone, Serialize)]
pub struct Heard {
    /// "reflector" or "radio"
    pub source: String,
    pub stream_id: u16,
    pub callsign: String,
    pub suffix: String,
    pub ur: String,
    pub rpt1: String,
    pub rpt2: String,
    pub text: Option<String>,
    pub started_unix_ms: u64,
    pub ended_unix_ms: Option<u64>,
    pub duration_ms: u64,
    pub frames: u64,
    pub loss_percent: f64,
    pub jitter_ms: f64,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub enum ServiceEvent {
    Status(Status),
    Heard(Heard),
    /// The mode to restore when we let go of the radio. `Some` once we
    /// have changed the mode, `None` once it is back. Save it, so a crash
    /// can be put right on the next start.
    RestoreMode(Option<RadioMode>),
    /// Something worth showing in the app's log view.
    Note(String),
}

pub struct ServiceHandle {
    pub commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<ServiceEvent>,
}

/// Starts the service on the current tokio runtime.
pub fn start(capture: Capture) -> ServiceHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (ev_tx, ev_rx) = mpsc::channel(1024);
    tokio::spawn(run(cmd_rx, ev_tx, capture));
    ServiceHandle {
        commands: cmd_tx,
        events: ev_rx,
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn trim(c: impl std::fmt::Display) -> String {
    c.to_string().trim_end().to_string()
}

struct State {
    status: Status,
    events: mpsc::Sender<ServiceEvent>,
    capture: Capture,
    radio: Option<RadioHandle>,
    radio_events: Option<mpsc::Receiver<RadioEvent>>,
    civ_addr: u8,
    ask_freq: bool,
    civ_rejected: u32,
    set_dv: bool,
    /// The radio's mode before we changed it.
    original_mode: Option<RadioMode>,
    mode_seen: bool,
    /// When the current connection attempt started, until it logs in.
    connect_started: Option<Instant>,
    reachable: bool,
    g3: Option<G3Handle>,
    g3_events: Option<mpsc::Receiver<G3Event>>,
    refl: Option<DExtraHandle>,
    linking: Option<tokio::task::JoinHandle<Result<linker::Linked, linker::LinkError>>>,
    playout: Playout,
    heard: HashMap<(String, u16), Heard>,
    dirty: bool,
}

impl State {
    async fn emit(&mut self, ev: ServiceEvent) {
        let _ = self.events.send(ev).await;
    }

    async fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        info!("{text}");
        self.emit(ServiceEvent::Note(text)).await;
    }

    async fn connect_radio(&mut self, s: RadioSettings) {
        self.disconnect_radio().await;
        self.status.radio = RadioStatus {
            state: "connecting".into(),
            ip: Some(s.ip.to_string()),
            ..Default::default()
        };
        self.set_dv = s.set_dv;
        self.original_mode = s.restore_mode;
        self.mode_seen = false;
        self.connect_started = Some(Instant::now());
        self.reachable = false;
        self.ask_freq = true;
        self.civ_rejected = 0;
        self.civ_addr = civ::IC9700_DEFAULT;
        self.dirty = true;
        // The gateway runs for the life of the app once started.
        if self.g3.is_none() {
            let advertise = local_ipv4_toward(s.ip).unwrap_or(Ipv4Addr::UNSPECIFIED);
            let cfg = G3Config {
                bind_ip: Ipv4Addr::UNSPECIFIED,
                advertise_ip: advertise,
                gateway_call: if s.callsign.is_empty() {
                    s.user.clone()
                } else {
                    s.callsign.clone()
                },
                radio_ip: None,
                sniff_ports: vec![],
            };
            match g3::start(cfg, self.capture.clone()).await {
                Ok((h, rx)) => {
                    self.status.gateway.listening = true;
                    self.status.gateway.advertise_ip = Some(advertise.to_string());
                    self.status.gateway.error = None;
                    self.g3 = Some(h);
                    self.g3_events = Some(rx);
                }
                Err(e) => {
                    warn!("gateway: {e}");
                    self.status.gateway.error = Some(e.to_string());
                }
            }
        }
        if let Some(g) = &self.g3 {
            // Reflector audio can be sent before the radio has keyed up.
            g.set_radio(s.ip).await;
        }
        let cfg = RadioConfig {
            radio: SocketAddrV4::new(s.ip, 50001),
            username: s.user,
            password: s.password,
            client_name: "IC9700-DSTAR".into(),
            request_audio: true,
        };
        match radio::connect(cfg, self.capture.clone()).await {
            Ok(mut h) => {
                let rx = std::mem::replace(&mut h.events, mpsc::channel(1).1);
                self.radio_events = Some(rx);
                self.radio = Some(h);
            }
            Err(e) => {
                self.status.radio.state = "failed".into();
                self.status.radio.detail = Some(e.to_string());
            }
        }
    }

    /// Puts back the mode the radio had before we changed it.
    async fn restore_mode(&mut self) {
        let Some(m) = self.original_mode else { return };
        let Some(r) = &self.radio else { return };
        if !self.status.radio.civ_ready {
            return;
        }
        let mut body = vec![civ::CMD_SET_MODE, m.mode];
        body.extend(m.filter);
        r.send_civ(self.civ_addr, &body).await;
        // Give the command time to reach the radio before logging out.
        tokio::time::sleep(Duration::from_millis(300)).await;
        info!("put the radio back to {}", civ::mode_name(m.mode));
        self.original_mode = None;
        self.emit(ServiceEvent::RestoreMode(None)).await;
    }

    async fn disconnect_radio(&mut self) {
        self.restore_mode().await;
        if let Some(r) = self.radio.take() {
            r.shutdown().await;
        }
        self.radio_events = None;
        self.status.radio = RadioStatus {
            state: "off".into(),
            ..Default::default()
        };
        self.dirty = true;
    }

    async fn unlink(&mut self) {
        if let Some(j) = self.linking.take() {
            j.abort();
        }
        if let Some(r) = self.refl.take() {
            r.unlink().await;
        }
        self.status.reflector = ReflectorStatus {
            state: "unlinked".into(),
            ..Default::default()
        };
        self.dirty = true;
    }

    async fn link(&mut self, req: LinkRequest) {
        self.unlink().await;
        self.status.reflector = ReflectorStatus {
            state: "linking".into(),
            name: Some(req.name.to_ascii_uppercase()),
            module: Some(req.module.to_ascii_uppercase()),
            protocol: Protocol::for_name(&req.name),
            ..Default::default()
        };
        self.dirty = true;
        let cap = self.capture.clone();
        self.linking = Some(tokio::spawn(linker::open(req, cap)));
    }

    async fn on_linked(&mut self, r: Result<linker::Linked, linker::LinkError>) {
        match r {
            Ok(l) => {
                for n in l.notes {
                    self.note(n).await;
                }
                self.status.reflector.address = Some(l.server.to_string());
                self.status.reflector.host = Some(l.host);
                self.status.reflector.detail = Some("waiting for the reflector to accept".into());
                self.refl = Some(l.handle);
            }
            Err(e) => {
                self.status.reflector.state = "failed".into();
                self.status.reflector.detail = Some(e.to_string());
                self.note(format!("link failed: {e}")).await;
            }
        }
        self.dirty = true;
    }

    async fn on_radio(&mut self, ev: RadioEvent) {
        self.dirty = true;
        let st = &mut self.status.radio;
        match ev {
            RadioEvent::Reachable => {
                self.reachable = true;
                st.detail = Some("the radio answered; logging in".into());
            }
            RadioEvent::LoginOk { .. } => {
                st.state = "connected".into();
                st.detail = None;
                self.connect_started = None;
            }
            RadioEvent::LoginFailed(why) => {
                st.state = "failed".into();
                st.detail = Some(format!("login failed: {why}"));
                self.radio = None;
                self.radio_events = None;
            }
            RadioEvent::Info(i) => {
                st.model = Some(i.name.clone());
                if i.civ_addr != 0 {
                    self.civ_addr = i.civ_addr;
                }
            }
            RadioEvent::Busy { computer, ip } => {
                st.state = "failed".into();
                st.detail = Some(format!("the radio is in use by {computer} at {ip}"));
            }
            RadioEvent::StreamPorts { .. } => {}
            RadioEvent::CivReady => {
                if !st.civ_ready {
                    st.civ_ready = true;
                    // Read the mode first; it is switched to DV (and the old
                    // mode remembered) when the answer comes back.
                    if let Some(r) = &self.radio {
                        r.send_civ(self.civ_addr, &[civ::CMD_READ_MODE]).await;
                    }
                }
            }
            RadioEvent::Civ(frame) => match civ::interpret(&frame.body) {
                Reply::FrequencyHz(f) => st.frequency_hz = Some(f),
                Reply::Mode { mode, filter } => {
                    st.mode = Some(civ::mode_name(mode).to_string());
                    if !self.mode_seen {
                        self.mode_seen = true;
                        if self.set_dv && mode != civ::MODE_DV {
                            if self.original_mode.is_none() {
                                let m = RadioMode { mode, filter };
                                self.original_mode = Some(m);
                                let _ = self.events.send(ServiceEvent::RestoreMode(Some(m))).await;
                            }
                            if let Some(r) = &self.radio {
                                info!("switching the radio from {} to DV", civ::mode_name(mode));
                                r.send_civ(self.civ_addr, &[civ::CMD_SET_MODE, civ::MODE_DV])
                                    .await;
                                r.send_civ(self.civ_addr, &[civ::CMD_READ_MODE]).await;
                            }
                        }
                    }
                }
                Reply::Transmitting(tx) => st.transmitting = Some(tx),
                Reply::Ng => {
                    self.civ_rejected += 1;
                    // In Terminal Mode the radio rejects the frequency read.
                    if st.frequency_hz.is_none() && self.civ_rejected >= 3 {
                        self.ask_freq = false;
                    }
                }
                _ => {}
            },
            RadioEvent::Stats { .. } => self.dirty = false,
            RadioEvent::Error(e) => st.detail = Some(e),
            RadioEvent::Closed(why) => {
                st.state = "failed".into();
                st.detail = Some(format!("connection closed: {why}"));
                st.civ_ready = false;
                self.radio = None;
                self.radio_events = None;
            }
        }
    }

    /// Turns a connection that is getting nowhere into a clear error. The
    /// attempt carries on in the background and recovers if the radio
    /// answers later.
    fn check_connect_timeout(&mut self) {
        let Some(t) = self.connect_started else {
            return;
        };
        let st = &mut self.status.radio;
        if st.state != "connecting" {
            return;
        }
        let ip = st.ip.clone().unwrap_or_default();
        if !self.reachable && t.elapsed() > CONNECT_TIMEOUT {
            st.state = "failed".into();
            st.detail = Some(format!(
                "no answer from the radio at {ip} (UDP 50001). Check the IP address, that Network Control is ON, and that this computer's firewall allows the app. Still trying."
            ));
            self.dirty = true;
        } else if self.reachable && t.elapsed() > LOGIN_TIMEOUT {
            st.state = "failed".into();
            st.detail = Some(
                "the radio answered but the login didn't finish. Check the network user name and password, and close any other program using the radio over the network. Still trying."
                    .into(),
            );
            self.dirty = true;
        }
    }

    async fn poll_radio(&mut self) {
        let Some(r) = &self.radio else { return };
        if !self.status.radio.civ_ready {
            return;
        }
        if self.ask_freq {
            r.send_civ(self.civ_addr, &[civ::CMD_READ_FREQ]).await;
        }
        r.send_civ(self.civ_addr, &[civ::CMD_READ_MODE]).await;
        r.send_civ(self.civ_addr, &civ::CMD_TX_STATUS).await;
    }

    async fn on_g3(&mut self, ev: G3Event) {
        match ev {
            G3Event::Presence { callsign, .. } => {
                self.status.gateway.radio_registered = true;
                self.status.gateway.radio_call = Some(trim(callsign));
                self.dirty = true;
            }
            G3Event::ConfigRequest { requested, .. } => {
                self.note(format!(
                    "the radio asked for a route to {}",
                    trim(requested)
                ))
                .await;
            }
            G3Event::Stream(ev) => self.on_stream("radio", ev).await,
            // Listen-only for now: nothing from the radio goes to the reflector.
            G3Event::Voice(_) | G3Event::Header { .. } => {}
            G3Event::Unknown { .. } | G3Event::Ignored { .. } => {}
        }
    }

    async fn on_reflector(&mut self, ev: DExtraEvent) {
        let now = Instant::now();
        match ev {
            DExtraEvent::Linked => {
                self.status.reflector.state = "linked".into();
                self.status.reflector.detail = None;
                self.status.reflector.linked_since_unix = Some(unix_ms() / 1000);
                self.dirty = true;
            }
            DExtraEvent::Refused => {
                self.status.reflector.state = "failed".into();
                self.status.reflector.detail = Some(
                    match self.status.reflector.protocol {
                        Some(Protocol::DPlus) => {
                            "the reflector refused the link; is your callsign registered for DPlus (REF)?"
                        }
                        _ => "the reflector refused the link",
                    }
                    .into(),
                );
                self.refl = None;
                self.dirty = true;
            }
            DExtraEvent::Lost(why) => {
                self.status.reflector.state = "linking".into();
                self.status.reflector.detail = Some(why);
                self.dirty = true;
            }
            DExtraEvent::Stream(ev) => self.on_stream("reflector", ev).await,
            DExtraEvent::Header { stream_id, raw } => {
                if let Some(Dsvt::Header { header, .. }) = Dsvt::parse(&raw) {
                    self.playout.header(stream_id, &header, now);
                }
            }
            DExtraEvent::Voice(v) => self.playout.voice(v, now),
            DExtraEvent::Unknown { .. } => {}
        }
    }

    async fn on_stream(&mut self, source: &str, ev: StreamEvent) {
        let entry = match ev {
            StreamEvent::Start {
                stream_id, header, ..
            } => {
                let h = header.unwrap_or_else(blank_header);
                let e = Heard {
                    source: source.into(),
                    stream_id,
                    callsign: trim(h.my),
                    suffix: String::from_utf8_lossy(&h.suffix).trim().to_string(),
                    ur: trim(h.ur),
                    rpt1: trim(h.rpt1),
                    rpt2: trim(h.rpt2),
                    text: None,
                    started_unix_ms: unix_ms(),
                    ended_unix_ms: None,
                    duration_ms: 0,
                    frames: 0,
                    loss_percent: 0.0,
                    jitter_ms: 0.0,
                    active: true,
                };
                self.heard.insert((source.into(), stream_id), e.clone());
                e
            }
            StreamEvent::Text { stream_id, text } => {
                let Some(e) = self.heard.get_mut(&(source.into(), stream_id)) else {
                    return;
                };
                e.text = Some(text);
                e.clone()
            }
            StreamEvent::End {
                stream_id,
                header,
                text,
                summary,
                ..
            } => {
                let Some(mut e) = self.heard.remove(&(source.into(), stream_id)) else {
                    return;
                };
                if e.callsign.is_empty() {
                    if let Some(h) = header {
                        e.callsign = trim(h.my);
                        e.ur = trim(h.ur);
                        e.rpt1 = trim(h.rpt1);
                        e.rpt2 = trim(h.rpt2);
                    }
                }
                e.text = text.or(e.text);
                e.active = false;
                e.ended_unix_ms = Some(unix_ms());
                e.duration_ms = summary.duration_ms;
                e.frames = summary.frames_received;
                e.loss_percent = summary.loss_percent;
                e.jitter_ms = summary.jitter_ms;
                e
            }
        };
        if self.heard.len() > HEARD_KEEP {
            self.heard.clear();
        }
        self.emit(ServiceEvent::Heard(entry)).await;
    }

    async fn pace(&mut self) {
        let pkts = self.playout.poll(Instant::now());
        if pkts.is_empty() {
            return;
        }
        if let Some(g) = &self.g3 {
            for p in pkts {
                if g.send_to_radio(&p).await && p.len() == 27 {
                    self.status.frames_to_radio += 1;
                }
            }
        }
    }
}

fn blank_header() -> Header {
    Header {
        flags: [0; 3],
        rpt2: crate::Callsign::new(""),
        rpt1: crate::Callsign::new(""),
        ur: crate::Callsign::new(""),
        my: crate::Callsign::new(""),
        suffix: *b"    ",
    }
}

async fn run(
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<ServiceEvent>,
    capture: Capture,
) {
    let mut st = State {
        status: Status {
            radio: RadioStatus {
                state: "off".into(),
                ..Default::default()
            },
            reflector: ReflectorStatus {
                state: "unlinked".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        events,
        capture,
        radio: None,
        radio_events: None,
        civ_addr: civ::IC9700_DEFAULT,
        ask_freq: true,
        civ_rejected: 0,
        set_dv: false,
        original_mode: None,
        mode_seen: false,
        connect_started: None,
        reachable: false,
        g3: None,
        g3_events: None,
        refl: None,
        linking: None,
        playout: Playout::new(),
        heard: HashMap::new(),
        dirty: true,
    };
    let mut pace = tokio::time::interval(Duration::from_millis(5));
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut poll = tokio::time::interval(POLL_PERIOD);
    let mut heartbeat = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            cmd = commands.recv() => match cmd {
                Some(Command::ConnectRadio(s)) => st.connect_radio(s).await,
                Some(Command::DisconnectRadio) => st.disconnect_radio().await,
                Some(Command::Link(req)) => st.link(req).await,
                Some(Command::Unlink) => st.unlink().await,
                Some(Command::Shutdown(done)) => {
                    st.unlink().await;
                    st.disconnect_radio().await;
                    st.capture.flush();
                    if let Some(d) = done {
                        let _ = d.send(());
                    }
                    return;
                }
                None => {
                    st.unlink().await;
                    st.disconnect_radio().await;
                    st.capture.flush();
                    return;
                }
            },
            r = async { st.linking.as_mut().unwrap().await }, if st.linking.is_some() => {
                st.linking = None;
                match r {
                    Ok(r) => st.on_linked(r).await,
                    Err(e) if e.is_cancelled() => {}
                    Err(e) => st.on_linked(Err(linker::LinkError::Io(std::io::Error::other(e.to_string())))).await,
                }
            }
            ev = async { st.radio_events.as_mut().unwrap().recv().await }, if st.radio_events.is_some() => {
                match ev {
                    Some(ev) => st.on_radio(ev).await,
                    None => st.radio_events = None,
                }
            }
            ev = async { st.g3_events.as_mut().unwrap().recv().await }, if st.g3_events.is_some() => {
                if let Some(ev) = ev { st.on_g3(ev).await; }
            }
            ev = async { st.refl.as_mut().unwrap().events.recv().await }, if st.refl.is_some() => {
                match ev {
                    Some(ev) => st.on_reflector(ev).await,
                    None => st.refl = None,
                }
            }
            _ = pace.tick() => st.pace().await,
            _ = poll.tick() => st.poll_radio().await,
            _ = heartbeat.tick() => {
                st.check_connect_timeout();
                st.dirty = true;
            }
        }
        if st.dirty {
            st.dirty = false;
            st.status.playout = st.playout.stats;
            let s = st.status.clone();
            st.emit(ServiceEvent::Status(s)).await;
        }
    }
}
