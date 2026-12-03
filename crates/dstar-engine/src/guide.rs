//! The reflector guide: what a reflector is, who runs it and which nets
//! meet on it, for the picker.
//!
//! Three kinds of information, each with its own source:
//!
//! * XLX reflectors: country, the owner's description, dashboard link and
//!   when the reflector last checked in with the XLX directory
//!   (`GetReflectorList`, XML). Downloaded and cached.
//! * Nets: dstarinfo.com's net list (plain text, one net per line),
//!   downloaded and cached, with a copy built into the app for when it
//!   cannot be reached. Plus the user's own `my-nets.json`.
//! * Hand-checked notes on popular reflectors (group, region, description)
//!   from `data/reflector-guide.json`, built in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// The XLX directory's full list, with descriptions.
pub const XLX_LIST_URL: &str = "http://xlxapi.rlx.lu/api.php?do=GetReflectorList";
/// dstarinfo.com's D-STAR net list.
pub const NETS_URL: &str = "http://apps.dstarinfo.com/nets.aspx";
/// The built-in guide.
pub const BUNDLED_GUIDE: &str = include_str!("../data/reflector-guide.json");

pub const XLX_CACHE: &str = "xlx-directory.xml";
pub const NETS_CACHE: &str = "dstarinfo-nets.txt";
/// The user's own nets, same format as the guide's `nets`.
pub const MY_NETS_FILE: &str = "my-nets.json";

/// One XLX reflector from the XLX directory.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct XlxInfo {
    pub name: String,
    pub country: String,
    pub comment: String,
    pub dashboard: String,
    /// When it last checked in with the directory (Unix seconds).
    pub last_contact_unix: Option<u64>,
}

/// Hand-written notes on one reflector (or one module of it).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReflectorNote {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    #[serde(default)]
    pub first_stop: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub source: String,
}

/// A weekly net. `time` is the net's local time in `tz` (an IANA zone
/// name); the UI converts it to the listener's time.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Net {
    pub name: String,
    /// e.g. "REF030"
    pub reflector: String,
    /// e.g. "C"
    pub module: String,
    /// Mon..Sun, or Daily.
    pub day: String,
    /// HH:MM, 24 hour.
    pub time: String,
    pub tz: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GuideFile {
    #[serde(default)]
    checked: String,
    #[serde(default)]
    reflectors: Vec<ReflectorNote>,
    #[serde(default)]
    nets: Vec<Net>,
}

/// What the picker shows.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GuideView {
    pub notes: Vec<ReflectorNote>,
    pub nets: Vec<Net>,
    /// XLX name (e.g. "XLX307") to directory info.
    pub xlx: BTreeMap<String, XlxInfo>,
    /// Where the nets came from, for the Setup page.
    pub nets_from: String,
    pub checked: String,
    pub my_nets_file: String,
}

pub struct Guide {
    cache_dir: PathBuf,
    pub view: GuideView,
}

impl Guide {
    /// Builds the guide from the built-in data and whatever is cached.
    pub fn load(cache_dir: &Path) -> Guide {
        let bundled: GuideFile = serde_json::from_str(BUNDLED_GUIDE).unwrap_or_else(|e| {
            warn!("built-in reflector guide is broken: {e}");
            GuideFile::default()
        });

        let xlx = std::fs::read_to_string(cache_dir.join(XLX_CACHE))
            .map(|t| parse_xlx_list(&t))
            .unwrap_or_default();

        let downloaded = std::fs::read_to_string(cache_dir.join(NETS_CACHE))
            .map(|t| parse_dstarinfo_nets(&t))
            .unwrap_or_default();
        let (mut nets, nets_from): (Vec<Net>, String) = if downloaded.len() >= 20 {
            let mut n = downloaded;
            n.extend(
                bundled
                    .nets
                    .iter()
                    .filter(|n| n.source != "dstarinfo")
                    .cloned(),
            );
            (n, "dstarinfo.com net list (downloaded)".into())
        } else {
            (
                bundled.nets.clone(),
                format!("built-in list (checked {})", bundled.checked),
            )
        };

        let my_nets_path = cache_dir.join(MY_NETS_FILE);
        if let Ok(text) = std::fs::read_to_string(&my_nets_path) {
            match serde_json::from_str::<Vec<Net>>(&text) {
                Ok(mine) => nets.extend(mine.into_iter().map(|mut n| {
                    n.source = "my-nets".into();
                    n
                })),
                Err(e) => warn!("{MY_NETS_FILE} is not valid: {e}"),
            }
        }
        for n in &mut nets {
            n.reflector = n.reflector.trim().to_ascii_uppercase();
            n.module = n.module.trim().to_ascii_uppercase();
        }

        Guide {
            cache_dir: cache_dir.to_path_buf(),
            view: GuideView {
                notes: bundled.reflectors,
                nets,
                xlx,
                nets_from,
                checked: bundled.checked,
                my_nets_file: my_nets_path.display().to_string(),
            },
        }
    }

