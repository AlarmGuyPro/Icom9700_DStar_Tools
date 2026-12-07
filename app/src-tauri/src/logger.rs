//! Sends a contact to a logging program over UDP, when you press Log on
//! the Recently Heard list.
//!
//! Two formats, so most loggers can take it:
//! * `wsjtx`: the WSJT-X "Logged ADIF" message (type 12), which Log4OM,
//!   HRD Logbook (through JTAlert), JTAlert and GridTracker listen for,
//!   normally on port 2237.
//! * `adif`: the ADIF record alone as one UDP datagram, for loggers with an
//!   "ADIF over UDP" input (Log4OM, HRD Logbook's port 2333, others).

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};

use dstar_engine::geo::{self, Position};
use serde::Deserialize;

/// A contact as the interface sends it.
#[derive(Debug, Clone, Deserialize)]
pub struct Contact {
    pub call: String,
    pub start_ms: i64,
    pub end_ms: i64,
    /// "REF030 C"
    pub reflector: Option<String>,
    pub country: Option<String>,
    pub state: Option<String>,
    pub city: Option<String>,
    /// The station's D-STAR text message.
    pub text: Option<String>,
    /// The operator's name (from QRZ).
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub grid: Option<String>,
    /// Where the station is: from its GPS data, else its QRZ/HamDB record.
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
}

/// An ADIF location: "XDDD MM.MMM" with X one of N, S, E, W.
fn adif_location(v: f64, lat: bool) -> String {
    let x = match (lat, v < 0.0) {
        (true, false) => 'N',
        (true, true) => 'S',
        (false, false) => 'E',
        (false, true) => 'W',
    };
    let a = v.abs();
    let deg = a.trunc();
    let min = (a - deg) * 60.0;
    format!("{x}{:03} {:06.3}", deg as u32, min.min(59.999))
}

/// UTC date (YYYYMMDD) and time (HHMMSS) for a Unix time in milliseconds.
fn date_time(ms: i64) -> (String, String) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        format!("{y:04}{m:02}{d:02}"),
        format!("{:02}{:02}{:02}", tod / 3600, tod % 3600 / 60, tod % 60),
    )
}

/// Text safe for an ADIF field: no control characters or angle brackets.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && *c != '<' && *c != '>')
        .collect::<String>()
        .trim()
        .to_string()
}

fn field(out: &mut String, name: &str, value: &str) {
    let v = clean(value);
    if !v.is_empty() {
        out.push_str(&format!("<{name}:{}>{v} ", v.len()));
    }
}

