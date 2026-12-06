//! Reflector host lists in the Pi-Star / ircDDBGateway text format:
//! one reflector per line, name then host, separated by whitespace, with
//! `#` comments.
//!
//! No single list is reliable. Pi-Star's list and ircDDBGateway's list
//! often disagree, and a reflector that moved may still have its old IP
//! in one of them. So a [`HostBook`] keeps every address seen for a name,
//! from every source, and the caller tries each one until a reflector
//! answers.

use std::collections::BTreeMap;

pub const PISTAR_DEXTRA_URL: &str = "http://www.pistar.uk/downloads/DExtra_Hosts.txt";
pub const PISTAR_DPLUS_URL: &str = "http://www.pistar.uk/downloads/DPlus_Hosts.txt";
pub const PISTAR_DCS_URL: &str = "http://www.pistar.uk/downloads/DCS_Hosts.txt";
/// Pi-Star's copy of the XLX directory. Lines are `XLXnnn;ip;port`.
pub const PISTAR_XLX_URL: &str = "http://www.pistar.uk/downloads/XLXHosts.txt";
/// The XLX directory, as ircDDBGateway downloads it. Lines are `XLXnnn ip ...`.
/// Every XLX reflector also answers DExtra as XRFnnn.
pub const XLX_API_URL: &str = "http://xlxapi.rlx.lu/api.php?do=GetXLXDMRMaster";

/// ircDDBGateway's bundled DExtra list (ar-dns.net, 2019). Old, but it
/// carries host names as well as IPs, so it is a useful last resort.
pub const BUNDLED_DEXTRA: &str = include_str!("../data/ircddbgateway_DExtra_Hosts.txt");
/// ircDDBGateway's bundled DPlus list. REF reflectors use the stable
/// `refNNN.dstargateway.org` names, so this one ages well.
pub const BUNDLED_DPLUS: &str = include_str!("../data/ircddbgateway_DPlus_Hosts.txt");

/// Reflector name (upper case) to every host seen for it, in the order
/// the sources were merged, without duplicates.
#[derive(Debug, Default, Clone)]
pub struct HostBook {
    entries: BTreeMap<String, Vec<String>>,
}

impl HostBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses one list. Duplicate names keep every host.
    pub fn parse(text: &str) -> Self {
        let mut book = Self::new();
        book.add_text(text);
        book
    }

    /// Adds every line of a list. Returns how many lines were usable.
    pub fn add_text(&mut self, text: &str) -> usize {
        let mut n = 0;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let mut parts = line.split(|c: char| c.is_whitespace() || c == ';');
            let mut next = || parts.by_ref().find(|p| !p.is_empty());
            if let (Some(name), Some(host)) = (next(), next()) {
                if is_plausible_host(host) {
                    self.add(name, host);
                    n += 1;
                }
            }
        }
        n
    }

    pub fn add(&mut self, name: &str, host: &str) {
        let list = self.entries.entry(name.to_ascii_uppercase()).or_default();
        if !list.iter().any(|h| h.eq_ignore_ascii_case(host)) {
            list.push(host.to_string());
        }
    }

    pub fn merge(&mut self, other: &HostBook) {
        for (name, hosts) in &other.entries {
            for h in hosts {
                self.add(name, h);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every reflector name, in order.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.entries.keys()
    }

    pub fn get(&self, name: &str) -> &[String] {
        self.entries
            .get(&name.to_ascii_uppercase())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Every host worth trying for a DExtra reflector, best first.
    ///
    /// Host names come before raw IPs because a name follows a reflector
    /// when it moves and an IP in a list does not. For `XRFnnn` the
    /// `XLXnnn` entries are included too, since XLX reflectors answer
    /// DExtra under their XRF name.
    pub fn candidates(&self, name: &str) -> Vec<String> {
        let name = name.to_ascii_uppercase();
        let mut all: Vec<String> = self.get(&name).to_vec();
        if let Some(num) = name.strip_prefix("XRF") {
            for h in self.get(&format!("XLX{num}")) {
                if !all.iter().any(|a| a.eq_ignore_ascii_case(h)) {
                    all.push(h.clone());
                }
            }
        }
        let (names, ips): (Vec<String>, Vec<String>) = all
            .into_iter()
            .partition(|h| h.parse::<std::net::IpAddr>().is_err());
        names.into_iter().chain(ips).collect()
    }
}

fn is_plausible_host(h: &str) -> bool {
    h.contains('.')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_and_tabs() {
        let text =
            "# DExtra hosts\n\nXRF030\txrf030.example.org\nxlx307 44.1.2.3  # note\nBROKEN\n";
        let m = HostBook::parse(text);
        assert_eq!(m.len(), 2);
        assert_eq!(m.get("XRF030"), ["xrf030.example.org"]);
        assert_eq!(m.get("xlx307"), ["44.1.2.3"]);
    }

    #[test]
    fn keeps_every_host_and_prefers_names() {
        let mut book = HostBook::parse("XRF030 185.230.132.103\n");
        book.merge(&HostBook::parse(
            "XRF030\t194.59.177.44\nXRF030\txrf030.oe3xht.at\nXRF030 185.230.132.103\n",
        ));
        book.merge(&HostBook::parse("XLX030;10.9.8.7;4001\n"));
        assert_eq!(
            book.candidates("xrf030"),
            [
                "xrf030.oe3xht.at",
                "185.230.132.103",
                "194.59.177.44",
                "10.9.8.7"
            ]
        );
    }

    #[test]
    fn bundled_list_parses() {
        let book = HostBook::parse(BUNDLED_DEXTRA);
        assert!(book.len() > 300);
        assert!(book.get("XRF030").len() >= 2);
    }
}
