//! Checks GitHub for a newer release. Nothing is downloaded or installed:
//! the app shows a note with a link to the release page.

use serde::Serialize;
use tracing::{debug, info};

const LATEST: &str =
    "https://api.github.com/repos/AlarmGuyPro/Icom9700_DStar_Tools/releases/latest";

#[derive(Debug, Serialize, PartialEq)]
pub struct Update {
    pub version: String,
    pub url: String,
}

/// "v1.2.3" or "1.2.3" as numbers; anything after a '-' is ignored.
fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let v = v.split(['-', '+']).next()?;
    let mut it = v.split('.').map(|p| p.parse::<u64>().ok());
    Some((
        it.next()??,
        it.next().flatten().unwrap_or(0),
        it.next().flatten().unwrap_or(0),
    ))
}

pub fn newer(current: &str, latest: &str) -> bool {
    matches!((parse(current), parse(latest)), (Some(c), Some(l)) if l > c)
}

/// The latest release, if it is newer than this version. Any failure (no
/// network, no releases yet, the repository not public) gives None.
pub fn check(current: &str) -> Option<Update> {
    let body = ureq::get(LATEST)
        .set("User-Agent", "ic9700-dstar-app")
        .set("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .call()
        .map_err(|e| debug!("update check failed: {e}"))
        .ok()?
        .into_string()
        .ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    let tag = v.get("tag_name")?.as_str()?;
    let url = v.get("html_url")?.as_str()?;
    if !url.starts_with("https://github.com/") {
        return None;
    }
    if newer(current, tag) {
        info!("a newer version is available: {tag}");
        Some(Update {
            version: tag.trim_start_matches(['v', 'V']).to_string(),
            url: url.to_string(),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(newer("1.0.0", "v1.0.1"));
        assert!(newer("1.0.0", "1.1"));
        assert!(newer("0.9.9", "v1.0.0"));
        assert!(!newer("1.0.0", "v1.0.0"));
        assert!(!newer("1.2.0", "v1.1.9"));
        assert!(!newer("1.0.0", "nonsense"));
        assert!(newer("1.0.0", "v1.0.1-beta"));
    }
}