/// The ADIF record for a contact, ending in `<EOR>`.
pub fn adif_record(c: &Contact, my_call: &str, my_pos: Option<Position>) -> Result<String, String> {
    let call = dstar_engine::lookup::base_call(&c.call);
    if call.len() < 3 || call.len() > 12 || !call.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        return Err(format!(
            "\"{}\" doesn't look like a callsign",
            c.call.trim()
        ));
    }
    let (date_on, time_on) = date_time(c.start_ms);
    let (date_off, time_off) = date_time(c.end_ms.max(c.start_ms));
    let mut r = String::new();
    field(&mut r, "CALL", &call);
    field(&mut r, "QSO_DATE", &date_on);
    field(&mut r, "TIME_ON", &time_on);
    field(&mut r, "QSO_DATE_OFF", &date_off);
    field(&mut r, "TIME_OFF", &time_off);
    field(&mut r, "MODE", "DIGITALVOICE");
    field(&mut r, "SUBMODE", "DSTAR");
    field(&mut r, "RST_SENT", "59");
    field(&mut r, "RST_RCVD", "59");
    field(&mut r, "PROP_MODE", "INTERNET");
    field(&mut r, "STATION_CALLSIGN", &my_call.to_ascii_uppercase());
    if let Some(v) = &c.country {
        field(&mut r, "COUNTRY", v);
    }
    if let Some(v) = &c.state {
        field(&mut r, "STATE", v);
    }
    let qth = [c.city.as_deref(), c.state.as_deref()]
        .into_iter()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    field(&mut r, "QTH", &qth);
    if let Some(v) = &c.name {
        field(&mut r, "NAME", v);
    }
    let pos = match (c.lat, c.lon) {
        (Some(a), Some(o)) => Position::new(a, o),
        _ => None,
    }
    .or_else(|| c.grid.as_deref().and_then(geo::grid_to_position));
    let grid = c
        .grid
        .clone()
        .filter(|g| geo::grid_to_position(g).is_some())
        .or_else(|| pos.map(geo::position_to_grid));
    if let Some(g) = &grid {
        field(&mut r, "GRIDSQUARE", g);
    }
    if let Some(p) = pos {
        field(&mut r, "LAT", &adif_location(p.lat, true));
        field(&mut r, "LON", &adif_location(p.lon, false));
    }
    if let Some(me) = my_pos {
        field(&mut r, "MY_GRIDSQUARE", &geo::position_to_grid(me));
        if let Some(p) = pos {
            // ADIF distances are in kilometres.
            field(
                &mut r,
                "DISTANCE",
                &format!("{:.0}", geo::distance_km(me, p)),
            );
        }
    }
    let mut comment = String::from("D-STAR");
    if let Some(refl) = c.reflector.as_deref().filter(|s| !s.trim().is_empty()) {
        comment.push_str(&format!(" via {}", refl.trim()));
    }
    if let Some(t) = c.text.as_deref().filter(|s| !s.trim().is_empty()) {
        comment.push_str(&format!(" | {}", t.trim()));
    }
    field(&mut r, "COMMENT", &comment);
    r.push_str("<EOR>");
    Ok(r)
}

/// A Qt QByteArray as WSJT-X writes it: big-endian length, then bytes.
fn qbytes(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// The WSJT-X "Logged ADIF" message (schema 2, type 12).
pub fn wsjtx_logged_adif(record: &str) -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(&0xADBC_CBDAu32.to_be_bytes());
    m.extend_from_slice(&2u32.to_be_bytes());
    m.extend_from_slice(&12u32.to_be_bytes());
    qbytes(&mut m, "IC9700-DSTAR");
    let adif = format!("\n<adif_ver:5>3.1.0\n<programid:12>IC9700-DSTAR\n<EOH>\n{record}\n");
    qbytes(&mut m, &adif);
    m
}

fn logger_addr(host: &str, port: u16) -> Result<SocketAddrV4, String> {
    let ip: Ipv4Addr = if host.trim().eq_ignore_ascii_case("localhost") {
        Ipv4Addr::LOCALHOST
    } else {
        host.trim()
            .parse()
            .map_err(|_| format!("\"{host}\" is not an IPv4 address"))?
    };
    if port == 0 {
        return Err("choose the logger's UDP port".into());
    }
    Ok(SocketAddrV4::new(ip, port))
}

fn packet(record: String, format: &str) -> Vec<u8> {
    if format == "adif" {
        record.into_bytes()
    } else {
        wsjtx_logged_adif(&record)
    }
}

/// Sends the contact; returns the address it went to.
pub fn send(
    c: &Contact,
    my_call: &str,
    host: &str,
    port: u16,
    format: &str,
    my_pos: Option<Position>,
) -> Result<String, String> {
    let to = logger_addr(host, port)?;
    let record = adif_record(c, my_call, my_pos)?;
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.send_to(&packet(record, format), to)
        .map_err(|e| e.to_string())?;
    Ok(to.to_string())
}

/// The callsign a test contact is logged under.
pub const TEST_CALL: &str = "N0CALL";

