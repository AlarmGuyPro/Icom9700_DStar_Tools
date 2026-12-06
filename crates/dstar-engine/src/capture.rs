//! Packet capture to JSON Lines, so a session on the radio can be replayed
//! and analysed later without the radio.
//!
//! Each line is one datagram:
//! `{"t_ms":1234,"unix_ms":...,"link":"g3-dv","dir":"rx","peer":"192.168.1.50:40000","hex":"44535654..."}`

use std::fs::File;
use std::io::{BufWriter, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    Rx,
    Tx,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub t_ms: u64,
    pub unix_ms: u64,
    pub link: String,
    pub dir: Dir,
    pub peer: String,
    pub hex: String,
}

impl Record {
    pub fn bytes(&self) -> Vec<u8> {
        hex::decode(&self.hex).unwrap_or_default()
    }
}

/// A cheap, cloneable handle. A disabled capture drops everything.
#[derive(Clone, Default)]
pub struct Capture {
    inner: Option<Arc<Mutex<Inner>>>,
}

struct Inner {
    out: BufWriter<File>,
    start: Instant,
    /// For a rotating capture: the file, bytes written to the current one,
    /// the size at which to switch, and which of the two files is current.
    /// Writing alternates between `<file>` and `<file>.1`, truncating the
    /// one it switches to, so the two together hold the latest traffic.
    rotate: Option<(std::path::PathBuf, u64, u64, bool)>,
}

impl Capture {
    pub fn disabled() -> Self {
        Self { inner: None }
    }

    pub fn to_file(path: &Path) -> std::io::Result<Self> {
        let f = File::create(path)?;
        Ok(Self {
            inner: Some(Arc::new(Mutex::new(Inner {
                out: BufWriter::new(f),
                start: Instant::now(),
                rotate: None,
            }))),
        })
    }

    /// A capture that never uses much more than `max_bytes` on disk: it
    /// writes to `path` and, at half that size, moves it to `path.1`.
    pub fn rotating(path: &Path, max_bytes: u64) -> std::io::Result<Self> {
        let f = File::create(path)?;
        Ok(Self {
            inner: Some(Arc::new(Mutex::new(Inner {
                out: BufWriter::new(f),
                start: Instant::now(),
                rotate: Some((path.to_path_buf(), 0, (max_bytes / 2).max(1024), false)),
            }))),
        })
    }

    pub fn record(&self, link: &str, dir: Dir, peer: SocketAddr, data: &[u8]) {
        let Some(inner) = &self.inner else { return };
        let Ok(mut g) = inner.lock() else { return };
        let rec = Record {
            t_ms: g.start.elapsed().as_millis() as u64,
            unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            link: link.to_string(),
            dir,
            peer: peer.to_string(),
            hex: hex::encode(data),
        };
        if let Ok(line) = serde_json::to_string(&rec) {
            let _ = writeln!(g.out, "{line}");
            let len = line.len() as u64 + 1;
            let mut swap = None;
            if let Some((path, written, limit, second)) = &mut g.rotate {
                *written += len;
                if *written >= *limit {
                    *written = 0;
                    *second = !*second;
                    swap = Some(if *second {
                        path.with_extension("jsonl.1")
                    } else {
                        path.clone()
                    });
                }
            }
            if let Some(next) = swap {
                let _ = g.out.flush();
                if let Ok(f) = File::create(&next) {
                    g.out = BufWriter::new(f);
                }
            }
        }
    }

    pub fn flush(&self) {
        if let Some(inner) = &self.inner {
            if let Ok(mut g) = inner.lock() {
                let _ = g.out.flush();
            }
        }
    }
}

/// Reads a capture file back.
pub fn read_capture(path: &Path) -> std::io::Result<Vec<Record>> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}
