//! Logging: a daily log file in the app's log folder (files older than
//! `KEEP_DAYS` are deleted at start-up), plus the most recent lines in
//! memory for the Debug page.

use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

const KEEP_DAYS: u64 = 14;
/// Everything in the log folder (logs and packet captures) is kept under
/// this total; the oldest files go first.
pub const MAX_TOTAL_BYTES: u64 = 200 * 1024 * 1024;
const RECENT_LINES: usize = 500;

static RECENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

pub fn recent() -> Vec<String> {
    RECENT.lock().unwrap().iter().cloned().collect()
}

#[derive(Clone, Copy)]
struct Recent;

struct RecentWriter(Vec<u8>);

impl Write for RecentWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for RecentWriter {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.0);
        let mut r = RECENT.lock().unwrap();
        for line in text.lines().filter(|l| !l.is_empty()) {
            r.push_back(line.to_string());
        }
        while r.len() > RECENT_LINES {
            r.pop_front();
        }
    }
}

impl<'a> MakeWriter<'a> for Recent {
    type Writer = RecentWriter;
    fn make_writer(&'a self) -> Self::Writer {
        RecentWriter(Vec::new())
    }
}

/// Deletes files older than `KEEP_DAYS`, then the oldest files until the
/// folder is under `MAX_TOTAL_BYTES`. `keep` names files never deleted
/// (ones open for writing right now).
pub fn prune(dir: &Path, keep: &[&str]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let cutoff = SystemTime::now() - Duration::from_secs(KEEP_DAYS * 86_400);
    let mut files: Vec<(SystemTime, u64, std::path::PathBuf)> = Vec::new();
    for e in entries.flatten() {
        let Ok(m) = e.metadata() else { continue };
        if !m.is_file() {
            continue;
        }
        let t = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let name = e.file_name().to_string_lossy().to_string();
        if keep.iter().any(|k| name.starts_with(k)) && t >= cutoff {
            continue;
        }
        if t < cutoff {
            let _ = std::fs::remove_file(e.path());
        } else {
            files.push((t, m.len(), e.path()));
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= MAX_TOTAL_BYTES {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

pub fn init(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    prune(dir, &["packets"]);
    let file = tracing_appender::rolling::daily(dir, "ic9700-dstar.log");
    // ureq's own messages can include request addresses, and the QRZ
    // sign-in carries the password in its address, so they stay out of
    // the log whatever RUST_LOG says.
    let filter = || {
        EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("info,dstar_engine=debug"))
            .add_directive("ureq=off".parse().expect("valid directive"))
    };
    let _ = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(file)
                .with_filter(filter()),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_writer(Recent)
                .with_filter(EnvFilter::new("info,ureq=off")),
        )
        .try_init();
}

use tracing_subscriber::Layer as _;