    /// Downloads the XLX directory and the net list (blocking), keeps the
    /// old copy of any that fails, and reloads. Returns (id, label,
    /// entries, error) for each download, for the Setup page.
    pub fn refresh(
        &mut self,
        agent: &ureq::Agent,
    ) -> Vec<(&'static str, &'static str, usize, Option<String>)> {
        let mut out = vec![];
        let get = |url: &str| -> Result<String, String> {
            agent
                .get(url)
                .call()
                .map_err(|e| e.to_string())
                .and_then(|r| r.into_string().map_err(|e| e.to_string()))
        };

        let (n, err) = match get(XLX_LIST_URL) {
            Ok(t) => {
                let n = parse_xlx_list(&t).len();
                if n > 20 {
                    self.save(XLX_CACHE, &t);
                    info!("downloaded the XLX directory ({n} reflectors)");
                    (n, None)
                } else {
                    (0, Some("the download had no usable entries".to_string()))
                }
            }
            Err(e) => {
                warn!("XLX directory download failed: {e}");
                (0, Some(e))
            }
        };
        out.push((
            "xlx-directory",
            "XLX directory (countries, descriptions)",
            n,
            err,
        ));

        let (n, err) = match get(NETS_URL) {
            Ok(t) => {
                let n = parse_dstarinfo_nets(&t).len();
                if n >= 20 {
                    self.save(NETS_CACHE, &t);
                    info!("downloaded the dstarinfo.com net list ({n} nets)");
                    (n, None)
                } else {
                    (0, Some("the download had no usable nets".to_string()))
                }
            }
            Err(e) => {
                warn!("net list download failed: {e}");
                (0, Some(e))
            }
        };
        out.push(("dstarinfo-nets", "dstarinfo.com net list", n, err));

        *self = Guide::load(&self.cache_dir);
        out
    }

    fn save(&self, file: &str, text: &str) {
        let _ = std::fs::create_dir_all(&self.cache_dir);
        if let Err(e) = std::fs::write(self.cache_dir.join(file), text) {
            warn!("cannot save {file}: {e}");
        }
    }

    /// How many cached entries each download has, for the Setup page.
    pub fn cached_counts(&self) -> Vec<(&'static str, &'static str, usize, PathBuf)> {
        let nets = std::fs::read_to_string(self.cache_dir.join(NETS_CACHE))
            .map(|t| parse_dstarinfo_nets(&t).len())
            .unwrap_or(0);
        vec![
            (
                "xlx-directory",
                "XLX directory (countries, descriptions)",
                self.view.xlx.len(),
                self.cache_dir.join(XLX_CACHE),
            ),
            (
                "dstarinfo-nets",
                "dstarinfo.com net list",
                nets,
                self.cache_dir.join(NETS_CACHE),
            ),
        ]
    }
}

// ---------- countries ----------

/// Country-code top-level domains seen in reflector host names.
const CC_TLDS: &[(&str, &str)] = &[
    ("ar", "Argentina"),
    ("at", "Austria"),
    ("au", "Australia"),
    ("be", "Belgium"),
    ("bg", "Bulgaria"),
    ("br", "Brazil"),
    ("ca", "Canada"),
    ("ch", "Switzerland"),
    ("cl", "Chile"),
    ("co", "Colombia"),
    ("cz", "Czech Republic"),
    ("de", "Germany"),
    ("dk", "Denmark"),
    ("ee", "Estonia"),
    ("es", "Spain"),
    ("fi", "Finland"),
    ("fr", "France"),
    ("gr", "Greece"),
    ("hr", "Croatia"),
    ("hu", "Hungary"),
    ("ie", "Ireland"),
    ("il", "Israel"),
    ("in", "India"),
    ("is", "Iceland"),
    ("it", "Italy"),
    ("jp", "Japan"),
    ("tokyo", "Japan"),
    ("kr", "South Korea"),
    ("lt", "Lithuania"),
    ("lu", "Luxembourg"),
    ("lv", "Latvia"),
    ("mx", "Mexico"),
    ("my", "Malaysia"),
    ("nl", "Netherlands"),
    ("no", "Norway"),
    ("nz", "New Zealand"),
    ("ph", "Philippines"),
    ("pl", "Poland"),
    ("pt", "Portugal"),
    ("ro", "Romania"),
    ("rs", "Serbia"),
    ("ru", "Russia"),
    ("se", "Sweden"),
    ("si", "Slovenia"),
    ("sk", "Slovakia"),
    ("th", "Thailand"),
    ("tr", "Turkey"),
    ("tw", "Taiwan"),
    ("ua", "Ukraine"),
    ("uk", "United Kingdom"),
    ("us", "United States"),
    ("za", "South Africa"),
];

