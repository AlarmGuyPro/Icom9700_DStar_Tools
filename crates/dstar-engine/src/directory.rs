//! The reflector directory: every REF, XRF and XLX reflector the app knows,
//! with every address seen for each, merged from several lists and cached
//! on disk so the app works offline and starts fast.
//!
//! Sources, best first:
//!
//! * `reflectors-extra.txt` in the cache folder, edited by hand;
//! * for REF: the list the DPlus network returns at registration (added
//!   when linking, see [`crate::linker`]) and Pi-Star's DPlus list;
//! * for XRF/XLX: Pi-Star's DExtra list, Pi-Star's XLX list and the XLX
//!   directory;
//! * ircDDBGateway's lists, built in, as a last resort.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::guide::Guide;
use crate::hosts::{
    HostBook, BUNDLED_DEXTRA, BUNDLED_DPLUS, PISTAR_DEXTRA_URL, PISTAR_DPLUS_URL, PISTAR_XLX_URL,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// REF reflectors.
    DPlus,
    /// XRF and XLX reflectors.
    DExtra,
}

impl Protocol {
    pub fn for_name(name: &str) -> Option<Protocol> {
        let n = name.to_ascii_uppercase();
        if n.starts_with("REF") {
            Some(Protocol::DPlus)
        } else if n.starts_with("XRF") || n.starts_with("XLX") {
            Some(Protocol::DExtra)
        } else {
            None
        }
    }
}

/// One downloadable list.
#[derive(Debug, Clone, Copy)]
pub struct Source {
    pub id: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub protocol: Protocol,
}

pub const SOURCES: &[Source] = &[
    Source {
        id: "pistar-dplus",
        label: "Pi-Star DPlus list",
        url: PISTAR_DPLUS_URL,
        protocol: Protocol::DPlus,
    },
    Source {
        id: "pistar-dextra",
        label: "Pi-Star DExtra list",
        url: PISTAR_DEXTRA_URL,
        protocol: Protocol::DExtra,
    },
    Source {
        id: "pistar-xlx",
        label: "Pi-Star XLX list",
        url: PISTAR_XLX_URL,
        protocol: Protocol::DExtra,
    },
];

pub const EXTRA_FILE: &str = "reflectors-extra.txt";

#[derive(Debug, Clone, Serialize)]
pub struct SourceStatus {
    pub id: String,
    pub label: String,
    pub entries: usize,
    /// When the cached copy was downloaded (Unix seconds), if there is one.
    pub updated_unix: Option<u64>,
    /// The last refresh's error, if it failed.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReflectorEntry {
    pub name: String,
    pub protocol: Protocol,
    pub addresses: usize,
    /// Best guess at where it is: the XLX directory, else a callsign or
    /// country domain in one of its host names.
    pub country: Option<String>,
}

