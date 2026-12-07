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
use tracing::{debug, info, warn};

use crate::capture::Capture;
use crate::dextra::{DExtraEvent, DExtraHandle, TxPacket};
use crate::directory::Protocol;
use crate::dstar::{Dsvt, DsvtVoice, Header};
use crate::g3::{self, G3Config, G3Event, G3Handle};
use crate::icom::civ::{self, Reply};
use crate::icom::radio::{self, RadioConfig, RadioEvent, RadioHandle};
use crate::linker::{self, LinkRequest};
use crate::net::local_ipv4_toward;
use crate::playout::{Playout, PlayoutStats};
use crate::streams::StreamEvent;

/// How often the radio is asked for its state. Once a second, so the
/// on-air indicator follows the PTT closely.
const POLL_PERIOD: Duration = Duration::from_secs(1);
const HEARD_KEEP: usize = 200;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone)]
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

impl std::fmt::Debug for RadioSettings {
    /// Never prints the user name or the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RadioSettings")
            .field("ip", &self.ip)
            .field("user", &"<hidden>")
            .field("password", &"<hidden>")
            .field("callsign", &self.callsign)
            .field("set_dv", &self.set_dv)
            .field("restore_mode", &self.restore_mode)
            .finish()
    }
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
    /// Play the last transmission heard from the reflector to the radio again.
    ReplayLast,
    /// Echo test: play each of your own transmissions back to the radio.
    SetEcho(bool),
    /// Set the radio's TO (UR) call sign over CI-V, keeping R1 and R2.
    SetRadioTo(String),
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
    /// Whether the radio looks to be in Terminal Mode. There is no CI-V
    /// command for it, so it is inferred: the radio refuses frequency reads
    /// in Terminal Mode and answers them otherwise, and it contacts the
    /// gateway only in Terminal Mode. `None` until there is evidence.
    pub terminal_mode: Option<bool>,
    /// The radio's TO (UR) call sign, as last read.
    pub to_call: Option<String>,
    /// Settings read from the radio over CI-V when it connects (read only),
    /// by name, for the Status page and diagnostics.
    pub settings: std::collections::BTreeMap<String, String>,
}

/// Read-only CI-V settings probes sent once CI-V is ready: (name, command).
const SETTING_READS: &[(&str, &[u8])] = &[
    ("My call sign (1F 00)", &[0x1F, 0x00]),
    ("UR / R1 / R2 call signs (1F 01)", &[0x1F, 0x01]),
    ("TX message (1F 02)", &[0x1F, 0x02]),
    ("Network DHCP (1A 05 01 37)", &[0x1A, 0x05, 0x01, 0x37]),
    (
        "Network IP address (1A 05 01 38)",
        &[0x1A, 0x05, 0x01, 0x38],
    ),
    (
        "Network IP from DHCP (1A 05 01 39)",
        &[0x1A, 0x05, 0x01, 0x39],
    ),
    (
        "Network subnet mask (1A 05 01 40)",
        &[0x1A, 0x05, 0x01, 0x40],
    ),
    (
        "Network default gateway (1A 05 01 41)",
        &[0x1A, 0x05, 0x01, 0x41],
    ),
    ("CI-V transceive (1A 05 01 27)", &[0x1A, 0x05, 0x01, 0x27]),
];

