//! Protocol engine for running an Icom IC-9700 in D-STAR Terminal Mode
//! over Ethernet only.
//!
//! The engine is split by the network peers it talks to:
//!
//! * [`icom`]: the radio's network control server (the protocol RS-BA1 and
//!   wfview use) carrying CI-V commands over UDP.
//! * [`g3`]: the Terminal Mode "gateway server" side. With Internal Gateway
//!   enabled, the radio registers with this endpoint and streams D-STAR
//!   voice to it.
//! * [`dextra`]: a client for DExtra (XRF and XLX) reflectors.
//!
//! [`dstar`] holds the shared over-the-air structures (header, voice frames,
//! slow data), and [`health`] measures stream quality (lost frames, jitter).
//!
//! Protocol details follow the GPL projects xlxd (LX3JL, YO2LOJ),
//! ircDDBGateway (G4KLX) and wfview (M0VSE and contributors).

pub mod callsign;
pub mod capture;
pub mod dextra;
pub mod directory;
pub mod dplus;
pub mod dstar;
pub mod g3;
pub mod geo;
pub mod guide;
pub mod health;
pub mod hosts;
pub mod icom;
pub mod linker;
pub mod lookup;
pub mod net;
pub mod playout;
pub mod replay;
pub mod service;
pub mod streams;

pub use callsign::Callsign;

/// Upper-case hex with spaces between bytes, for logs.
pub fn hexfmt(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