/// True for something shaped like an amateur callsign: a prefix, one
/// digit, then one to four letters (e.g. KB8ZGL, OE3XHT, IZ0RIN).
fn looks_like_callsign(s: &str) -> bool {
    let b = s.as_bytes();
    if !(4..=7).contains(&b.len()) || !b.iter().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    // Last digit, followed only by letters.
    let Some(d) = b.iter().rposition(|c| c.is_ascii_digit()) else {
        return false;
    };
    let suffix = &b[d + 1..];
    let prefix = &b[..d];
    (1..=4).contains(&suffix.len())
        && suffix.iter().all(|c| c.is_ascii_alphabetic())
        && (1..=3).contains(&prefix.len())
        && prefix.iter().any(|c| c.is_ascii_alphabetic())
}

/// Words in host names that look like callsigns but aren't.
const NOT_CALLSIGNS: &[&str] = &["C4FM", "UP4DAR", "M17", "P25"];

/// A best guess at a reflector's country from one of its host names: a
/// country-code domain, else a callsign in the name (the owner's).
pub fn country_from_host(host: &str) -> Option<&'static str> {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    let labels: Vec<String> = host.split('.').map(|l| l.to_ascii_uppercase()).collect();
    let tld = labels.last()?.to_ascii_lowercase();
    if let Some((_, c)) = CC_TLDS.iter().find(|(t, _)| *t == tld) {
        return Some(c);
    }
    labels
        .iter()
        .flat_map(|l| l.split('-'))
        .filter(|p| looks_like_callsign(p) && !NOT_CALLSIGNS.contains(p))
        .find_map(crate::lookup::country_for)
}

// ---------- XLX directory ----------

/// The text of the first `<tag>…</tag>` in `s`, trimmed and unescaped.
fn tag(s: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = s.find(&open)? + open.len();
    let end = s[start..].find(&close)? + start;
    let v = s[start..end].trim();
    let v = v
        .strip_prefix("<![CDATA[")
        .and_then(|v| v.strip_suffix("]]>"))
        .unwrap_or(v);
    Some(unescape(v.trim()))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

/// Parses the XLX directory's `GetReflectorList` answer: a list of
/// `<reflector>` elements with `name`, `country`, `comment`,
/// `dashboardurl` and `lastcontact` (Unix seconds).
pub fn parse_xlx_list(xml: &str) -> BTreeMap<String, XlxInfo> {
    let mut out = BTreeMap::new();
    for chunk in xml.split("<reflector>").skip(1) {
        let chunk = chunk.split("</reflector>").next().unwrap_or("");
        let Some(raw) = tag(chunk, "name") else {
            continue;
        };
        let raw = raw.to_ascii_uppercase();
        let digits = raw.trim_start_matches("XLX");
        if digits.len() != 3 || !digits.chars().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let name = format!("XLX{digits}");
        out.insert(
            name.clone(),
            XlxInfo {
                name,
                country: tag(chunk, "country").unwrap_or_default(),
                comment: tag(chunk, "comment").unwrap_or_default(),
                dashboard: tag(chunk, "dashboardurl").unwrap_or_default(),
                last_contact_unix: tag(chunk, "lastcontact").and_then(|v| v.parse().ok()),
            },
        );
    }
    out
}

// ---------- dstarinfo.com net list ----------

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn is_hms(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() == 8 || b.len() == 5)
        && b[2] == b':'
        && s.split(':')
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
}