/// Names a reply to one of `SETTING_READS` and turns its data into text.
fn setting_reply(body: &[u8]) -> Option<(String, String)> {
    let ascii = |b: &[u8]| String::from_utf8_lossy(b).trim_end().to_string();
    for (name, cmd) in SETTING_READS {
        if body.len() > cmd.len() && body.starts_with(cmd) {
            let data = &body[cmd.len()..];
            let text = match cmd {
                [0x1F, 0x00] if data.len() >= 8 => {
                    let note = ascii(data.get(8..).unwrap_or(&[]));
                    if note.is_empty() {
                        ascii(&data[..8])
                    } else {
                        format!("{} / {}", ascii(&data[..8]), note)
                    }
                }
                [0x1F, 0x01] if data.len() >= 24 => format!(
                    "UR \"{}\", R1 \"{}\", R2 \"{}\"",
                    ascii(&data[..8]),
                    ascii(&data[8..16]),
                    ascii(&data[16..24])
                ),
                [0x1F, 0x02] if data.first() == Some(&0xFF) => "(none)".to_string(),
                [0x1F, 0x02] => ascii(data),
                // IP addresses come back as four 2-byte BCD numbers.
                [0x1A, 0x05, 0x01, 0x38 | 0x39 | 0x41] if data.len() == 8 => data
                    .chunks(2)
                    .map(|c| civ::bcd_be_to_u32(c).to_string())
                    .collect::<Vec<_>>()
                    .join("."),
                [0x1A, 0x05, 0x01, 0x40] if data.len() == 1 => {
                    format!("/{}", civ::bcd_be_to_u32(data))
                }
                [0x1A, 0x05, 0x01, 0x37 | 0x27] if data.len() == 1 => {
                    if data[0] == 1 { "ON" } else { "OFF" }.to_string()
                }
                [0x1A, 0x05, 0x01, 0x41] if data.first() == Some(&0xFF) => "(blank)".to_string(),
                _ if data.len() == 1 => format!("{:02X}", data[0]),
                _ => crate::hexfmt(data),
            };
            return Some((name.to_string(), text));
        }
    }
    None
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
    pub test: TestStatus,
}

/// The audio test tools: replaying the last transmission and the echo test.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TestStatus {
    pub echo: bool,
    /// Who the replayable transmission is from, if there is one.
    pub replay_from: Option<String>,
    pub replay_seconds: f64,
    pub playing: bool,
    /// Your last transmission's length, once the echo test has heard one.
    pub last_radio_seconds: Option<f64>,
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
    /// Where the station is, from the GPS data in its transmission.
    pub lat: Option<f64>,
    pub lon: Option<f64>,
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
    Status(Box<Status>),
    Heard(Box<Heard>),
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

