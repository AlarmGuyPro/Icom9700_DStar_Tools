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

fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let cutoff = SystemTime::now() - Duration::from_secs(KEEP_DAYS * 86_400);
    for e in entries.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < cutoff);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn init(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    prune(dir);
    let file = tracing_appender::rolling::daily(dir, "ic9700-dstar.log");
    let filter = || {
        EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("info,dstar_engine=debug"))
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
                .with_filter(EnvFilter::new("info")),
        )
        .try_init();
}

use tracing_subscriber::Layer as _;