/// Checks something is listening at the logger's address, then sends it a
/// test contact for N0CALL. UDP has no replies, but when nothing listens
/// on the port the computer at that address answers "port unreachable",
/// which shows up here as a refused connection.
pub fn test(
    host: &str,
    port: u16,
    format: &str,
    my_call: &str,
    now_ms: i64,
) -> Result<String, String> {
    let to = logger_addr(host, port)?;
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.connect(to)
        .map_err(|e| format!("can't reach {to}: {e}"))?;
    let c = Contact {
        call: TEST_CALL.into(),
        start_ms: now_ms,
        end_ms: now_ms,
        reflector: None,
        country: None,
        state: None,
        city: None,
        text: Some("Test from IC9700-DSTAR, delete me".into()),
        name: None,
        grid: None,
        lat: None,
        lon: None,
    };
    let my = if my_call.trim().is_empty() {
        TEST_CALL
    } else {
        my_call
    };
    let record = adif_record(&c, my, None)?;
    let refused = |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset
        )
    };
    let nobody = || {
        format!(
            "Nothing is listening on {to}. Check the logging program is running and its UDP input is turned on and set to port {port}."
        )
    };
    // A first, empty-handed datagram finds out whether the port is open
    // before anything is logged.
    let probe = if format == "adif" {
        b"<adif_ver:5>3.1.0 <programid:12>IC9700-DSTAR <EOH>".to_vec()
    } else {
        wsjtx_heartbeat()
    };
    match sock.send(&probe) {
        Err(e) if refused(&e) => return Err(nobody()),
        Err(e) => return Err(format!("couldn't send to {to}: {e}")),
        Ok(_) => {}
    }
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(600)));
    let mut buf = [0u8; 1500];
    if let Err(e) = sock.recv(&mut buf) {
        if refused(&e) {
            return Err(nobody());
        }
    }
    match sock.send(&packet(record, format)) {
        Err(e) if refused(&e) => Err(nobody()),
        Err(e) => Err(format!("couldn't send to {to}: {e}")),
        Ok(_) => Ok(format!(
            "Sent a test contact with {TEST_CALL} to {to}. It should now be in your log; delete it there afterwards. If it isn't, check the logger's UDP settings and the format chosen here."
        )),
    }
}

