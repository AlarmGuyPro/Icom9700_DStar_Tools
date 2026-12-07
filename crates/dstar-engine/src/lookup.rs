//! Where a station is, from its callsign.
//!
//! The country comes from the callsign prefix, offline (`country_for`).
//! City and state or province come from free public callsign databases
//! when the app is online: RadioID.net (worldwide, for stations with a
//! DMR ID) and then HamDB (US and Canadian licences). Neither needs an
//! account. Answers are cached for the session.
//!
//! With a QRZ.com login (an XML Data subscription gives the full record)
//! QRZ is asked first, which adds the operator's name, grid square and
//! coordinates. The login is kept by the app in the system credential
//! store and only ever sent to QRZ over HTTPS.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CallInfo {
    pub callsign: String,
    pub country: Option<String>,
    pub state: Option<String>,
    pub city: Option<String>,
    /// The operator's name, from QRZ.
    pub name: Option<String>,
    pub grid: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Where city and state came from, if an online source answered.
    pub source: Option<String>,
}

/// The base callsign: without /P, /M, portable prefixes like VE3/ and
/// the D-STAR module or suffix letters after a space.
pub fn base_call(call: &str) -> String {
    let c = call
        .trim()
        .split(' ')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let parts: Vec<&str> = c.split('/').filter(|p| !p.is_empty()).collect();
    // The part with a digit and the most letters is the callsign proper.
    parts
        .iter()
        .filter(|p| p.chars().any(|ch| ch.is_ascii_digit()) && p.len() >= 3)
        .max_by_key(|p| p.len())
        .unwrap_or(&c.as_str())
        .to_string()
}

/// The country a callsign belongs to, from its prefix. A portable prefix
/// (EA8/G4ABC) counts as the location.
pub fn country_for(call: &str) -> Option<&'static str> {
    let c = call
        .trim()
        .split(' ')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let parts: Vec<&str> = c.split('/').filter(|p| !p.is_empty()).collect();
    let main = base_call(&c);
    // A short leading part (e.g. "EA8" in EA8/G4ABC) is where they are.
    let lookup = match parts.first() {
        Some(p) if parts.len() > 1 && *p != main && p.len() <= 4 => p.to_string(),
        _ => main,
    };
    let mut best: Option<(&str, &str)> = None;
    for (prefix, country) in PREFIXES {
        if lookup.starts_with(prefix) && best.is_none_or(|(b, _)| prefix.len() > b.len()) {
            best = Some((prefix, country));
        }
    }
    best.map(|(_, c)| c)
}