/// Windows time zone names, as dstarinfo.com writes them, to IANA names.
fn iana_zone(windows: &str) -> Option<&'static str> {
    let w = windows
        .trim()
        .replace("Daylight Time", "Standard Time")
        .replace("Summer Time", "Standard Time");
    Some(match w.as_str() {
        "Eastern Standard Time" | "US Eastern Standard Time" => "America/New_York",
        "Central Standard Time" | "Canada Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "US Mountain Standard Time" => "America/Phoenix",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Alaskan Standard Time" => "America/Anchorage",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "Atlantic Standard Time" => "America/Halifax",
        "Newfoundland Standard Time" => "America/St_Johns",
        "GMT Standard Time" | "Greenwich Standard Time" => "Europe/London",
        "W. Europe Standard Time"
        | "Central Europe Standard Time"
        | "Central European Standard Time"
        | "Romance Standard Time" => "Europe/Berlin",
        "E. Europe Standard Time" | "FLE Standard Time" | "GTB Standard Time" => "Europe/Helsinki",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "E. Australia Standard Time" => "Australia/Brisbane",
        "Cen. Australia Standard Time" => "Australia/Adelaide",
        "W. Australia Standard Time" => "Australia/Perth",
        "New Zealand Standard Time" => "Pacific/Auckland",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "UTC" | "Coordinated Universal Time" => "UTC",
        _ => return None,
    })
}

/// A reflector and module, e.g. "REF030C" or "XREF014B", anywhere in
/// `location`. Returns ("REF030", "C").
fn reflector_in(location: &str) -> Option<(String, String)> {
    for word in location.split(|c: char| !c.is_ascii_alphanumeric()).rev() {
        let w = word.to_ascii_uppercase();
        let w = w
            .strip_prefix("XREF")
            .map(|r| format!("XRF{r}"))
            .unwrap_or(w);
        for p in ["REF", "XRF", "XLX"] {
            if let Some(rest) = w.strip_prefix(p) {
                let b = rest.as_bytes();
                if b.len() == 4
                    && b[..3].iter().all(|c| c.is_ascii_alphanumeric())
                    && b[3].is_ascii_uppercase()
                {
                    return Some((format!("{p}{}", &rest[..3]), rest[3..].to_string()));
                }
            }
        }
    }
    None
}

/// Turns an HTML table into lines of space-separated cells; plain text is
/// returned as it is.
fn html_to_lines(text: &str) -> String {
    if !text.contains('<') {
        return text.to_string();
    }
    let t = text
        .replace("</tr>", "\n")
        .replace("</TR>", "\n")
        .replace("<br", "\n<br");
    let mut out = String::with_capacity(t.len());
    let mut in_tag = false;
    for c in t.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    unescape(&out)
}

