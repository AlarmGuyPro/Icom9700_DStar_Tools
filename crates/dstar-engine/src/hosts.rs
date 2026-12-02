//! Reflector host lists in the Pi-Star / ircDDBGateway text format:
//! one reflector per line, name then host, separated by whitespace, with
//! `#` comments.

use std::collections::BTreeMap;

pub const PISTAR_DEXTRA_URL: &str = "http://www.pistar.uk/downloads/DExtra_Hosts.txt";
pub const PISTAR_DPLUS_URL: &str = "http://www.pistar.uk/downloads/DPlus_Hosts.txt";
pub const PISTAR_DCS_URL: &str = "http://www.pistar.uk/downloads/DCS_Hosts.txt";

/// Parses a host list into name (upper case) to host.
pub fn parse_host_list(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if let (Some(name), Some(host)) = (parts.next(), parts.next()) {
            out.insert(name.to_ascii_uppercase(), host.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_and_tabs() {
        let text =
            "# DExtra hosts\n\nXRF030\txrf030.example.org\nxlx307 44.1.2.3  # note\nBROKEN\n";
        let m = parse_host_list(text);
        assert_eq!(m.len(), 2);
        assert_eq!(m["XRF030"], "xrf030.example.org");
        assert_eq!(m["XLX307"], "44.1.2.3");
    }
}