/// Longest match wins. Covers the countries heard on D-STAR; ranges
/// are spelled out where a block is split.
const PREFIXES: &[(&str, &str)] = &[
    // United States
    ("K", "United States"),
    ("N", "United States"),
    ("W", "United States"),
    ("AA", "United States"),
    ("AB", "United States"),
    ("AC", "United States"),
    ("AD", "United States"),
    ("AE", "United States"),
    ("AF", "United States"),
    ("AG", "United States"),
    ("AI", "United States"),
    ("AJ", "United States"),
    ("AK", "United States"),
    ("KH6", "Hawaii"),
    ("NH6", "Hawaii"),
    ("WH6", "Hawaii"),
    ("AH6", "Hawaii"),
    ("KL7", "Alaska"),
    ("NL7", "Alaska"),
    ("WL7", "Alaska"),
    ("AL7", "Alaska"),
    ("KP4", "Puerto Rico"),
    ("NP4", "Puerto Rico"),
    ("WP4", "Puerto Rico"),
    ("KP3", "Puerto Rico"),
    ("KP2", "US Virgin Islands"),
    ("NP2", "US Virgin Islands"),
    ("WP2", "US Virgin Islands"),
    ("KH2", "Guam"),
    ("NH2", "Guam"),
    // Canada
    ("VA", "Canada"),
    ("VE", "Canada"),
    ("VO", "Canada"),
    ("VY", "Canada"),
    ("CY", "Canada"),
    ("CF", "Canada"),
    ("XJ", "Canada"),
    ("XK", "Canada"),
    ("XL", "Canada"),
    ("XM", "Canada"),
    ("XN", "Canada"),
    ("XO", "Canada"),
    // Mexico, Central America, Caribbean
    ("XE", "Mexico"),
    ("XF", "Mexico"),
    ("4A", "Mexico"),
    ("6D", "Mexico"),
    ("TI", "Costa Rica"),
    ("HP", "Panama"),
    ("HO", "Panama"),
    ("TG", "Guatemala"),
    ("YS", "El Salvador"),
    ("HR", "Honduras"),
    ("YN", "Nicaragua"),
    ("V3", "Belize"),
    ("CO", "Cuba"),
    ("CM", "Cuba"),
    ("CL", "Cuba"),
    ("HI", "Dominican Republic"),
    ("HH", "Haiti"),
    ("6Y", "Jamaica"),
    ("9Y", "Trinidad and Tobago"),
    ("8P", "Barbados"),
    ("C6", "Bahamas"),
    ("VP9", "Bermuda"),
    ("PJ", "Caribbean Netherlands"),
    ("P4", "Aruba"),
    ("FM", "Martinique"),
    ("FG", "Guadeloupe"),
    ("J6", "Saint Lucia"),
    ("J3", "Grenada"),
    ("V2", "Antigua and Barbuda"),
    ("VP5", "Turks and Caicos"),
    ("ZF", "Cayman Islands"),
    // South America
    ("PP", "Brazil"),
    ("PQ", "Brazil"),
    ("PR", "Brazil"),
    ("PS", "Brazil"),
    ("PT", "Brazil"),
    ("PU", "Brazil"),
    ("PV", "Brazil"),
    ("PW", "Brazil"),
    ("PX", "Brazil"),
    ("PY", "Brazil"),
    ("ZV", "Brazil"),
    ("ZW", "Brazil"),
    ("ZX", "Brazil"),
    ("ZY", "Brazil"),
    ("ZZ", "Brazil"),
    ("LU", "Argentina"),
    ("LO", "Argentina"),
    ("LP", "Argentina"),
    ("LQ", "Argentina"),
    ("LR", "Argentina"),
    ("LS", "Argentina"),
    ("LT", "Argentina"),
    ("LV", "Argentina"),
    ("LW", "Argentina"),
    ("AY", "Argentina"),
    ("AZ", "Argentina"),
    ("L2", "Argentina"),
    ("L3", "Argentina"),
    ("L4", "Argentina"),
    ("L5", "Argentina"),
    ("L6", "Argentina"),
    ("L7", "Argentina"),
    ("L8", "Argentina"),
    ("L9", "Argentina"),
    ("CA", "Chile"),
    ("CB", "Chile"),
    ("CC", "Chile"),
    ("CD", "Chile"),
    ("CE", "Chile"),
    ("XQ", "Chile"),
    ("XR", "Chile"),
    ("3G", "Chile"),
    ("CX", "Uruguay"),
    ("CV", "Uruguay"),
    ("CW", "Uruguay"),
    ("ZP", "Paraguay"),
    ("CP", "Bolivia"),
    ("OA", "Peru"),
    ("OB", "Peru"),
    ("OC", "Peru"),
    ("4T", "Peru"),
    ("HC", "Ecuador"),
    ("HD", "Ecuador"),
    ("HK", "Colombia"),
    ("HJ", "Colombia"),
    ("5J", "Colombia"),
    ("5K", "Colombia"),
    ("YV", "Venezuela"),
    ("YW", "Venezuela"),
    ("YX", "Venezuela"),
    ("YY", "Venezuela"),
    ("4M", "Venezuela"),
    ("8R", "Guyana"),
    ("PZ", "Suriname"),
    ("FY", "French Guiana"),
    // United Kingdom and Ireland
    ("G", "England"),
    ("M", "England"),
    ("2E", "England"),
    ("2M", "Scotland"),
    ("2W", "Wales"),
    ("2I", "Northern Ireland"),
    ("2D", "Isle of Man"),
    ("2J", "Jersey"),
    ("2U", "Guernsey"),
    ("GM", "Scotland"),
    ("MM", "Scotland"),
    ("GS", "Scotland"),
    ("MS", "Scotland"),
    ("GW", "Wales"),
    ("MW", "Wales"),
    ("GC", "Wales"),
    ("MC", "Wales"),
    ("GI", "Northern Ireland"),
    ("MI", "Northern Ireland"),
    ("GN", "Northern Ireland"),
    ("MN", "Northern Ireland"),
    ("GD", "Isle of Man"),
    ("MD", "Isle of Man"),
    ("GT", "Isle of Man"),
    ("MT", "Isle of Man"),
    ("GJ", "Jersey"),
    ("MJ", "Jersey"),
    ("GH", "Jersey"),
    ("MH", "Jersey"),
    ("GU", "Guernsey"),
    ("MU", "Guernsey"),
    ("GP", "Guernsey"),
    ("MP", "Guernsey"),
    ("2", "England"),
    ("EI", "Ireland"),
    ("EJ", "Ireland"),
    // Western Europe
    ("F", "France"),
    ("TM", "France"),
    ("TK", "Corsica"),
    ("DA", "Germany"),
    ("DB", "Germany"),
    ("DC", "Germany"),
    ("DD", "Germany"),
    ("DE", "Germany"),
    ("DF", "Germany"),
    ("DG", "Germany"),
    ("DH", "Germany"),
    ("DJ", "Germany"),
    ("DK", "Germany"),
    ("DL", "Germany"),
    ("DM", "Germany"),
    ("DN", "Germany"),
    ("DO", "Germany"),
    ("DP", "Germany"),
    ("DQ", "Germany"),
    ("DR", "Germany"),
    ("PA", "Netherlands"),
    ("PB", "Netherlands"),
    ("PC", "Netherlands"),
    ("PD", "Netherlands"),
    ("PE", "Netherlands"),
    ("PF", "Netherlands"),
    ("PG", "Netherlands"),
    ("PH", "Netherlands"),
    ("PI", "Netherlands"),
    ("ON", "Belgium"),
    ("OO", "Belgium"),
    ("OP", "Belgium"),
    ("OQ", "Belgium"),
    ("OR", "Belgium"),
    ("OS", "Belgium"),
    ("OT", "Belgium"),
    ("LX", "Luxembourg"),
    ("HB9", "Switzerland"),
    ("HB3", "Switzerland"),
    ("HE", "Switzerland"),
    ("HB0", "Liechtenstein"),
    ("OE", "Austria"),
    ("I", "Italy"),
    ("IS0", "Sardinia"),
    ("IM0", "Sardinia"),
    ("IT9", "Sicily"),
    ("IW9", "Sicily"),
    ("IZ9", "Sicily"),
    ("IQ9", "Sicily"),
    ("T7", "San Marino"),
    ("HV", "Vatican"),
    ("3A", "Monaco"),
    ("EA", "Spain"),
    ("EB", "Spain"),
    ("EC", "Spain"),
    ("ED", "Spain"),
    ("EE", "Spain"),
    ("EF", "Spain"),
    ("EG", "Spain"),
    ("EH", "Spain"),
    ("EA6", "Balearic Islands"),
    ("EA8", "Canary Islands"),
    ("EA9", "Ceuta and Melilla"),
    ("CT", "Portugal"),
    ("CQ", "Portugal"),
    ("CR", "Portugal"),
    ("CS", "Portugal"),
    ("CU", "Azores"),
    ("CT3", "Madeira"),
    ("CR3", "Madeira"),
    ("C3", "Andorra"),
    ("ZB", "Gibraltar"),
    ("9H", "Malta"),
    // Nordic
    ("OZ", "Denmark"),
    ("OU", "Denmark"),
    ("OV", "Denmark"),
    ("5P", "Denmark"),
    ("5Q", "Denmark"),
    ("OX", "Greenland"),
    ("OY", "Faroe Islands"),
    ("LA", "Norway"),
    ("LB", "Norway"),
    ("LC", "Norway"),
    ("LD", "Norway"),
    ("LE", "Norway"),
    ("LF", "Norway"),
    ("LG", "Norway"),
    ("LH", "Norway"),
    ("LI", "Norway"),
    ("LJ", "Norway"),
    ("LK", "Norway"),
    ("LL", "Norway"),
    ("LM", "Norway"),
    ("LN", "Norway"),
    ("SA", "Sweden"),
    ("SB", "Sweden"),
    ("SC", "Sweden"),
    ("SD", "Sweden"),
    ("SE", "Sweden"),
    ("SF", "Sweden"),
    ("SG", "Sweden"),
    ("SH", "Sweden"),
    ("SI", "Sweden"),
    ("SJ", "Sweden"),
    ("SK", "Sweden"),
    ("SL", "Sweden"),
    ("SM", "Sweden"),
    ("7S", "Sweden"),
    ("8S", "Sweden"),
    ("OH", "Finland"),
    ("OF", "Finland"),
    ("OG", "Finland"),
    ("OI", "Finland"),
    ("OJ", "Finland"),
    ("OH0", "Aland Islands"),
    ("TF", "Iceland"),
    // Central and Eastern Europe
    ("SP", "Poland"),
    ("SN", "Poland"),
    ("SO", "Poland"),
    ("SQ", "Poland"),
    ("SR", "Poland"),
    ("3Z", "Poland"),
    ("HF", "Poland"),
    ("OK", "Czech Republic"),
    ("OL", "Czech Republic"),
    ("OM", "Slovakia"),
    ("HA", "Hungary"),
    ("HG", "Hungary"),
    ("YO", "Romania"),
    ("YP", "Romania"),
    ("YQ", "Romania"),
    ("YR", "Romania"),
    ("LZ", "Bulgaria"),
    ("S5", "Slovenia"),
    ("9A", "Croatia"),
    ("E7", "Bosnia and Herzegovina"),
    ("YU", "Serbia"),
    ("YT", "Serbia"),
    ("4O", "Montenegro"),
    ("Z3", "North Macedonia"),
    ("ZA", "Albania"),
    ("Z6", "Kosovo"),
    ("SV", "Greece"),
    ("SW", "Greece"),
    ("SX", "Greece"),
    ("SY", "Greece"),
    ("SZ", "Greece"),
    ("J4", "Greece"),
    ("SV9", "Crete"),
    ("5B", "Cyprus"),
    ("C4", "Cyprus"),
    ("H2", "Cyprus"),
    ("P3", "Cyprus"),
    ("TA", "Turkey"),
    ("TB", "Turkey"),
    ("TC", "Turkey"),
    ("YM", "Turkey"),
    ("ES", "Estonia"),
    ("YL", "Latvia"),
    ("LY", "Lithuania"),
    ("UR", "Ukraine"),
    ("US", "Ukraine"),
    ("UT", "Ukraine"),
    ("UU", "Ukraine"),
    ("UV", "Ukraine"),
    ("UW", "Ukraine"),
    ("UX", "Ukraine"),
    ("UY", "Ukraine"),
    ("UZ", "Ukraine"),
    ("EM", "Ukraine"),
    ("EN", "Ukraine"),
    ("EO", "Ukraine"),
    ("EW", "Belarus"),
    ("EU", "Belarus"),
    ("EV", "Belarus"),
    ("ER", "Moldova"),
    ("R", "Russia"),
    ("UA", "Russia"),
    ("UB", "Russia"),
    ("UC", "Russia"),
    ("UD", "Russia"),
    ("UE", "Russia"),
    ("UF", "Russia"),
    ("UG", "Russia"),
    ("UH", "Russia"),
    ("UI", "Russia"),
    ("4L", "Georgia"),
    ("EK", "Armenia"),
    ("4J", "Azerbaijan"),
    ("4K", "Azerbaijan"),
    ("UN", "Kazakhstan"),
    ("UP", "Kazakhstan"),
    ("UQ", "Kazakhstan"),
    // Middle East and Africa
    ("4X", "Israel"),
    ("4Z", "Israel"),
    ("JY", "Jordan"),
    ("OD", "Lebanon"),
    ("A4", "Oman"),
    ("A6", "United Arab Emirates"),
    ("A7", "Qatar"),
    ("A9", "Bahrain"),
    ("9K", "Kuwait"),
    ("HZ", "Saudi Arabia"),
    ("7Z", "Saudi Arabia"),
    ("EP", "Iran"),
    ("YI", "Iraq"),
    ("SU", "Egypt"),
    ("CN", "Morocco"),
    ("7X", "Algeria"),
    ("3V", "Tunisia"),
    ("ZS", "South Africa"),
    ("ZR", "South Africa"),
    ("ZT", "South Africa"),
    ("ZU", "South Africa"),
    ("V5", "Namibia"),
    ("A2", "Botswana"),
    ("Z2", "Zimbabwe"),
    ("9J", "Zambia"),
    ("5Z", "Kenya"),
    ("5H", "Tanzania"),
    ("5X", "Uganda"),
    ("ET", "Ethiopia"),
    ("5N", "Nigeria"),
    ("9G", "Ghana"),
    ("6W", "Senegal"),
    ("3B8", "Mauritius"),
    ("FR", "Reunion"),
    ("5R", "Madagascar"),
    ("C9", "Mozambique"),
    ("D2", "Angola"),
    // Asia and Pacific
    ("JA", "Japan"),
    ("JE", "Japan"),
    ("JF", "Japan"),
    ("JG", "Japan"),
    ("JH", "Japan"),
    ("JI", "Japan"),
    ("JJ", "Japan"),
    ("JK", "Japan"),
    ("JL", "Japan"),
    ("JM", "Japan"),
    ("JN", "Japan"),
    ("JO", "Japan"),
    ("JP", "Japan"),
    ("JQ", "Japan"),
    ("JR", "Japan"),
    ("JS", "Japan"),
    ("7J", "Japan"),
    ("7K", "Japan"),
    ("7L", "Japan"),
    ("7M", "Japan"),
    ("7N", "Japan"),
    ("8J", "Japan"),
    ("8N", "Japan"),
    ("HL", "South Korea"),
    ("DS", "South Korea"),
    ("DT", "South Korea"),
    ("6K", "South Korea"),
    ("6L", "South Korea"),
    ("6M", "South Korea"),
    ("6N", "South Korea"),
    ("BV", "Taiwan"),
    ("BU", "Taiwan"),
    ("BX", "Taiwan"),
    ("BM", "Taiwan"),
    ("BN", "Taiwan"),
    ("BO", "Taiwan"),
    ("BP", "Taiwan"),
    ("BQ", "Taiwan"),
    ("BW", "Taiwan"),
    ("B", "China"),
    ("VR", "Hong Kong"),
    ("XX9", "Macao"),
    ("DU", "Philippines"),
    ("DV", "Philippines"),
    ("DW", "Philippines"),
    ("DX", "Philippines"),
    ("DY", "Philippines"),
    ("DZ", "Philippines"),
    ("4D", "Philippines"),
    ("4E", "Philippines"),
    ("4F", "Philippines"),
    ("4G", "Philippines"),
    ("4H", "Philippines"),
    ("4I", "Philippines"),
    ("HS", "Thailand"),
    ("E2", "Thailand"),
    ("9M2", "West Malaysia"),
    ("9W2", "West Malaysia"),
    ("9M6", "East Malaysia"),
    ("9M8", "East Malaysia"),
    ("9V", "Singapore"),
    ("S6", "Singapore"),
    ("YB", "Indonesia"),
    ("YC", "Indonesia"),
    ("YD", "Indonesia"),
    ("YE", "Indonesia"),
    ("YF", "Indonesia"),
    ("YG", "Indonesia"),
    ("YH", "Indonesia"),
    ("7A", "Indonesia"),
    ("7B", "Indonesia"),
    ("7C", "Indonesia"),
    ("7D", "Indonesia"),
    ("7E", "Indonesia"),
    ("7F", "Indonesia"),
    ("7G", "Indonesia"),
    ("7H", "Indonesia"),
    ("7I", "Indonesia"),
    ("XV", "Vietnam"),
    ("3W", "Vietnam"),
    ("VU", "India"),
    ("AT", "India"),
    ("AU", "India"),
    ("AV", "India"),
    ("AW", "India"),
    ("8T", "India"),
    ("8U", "India"),
    ("8V", "India"),
    ("8W", "India"),
    ("8X", "India"),
    ("8Y", "India"),
    ("AP", "Pakistan"),
    ("4S", "Sri Lanka"),
    ("S2", "Bangladesh"),
    ("9N", "Nepal"),
    ("VK", "Australia"),
    ("AX", "Australia"),
    ("VH", "Australia"),
    ("VI", "Australia"),
    ("VJ", "Australia"),
    ("VL", "Australia"),
    ("VM", "Australia"),
    ("VN", "Australia"),
    ("VZ", "Australia"),
    ("ZL", "New Zealand"),
    ("ZK", "New Zealand"),
    ("ZM", "New Zealand"),
    ("E5", "Cook Islands"),
    ("3D2", "Fiji"),
    ("FK", "New Caledonia"),
    ("FO", "French Polynesia"),
    ("P2", "Papua New Guinea"),
];