pub struct Directory {
    cache_dir: PathBuf,
    dplus: HostBook,
    dextra: HostBook,
    pub sources: Vec<SourceStatus>,
    /// Descriptions, countries and nets for the picker.
    pub guide: Guide,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn mtime_unix(p: &Path) -> Option<u64> {
    std::fs::metadata(p)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

impl Directory {
    /// Builds the directory from whatever is cached, without the network.
    pub fn load(cache_dir: &Path) -> Directory {
        let mut d = Directory {
            cache_dir: cache_dir.to_path_buf(),
            dplus: HostBook::new(),
            dextra: HostBook::new(),
            sources: vec![],
            guide: Guide::load(cache_dir),
        };
        d.rebuild(&[]);
        d
    }

    fn cached(&self, s: &Source) -> PathBuf {
        self.cache_dir.join(format!("{}.txt", s.id))
    }

    fn rebuild(&mut self, errors: &[(&str, String)]) {
        let mut dplus = HostBook::new();
        let mut dextra = HostBook::new();
        let mut sources = vec![];
        let extra = self.cache_dir.join(EXTRA_FILE);
        if let Ok(text) = std::fs::read_to_string(&extra) {
            let book = HostBook::parse(&text);
            for name in book.names() {
                for h in book.get(name) {
                    match Protocol::for_name(name) {
                        Some(Protocol::DPlus) => dplus.add(name, h),
                        Some(Protocol::DExtra) => dextra.add(name, h),
                        None => {}
                    }
                }
            }
            sources.push(SourceStatus {
                id: "extra".into(),
                label: format!("Your own list ({EXTRA_FILE})"),
                entries: book.len(),
                updated_unix: mtime_unix(&extra),
                error: None,
            });
        }
        for s in SOURCES {
            let path = self.cached(s);
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let book = match s.protocol {
                Protocol::DPlus => &mut dplus,
                Protocol::DExtra => &mut dextra,
            };
            let n = book.add_text(&text);
            sources.push(SourceStatus {
                id: s.id.into(),
                label: s.label.into(),
                entries: n,
                updated_unix: mtime_unix(&path),
                error: errors
                    .iter()
                    .find(|(id, _)| *id == s.id)
                    .map(|(_, e)| e.clone()),
            });
        }
        let n1 = dplus.add_text(BUNDLED_DPLUS);
        let n2 = dextra.add_text(BUNDLED_DEXTRA);
        sources.push(SourceStatus {
            id: "bundled".into(),
            label: "Built-in ircDDBGateway lists (2019)".into(),
            entries: n1 + n2,
            updated_unix: None,
            error: None,
        });
        for (id, label, entries, path) in self.guide.cached_counts() {
            sources.push(SourceStatus {
                id: id.into(),
                label: label.into(),
                entries,
                updated_unix: mtime_unix(&path),
                error: errors
                    .iter()
                    .find(|(e, _)| *e == id)
                    .map(|(_, e)| e.clone()),
            });
        }
        self.dplus = dplus;
        self.dextra = dextra;
        self.sources = sources;
    }

    /// The oldest download among the cached lists, if any.
    pub fn oldest_update(&self) -> Option<u64> {
        SOURCES
            .iter()
            .map(|s| mtime_unix(&self.cached(s)).unwrap_or(0))
            .min()
    }

    /// True when the lists are older than `max_age` (or missing).
    pub fn is_stale(&self, max_age: Duration) -> bool {
        self.oldest_update()
            .is_none_or(|t| now_unix().saturating_sub(t) > max_age.as_secs())
    }

    /// Downloads every list (blocking), keeps the old copy of any that
    /// fails, and rebuilds the directory.
    pub fn refresh(&mut self) {
        let _ = std::fs::create_dir_all(&self.cache_dir);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("ic9700-dstar/", env!("CARGO_PKG_VERSION")))
            .build();
        let mut errors = vec![];
        for s in SOURCES {
            let r = get_preferring_https(&agent, s.url);
            match r {
                Ok(text) if HostBook::parse(&text).len() > 10 => {
                    if let Err(e) = std::fs::write(self.cached(s), &text) {
                        errors.push((s.id, format!("cannot save: {e}")));
                    } else {
                        info!("downloaded {}", s.label);
                    }
                }
                Ok(_) => errors.push((s.id, "the download had no usable entries".into())),
                Err(e) => {
                    warn!("{} download failed: {e}", s.label);
                    errors.push((s.id, e));
                }
            }
        }
        for (id, _, _, err) in self.guide.refresh(&agent) {
            if let Some(e) = err {
                errors.push((id, e));
            }
        }
        self.rebuild(&errors);
    }

    pub fn list(&self) -> Vec<ReflectorEntry> {
        let mut out: Vec<ReflectorEntry> = vec![];
        for (book, protocol) in [
            (&self.dplus, Protocol::DPlus),
            (&self.dextra, Protocol::DExtra),
        ] {
            for name in book.names() {
                if Protocol::for_name(name) != Some(protocol) {
                    continue;
                }
                // XLXnnn and XRFnnn are the same reflector over DExtra; list
                // it once, as XLX when only the XLX name is known.
                if let Some(num) = name.strip_prefix("XLX") {
                    if !book.get(&format!("XRF{num}")).is_empty() {
                        continue;
                    }
                }
                let hosts = book.candidates(name);
                out.push(ReflectorEntry {
                    name: name.clone(),
                    protocol,
                    addresses: hosts.len(),
                    country: self.country(name, &hosts),
                });
            }
        }
        out
    }

    fn country(&self, name: &str, hosts: &[String]) -> Option<String> {
        let num = name.get(3..).unwrap_or("");
        if name.starts_with("XLX") || name.starts_with("XRF") {
            if let Some(x) = self.guide.view.xlx.get(&format!("XLX{num}")) {
                if !x.country.trim().is_empty() {
                    return Some(x.country.trim().to_string());
                }
            }
        }
        hosts
            .iter()
            .find_map(|h| crate::guide::country_from_host(h))
            .map(str::to_string)
    }

    /// Every host to try for a reflector, best first.
    pub fn candidates(&self, name: &str) -> Vec<String> {
        let name = name.to_ascii_uppercase();
        match Protocol::for_name(&name) {
            Some(Protocol::DPlus) => self.dplus.candidates(&name),
            Some(Protocol::DExtra) => {
                // XLXnnn links over DExtra as XRFnnn.
                let xrf = match name.strip_prefix("XLX") {
                    Some(num) => format!("XRF{num}"),
                    None => name,
                };
                self.dextra.candidates(&xrf)
            }
            None => vec![],
        }
    }
}

/// The DExtra name to link with: XLXnnn is linked as XRFnnn.
pub fn link_name(name: &str) -> String {
    let name = name.to_ascii_uppercase();
    match name.strip_prefix("XLX") {
        Some(num) => format!("XRF{num}"),
        None => name,
    }
}

/// Fetches a list over HTTPS when the server offers it, else over plain
/// HTTP (some list servers only speak HTTP). HTTPS keeps anyone on the
/// path from quietly changing the reflector addresses.
pub fn get_preferring_https(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let fetch = |u: &str| {
        agent
            .get(u)
            .call()
            .map_err(|e| e.to_string())
            .and_then(|r| r.into_string().map_err(|e| e.to_string()))
    };
    if let Some(rest) = url.strip_prefix("http://") {
        match fetch(&format!("https://{rest}")) {
            Ok(t) => return Ok(t),
            Err(e) => tracing::debug!("HTTPS failed for {rest} ({e}), trying HTTP"),
        }
    }
    fetch(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works_offline_from_the_built_in_lists() {
        let dir = std::env::temp_dir().join(format!("dstar-dir-test-{}", std::process::id()));
        let d = Directory::load(&dir);
        let list = d.list();
        assert!(list
            .iter()
            .any(|e| e.name == "REF030" && e.protocol == Protocol::DPlus));
        assert!(list
            .iter()
            .any(|e| e.name == "XRF757" && e.protocol == Protocol::DExtra));
        assert!(!d.candidates("REF030").is_empty());
        assert!(d.is_stale(Duration::from_secs(3600)));
    }

    #[test]
    fn extra_file_comes_first() {
        let dir = std::env::temp_dir().join(format!("dstar-dir-test2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(EXTRA_FILE), "XRF030 my.example.org\n").unwrap();
        let d = Directory::load(&dir);
        assert_eq!(d.candidates("xrf030")[0], "my.example.org");
        assert_eq!(d.candidates("XLX030")[0], "my.example.org");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