/// Whether a transmission with this UR is a call to the reflector: CQ,
/// blank, a Gateway CQ ("/REF030C") or a reflector name ("REF030 C"). A
/// plain callsign is a direct call to one station.
fn talks_to_reflector(ur: &str) -> bool {
    let ur = ur.trim();
    ur.is_empty()
        || ur == "CQCQCQ"
        || ur.starts_with('/')
        || ["REF", "XRF", "XLX", "DCS"]
            .iter()
            .any(|p| ur.starts_with(p))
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
    polls: u32,
    civ_rejected: u32,
    setting_reads_pending: u32,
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
    replay: crate::replay::Replay,
    /// Our callsign and module on the reflector, for addressing what we send.
    link_from: Option<(String, char)>,
    /// The radio stream being sent to the reflector, and its next sequence number.
    tx_stream: Option<(u16, u8)>,
    /// The last radio stream already considered for sending, so its
    /// repeated headers don't repeat the decision or its note.
    refused_stream: Option<u16>,
    /// UR, R1, R2 as last read from the radio.
    radio_calls: Option<[u8; 24]>,
    to_write_pending: bool,
    /// The TO last written automatically, so a refusal isn't retried.
    to_asked: Option<String>,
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
        self.setting_reads_pending = 0;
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
                radio_ip: Some(s.ip),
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
            g.allow_only(s.ip);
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
        self.tx_stream = None;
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
        self.link_from = Some((req.callsign.clone(), req.local_module));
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
        match &ev {
            RadioEvent::Civ(f) => {
                debug!("radio CI-V from {:02X}: {}", f.from, crate::hexfmt(&f.body))
            }
            RadioEvent::Stats { .. } => info!("radio link stats: {ev:?}"),
            _ => info!("radio: {ev:?}"),
        }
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
                        // Read-only probes: how the radio is set, for
                        // diagnostics. Nothing here writes to the radio.
                        for (_, cmd) in SETTING_READS {
                            r.send_civ(self.civ_addr, cmd).await;
                        }
                        self.setting_reads_pending = SETTING_READS.len() as u32;
                    }
                }
            }
            RadioEvent::Civ(frame) => match civ::interpret(&frame.body) {
                Reply::FrequencyHz(f) => {
                    st.frequency_hz = Some(f);
                    self.civ_rejected = 0;
                    if st.terminal_mode != Some(false) {
                        info!("the radio reports a frequency, so it is not in Terminal Mode");
                    }
                    st.terminal_mode = Some(false);
                }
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
                Reply::Transmitting(tx) => {
                    if st.transmitting != Some(tx) {
                        st.transmitting = Some(tx);
                        self.dirty = true;
                    }
                }
                Reply::Ng if self.setting_reads_pending > 0 => {
                    // One of the read-only probes was refused; that is fine.
                    self.setting_reads_pending -= 1;
                    debug!("radio refused a settings read");
                }
                Reply::Ng if self.to_write_pending => {
                    self.to_write_pending = false;
                    warn!("the radio refused the TO call sign change");
                    let _ = self.events.send(ServiceEvent::Note(
                        "the radio refused the TO change over the network; on the radio choose TO › Direct Input (UR) and enter a Gateway CQ such as /REF030C".into(),
                    )).await;
                }
                Reply::Ok if self.to_write_pending => {
                    self.to_write_pending = false;
                    info!("the radio accepted the TO call sign change");
                    if let Some(r) = &self.radio {
                        r.send_civ(self.civ_addr, &[0x1F, 0x01]).await;
                    }
                }
                Reply::Other(body) if setting_reply(&body).is_some() => {
                    if let [0x1F, 0x01, rest @ ..] = body.as_slice() {
                        if rest.len() >= 24 {
                            let mut calls = [0u8; 24];
                            calls.copy_from_slice(&rest[..24]);
                            self.radio_calls = Some(calls);
                            st.to_call =
                                Some(String::from_utf8_lossy(&calls[..8]).trim_end().to_string());
                        }
                    }
                    let (name, value) = setting_reply(&body).unwrap();
                    self.setting_reads_pending = self.setting_reads_pending.saturating_sub(1);
                    // Logged when it changes: the TO field is read often.
                    if st.settings.get(&name) != Some(&value) {
                        info!("radio setting {name}: {value}");
                    }
                    st.settings.insert(name, value);
                }
                Reply::Ng => {
                    self.civ_rejected += 1;
                    // In Terminal Mode the radio rejects the frequency read.
                    if self.civ_rejected >= 3 && st.terminal_mode != Some(true) {
                        info!(
                            "the radio refuses frequency reads, so it looks to be in Terminal Mode"
                        );
                        st.terminal_mode = Some(true);
                        st.frequency_hz = None;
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
                self.to_asked = None;
            }
        }
        self.sync_radio_to().await;
    }

    /// The radio's TO for talking on the reflector: a Gateway CQ, "/" then
    /// the reflector and module, such as "/REF030C". In Terminal Mode the
    /// radio only sends a call to the gateway when TO is a Gateway CQ; a
    /// plain CQCQCQ stays on the radio.
    fn gateway_cq(&self) -> Option<String> {
        let r = &self.status.reflector;
        let linked = r.state == "linked" || r.state == "linking";
        let (name, module) = match (&r.name, r.module) {
            (Some(n), Some(m)) if linked => (n.clone(), m),
            // Not linked but the echo test is on: any Gateway CQ will do.
            _ if self.replay.echo => (
                r.name.clone().unwrap_or_else(|| "REF030".into()),
                r.module.unwrap_or('C'),
            ),
            _ => return None,
        };
        let name: String = name.chars().take(6).collect();
        Some(format!("/{name:<6}{module}"))
    }

    /// Keeps the radio's TO set to the Gateway CQ for the linked reflector,
    /// so talking works without touching the radio. Asked once per target:
    /// if the radio refuses, the user is told how to set it by hand.
    async fn sync_radio_to(&mut self) {
        if self.to_write_pending || self.status.radio.state != "connected" {
            return;
        }
        let (Some(want), Some(calls)) = (self.gateway_cq(), self.radio_calls) else {
            return;
        };
        let have = String::from_utf8_lossy(&calls[..8]).to_string();
        if have.trim_end() == want.trim_end() || self.to_asked.as_deref() == Some(want.as_str()) {
            return;
        }
        self.to_asked = Some(want.clone());
        self.set_radio_to(&want).await;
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
        // Once it looks like Terminal Mode, still ask now and then, to see
        // when the radio leaves it.
        self.polls = self.polls.wrapping_add(1);
        if self.ask_freq || self.polls % 20 == 0 {
            r.send_civ(self.civ_addr, &[civ::CMD_READ_FREQ]).await;
        }
        // Keep the TO call sign current; it changes on the radio.
        if self.polls % 20 == 5 {
            r.send_civ(self.civ_addr, &[0x1F, 0x01]).await;
        }
        r.send_civ(self.civ_addr, &[civ::CMD_READ_MODE]).await;
        r.send_civ(self.civ_addr, &civ::CMD_TX_STATUS).await;
    }

    async fn on_g3(&mut self, ev: G3Event) {
        match &ev {
            G3Event::Voice(_) | G3Event::Header { .. } | G3Event::Stream(_) => {}
            _ => info!("gateway: {ev:?}"),
        }
        match ev {
            G3Event::Presence { callsign, .. } => {
                // The radio checks in as you key up: show it on air now,
                // before the next status poll confirms it.
                self.status.radio.transmitting = Some(true);
                self.status.gateway.radio_registered = true;
                self.status.radio.terminal_mode = Some(true);
                self.status.gateway.radio_call = Some(trim(callsign));
                self.dirty = true;
            }
            // A Gateway CQ (TO starting with "/"): the radio asks for the
            // route, gets it, then sends your voice, which goes to the linked
            // reflector. In Terminal Mode this is the only way the radio
            // sends a call to the app; a plain CQCQCQ stays local.
            G3Event::ConfigRequest {
                repeater_call: true,
                ..
            } => {}
            G3Event::ConfigRequest { requested, .. } => {
                // The radio wants to call this station directly (its TO
                // holds a callsign, often set by RX>CS). This app links
                // reflectors and has no callsign routes, so the radio gives
                // up after a few header-only packets.
                self.note(format!(
                    "the radio tried to call {} directly, which this app doesn't do. To talk on the reflector, set TO to a Gateway CQ such as /REF030C.",
                    trim(requested)
                ))
                .await;
            }
            G3Event::Stream(ev) => {
                if let StreamEvent::End { stream_id, .. } = &ev {
                    self.replay.radio_end(*stream_id, Instant::now());
                    // Stopped without an end frame: end it for the reflector.
                    if let Some((id, seq)) = self.tx_stream.take() {
                        if id == *stream_id {
                            if let Some(r) = &self.refl {
                                r.send(TxPacket::Voice(end_frame(id, seq)));
                            }
                        }
                    }
                }
                self.on_stream("radio", ev).await
            }
            // Your transmission: recorded for the echo test, and sent to
            // the linked reflector unless the echo test is on.
            G3Event::Header { stream_id, raw } => {
                if let Some(Dsvt::Header { mut header, .. }) = Dsvt::parse(&raw) {
                    let ur = header.ur;
                    header.ur = crate::Callsign::CQCQCQ;
                    self.replay.radio_header(stream_id, &header);
                    self.start_tx(stream_id, &header, ur).await;
                }
            }
            G3Event::Voice(v) => {
                self.replay.radio_voice(&v, Instant::now());
                if let Some((id, seq)) = &mut self.tx_stream {
                    if *id == v.stream_id {
                        *seq = (v.seq + 1) % 21;
                        if let Some(r) = &self.refl {
                            r.send(TxPacket::Voice(v.clone()));
                        }
                        if v.last {
                            self.tx_stream = None;
                        }
                    }
                }
            }
            G3Event::Unknown { .. } | G3Event::Ignored { .. } => {}
        }
    }

    async fn on_reflector(&mut self, ev: DExtraEvent) {
        match &ev {
            DExtraEvent::Voice(_) | DExtraEvent::Header { .. } | DExtraEvent::Stream(_) => {}
            DExtraEvent::Unknown { .. } => debug!("reflector: {ev:?}"),
            _ => info!("reflector: {ev:?}"),
        }
        let now = Instant::now();
        match ev {
            DExtraEvent::Linked => {
                self.status.reflector.state = "linked".into();
                self.status.reflector.detail = None;
                self.status.reflector.linked_since_unix = Some(unix_ms() / 1000);
                self.dirty = true;
                self.to_asked = None;
                self.sync_radio_to().await;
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
            DExtraEvent::Stream(ev) => {
                if let StreamEvent::End { stream_id, .. } = &ev {
                    self.replay.reflector_end(*stream_id);
                    self.dirty = true;
                }
                self.on_stream("reflector", ev).await
            }
            DExtraEvent::Header { stream_id, raw } => {
                if let Some(Dsvt::Header { header, .. }) = Dsvt::parse(&raw) {
                    self.replay.reflector_header(stream_id, &header);
                    self.playout.header(stream_id, &header, now);
                }
            }
            DExtraEvent::Voice(v) => {
                self.replay.reflector_voice(&v);
                self.playout.voice(v, now)
            }
            DExtraEvent::Unknown { .. } => {}
        }
    }

    async fn on_stream(&mut self, source: &str, ev: StreamEvent) {
        match &ev {
            StreamEvent::Start {
                stream_id,
                header,
                crc_ok,
            } => match header {
                Some(h) => info!(
                    "{source} stream {stream_id:04X} started: {h}{}",
                    if *crc_ok { "" } else { " (header CRC wrong)" }
                ),
                None => info!("{source} stream {stream_id:04X} started without a header"),
            },
            StreamEvent::Text { stream_id, text } => {
                info!("{source} stream {stream_id:04X} message \"{text}\"")
            }
            StreamEvent::Position { stream_id, .. } => {
                info!("{source} stream {stream_id:04X} sent a GPS position")
            }
            StreamEvent::End {
                stream_id,
                summary,
                timed_out,
                ..
            } => info!(
                "{source} stream {stream_id:04X} ended{}: {} frames, {} lost ({:.1}%), jitter {:.1} ms, max gap {:.0} ms",
                if *timed_out { " (no end frame)" } else { "" },
                summary.frames_received,
                summary.frames_lost,
                summary.loss_percent,
                summary.jitter_ms,
                summary.max_gap_ms
            ),
        }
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
                    lat: None,
                    lon: None,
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
            StreamEvent::Position {
                stream_id,
                position,
            } => {
                let Some(e) = self.heard.get_mut(&(source.into(), stream_id)) else {
                    return;
                };
                e.lat = Some(position.lat);
                e.lon = Some(position.lon);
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
        self.emit(ServiceEvent::Heard(Box::new(entry))).await;
    }

    /// Starts sending a radio transmission to the reflector, if linked.
    async fn start_tx(&mut self, stream_id: u16, radio: &Header, ur: crate::Callsign) {
        if self.tx_stream.is_some_and(|(id, _)| id == stream_id)
            || self.refused_stream == Some(stream_id)
        {
            return; // the radio repeats its header
        }
        self.tx_stream = None;
        self.refused_stream = Some(stream_id);
        // A header with a control flag (no response, ACK, relay
        // unavailable, ...) is the radio's own signalling, not a call.
        if radio.flags[0] & 0x07 != 0 {
            debug!(
                "radio stream {stream_id:04X} is a control header (flags {:02X}), not sent",
                radio.flags[0]
            );
            return;
        }
        if self.replay.echo {
            info!("your transmission is for the echo test, not sent to the reflector");
            return;
        }
        let (Some(r), true) = (&self.refl, self.status.reflector.state == "linked") else {
            return;
        };
        let ur_text = trim(ur);
        if !talks_to_reflector(&ur_text) {
            self.note(format!(
                "not sent to the reflector: the radio's TO is \"{ur_text}\". Set TO to a Gateway CQ such as /REF030C to talk on the reflector."
            ))
            .await;
            return;
        }
        let (Some(name), Some(module), Some((call, local))) = (
            self.status.reflector.name.clone(),
            self.status.reflector.module,
            self.link_from.clone(),
        ) else {
            return;
        };
        let header = Header {
            flags: [0; 3],
            rpt1: crate::Callsign::with_module(&call, local),
            rpt2: crate::Callsign::with_module(&name, module),
            ur: crate::Callsign::CQCQCQ,
            my: radio.my,
            suffix: radio.suffix,
        };
        info!(
            "sending your transmission to {name} {module}: MY={} RPT1={} RPT2={}",
            trim(header.my),
            trim(header.rpt1),
            trim(header.rpt2)
        );
        // Sent a few times, as gateways do, in case one is lost.
        for _ in 0..3 {
            r.send(TxPacket::Header {
                stream_id,
                header: header.clone(),
            });
        }
        self.tx_stream = Some((stream_id, 0));
    }

    /// Writes the radio's TO call sign (CI-V 1F 01), keeping R1 and R2 as
    /// read, then reads it back.
    async fn set_radio_to(&mut self, to: &str) {
        let (Some(r), Some(calls)) = (&self.radio, self.radio_calls) else {
            self.note("connect to the radio first").await;
            return;
        };
        let mut body = vec![0x1F, 0x01];
        body.extend_from_slice(&crate::Callsign::new(to).0);
        body.extend_from_slice(&calls[8..24]);
        info!("setting the radio's TO to {to:?}");
        self.to_write_pending = true;
        r.send_civ(self.civ_addr, &body).await;
    }

    async fn pace(&mut self) {
        let now = Instant::now();
        let was = self.replay.is_playing();
        self.replay.pace(&mut self.playout, now);
        if was != self.replay.is_playing() {
            self.dirty = true;
        }
        let pkts = self.playout.poll(now);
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

/// A silent end-of-transmission frame.
fn end_frame(stream_id: u16, seq: u8) -> DsvtVoice {
    DsvtVoice {
        stream_id,
        seq,
        last: true,
        ambe: crate::playout::AMBE_SILENCE,
        slow_data: [0x55, 0x55, 0x55],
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

/// Logs a command without its password.
fn log_command(c: &Command) {
    match c {
        Command::ConnectRadio(s) => info!(
            "command: connect to the radio at {}, callsign {:?}, set DV {}",
            s.ip, s.callsign, s.set_dv
        ),
        Command::Link(r) => info!(
            "command: link {} {} as {} (module {}), {} known addresses",
            r.name,
            r.module,
            r.callsign,
            r.local_module,
            r.hosts.len()
        ),
        _ => {}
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
        polls: 0,
        civ_rejected: 0,
        setting_reads_pending: 0,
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
        replay: crate::replay::Replay::default(),
        link_from: None,
        tx_stream: None,
        refused_stream: None,
        radio_calls: None,
        to_write_pending: false,
        to_asked: None,
        heard: HashMap::new(),
        dirty: true,
    };
    let mut pace = tokio::time::interval(Duration::from_millis(5));
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut poll = tokio::time::interval(POLL_PERIOD);
    let mut heartbeat = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            cmd = commands.recv() => match cmd.inspect(log_command) {
                Some(Command::ConnectRadio(s)) => st.connect_radio(s).await,
                Some(Command::DisconnectRadio) => {
                    info!("command: disconnect the radio");
                    st.disconnect_radio().await
                }
                Some(Command::Link(req)) => st.link(req).await,
                Some(Command::Unlink) => {
                    info!("command: unlink");
                    st.unlink().await
                }
                Some(Command::ReplayLast) => {
                    match st.replay.last_reflector.clone() {
                        Some(r) => {
                            info!("command: play the last transmission again ({} frames from {})", r.frames.len(), r.header.my);
                            st.replay.play(r, Instant::now());
                        }
                        None => info!("command: play last again, but nothing has been heard yet"),
                    }
                    st.dirty = true;
                }
                Some(Command::SetRadioTo(to)) => st.set_radio_to(&to).await,
                Some(Command::SetEcho(on)) => {
                    info!("command: echo test {}", if on { "on" } else { "off" });
                    st.replay.echo = on;
                    st.dirty = true;
                    st.sync_radio_to().await;
                }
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
            st.status.test = TestStatus {
                echo: st.replay.echo,
                replay_from: st.replay.last_reflector.as_ref().map(|r| trim(r.header.my)),
                replay_seconds: st
                    .replay
                    .last_reflector
                    .as_ref()
                    .map_or(0.0, |r| r.frames.len() as f64 * 0.02),
                playing: st.replay.is_playing(),
                last_radio_seconds: st
                    .replay
                    .last_radio
                    .as_ref()
                    .map(|r| r.frames.len() as f64 * 0.02),
            };
            let s = st.status.clone();
            st.emit(ServiceEvent::Status(Box::new(s))).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::talks_to_reflector;

    #[test]
    fn calls_that_go_to_the_reflector() {
        for ur in ["", "CQCQCQ", "/REF030C", "/XLX307A", "REF030 C", "XRF030 C"] {
            assert!(talks_to_reflector(ur), "{ur:?}");
        }
        for ur in ["WJ3H", "N0CALL", "VO1WAR"] {
            assert!(!talks_to_reflector(ur), "{ur:?}");
        }
    }
}
