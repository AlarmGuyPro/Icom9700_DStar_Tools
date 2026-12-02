//! The diagnostic runs. All of them share one event loop that has an
//! optional radio link, terminal endpoint and reflector link.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use dstar_engine::capture::{read_capture, Dir};
use dstar_engine::dextra::{self, DExtraConfig, DExtraEvent, DExtraHandle};
use dstar_engine::dplus::{self, DPlusConfig};
use dstar_engine::dstar::Dsvt;
use dstar_engine::g3::{self, G3Config, G3Event, G3Handle};
use dstar_engine::hosts::{
    HostBook, BUNDLED_DEXTRA, BUNDLED_DPLUS, PISTAR_DEXTRA_URL, PISTAR_DPLUS_URL, PISTAR_XLX_URL,
    XLX_API_URL,
};
use dstar_engine::icom::civ::{self, Reply};
use dstar_engine::icom::radio::{connect, RadioConfig, RadioEvent, RadioHandle};
use dstar_engine::net::local_ipv4_toward;
use dstar_engine::playout::Playout;
use dstar_engine::streams::{StreamEvent, StreamTracker};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::logs::Session;
use crate::report::StreamRecord;
use crate::{RadioArgs, ReflectorArgs, TerminalArgs};

const POLL_PERIOD: Duration = Duration::from_secs(2);

struct Parts {
    radio: Option<(RadioHandle, RadioArgs)>,
    g3: Option<(G3Handle, mpsc::Receiver<G3Event>)>,
    refl: Option<DExtraHandle>,
    forward: bool,
    seconds: u64,
}

pub async fn radio_only(s: &Session, args: RadioArgs, seconds: u64) -> anyhow::Result<()> {
    let radio = start_radio(s, &args).await?;
    event_loop(
        s,
        Parts {
            radio: Some((radio, args)),
            g3: None,
            refl: None,
            forward: false,
            seconds,
        },
    )
    .await
}

pub async fn terminal_only(
    s: &Session,
    term: TerminalArgs,
    radio_ip: Option<Ipv4Addr>,
    seconds: u64,
) -> anyhow::Result<()> {
    let g3 = start_terminal(s, &term, radio_ip).await?;
    event_loop(
        s,
        Parts {
            radio: None,
            g3: Some(g3),
            refl: None,
            forward: false,
            seconds,
        },
    )
    .await
}

pub async fn reflector_only(s: &Session, refl: ReflectorArgs, seconds: u64) -> anyhow::Result<()> {
    let r = start_reflector(s, &refl).await?;
    event_loop(
        s,
        Parts {
            radio: None,
            g3: None,
            refl: Some(r),
            forward: false,
            seconds,
        },
    )
    .await
}

pub async fn all(
    s: &Session,
    radio: RadioArgs,
    term: TerminalArgs,
    refl: ReflectorArgs,
    forward: bool,
    seconds: u64,
) -> anyhow::Result<()> {
    // Gateway first: if those ports are taken there is no point logging in.
    let g3 = start_terminal(s, &term, Some(radio.radio_ip)).await?;
    let r = start_radio(s, &radio).await?;
    let x = match start_reflector(s, &refl).await {
        Ok(x) => Some(x),
        Err(e) => {
            warn!("reflector link not started: {e:#}");
            s.report.lock().unwrap().error(format!("reflector: {e:#}"));
            None
        }
    };
    event_loop(
        s,
        Parts {
            radio: Some((r, radio)),
            g3: Some(g3),
            refl: x,
            forward,
            seconds,
        },
    )
    .await
}

async fn start_radio(s: &Session, a: &RadioArgs) -> anyhow::Result<RadioHandle> {
    s.report.lock().unwrap().radio_reachable = Some(false);
    let cfg = RadioConfig {
        radio: SocketAddrV4::new(a.radio_ip, a.control_port),
        username: a.user.clone(),
        password: a.password.clone(),
        client_name: "ic9700-diag".into(),
        request_audio: !a.no_audio,
    };
    connect(cfg, s.capture.clone())
        .await
        .context("opening the radio session")
}

