//! Opens a reflector link: picks the protocol from the name, registers
//! with the DPlus network for REF reflectors, tries every known address
//! and links to the first that accepts.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use tracing::{info, warn};

use crate::capture::{Capture, Dir};
use crate::dextra::{self, DExtraConfig, DExtraHandle};
use crate::directory::{link_name, Protocol};
use crate::dplus::{self, DPlusConfig};
use crate::hosts::HostBook;

#[derive(Debug, Clone)]
pub struct LinkRequest {
    /// REF030, XRF757, XLX307 ...
    pub name: String,
    pub module: char,
    /// Your callsign (registered for DPlus when linking REF).
    pub callsign: String,
    /// The module you appear as on DExtra reflectors.
    pub local_module: char,
    /// Hosts to try, best first.
    pub hosts: Vec<String>,
}

pub struct Linked {
    pub handle: DExtraHandle,
    pub protocol: Protocol,
    pub server: SocketAddr,
    pub host: String,
    /// What happened along the way, for the log and the debug page.
    pub notes: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("{0} is not a REF, XRF or XLX reflector")]
    UnknownKind(String),
    #[error("no address is known for {0}")]
    NoAddress(String),
    #[error("none of the addresses for {0} could be looked up")]
    Unresolvable(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Registers with the DPlus network. Returns the active REF reflectors it
/// lists, which are the most up-to-date REF addresses there are.
pub async fn dplus_register(callsign: &str) -> Result<HostBook, String> {
    let call = callsign.to_ascii_uppercase();
    let r =
        tokio::task::spawn_blocking(move || dplus::authenticate(&call, Duration::from_secs(10)))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    let mut book = HostBook::new();
    for e in r.iter().filter(|e| e.active && dplus::is_ipv4(&e.ip)) {
        if e.name.starts_with("REF") {
            book.add(&e.name, &e.ip);
        }
    }
    Ok(book)
}

pub fn resolve_all(hosts: &[String], port: u16) -> Vec<(String, SocketAddr)> {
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

/// Sends a link request (DExtra) or connect + login (DPlus) to every
/// address, collects answers for up to 4 s, then unlinks from all of them.
/// Returns what each address answered: "ACK", "NAK", "OKRW", "BUSY", or
/// another short description.
pub async fn probe(
    protocol: Protocol,
    name: &str,
    module: char,
    callsign: &str,
    local_module: char,
    targets: &[SocketAddr],
    capture: &Capture,
) -> std::io::Result<BTreeMap<SocketAddr, String>> {
    let sock = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    let cfg = |addr| DExtraConfig {
        callsign: callsign.to_ascii_uppercase(),
        local_module,
        reflector: name.to_string(),
        module,
        server: addr,
    };
    let first = |addr: SocketAddr| match protocol {
        Protocol::DExtra => dextra::link_packet(&cfg(addr), module),
        Protocol::DPlus => dplus::CONNECT.to_vec(),
    };
    for _ in 0..2 {
        for a in targets {
            let p = first(*a);
            capture.record("probe", Dir::Tx, *a, &p);
            let _ = sock.send_to(&p, a).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let mut answered: BTreeMap<SocketAddr, String> = BTreeMap::new();
    let mut buf = [0u8; 2048];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while let Ok(Ok((n, from))) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await
    {
        let d = &buf[..n];
        capture.record("probe", Dir::Rx, from, d);
        let Some(addr) = targets.iter().find(|a| a.ip() == from.ip()).copied() else {
            continue;
        };
        match protocol {
            Protocol::DExtra => {
                let what = match dextra::classify(d) {
                    dextra::Reply::Ack => "ACK",
                    dextra::Reply::Nak => "NAK",
                    _ => "answered",
                };
                answered.entry(addr).or_insert_with(|| what.into());
            }
            Protocol::DPlus => match dplus::classify(d) {
                dplus::Reply::Connected => {
                    answered.entry(addr).or_insert_with(|| "answered".into());
                    let p = dplus::login_packet(callsign);
                    capture.record("probe", Dir::Tx, from, &p);
                    let _ = sock.send_to(&p, from).await;
                }
                dplus::Reply::Accepted => {
                    answered.insert(addr, "OKRW".into());
                }
                dplus::Reply::Refused(why) => {
                    answered.insert(addr, why);
                }
                _ => {
                    answered.entry(addr).or_insert_with(|| "answered".into());
                }
            },
        }
        let done = targets
            .iter()
            .all(|a| answered.get(a).is_some_and(|w| w != "answered"));
        if done {
            break;
        }
    }
    for a in targets {
        let p = match protocol {
            Protocol::DExtra => dextra::link_packet(&cfg(*a), ' '),
            Protocol::DPlus => dplus::DISCONNECT.to_vec(),
        };
        capture.record("probe", Dir::Tx, *a, &p);
        let _ = sock.send_to(&p, a).await;
    }
    Ok(answered)
}

/// Opens the link. For DPlus, `hosts` is tried after the addresses the
/// DPlus registration returns.
pub async fn open(req: LinkRequest, capture: Capture) -> Result<Linked, LinkError> {
    let protocol =
        Protocol::for_name(&req.name).ok_or_else(|| LinkError::UnknownKind(req.name.clone()))?;
    let name = match protocol {
        Protocol::DExtra => link_name(&req.name),
        Protocol::DPlus => req.name.to_ascii_uppercase(),
    };
    let module = req.module.to_ascii_uppercase();
    let mut notes = vec![];
    let mut hosts = req.hosts.clone();
    if protocol == Protocol::DPlus {
        match dplus_register(&req.callsign).await {
            Ok(book) => {
                notes.push(format!(
                    "registered {} with the DPlus network ({} REF reflectors listed)",
                    req.callsign.to_ascii_uppercase(),
                    book.len()
                ));
                let mut first: Vec<String> = book.get(&name).to_vec();
                first.extend(hosts.into_iter().filter(|h| !book.get(&name).contains(h)));
                hosts = first;
            }
            Err(e) => notes.push(format!("DPlus registration failed: {e}")),
        }
    }
    if hosts.is_empty() {
        return Err(LinkError::NoAddress(name));
    }
    let port = match protocol {
        Protocol::DPlus => dplus::DPLUS_PORT,
        Protocol::DExtra => dextra::DEXTRA_PORT,
    };
    let host_list = hosts.clone();
    let addrs = tokio::task::spawn_blocking(move || resolve_all(&host_list, port))
        .await
        .unwrap_or_default();
    if addrs.is_empty() {
        return Err(LinkError::Unresolvable(name));
    }
    let (host, server) = if addrs.len() == 1 {
        addrs[0].clone()
    } else {
        let targets: Vec<SocketAddr> = addrs.iter().map(|(_, a)| *a).collect();
        let answers = probe(
            protocol,
            &name,
            module,
            &req.callsign,
            req.local_module,
            &targets,
            &capture,
        )
        .await?;
        for (h, a) in &addrs {
            notes.push(format!(
                "{name} via {h} ({a}): {}",
                answers.get(a).map(String::as_str).unwrap_or("no answer")
            ));
        }
        addrs
            .iter()
            .find(|(_, a)| answers.get(a).is_some_and(|w| w == "ACK" || w == "OKRW"))
            .or_else(|| addrs.iter().find(|(_, a)| answers.contains_key(a)))
            .unwrap_or(&addrs[0])
            .clone()
    };
    info!(%server, %host, "linking {name} {module}");
    let handle = match protocol {
        Protocol::DExtra => {
            dextra::link(
                DExtraConfig {
                    callsign: req.callsign.to_ascii_uppercase(),
                    local_module: req.local_module.to_ascii_uppercase(),
                    reflector: name.clone(),
                    module,
                    server,
                },
                capture,
            )
            .await?
        }
        Protocol::DPlus => {
            dplus::link(
                DPlusConfig {
                    callsign: req.callsign.to_ascii_uppercase(),
                    reflector: name.clone(),
                    module,
                    server,
                },
                capture,
            )
            .await?
        }
    };
    Ok(Linked {
        handle,
        protocol,
        server,
        host,
        notes,
    })
}