/// Looks up city and state online, with a session cache. Blocking: call
/// it off the async runtime.
pub struct Lookup {
    cache: Mutex<HashMap<String, CallInfo>>,
    agent: ureq::Agent,
    qrz: Mutex<Qrz>,
}

#[derive(Default)]
struct Qrz {
    user: String,
    password: String,
    key: Option<String>,
    /// Why the last sign-in failed, so it isn't retried on every lookup.
    failed: Option<String>,
}

const QRZ_URL: &str = "https://xmldata.qrz.com/xml/current/";
const AGENT: &str = concat!("ic9700-dstar-", env!("CARGO_PKG_VERSION"));

impl Default for Lookup {
    fn default() -> Self {
        Self::new()
    }
}

impl Lookup {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(4))
                .timeout(Duration::from_secs(6))
                .user_agent(concat!("ic9700-dstar/", env!("CARGO_PKG_VERSION")))
                .build(),
            qrz: Mutex::new(Qrz::default()),
        }
    }

    /// Sets (or with blanks, removes) the QRZ login. Clears the cache so
    /// stations are looked up again.
    pub fn set_qrz_login(&self, user: &str, password: &str) {
        let mut q = self.qrz.lock().unwrap();
        if q.user == user && q.password == password {
            return;
        }
        *q = Qrz {
            user: user.trim().to_string(),
            password: password.to_string(),
            ..Default::default()
        };
        drop(q);
        self.cache.lock().unwrap().clear();
    }

    pub fn has_qrz_login(&self) -> bool {
        let q = self.qrz.lock().unwrap();
        !q.user.is_empty() && !q.password.is_empty()
    }

    /// Signs in to QRZ and says what the account gives access to.
    pub fn qrz_test(&self) -> Result<String, String> {
        {
            let mut q = self.qrz.lock().unwrap();
            if q.user.is_empty() || q.password.is_empty() {
                return Err("enter your QRZ user name and password first".into());
            }
            q.key = None;
            q.failed = None;
        }
        let session = self.qrz_login()?;
        self.cache.lock().unwrap().clear();
        Ok(match session.sub_exp.as_deref() {
            Some(x) if x.to_ascii_lowercase().contains("non-subscriber") => {
                "Signed in, but this account has no XML Data subscription, so QRZ only gives name and country. Location and distance come from the free databases.".into()
            }
            Some(x) if !x.is_empty() => format!("Signed in. XML Data subscription until {x}."),
            _ => "Signed in.".into(),
        })
    }

    fn qrz_login(&self) -> Result<QrzSession, String> {
        let (user, password) = {
            let q = self.qrz.lock().unwrap();
            (q.user.clone(), q.password.clone())
        };
        let text = self
            .agent
            .get(QRZ_URL)
            .query("username", &user)
            .query("password", &password)
            .query("agent", AGENT)
            .call()
            .map_err(|e| format!("couldn't reach QRZ: {}", http_error(e)))?
            .into_string()
            .map_err(|e| format!("couldn't read QRZ's answer: {e}"))?;
        let session = QrzSession::parse(&text);
        let mut q = self.qrz.lock().unwrap();
        match &session.key {
            Some(k) => {
                q.key = Some(k.clone());
                q.failed = None;
                Ok(session)
            }
            None => {
                let why = session
                    .error
                    .clone()
                    .unwrap_or_else(|| "QRZ did not sign you in".into());
                q.failed = Some(why.clone());
                Err(format!("QRZ: {why}"))
            }
        }
    }

    /// The station's QRZ record, signing in (again) when needed.
    fn qrz(&self, call: &str) -> Option<CallInfo> {
        let key = {
            let q = self.qrz.lock().unwrap();
            if q.user.is_empty() || q.password.is_empty() || q.failed.is_some() {
                return None;
            }
            q.key.clone()
        };
        let key = match key {
            Some(k) => k,
            None => self.qrz_login().ok()?.key?,
        };
        let ask = |key: &str| -> Option<String> {
            self.agent
                .get(QRZ_URL)
                .query("s", key)
                .query("callsign", call)
                .call()
                .ok()?
                .into_string()
                .ok()
        };
        let mut text = ask(&key)?;
        let session = QrzSession::parse(&text);
        if session.key.is_none() {
            // The session timed out or the key went bad: sign in again once.
            self.qrz.lock().unwrap().key = None;
            let key = self.qrz_login().ok()?.key?;
            text = ask(&key)?;
        }
        qrz_record(&text)
    }

    pub fn lookup(&self, call: &str, online: bool) -> CallInfo {
        let base = base_call(call);
        if base.is_empty() {
            return CallInfo::default();
        }
        if let Some(c) = self.cache.lock().unwrap().get(&base) {
            return c.clone();
        }
        let mut info = CallInfo {
            callsign: base.clone(),
            country: country_for(call).map(str::to_string),
            ..Default::default()
        };
        // Only plain callsigns go into a web address.
        let plain = base.len() <= 10 && base.chars().all(|c| c.is_ascii_alphanumeric());
        if online && plain {
            if let Some(q) = self.qrz(&base) {
                info.name = q.name;
                info.grid = q.grid;
                info.lat = q.lat;
                info.lon = q.lon;
                info.city = q.city;
                info.state = q.state;
                if q.country.is_some() {
                    info.country = q.country;
                }
                info.source = Some("QRZ.com".into());
            }
        }
        if online && plain && info.city.is_none() && info.state.is_none() {
            if let Some((city, state, country, source)) =
                self.radioid(&base).or_else(|| self.hamdb(&base))
            {
                info.city = city;
                info.state = state;
                if info.country.is_none() {
                    info.country = country;
                }
                info.source = Some(source.into());
            }
        }
        // No coordinates yet: HamDB has them for US and Canadian stations.
        if online && plain && info.lat.is_none() && info.grid.is_none() {
            if let Some((grid, lat, lon)) = self.hamdb_position(&base) {
                info.grid = grid;
                info.lat = lat;
                info.lon = lon;
            }
        }
        self.cache.lock().unwrap().insert(base, info.clone());
        info
    }

    #[allow(clippy::type_complexity)]
    fn radioid(
        &self,
        call: &str,
    ) -> Option<(Option<String>, Option<String>, Option<String>, &'static str)> {
        let v: serde_json::Value = self
            .agent
            .get("https://radioid.net/api/dmr/user/")
            .query("callsign", call)
            .call()
            .ok()?
            .into_string()
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())?;
        let r = v.get("results")?.as_array()?.first()?;
        let s = |k: &str| {
            r.get(k)
                .and_then(|x| x.as_str())
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
        };
        Some((s("city"), s("state"), s("country"), "RadioID.net"))
    }

    #[allow(clippy::type_complexity)]
    fn hamdb(
        &self,
        call: &str,
    ) -> Option<(Option<String>, Option<String>, Option<String>, &'static str)> {
        let url = format!("https://api.hamdb.org/{call}/json/ic9700-dstar");
        let v: serde_json::Value = self
            .agent
            .get(&url)
            .call()
            .ok()?
            .into_string()
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())?;
        let c = v.get("hamdb")?.get("callsign")?;
        let s = |k: &str| {
            c.get(k)
                .and_then(|x| x.as_str())
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty() && x != "NOT_FOUND")
        };
        // HamDB answers NOT_FOUND in every field for unknown calls.
        s("call")?;
        Some((
            s("addr2").map(|x: String| title_case(&x)),
            s("state"),
            s("country"),
            "HamDB",
        ))
    }
}