async fn start_terminal(
    s: &Session,
    t: &TerminalArgs,
    radio_ip: Option<Ipv4Addr>,
) -> anyhow::Result<(G3Handle, mpsc::Receiver<G3Event>)> {
    let only = t.only_radio.or(radio_ip);
    let advertise = match (t.advertise_ip, only) {
        (Some(ip), _) => ip,
        (None, Some(radio)) => local_ipv4_toward(radio).context("finding this PC's LAN address")?,
        (None, None) => {
            bail!("give --advertise-ip (this PC's LAN address) or --only-radio (the radio's IP)")
        }
    };
    info!("telling the radio to send voice to {advertise}");
    let cfg = G3Config {
        bind_ip: t.bind,
        advertise_ip: advertise,
        gateway_call: t.callsign.clone(),
        radio_ip: only,
        sniff_ports: t.sniff_ports.clone(),
    };
    let r = g3::start(cfg, s.capture.clone()).await;
    s.report.lock().unwrap().terminal_listening = Some(r.is_ok());
    let r = r?;
    s.report.lock().unwrap().note(format!(
        "In the radio's Terminal Mode Internal Gateway settings, the gateway server address must be {advertise}."
    ));
    Ok(r)
}

async fn start_reflector(s: &Session, r: &ReflectorArgs) -> anyhow::Result<DExtraHandle> {
    let name = r.reflector.to_ascii_uppercase();
    let module = r.module.to_ascii_uppercase();
    {
        let mut rep = s.report.lock().unwrap();
        rep.reflector = Some(format!("{name} {module}"));
        rep.reflector_linked = Some(false);
    }
    let is_dplus = name.starts_with("REF");
    let mut book = HostBook::new();
    if is_dplus {
        // Registering with the DPlus network is required before a REF
        // reflector will accept the link, so it happens even with --host.
        book.merge(&dplus_login(s, &r.link_callsign).await);
    }
    let hosts: Vec<String> = match &r.host {
        Some(h) => h
            .split(',')
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .collect(),
        None => {
            book.merge(&load_hosts(s, is_dplus).await);
            let c = book.candidates(&name);
            if c.is_empty() {
                bail!("{name} is not in any reflector list; pass --host");
            }
            c
        }
    };
    let addrs = resolve_all(
        &hosts,
        if is_dplus {
            dplus::DPLUS_PORT
        } else {
            dextra::DEXTRA_PORT
        },
    );
    if addrs.is_empty() {
        bail!(
            "none of the addresses for {name} resolve: {}",
            hosts.join(", ")
        );
    }
    let cfg = |server| DExtraConfig {
        callsign: r.link_callsign.to_ascii_uppercase(),
        local_module: r.local_module.to_ascii_uppercase(),
        reflector: name.clone(),
        module,
        server,
    };
    let server = if addrs.len() == 1 {
        addrs[0].1
    } else {
        info!(
            "{name} has {} addresses; asking each which one answers",
            addrs.len()
        );
        let targets: Vec<(String, SocketAddr)> =
            addrs.iter().map(|(_, a)| (name.clone(), *a)).collect();
        let answers = if is_dplus {
            probe_dplus(s, &targets, &r.link_callsign).await?
        } else {
            probe(s, &targets, |_, a| cfg(a), module).await?
        };
        let mut rep = s.report.lock().unwrap();
        for (host, addr) in &addrs {
            let what = answers.get(addr).map(String::as_str).unwrap_or("no answer");
            rep.note(format!("{name} via {host} ({addr}): {what}"));
        }
        match addrs
            .iter()
            .find(|(_, a)| {
                answers
                    .get(a)
                    .is_some_and(|w| w.starts_with("ACK") || w.starts_with("OKRW"))
            })
            .or_else(|| addrs.iter().find(|(_, a)| answers.contains_key(a)))
        {
            Some((host, addr)) => {
                info!("using {host} ({addr}) for {name}");
                *addr
            }
            None => {
                warn!(
                    "no address for {name} answered; trying {} anyway",
                    addrs[0].0
                );
                addrs[0].1
            }
        }
    };
    if is_dplus {
        let cfg = DPlusConfig {
            callsign: r.link_callsign.to_ascii_uppercase(),
            reflector: name.clone(),
            module,
            server,
        };
        return Ok(dplus::link(cfg, s.capture.clone()).await?);
    }
    Ok(dextra::link(cfg(server), s.capture.clone()).await?)
}

