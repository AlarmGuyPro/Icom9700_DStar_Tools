//! Per-run log folder: diag.log, capture.jsonl, summary.json. Keeps the
//! newest runs and deletes older ones so logs never pile up.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use dstar_engine::capture::Capture;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

use crate::report::Report;

const KEEP_RUNS: usize = 20;

pub struct Session {
    pub dir: PathBuf,
    pub capture: Capture,
    pub report: Arc<Mutex<Report>>,
    _guard: WorkerGuard,
}

impl Session {
    pub fn start(root: &Path, verbose: bool) -> anyhow::Result<Session> {
        std::fs::create_dir_all(root)?;
        prune(root, KEEP_RUNS - 1);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let dir = root.join(format!("run-{stamp}"));
        std::fs::create_dir_all(&dir)?;

        let file = tracing_appender::rolling::never(&dir, "diag.log");
        let (writer, guard) = tracing_appender::non_blocking(file);
        let console_level = if verbose { "debug" } else { "info" };
        tracing_subscriber::registry()
            .with(
                fmt::layer()
                    .with_target(false)
                    .with_filter(EnvFilter::new(format!(
                        "{console_level},ureq=warn,rustls=warn"
                    ))),
            )
            .with(
                fmt::layer()
                    .with_ansi(false)
                    .with_writer(writer)
                    .with_filter(EnvFilter::new("debug,ureq=warn,rustls=warn")),
            )
            .init();

        let capture = Capture::to_file(&dir.join("capture.jsonl"))?;
        let report = Arc::new(Mutex::new(Report::new(std::env::args().collect())));
        tracing::info!(
            "ic9700-diag {} on {} {}, writing to {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            dir.display()
        );
        Ok(Session {
            dir,
            capture,
            report,
            _guard: guard,
        })
    }

    pub fn finish(&self, result: &anyhow::Result<()>) {
        self.capture.flush();
        let mut r = self.report.lock().unwrap();
        if let Err(e) = result {
            r.error(format!("{e:#}"));
        }
        r.finalize();
        let path = self.dir.join("summary.json");
        if let Ok(json) = serde_json::to_string_pretty(&*r) {
            let _ = std::fs::write(&path, json);
        }
        r.print_verdict();
        println!("\nLogs for this run are in {}", self.dir.display());
        println!("Zip that folder and send it back for analysis.");
    }
}

/// Deletes the oldest `run-*` folders so at most `keep` remain.
fn prune(root: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut runs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("run-"))
        })
        .collect();
    runs.sort();
    while runs.len() > keep {
        let old = runs.remove(0);
        let _ = std::fs::remove_dir_all(old);
    }
}