impl Lookup {
    /// Grid square and coordinates from HamDB (US and Canadian licences).
    fn hamdb_position(&self, call: &str) -> Option<(Option<String>, Option<f64>, Option<f64>)> {
        let url = format!("https://api.hamdb.org/{call}/json/ic9700-dstar");
        let v: serde_json::Value = self
            .agent
            .get(&url)
            .call()
            .ok()?
            .into_string()
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())?;
        let c = v.get("hamdb")?.get("callsign")?;
        let s = |k: &str| {
            c.get(k)
                .and_then(|x| x.as_str())
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty() && x != "NOT_FOUND")
        };
        s("call")?;
        let lat = s("lat").and_then(|x| x.parse::<f64>().ok());
        let lon = s("lon").and_then(|x| x.parse::<f64>().ok());
        let pos = match (lat, lon) {
            (Some(a), Some(o)) => crate::geo::Position::new(a, o),
            _ => None,
        };
        let grid = s("grid").filter(|g| crate::geo::grid_to_position(g).is_some());
        if pos.is_none() && grid.is_none() {
            return None;
        }
        Some((grid, pos.map(|p| p.lat), pos.map(|p| p.lon)))
    }
}

/// An HTTP error without the request address, which can hold the password.
fn http_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(t) => t.kind().to_string(),
    }
}