/// Registers the callsign with the DPlus network. The answer lists every
/// active REF reflector with its current IP, which goes first in the book.
async fn dplus_login(s: &Session, callsign: &str) -> HostBook {
    let call = callsign.to_ascii_uppercase();
    info!("registering {call} with {} (DPlus)", dplus::AUTH_HOST);
    let r =
        tokio::task::spawn_blocking(move || dplus::authenticate(&call, Duration::from_secs(10)))
            .await;
    let mut book = HostBook::new();
    let mut rep = s.report.lock().unwrap();
    match r {
        Ok(Ok(entries)) => {
            for e in entries.iter().filter(|e| e.active && dplus::is_ipv4(&e.ip)) {
                if e.name.starts_with("REF") {
                    book.add(&e.name, &e.ip);
                }
            }
            let line = format!(
                "DPlus registration OK; it listed {} REF reflectors",
                book.len()
            );
            info!("{line}");
            rep.note(line);
        }
        Ok(Err(e)) => {
            let line = format!("DPlus registration with {} failed: {e}", dplus::AUTH_HOST);
            warn!("{line}");
            rep.error(line);
        }
        Err(e) => rep.error(format!("DPlus registration failed: {e}")),
    }
    book
}

/// Sends the DPlus connect to every target, logs in to those that echo it,
/// and reports `OKRW` (accepted), `BUSY` (refused) or "connected" for each
/// address that answered. Then disconnects from all of them.
async fn probe_dplus(
    s: &Session,
    targets: &[(String, SocketAddr)],
    callsign: &str,
) -> anyhow::Result<BTreeMap<SocketAddr, String>> {
    let sock = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    for _ in 0..2 {
        for (_, addr) in targets {
            s.capture
                .record("dplus-scan", Dir::Tx, *addr, &dplus::CONNECT);
            let _ = sock.send_to(&dplus::CONNECT, addr).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let mut answered: BTreeMap<SocketAddr, String> = BTreeMap::new();
    let mut buf = [0u8; 2048];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while let Ok(Ok((n, from))) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await
    {
        s.capture.record("dplus-scan", Dir::Rx, from, &buf[..n]);
        let Some((_, addr)) = targets.iter().find(|(_, a)| a.ip() == from.ip()) else {
            continue;
        };
        match dplus::classify(&buf[..n]) {
            dplus::Reply::Connected => {
                answered
                    .entry(*addr)
                    .or_insert_with(|| "connected, no login answer".into());
                let p = dplus::login_packet(callsign);
                s.capture.record("dplus-scan", Dir::Tx, from, &p);
                let _ = sock.send_to(&p, from).await;
            }
            dplus::Reply::Accepted => {
                answered.insert(*addr, "OKRW (login accepted)".into());
            }
            dplus::Reply::Refused(why) => {
                answered.insert(
                    *addr,
                    format!("{why} (login refused; callsign not registered for DPlus?)"),
                );
            }
            _ => {
                answered
                    .entry(*addr)
                    .or_insert_with(|| format!("{n} bytes: {}", hex::encode(&buf[..n.min(32)])));
            }
        }
    }
    for (_, addr) in targets {
        s.capture
            .record("dplus-scan", Dir::Tx, *addr, &dplus::DISCONNECT);
        let _ = sock.send_to(&dplus::DISCONNECT, addr).await;
    }
    Ok(answered)
}

/// Resolves each host to its IPv4 addresses, keeping the host it came from.
fn resolve_all(hosts: &[String], port: u16) -> Vec<(String, SocketAddr)> {
    let mut out: Vec<(String, SocketAddr)> = vec![];
    for h in hosts {
        match (h.as_str(), port).to_socket_addrs() {
            Ok(it) => {
                for a in it.filter(SocketAddr::is_ipv4) {
                    if !out.iter().any(|(_, b)| *b == a) {
                        out.push((h.clone(), a));
                    }
                }
            }
            Err(e) => warn!("cannot resolve {h}: {e}"),
        }
    }
    out
}

fn fetch(url: &'static str) -> anyhow::Result<String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build();
    Ok(agent
        .get(url)
        .set("User-Agent", "ic9700-diag")
        .call()?
        .into_string()?)
}

/// Builds one book from every source. A file named `reflectors-extra.txt`
/// next to where the tool runs comes first, so a known good address can be
/// added by hand. Then Pi-Star's DExtra list, the XLX directory, and the
/// ircDDBGateway list bundled with the tool.
async fn load_hosts(s: &Session, dplus: bool) -> HostBook {
    let mut book = HostBook::new();
    let mut sources = vec![];
    if let Ok(text) = std::fs::read_to_string("reflectors-extra.txt") {
        let n = book.add_text(&text);
        sources.push(format!("reflectors-extra.txt: {n} entries"));
    }
    let urls: &[&'static str] = if dplus {
        &[PISTAR_DPLUS_URL]
    } else {
        &[PISTAR_DEXTRA_URL, PISTAR_XLX_URL, XLX_API_URL]
    };
    for &url in urls {
        info!("downloading {url}");
        let line = match tokio::task::spawn_blocking(move || fetch(url)).await {
            Ok(Ok(text)) => format!("{url}: {} entries", book.add_text(&text)),
            Ok(Err(e)) => format!("{url}: download failed ({e})"),
            Err(e) => format!("{url}: download failed ({e})"),
        };
        info!("{line}");
        sources.push(line);
    }
    let n = book.add_text(if dplus { BUNDLED_DPLUS } else { BUNDLED_DEXTRA });
    sources.push(format!("bundled ircDDBGateway list (2019): {n} entries"));
    info!("reflector lists merged: {} names", book.len());
    let mut rep = s.report.lock().unwrap();
    for l in sources {
        rep.note(format!("host list {l}"));
    }
    book
}

/// Sends a link request to every target twice, collects what answers for
/// 5 s, then unlinks all of them. Returns a description of the first reply
/// from each address.
async fn probe(
    s: &Session,
    targets: &[(String, SocketAddr)],
    cfg: impl Fn(&str, SocketAddr) -> DExtraConfig,
    module: char,
) -> anyhow::Result<BTreeMap<SocketAddr, String>> {
    let sock = dextra::bind_client_socket().await?;
    for attempt in 0..2 {
        for (name, addr) in targets {
            let p = dextra::link_packet(&cfg(name, *addr), module);
            s.capture.record("dextra-scan", Dir::Tx, *addr, &p);
            let _ = sock.send_to(&p, addr).await;
        }
        debug!(
            "sent {} link requests (round {})",
            targets.len(),
            attempt + 1
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let mut answered: BTreeMap<SocketAddr, String> = BTreeMap::new();
    let mut buf = [0u8; 2048];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while let Ok(Ok((n, from))) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await
    {
        s.capture.record("dextra-scan", Dir::Rx, from, &buf[..n]);
        let Some((_, addr)) = targets.iter().find(|(_, a)| a.ip() == from.ip()) else {
            info!("reply from unexpected address {from}");
            continue;
        };
        let what = match dextra::classify(&buf[..n]) {
            dextra::Reply::Ack => "ACK (link accepted)".to_string(),
            dextra::Reply::Nak => "NAK (link refused)".to_string(),
            dextra::Reply::Keepalive => "keepalive".to_string(),
            dextra::Reply::Disconnected => "DISCONNECTED".to_string(),
            dextra::Reply::Dv(_) => "voice traffic".to_string(),
            dextra::Reply::Other => format!("{n} bytes: {}", hex::encode(&buf[..n.min(32)])),
        };
        answered.entry(*addr).or_insert(what);
    }
    for (name, addr) in targets {
        let unlink = dextra::link_packet(&cfg(name, *addr), ' ');
        s.capture.record("dextra-scan", Dir::Tx, *addr, &unlink);
        let _ = sock.send_to(&unlink, addr).await;
    }
    Ok(answered)
}

/// Sends a link request to every known address of each reflector, waits
/// for answers, then unlinks every one.
pub async fn scan(
    s: &Session,
    names: Vec<String>,
    module: char,
    callsign: String,
) -> anyhow::Result<()> {
    let names: Vec<String> = names
        .iter()
        .map(|n| n.trim().to_ascii_uppercase())
        .collect();
    let (ref_names, xrf_names): (Vec<String>, Vec<String>) =
        names.into_iter().partition(|n| n.starts_with("REF"));
    if !ref_names.is_empty() {
        let mut book = dplus_login(s, &callsign).await;
        book.merge(&load_hosts(s, true).await);
        let mut targets: Vec<(String, SocketAddr)> = vec![];
        let mut via: BTreeMap<SocketAddr, String> = BTreeMap::new();
        for name in &ref_names {
            for (host, addr) in resolve_all(&book.candidates(name), dplus::DPLUS_PORT) {
                via.insert(addr, host);
                targets.push((name.clone(), addr));
            }
        }
        let answered = probe_dplus(s, &targets, &callsign).await?;
        let mut r = s.report.lock().unwrap();
        for (name, addr) in &targets {
            let what = answered
                .get(addr)
                .map(String::as_str)
                .unwrap_or("no answer");
            let line = format!("{name} via {} ({addr}): {what}", via[addr]);
            info!("{line}");
            r.note(line);
        }
    }
    if xrf_names.is_empty() {
        return Ok(());
    }
    let book = load_hosts(s, false).await;
    let module = module.to_ascii_uppercase();
    let mut targets: Vec<(String, SocketAddr)> = vec![];
    let mut via: BTreeMap<SocketAddr, String> = BTreeMap::new();
    for name in xrf_names {
        let hosts = book.candidates(&name);
        if hosts.is_empty() {
            warn!("{name}: not in any reflector list");
            s.report
                .lock()
                .unwrap()
                .note(format!("{name}: not in any reflector list"));
            continue;
        }
        for (host, addr) in resolve_all(&hosts, dextra::DEXTRA_PORT) {
            via.insert(addr, host);
            targets.push((name.clone(), addr));
        }
    }
    info!("trying {} addresses", targets.len());
    let cfg = |name: &str, addr| DExtraConfig {
        callsign: callsign.to_ascii_uppercase(),
        local_module: 'B',
        reflector: name.to_string(),
        module,
        server: addr,
    };
    let answered = probe(s, &targets, cfg, module).await?;
    let mut r = s.report.lock().unwrap();
    for (name, addr) in &targets {
        let host = &via[addr];
        let line = match answered.get(addr) {
            Some(what) => format!("{name} via {host} ({addr}): answered, {what}"),
            None => format!("{name} via {host} ({addr}): no answer"),
        };
        info!("{line}");
        r.note(line);
    }
    if answered.is_empty() && !targets.is_empty() {
        r.error("no reflector answered: outbound UDP to port 30001, or the replies, are being blocked between this PC and the internet".to_string());
    }
    Ok(())
}

async fn event_loop(s: &Session, mut p: Parts) -> anyhow::Result<()> {
    let deadline =
        (p.seconds > 0).then(|| tokio::time::Instant::now() + Duration::from_secs(p.seconds));
    let mut poll = tokio::time::interval(POLL_PERIOD);
    let mut hint = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(30),
        Duration::from_secs(30),
    );
    let mut civ_addr = civ::IC9700_DEFAULT;
    let mut civ_ready = false;
    let mut ask_freq = true;
    // Reflector audio is re-paced to one frame every 20 ms for the radio.
    let mut playout = Playout::new();
    let mut pace = tokio::time::interval(Duration::from_millis(5));
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut closed = false;
    if p.seconds > 0 {
        info!("running for {} s (Ctrl+C to stop early)", p.seconds);
    } else {
        info!("running until Ctrl+C");
    }

    loop {
        let sleep = async {
            match deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = sleep => { info!("time is up"); break; }
            _ = tokio::signal::ctrl_c() => { info!("stopping"); break; }

            ev = async { p.radio.as_mut().unwrap().0.events.recv().await }, if p.radio.is_some() && !closed => {
                let Some(ev) = ev else { closed = true; continue };
                let (radio, args) = p.radio.as_ref().unwrap();
                match on_radio_event(s, ev, &mut civ_addr) {
                    RadioStep::CivReady if !civ_ready => {
                        civ_ready = true;
                        for body in [&civ::CMD_TRANSCEIVER_ID[..], &[civ::CMD_READ_FREQ], &[civ::CMD_READ_MODE], &civ::CMD_TX_STATUS] {
                            radio.send_civ(civ_addr, body).await;
                        }
                        if args.set_dv {
                            info!("switching the radio to DV");
                            radio.send_civ(civ_addr, &[civ::CMD_SET_MODE, civ::MODE_DV]).await;
                        }
                        for h in &args.civ {
                            match hex::decode(h.replace([' ', ':'], "")) {
                                Ok(body) if !body.is_empty() => {
                                    info!("sending CI-V {}", hex::encode_upper(&body));
                                    radio.send_civ(civ_addr, &body).await;
                                }
                                _ => warn!("--civ {h} is not hex"),
                            }
                        }
                    }
                    RadioStep::Stop => { closed = true; }
                    _ => {}
                }
            }

            _ = poll.tick(), if civ_ready && !closed => {
                let radio = &p.radio.as_ref().unwrap().0;
                if ask_freq {
                    let mut r = s.report.lock().unwrap();
                    let st = &r.radio_state;
                    // In Terminal Mode the radio has no operating frequency and
                    // answers the frequency read with FA. Stop asking.
                    if st.frequency_hz.is_none() && st.civ_rejected >= 3 {
                        ask_freq = false;
                        let line = "the radio rejects the frequency read (expected in Terminal Mode); no longer asking for it";
                        info!("{line}");
                        r.note(line.to_string());
                    }
                }
                if ask_freq {
                    radio.send_civ(civ_addr, &[civ::CMD_READ_FREQ]).await;
                }
                for body in [&[civ::CMD_READ_MODE][..], &civ::CMD_S_METER, &civ::CMD_TX_STATUS] {
                    radio.send_civ(civ_addr, body).await;
                }
            }

            _ = hint.tick(), if p.g3.is_some() => {
                let r = s.report.lock().unwrap();
                if r.terminal_packets_from_anyone == 0 {
                    if p.forward {
                        info!("the radio hasn't contacted the gateway yet. That's normal while only listening: the radio only contacts it when you key up. Reflector audio is still sent to the radio.");
                    } else {
                        warn!("nothing has reached the gateway ports yet. Check the radio is in Terminal Mode (FROM shows \"Terminal Mode (Int)\"), its gateway server is this PC's address, and key up with TO set to a /callsign route");
                    }
                }
            }

            ev = async { p.g3.as_mut().unwrap().1.recv().await }, if p.g3.is_some() => {
                if let Some(ev) = ev { on_g3_event(s, ev); }
            }

            ev = async { p.refl.as_mut().unwrap().events.recv().await }, if p.refl.is_some() => {
                let Some(ev) = ev else { p.refl = None; continue };
                let to_radio = p.forward && p.g3.is_some();
                on_reflector_event(s, ev, to_radio.then_some(&mut playout));
            }

            _ = pace.tick(), if p.forward && p.g3.is_some() => {
                let pkts = playout.poll(std::time::Instant::now());
                if !pkts.is_empty() {
                    let g = &p.g3.as_ref().unwrap().0;
                    for pkt in pkts {
                        if g.send_to_radio(&pkt).await && pkt.len() == 27 {
                            s.report.lock().unwrap().frames_forwarded_to_radio += 1;
                        }
                    }
                }
            }
        }
    }
    if p.forward {
        let st = playout.stats;
        let line = format!(
            "playout to the radio: {} frames played, {} lost frames filled with silence, {} arrived too late, {} skipped to catch up",
            st.played, st.filled, st.late, st.skipped
        );
        info!("{line}");
        s.report.lock().unwrap().note(line);
    }

    if let Some(r) = &p.refl {
        r.unlink().await;
    }
    if let Some((radio, _)) = &mut p.radio {
        radio.shutdown().await;
        // Give the logout packets a moment to go out.
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            while let Some(ev) = radio.events.recv().await {
                if matches!(ev, RadioEvent::Closed(_)) {
                    break;
                }
            }
        })
        .await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    Ok(())
}

enum RadioStep {
    CivReady,
    Stop,
    Continue,
}

fn on_radio_event(s: &Session, ev: RadioEvent, civ_addr: &mut u8) -> RadioStep {
    let mut r = s.report.lock().unwrap();
    match ev {
        RadioEvent::Reachable => {
            info!("radio answered on the control port");
            r.radio_reachable = Some(true);
        }
        RadioEvent::LoginOk { connection } => {
            info!("logged in (radio reports connection type {connection:?})");
            r.radio_login = Some(format!("ok, {connection}"));
        }
        RadioEvent::LoginFailed(why) => {
            warn!("login failed: {why}");
            r.radio_login = Some(format!("failed: {why}"));
            r.error(format!("radio login failed: {why}"));
            return RadioStep::Stop;
        }
        RadioEvent::Info(info) => {
            info!(
                "radio says it is {:?}, CI-V address {:02X}h, audio {:?}",
                info.name, info.civ_addr, info.audio
            );
            if info.civ_addr != 0 {
                *civ_addr = info.civ_addr;
            }
            r.radio_info = Some(info);
        }
        RadioEvent::Busy { computer, ip } => {
            warn!("the radio is in use by {computer} at {ip}");
            r.error(format!("radio busy: in use by {computer} at {ip}"));
        }
        RadioEvent::StreamPorts { civ, audio } => {
            info!("radio CI-V port {civ}, audio port {audio}");
            r.civ_flowing = Some(false);
        }
        RadioEvent::CivReady => {
            info!("CI-V stream open, sending commands");
            return RadioStep::CivReady;
        }
        RadioEvent::Civ(frame) => {
            if r.civ_flowing != Some(true) {
                info!("CI-V replies are coming back over the LAN");
                r.civ_flowing = Some(true);
            }
            r.radio_state.civ_replies += 1;
            debug!(
                "CI-V from {:02X}: {}",
                frame.from,
                hex::encode_upper(&frame.body)
            );
            let st = &mut r.radio_state;
            match civ::interpret(&frame.body) {
                Reply::FrequencyHz(f) => {
                    if st.frequency_hz != Some(f) {
                        info!("frequency {:.6} MHz", f as f64 / 1e6);
                    }
                    st.frequency_hz = Some(f);
                }
                Reply::Mode { mode, .. } => {
                    let name = format!("{} ({mode:02X}h)", civ::mode_name(mode));
                    if st.mode.as_deref() != Some(&name) {
                        info!("mode {name}");
                        if mode != civ::MODE_DV {
                            warn!("the radio is not in DV mode; D-STAR needs DV (use --set-dv)");
                        }
                    }
                    st.mode = Some(name);
                }
                Reply::TransceiverId(id) => {
                    info!("transceiver id {id:02X}h");
                    st.transceiver_id = Some(format!("{id:02X}"));
                }
                Reply::Transmitting(tx) => {
                    if st.transmitting != Some(tx) {
                        info!(
                            "{}",
                            if tx {
                                "radio is transmitting"
                            } else {
                                "radio is receiving"
                            }
                        );
                    }
                    st.transmitting = Some(tx);
                }
                Reply::SMeter(v) => st.s_meter = Some(v),
                Reply::Ng => {
                    st.civ_rejected += 1;
                    warn!("radio rejected a CI-V command (FA)");
                }
                Reply::Ok => debug!("CI-V OK"),
                Reply::Other(body) => info!("CI-V reply {}", hex::encode_upper(body)),
            }
        }
        RadioEvent::Stats {
            control,
            civ,
            audio,
            audio_datagrams,
        } => {
            debug!(?control, ?civ, ?audio, audio_datagrams, "radio link stats");
            r.radio_link_stats = serde_json::to_value(serde_json::json!({
                "control": control, "civ": civ, "audio": audio, "audio_datagrams": audio_datagrams
            }))
            .ok();
        }
        RadioEvent::Error(e) => {
            warn!("radio: {e}");
            r.error(format!("radio: {e}"));
        }
        RadioEvent::Closed(why) => {
            info!("radio session closed: {why}");
            return RadioStep::Stop;
        }
    }
    RadioStep::Continue
}

fn on_g3_event(s: &Session, ev: G3Event) {
    let mut r = s.report.lock().unwrap();
    r.terminal_packets_from_anyone += 1;
    match ev {
        G3Event::Presence {
            from,
            callsign,
            owner,
            terminal,
        } => {
            info!(
                "radio {from} registered: callsign {callsign}, owner {owner}, terminal {terminal}"
            );
            if r.terminal_presence.is_empty() {
                r.terminal_presence
                    .push(format!("{from} {callsign}/{owner}/{terminal}"));
            }
        }
        G3Event::ConfigRequest {
            from,
            requested,
            repeater_call,
            reply_ur,
            reply_rpt1,
            reply_rpt2,
        } => {
            info!(
                "radio {from} asked for a route to {requested} ({}); answered UR={reply_ur} RPT1={reply_rpt1} RPT2={reply_rpt2}",
                if repeater_call { "repeater call" } else { "callsign route" }
            );
            r.terminal_config_requests
                .push(format!("{requested} repeater_call={repeater_call}"));
        }
        G3Event::Stream(ev) => stream_event(&mut r, "radio", ev),
        G3Event::Voice(_) | G3Event::Header { .. } => {}
        G3Event::Unknown {
            port,
            from,
            len,
            hex,
        } => {
            r.terminal_unknown_packets += 1;
            info!("unrecognised {len}-byte packet on UDP {port} from {from}: {hex}");
        }
        G3Event::Ignored { port, from } => {
            info!("ignored a packet on UDP {port} from {from} (not the radio's address)");
        }
    }
}

fn on_reflector_event(s: &Session, ev: DExtraEvent, playout: Option<&mut Playout>) {
    match ev {
        DExtraEvent::Linked => {
            info!("linked to the reflector");
            s.report.lock().unwrap().reflector_linked = Some(true);
        }
        DExtraEvent::Refused => {
            warn!("the reflector refused the link (NAK)");
            s.report.lock().unwrap().error("reflector refused the link");
        }
        DExtraEvent::Lost(why) => {
            warn!("reflector link lost: {why}");
            s.report.lock().unwrap().error(format!("reflector: {why}"));
        }
        DExtraEvent::Stream(ev) => stream_event(&mut s.report.lock().unwrap(), "reflector", ev),
        DExtraEvent::Header { stream_id, raw } => {
            if let (Some(pl), Some(Dsvt::Header { header, .. })) = (playout, Dsvt::parse(&raw)) {
                pl.header(stream_id, &header, std::time::Instant::now());
            }
        }
        DExtraEvent::Voice(v) => {
            if let Some(pl) = playout {
                pl.voice(v, std::time::Instant::now());
            }
        }
        DExtraEvent::Unknown { len, hex } => {
            debug!("unrecognised {len}-byte reflector packet: {hex}")
        }
    }
}

fn stream_event(r: &mut crate::report::Report, source: &str, ev: StreamEvent) {
    match ev {
        StreamEvent::Start {
            stream_id,
            header,
            crc_ok,
        } => match header {
            Some(h) => info!(
                "{source} stream {stream_id:04X} started: {h}{}",
                if crc_ok { "" } else { " (header CRC wrong)" }
            ),
            None => info!("{source} stream {stream_id:04X} started without a header (joined late)"),
        },
        StreamEvent::Text { .. } => {}
        StreamEvent::End {
            stream_id,
            header,
            text,
            summary,
            timed_out,
        } => {
            info!(
                "{source} stream {stream_id:04X} ended{}: {} frames, {} lost ({:.1}%), jitter {:.1} ms, max gap {:.0} ms{}",
                if timed_out { " (timed out, no end frame)" } else { "" },
                summary.frames_received,
                summary.frames_lost,
                summary.loss_percent,
                summary.jitter_ms,
                summary.max_gap_ms,
                text.as_ref().map(|t| format!(", message \"{t}\"")).unwrap_or_default()
            );
            r.streams.push(StreamRecord {
                source: source.into(),
                stream_id,
                my: header
                    .as_ref()
                    .map(|h| format!("{}", h.my).trim_end().to_string()),
                ur: header.as_ref().map(|h| h.ur.to_string()),
                rpt1: header.as_ref().map(|h| h.rpt1.to_string()),
                rpt2: header.as_ref().map(|h| h.rpt2.to_string()),
                had_header: header.is_some(),
                text,
                timed_out,
                health: summary,
            });
        }
    }
}

pub fn analyze(s: &Session, path: &Path) -> anyhow::Result<()> {
    let recs = read_capture(path).with_context(|| format!("reading {}", path.display()))?;
    info!("{} packets in {}", recs.len(), path.display());
    let base = Instant::now();
    let mut trackers: BTreeMap<String, StreamTracker> = BTreeMap::new();
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut r = s.report.lock().unwrap();
    let mut last = base;
    for rec in &recs {
        *counts
            .entry(format!("{} {:?}", rec.link, rec.dir))
            .or_default() += 1;
        let at = base + Duration::from_millis(rec.t_ms);
        last = at;
        let source = match (rec.link.as_str(), rec.dir) {
            ("g3-dv", Dir::Rx) => "radio",
            ("dextra", Dir::Rx) | ("dplus", Dir::Rx) => "reflector",
            _ => continue,
        };
        let bytes = rec.bytes();
        // DPlus puts a two-byte length prefix before each DSVT packet.
        let dsvt = if rec.link == "dplus" && bytes.len() > 2 {
            &bytes[2..]
        } else {
            &bytes[..]
        };
        let Some(pkt) = Dsvt::parse(dsvt) else {
            continue;
        };
        let tr = trackers.entry(source.into()).or_default();
        for ev in tr.on_packet(&pkt, at) {
            stream_event(&mut r, source, ev);
        }
    }
    for (source, tr) in trackers.iter_mut() {
        for ev in tr.tick(last + Duration::from_secs(10)) {
            stream_event(&mut r, source, ev);
        }
    }
    for (k, v) in counts {
        r.note(format!("{k}: {v} packets"));
    }
    Ok(())
}