/// Parses dstarinfo.com's net list: lines of
/// `Name Description Day LocalTime TimeZone UTC Location`. Fields are
/// found by shape (the day, then two times), so tabs, spaces or an HTML
/// table all work. Nets not held on a REF/XRF/XLX module, with an unknown
/// time zone, or marked discontinued are left out.
pub fn parse_dstarinfo_nets(text: &str) -> Vec<Net> {
    let mut out = vec![];
    for line in html_to_lines(text).lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        let Some(d) =
            (2..t.len().saturating_sub(2)).find(|&i| DAYS.contains(&t[i]) && is_hms(t[i + 1]))
        else {
            continue;
        };
        let Some(u) = (d + 2..t.len()).find(|&i| is_hms(t[i])) else {
            continue;
        };
        let desc = t[1..d].join(" ");
        if desc.to_ascii_lowercase().contains("discontinued") {
            continue;
        }
        let Some(tz) = iana_zone(&t[d + 2..u].join(" ")) else {
            continue;
        };
        let Some((reflector, module)) = reflector_in(&t[u + 1..].join(" ")) else {
            continue;
        };
        out.push(Net {
            name: desc,
            reflector,
            module,
            day: t[d].to_string(),
            time: t[d + 1][..5].to_string(),
            tz: tz.to_string(),
            note: None,
            source: "dstarinfo".into(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_guide_parses() {
        let g: GuideFile = serde_json::from_str(BUNDLED_GUIDE).unwrap();
        assert!(g.nets.len() > 50);
        assert!(g.reflectors.iter().any(|r| r.first_stop));
        for n in &g.nets {
            assert!(n.day == "Daily" || DAYS.contains(&n.day.as_str()), "{n:?}");
            assert!(is_hms(&n.time), "{n:?}");
            assert!(n.tz.contains('/'), "{n:?}");
            assert_eq!(n.module.len(), 1, "{n:?}");
            assert_eq!(n.reflector.len(), 6, "{n:?}");
        }
    }

    #[test]
    fn parses_dstarinfo_lines() {
        let text = "For Net additions and changes, send updates to\n\
            Name Description Day Local Time TimeZone UTC Location\n\
            AZDS Arizona D-STAR Net Sat 18:00:00 US Mountain Standard Time 01:00:00 REF009C\n\
            EMDRC\tAustralian D-Star Net\tThu\t22:00:00\tAUS Eastern Daylight Time\t11:00:00\tREF003C\n\
            ROCKET Huntsville D-STAR Net Tue 19:30:00 Central Standard Time 01:30:00 KI4PPFC\n\
            PDAN Pacific Division D-Star ARES Net Thu 18:30:00 Pacific Standard Time 02:30:00 XREF014B\n\
            HFSAT D-STAR HF Net Sat 19:00:00 Eastern Standard Time 00:00:00 HF Freq & REF030C\n\
            SEWX Discontinued Sun 21:00:00 Eastern Standard Time 02:00:00 REF004A\n";
        let n = parse_dstarinfo_nets(text);
        assert_eq!(n.len(), 4);
        assert_eq!(n[0].name, "Arizona D-STAR Net");
        assert_eq!(
            (
                n[0].reflector.as_str(),
                n[0].module.as_str(),
                n[0].day.as_str(),
                n[0].time.as_str(),
                n[0].tz.as_str()
            ),
            ("REF009", "C", "Sat", "18:00", "America/Phoenix")
        );
        assert_eq!(n[1].tz, "Australia/Sydney");
        assert_eq!(
            (n[2].reflector.as_str(), n[2].module.as_str()),
            ("XRF014", "B")
        );
        assert_eq!(
            (n[3].reflector.as_str(), n[3].module.as_str()),
            ("REF030", "C")
        );
    }

    #[test]
    fn parses_dstarinfo_html_table() {
        let html = "<table><tr><th>Name</th><th>Description</th></tr>\
            <tr><td>OWDN</td><td>Ohio Wide D-Star Net</td><td>Sun</td><td>20:00:00</td>\
            <td>Eastern Standard Time</td><td>01:00:00</td><td>XRF038A</td></tr></table>";
        let n = parse_dstarinfo_nets(html);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].name, "Ohio Wide D-Star Net");
        assert_eq!(n[0].reflector, "XRF038");
    }

    #[test]
    fn parses_xlx_directory() {
        let xml = r#"<?xml version="1.0"?><query>GetReflectorList</query><answer><reflectorlist>
            <reflector><name>XLX307</name><lastip>1.2.3.4</lastip>
            <dashboardurl>http://xlx307.example.org/</dashboardurl><uptime>123</uptime>
            <lastcontact>1764770000</lastcontact><country>United States</country>
            <comment>Some &amp; club</comment></reflector>
            <reflector><name>021</name><country>Germany</country><comment><![CDATA[Pegasus]]></comment></reflector>
            <reflector><name>bad name</name></reflector>
            </reflectorlist></answer>"#;
        let m = parse_xlx_list(xml);
        assert_eq!(m.len(), 2);
        let a = &m["XLX307"];
        assert_eq!(a.country, "United States");
        assert_eq!(a.comment, "Some & club");
        assert_eq!(a.dashboard, "http://xlx307.example.org/");
        assert_eq!(a.last_contact_unix, Some(1764770000));
        assert_eq!(m["XLX021"].comment, "Pegasus");
    }

    #[test]
    fn countries_from_host_names() {
        assert_eq!(country_from_host("xrf030.oe3xht.at"), Some("Austria"));
        assert_eq!(
            country_from_host("xrf004.kb8zgl.net"),
            Some("United States")
        );
        assert_eq!(country_from_host("xrf014.iz0rin.it"), Some("Italy"));
        assert_eq!(country_from_host("xlx001.homepc.it"), Some("Italy"));
        assert_eq!(country_from_host("ref001.dstargateway.org"), None);
        assert_eq!(country_from_host("xrf006.xrefl.net"), None);
        assert_eq!(country_from_host("44.1.2.3"), None);
        assert_eq!(country_from_host("xlx.c4fm.se"), Some("Sweden"));
        assert_eq!(
            country_from_host("xrf270.reflector.up4dar.de"),
            Some("Germany")
        );
        assert_eq!(country_from_host("c4fm.example.net"), None);
        assert!(!looks_like_callsign("XRF030"));
        assert!(!looks_like_callsign("DSTAR"));
    }

    #[test]
    fn my_nets_are_added() {
        let dir = std::env::temp_dir().join(format!("dstar-guide-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MY_NETS_FILE),
            r#"[{"name":"Club net","reflector":"xlx307","module":"d","day":"Mon","time":"19:00","tz":"America/Chicago"}]"#,
        )
        .unwrap();
        let g = Guide::load(&dir);
        let mine = g.view.nets.iter().find(|n| n.source == "my-nets").unwrap();
        assert_eq!(
            (mine.reflector.as_str(), mine.module.as_str()),
            ("XLX307", "D")
        );
        assert!(g.view.nets_from.starts_with("built-in"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