/// The Session part of a QRZ answer.
#[derive(Debug, Default, PartialEq)]
struct QrzSession {
    key: Option<String>,
    error: Option<String>,
    sub_exp: Option<String>,
}

impl QrzSession {
    fn parse(xml: &str) -> QrzSession {
        let session = xml_tag(xml, "Session").unwrap_or_default();
        QrzSession {
            key: xml_tag(&session, "Key"),
            error: xml_tag(&session, "Error"),
            sub_exp: xml_tag(&session, "SubExp"),
        }
    }
}

/// The Callsign part of a QRZ answer, if it found the station.
fn qrz_record(xml: &str) -> Option<CallInfo> {
    let c = xml_tag(xml, "Callsign")?;
    let f = |k: &str| xml_tag(&c, k);
    let call = f("call")?;
    let name = [f("fname"), f("name")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    let lat = f("lat").and_then(|x| x.parse::<f64>().ok());
    let lon = f("lon").and_then(|x| x.parse::<f64>().ok());
    let pos = match (lat, lon) {
        (Some(a), Some(o)) => crate::geo::Position::new(a, o),
        _ => None,
    };
    Some(CallInfo {
        callsign: call,
        country: f("country"),
        state: f("state"),
        city: f("addr2"),
        name: Some(name).filter(|n| !n.is_empty()),
        grid: f("grid").filter(|g| crate::geo::grid_to_position(g).is_some()),
        lat: pos.map(|p| p.lat),
        lon: pos.map(|p| p.lon),
        source: Some("QRZ.com".into()),
    })
}

/// The text inside the first <tag>...</tag>, with entities decoded.
/// QRZ's answers are flat and simple enough not to need an XML parser.
fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    let v = xml[start..end]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    let v = v.trim().to_string();
    (!v.is_empty()).then_some(v)
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qrz_answers() {
        let login = r#"<?xml version="1.0" ?>
<QRZDatabase version="1.34" xmlns="http://xmldata.qrz.com">
  <Session>
    <Key>2331uf894c4bd29f3923f3bacf02c532d7bd9</Key>
    <Count>123</Count>
    <SubExp>Wed Jan 1 12:34:03 2027</SubExp>
    <GMTime>Sun Dec  7 22:21:14 2026</GMTime>
  </Session>
</QRZDatabase>"#;
        let s = QrzSession::parse(login);
        assert_eq!(
            s.key.as_deref(),
            Some("2331uf894c4bd29f3923f3bacf02c532d7bd9")
        );
        assert_eq!(s.sub_exp.as_deref(), Some("Wed Jan 1 12:34:03 2027"));
        assert_eq!(s.error, None);

        let bad = "<QRZDatabase><Session><Error>Username/password incorrect</Error></Session></QRZDatabase>";
        let s = QrzSession::parse(bad);
        assert_eq!(s.key, None);
        assert_eq!(s.error.as_deref(), Some("Username/password incorrect"));

        let rec = r#"<QRZDatabase><Callsign>
  <call>N0CALL</call><fname>Pat &amp; Sam</fname><name>Example</name>
  <addr2>Springfield</addr2><state>VA</state><country>United States</country>
  <lat>38.789</lat><lon>-77.187</lon><grid>FM18jt</grid>
</Callsign><Session><Key>abc</Key></Session></QRZDatabase>"#;
        let c = qrz_record(rec).unwrap();
        assert_eq!(c.callsign, "N0CALL");
        assert_eq!(c.name.as_deref(), Some("Pat & Sam Example"));
        assert_eq!(c.city.as_deref(), Some("Springfield"));
        assert_eq!(c.grid.as_deref(), Some("FM18jt"));
        assert_eq!(c.lat, Some(38.789));
        assert_eq!(c.lon, Some(-77.187));

        let missing = "<QRZDatabase><Session><Error>Not found: N0CALL</Error><Key>abc</Key></Session></QRZDatabase>";
        assert!(qrz_record(missing).is_none());
        assert_eq!(QrzSession::parse(missing).key.as_deref(), Some("abc"));
    }

    #[test]
    fn countries_from_prefixes() {
        assert_eq!(country_for("N0CALL"), Some("United States"));
        assert_eq!(country_for("M9KKB"), Some("England"));
        assert_eq!(country_for("M0HPL"), Some("England"));
        assert_eq!(country_for("MM0ABC"), Some("Scotland"));
        assert_eq!(country_for("2E0XYZ"), Some("England"));
        assert_eq!(country_for("VK2XYZ"), Some("Australia"));
        assert_eq!(country_for("VE3ABC"), Some("Canada"));
        assert_eq!(country_for("DL1ABC"), Some("Germany"));
        assert_eq!(country_for("KH6ABC"), Some("Hawaii"));
        assert_eq!(country_for("EA8/G4ABC"), Some("Canary Islands"));
        assert_eq!(country_for("G4ABC/P"), Some("England"));
        assert_eq!(country_for("IZ9ABC"), Some("Sicily"));
        assert_eq!(country_for("JA1XYZ"), Some("Japan"));
    }

    #[test]
    fn base_calls() {
        assert_eq!(base_call("M9KKB   D"), "M9KKB");
        assert_eq!(base_call("EA8/G4ABC"), "G4ABC");
        assert_eq!(base_call("G4ABC/P"), "G4ABC");
        assert_eq!(base_call("n0call"), "N0CALL");
    }

    #[test]
    fn titles() {
        assert_eq!(title_case("NEWINGTON"), "Newington");
        assert_eq!(title_case("SAN JOSE"), "San Jose");
    }
}
