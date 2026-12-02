//! What a run found, written to summary.json and printed as a checklist.

use std::time::{SystemTime, UNIX_EPOCH};

use dstar_engine::health::StreamHealthSummary;
use dstar_engine::icom::RadioInfo;
use serde::Serialize;

#[derive(Debug, Default, Serialize)]
pub struct RadioState {
    pub transceiver_id: Option<String>,
    pub frequency_hz: Option<u64>,
    pub mode: Option<String>,
    pub transmitting: Option<bool>,
    pub s_meter: Option<u32>,
    pub civ_replies: u64,
    pub civ_rejected: u64,
    pub firmware: String,
}

#[derive(Debug, Serialize)]
pub struct StreamRecord {
    pub source: String,
    pub stream_id: u16,
    pub my: Option<String>,
    pub ur: Option<String>,
    pub rpt1: Option<String>,
    pub rpt2: Option<String>,
    pub had_header: bool,
    pub text: Option<String>,
    pub timed_out: bool,
    pub health: StreamHealthSummary,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub app_version: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub args: Vec<String>,
    pub started_unix: u64,
    pub ended_unix: u64,

    pub radio_reachable: Option<bool>,
    pub radio_login: Option<String>,
    pub radio_info: Option<RadioInfo>,
    pub civ_flowing: Option<bool>,
    pub radio_state: RadioState,
    pub radio_link_stats: Option<serde_json::Value>,

    pub terminal_listening: Option<bool>,
    pub terminal_presence: Vec<String>,
    pub terminal_config_requests: Vec<String>,
    pub terminal_unknown_packets: u64,
    pub terminal_packets_from_anyone: u64,

    pub reflector: Option<String>,
    pub reflector_linked: Option<bool>,
    pub frames_forwarded_to_radio: u64,

    pub streams: Vec<StreamRecord>,
    pub notes: Vec<String>,
    pub errors: Vec<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Report {
    pub fn new(mut args: Vec<String>) -> Self {
        // Never write the password into the summary.
        let mut hide_next = false;
        for a in args.iter_mut() {
            if hide_next {
                *a = "********".into();
                hide_next = false;
            } else if a == "--password" {
                hide_next = true;
            } else if a.starts_with("--password=") {
                *a = "--password=********".into();
            }
        }
        Report {
            app_version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            args,
            started_unix: now(),
            ended_unix: 0,
            radio_reachable: None,
            radio_login: None,
            radio_info: None,
            civ_flowing: None,
            radio_state: RadioState {
                firmware:
                    "not readable over CI-V; check MENU > SET > Others > Information > Version"
                        .into(),
                ..Default::default()
            },
            radio_link_stats: None,
            terminal_listening: None,
            terminal_presence: vec![],
            terminal_config_requests: vec![],
            terminal_unknown_packets: 0,
            terminal_packets_from_anyone: 0,
            reflector: None,
            reflector_linked: None,
            frames_forwarded_to_radio: 0,
            streams: vec![],
            notes: vec![],
            errors: vec![],
        }
    }

    pub fn error(&mut self, e: impl Into<String>) {
        self.errors.push(e.into());
    }

    pub fn note(&mut self, n: impl Into<String>) {
        self.notes.push(n.into());
    }

    pub fn finalize(&mut self) {
        self.ended_unix = now();
    }

    pub fn print_verdict(&self) {
        let mark = |v: Option<bool>| match v {
            Some(true) => "PASS",
            Some(false) => "FAIL",
            None => "  - ",
        };
        let radio_streams = self.streams.iter().filter(|s| s.source == "radio").count();
        let refl_streams = self
            .streams
            .iter()
            .filter(|s| s.source == "reflector")
            .count();
        println!("\n==== ic9700-diag summary ====");
        println!("[{}] Radio answers on the LAN", mark(self.radio_reachable));
        println!(
            "[{}] Network login{}",
            mark(self.radio_login.as_ref().map(|l| l.starts_with("ok"))),
            self.radio_login
                .as_ref()
                .map(|l| format!(" ({l})"))
                .unwrap_or_default()
        );
        if let Some(info) = &self.radio_info {
            println!(
                "       Radio: {} (CI-V address {:02X}h)",
                info.name, info.civ_addr
            );
        }
        println!("[{}] CI-V over LAN", mark(self.civ_flowing));
        let st = &self.radio_state;
        if let Some(f) = st.frequency_hz {
            println!(
                "       {:.6} MHz, mode {}",
                f as f64 / 1e6,
                st.mode.clone().unwrap_or_else(|| "?".into())
            );
        }
        println!(
            "[{}] Terminal Mode gateway ports open",
            mark(self.terminal_listening)
        );
        if self.terminal_listening == Some(true) {
            println!(
                "[{}] Radio registered with the gateway (presence)",
                mark(Some(!self.terminal_presence.is_empty()))
            );
            println!(
                "[{}] Radio asked for a route when keyed (config)",
                mark(Some(!self.terminal_config_requests.is_empty()))
            );
            println!(
                "[{}] Voice received from the radio ({radio_streams} transmissions)",
                mark(Some(radio_streams > 0))
            );
        }
        if let Some(r) = &self.reflector {
            println!("[{}] Linked to {r}", mark(self.reflector_linked));
            if self.reflector_linked == Some(true) {
                println!("       Heard {refl_streams} transmissions from the reflector");
            }
        }
        for s in &self.streams {
            let h = &s.health;
            println!(
                "  {:9} {:8} {:>5} frames, {:>3} lost ({:.1}%), jitter {:.1} ms, max gap {:.0} ms{}",
                s.source,
                s.my.clone().unwrap_or_else(|| "?".into()),
                h.frames_received,
                h.frames_lost,
                h.loss_percent,
                h.jitter_ms,
                h.max_gap_ms,
                if s.timed_out { ", timed out" } else { "" }
            );
        }
        for e in &self.errors {
            println!("ERROR: {e}");
        }
        for n in &self.notes {
            println!("note: {n}");
        }
    }
}
