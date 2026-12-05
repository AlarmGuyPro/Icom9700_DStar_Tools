//! Replays the reflector traffic from a packet recording (packets.jsonl in
//! the log folder) through the playout, with the original timing, and
//! prints what the radio would have got. For checking playout changes
//! against real traffic:
//!
//!     cargo run --example replay_playout -- packets.jsonl.1 packets.jsonl

use std::collections::HashSet;
use std::time::{Duration, Instant};

use dstar_engine::dplus::{classify, Reply};
use dstar_engine::dstar::Dsvt;
use dstar_engine::playout::Playout;

fn main() {
    let mut pkts: Vec<(u64, Vec<u8>)> = vec![];
    for f in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&f).expect("read");
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if v["link"] != "dplus" || v["dir"] != "rx" {
                continue;
            }
            let (Some(t), Some(h)) = (v["t_ms"].as_u64(), v["hex"].as_str()) else {
                continue;
            };
            if let Ok(b) = hex::decode(h) {
                pkts.push((t, b));
            }
        }
    }
    pkts.sort_by_key(|p| p.0);
    let Some(&(t_first, _)) = pkts.first() else {
        println!("no DPlus packets");
        return;
    };
    let t0 = Instant::now();
    let at = |t: u64| t0 + Duration::from_millis(t - t_first);
    let mut p = Playout::new();
    let mut wanted = HashSet::new();
    let (mut headers_out, mut voice_out, mut streams) = (0, 0, HashSet::new());
    let mut clock = t0;
    let mut out_streams: Vec<u16> = vec![];
    for (t, b) in &pkts {
        let now = at(*t);
        while clock + Duration::from_millis(5) <= now {
            clock += Duration::from_millis(5);
            for o in p.poll(clock) {
                match Dsvt::parse(&o) {
                    Some(Dsvt::Header { stream_id, .. }) => {
                        headers_out += 1;
                        if out_streams.last() != Some(&stream_id) {
                            out_streams.push(stream_id);
                        }
                    }
                    Some(Dsvt::Voice { .. }) => voice_out += 1,
                    None => {}
                }
            }
        }
        if let Reply::Dv(pkt, _) = classify(b) {
            let id = pkt.stream_id();
            match pkt {
                Dsvt::Header { header, .. } => {
                    wanted.insert(id);
                    streams.insert(id);
                    p.header(id, &header, now);
                }
                Dsvt::Voice { voice, .. } if wanted.contains(&id) => {
                    if voice.last {
                        wanted.remove(&id);
                    }
                    p.voice(voice, now);
                }
                _ => {}
            }
        }
    }
    let s = p.stats;
    let mins = (pkts.last().unwrap().0 - t_first) as f64 / 60000.0;
    println!(
        "{:.1} minutes, {} reflector streams, {} streams played",
        mins,
        streams.len(),
        out_streams.len()
    );
    println!("headers to radio {headers_out}, voice frames {voice_out}");
    println!(
        "played {} filled {} ({:.2}%) late {} skipped {} waited {}",
        s.played,
        s.filled,
        100.0 * s.filled as f64 / s.played.max(1) as f64,
        s.late,
        s.skipped,
        s.waited
    );
}