/// The WSJT-X Heartbeat message (type 0), which announces a program to
/// whatever listens without logging anything.
fn wsjtx_heartbeat() -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(&0xADBC_CBDAu32.to_be_bytes());
    m.extend_from_slice(&2u32.to_be_bytes());
    m.extend_from_slice(&0u32.to_be_bytes());
    qbytes(&mut m, "IC9700-DSTAR");
    m.extend_from_slice(&3u32.to_be_bytes());
    qbytes(&mut m, env!("CARGO_PKG_VERSION"));
    qbytes(&mut m, "");
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact() -> Contact {
        Contact {
            call: "w9ebb d".into(),
            // 2026-12-07 15:21:23 UTC
            start_ms: 1_796_656_883_000,
            end_ms: 1_796_656_901_000,
            reflector: Some("REF030 C".into()),
            country: Some("United States".into()),
            state: Some("Ohio".into()),
            city: Some("Akron".into()),
            text: Some("Bob <in> Akron".into()),
            name: None,
            grid: None,
            lat: None,
            lon: None,
        }
    }

    #[test]
    fn dates_are_utc() {
        assert_eq!(date_time(0), ("19700101".into(), "000000".into()));
        assert_eq!(
            date_time(1_796_656_883_000),
            ("20261207".into(), "152123".into())
        );
        assert_eq!(date_time(951_782_400_000).0, "20000229");
    }

    #[test]
    fn builds_an_adif_record() {
        let r = adif_record(&contact(), "n0call", None).unwrap();
        assert!(r.starts_with("<CALL:5>W9EBB "));
        assert!(r.contains("<QSO_DATE:8>20261207 <TIME_ON:6>152123 "));
        assert!(r.contains("<TIME_OFF:6>152141 "));
        assert!(r.contains("<MODE:12>DIGITALVOICE <SUBMODE:5>DSTAR "));
        assert!(r.contains("<STATION_CALLSIGN:6>N0CALL "));
        assert!(r.contains("<QTH:11>Akron, Ohio "));
        assert!(r.contains(">D-STAR via REF030 C | Bob in Akron "));
        assert!(r.ends_with("<EOR>"));
    }

    #[test]
    fn adds_location_and_distance() {
        let mut c = contact();
        c.name = Some("Pat Example".into());
        c.lat = Some(41.0814);
        c.lon = Some(-81.519);
        let me = geo::grid_to_position("FM18lv");
        let r = adif_record(&c, "N0CALL", me).unwrap();
        assert!(r.contains("<NAME:11>Pat Example "));
        assert!(r.contains("<GRIDSQUARE:6>EN91fb "), "{r}");
        assert!(r.contains("<LAT:11>N041 04.884 "), "{r}");
        assert!(r.contains("<LON:11>W081 31.140 "), "{r}");
        assert!(r.contains("<MY_GRIDSQUARE:6>FM18lv "));
        // Akron is about 455 km from Washington DC.
        let d: f64 = r.split("<DISTANCE:3>").nth(1).unwrap()[..3]
            .parse()
            .unwrap();
        assert!((440.0..470.0).contains(&d), "{d}");
        // A grid square alone still gives a distance.
        c.lat = None;
        c.lon = None;
        c.grid = Some("EN91".into());
        let r = adif_record(&c, "N0CALL", me).unwrap();
        assert!(r.contains("<GRIDSQUARE:4>EN91 ") && r.contains("<DISTANCE:"));
    }

    #[test]
    fn refuses_something_that_is_not_a_callsign() {
        let mut c = contact();
        c.call = "<script>".into();
        assert!(adif_record(&c, "N0CALL", None).is_err());
    }

    #[test]
    fn wsjtx_message_has_the_header_and_record() {
        let m = wsjtx_logged_adif("<CALL:5>W9EBB <EOR>");
        assert_eq!(&m[..12], &[0xAD, 0xBC, 0xCB, 0xDA, 0, 0, 0, 2, 0, 0, 0, 12]);
        let id_len = u32::from_be_bytes(m[12..16].try_into().unwrap()) as usize;
        assert_eq!(&m[16..16 + id_len], b"IC9700-DSTAR");
        let rest = &m[16 + id_len..];
        let len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let adif = std::str::from_utf8(&rest[4..4 + len]).unwrap();
        assert!(adif.contains("<EOH>") && adif.contains("<CALL:5>W9EBB <EOR>"));
    }

    #[test]
    fn sends_to_a_listening_logger() {
        let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        send(&contact(), "N0CALL", "127.0.0.1", port, "adif", None).unwrap();
        let mut buf = [0u8; 2048];
        listener
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let (n, _) = listener.recv_from(&mut buf).unwrap();
        assert!(std::str::from_utf8(&buf[..n])
            .unwrap()
            .starts_with("<CALL:5>W9EBB"));
    }

    #[test]
    fn test_button_finds_a_listening_logger() {
        let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let msg = test("127.0.0.1", port, "wsjtx", "N0CALL", 1_796_656_883_000).unwrap();
        assert!(msg.contains("Sent a test contact"));
        listener
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let mut buf = [0u8; 2048];
        // The heartbeat first, then the contact.
        let (n, _) = listener.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[8..12], &[0, 0, 0, 0], "heartbeat type {:?}", &buf[..n]);
        let (n, _) = listener.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[8..12], &[0, 0, 0, 12]);
        assert!(String::from_utf8_lossy(&buf[..n]).contains("<CALL:6>N0CALL"));
    }

    #[test]
    fn test_button_says_when_nothing_listens() {
        // Take a free port, then close it so nothing listens there.
        let port = UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let r = test("127.0.0.1", port, "adif", "N0CALL", 0);
        assert!(r.unwrap_err().contains("Nothing is listening"));
    }
}
