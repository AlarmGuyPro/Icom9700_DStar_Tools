//! Positions: reading them from what radios send (NMEA sentences and
//! D-PRS/APRS reports), Maidenhead grid squares, and the distance and
//! bearing between two places.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
}

impl Position {
    pub fn new(lat: f64, lon: f64) -> Option<Position> {
        let ok = lat.is_finite()
            && lon.is_finite()
            && (-90.0..=90.0).contains(&lat)
            && (-180.0..=180.0).contains(&lon)
            // 0,0 is what a GPS with no fix often reports.
            && !(lat == 0.0 && lon == 0.0);
        ok.then_some(Position { lat, lon })
    }
}

const EARTH_RADIUS_KM: f64 = 6371.0088;
pub const KM_PER_MILE: f64 = 1.609344;

/// Great-circle distance in kilometres.
pub fn distance_km(a: Position, b: Position) -> f64 {
    let (la1, la2) = (a.lat.to_radians(), b.lat.to_radians());
    let dla = la2 - la1;
    let dlo = (b.lon - a.lon).to_radians();
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * h.sqrt().min(1.0).asin()
}

/// Initial bearing from a to b, degrees clockwise from true north (0..360).
pub fn bearing_deg(a: Position, b: Position) -> f64 {
    let (la1, la2) = (a.lat.to_radians(), b.lat.to_radians());
    let dlo = (b.lon - a.lon).to_radians();
    let y = dlo.sin() * la2.cos();
    let x = la1.cos() * la2.sin() - la1.sin() * la2.cos() * dlo.cos();
    (y.atan2(x).to_degrees() + 360.0) % 360.0
}

/// The centre of a Maidenhead grid square (4, 6 or 8 characters).
pub fn grid_to_position(grid: &str) -> Option<Position> {
    let g: Vec<u8> = grid.trim().bytes().collect();
    if !matches!(g.len(), 4 | 6 | 8) {
        return None;
    }
    let up = |b: u8| b.to_ascii_uppercase();
    let (f0, f1) = (up(g[0]), up(g[1]));
    if !(b'A'..=b'R').contains(&f0) || !(b'A'..=b'R').contains(&f1) {
        return None;
    }
    if !g[2].is_ascii_digit() || !g[3].is_ascii_digit() {
        return None;
    }
    let mut lon = (f0 - b'A') as f64 * 20.0 - 180.0 + (g[2] - b'0') as f64 * 2.0;
    let mut lat = (f1 - b'A') as f64 * 10.0 - 90.0 + (g[3] - b'0') as f64;
    let (mut w, mut h) = (2.0, 1.0);
    if g.len() >= 6 {
        let (s0, s1) = (up(g[4]), up(g[5]));
        if !(b'A'..=b'X').contains(&s0) || !(b'A'..=b'X').contains(&s1) {
            return None;
        }
        w /= 24.0;
        h /= 24.0;
        lon += (s0 - b'A') as f64 * w;
        lat += (s1 - b'A') as f64 * h;
    }
    if g.len() == 8 {
        if !g[6].is_ascii_digit() || !g[7].is_ascii_digit() {
            return None;
        }
        w /= 10.0;
        h /= 10.0;
        lon += (g[6] - b'0') as f64 * w;
        lat += (g[7] - b'0') as f64 * h;
    }
    Position::new(lat + h / 2.0, lon + w / 2.0)
}

/// The 6-character grid square a position is in, e.g. "FM18lv".
pub fn position_to_grid(p: Position) -> String {
    let lon = (p.lon + 180.0).clamp(0.0, 359.999_999);
    let lat = (p.lat + 90.0).clamp(0.0, 179.999_999);
    let a = (lon / 20.0) as u8;
    let b = (lat / 10.0) as u8;
    let c = ((lon % 20.0) / 2.0) as u8;
    let d = (lat % 10.0) as u8;
    let e = ((lon % 2.0) * 12.0) as u8;
    let f = ((lat % 1.0) * 24.0) as u8;
    format!(
        "{}{}{}{}{}{}",
        (b'A' + a) as char,
        (b'A' + b) as char,
        (b'0' + c) as char,
        (b'0' + d) as char,
        (b'a' + e) as char,
        (b'a' + f) as char
    )
}

/// A place typed by the user: a grid square, or "lat, lon" in decimal
/// degrees (south and west negative).
pub fn parse_location(s: &str) -> Option<Position> {
    let s = s.trim();
    if let Some(p) = grid_to_position(s) {
        return Some(p);
    }
    let parts: Vec<&str> = s
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 2 {
        return None;
    }
    Position::new(parts[0].parse().ok()?, parts[1].parse().ok()?)
}

/// "ddmm.mm" or "dddmm.mm" with a hemisphere letter, as NMEA and APRS
/// write them.
fn dm(value: &str, hemi: &str, deg_digits: usize) -> Option<f64> {
    let v = value.trim();
    if v.len() < deg_digits + 2 || !v.is_ascii() {
        return None;
    }
    let deg: f64 = v[..deg_digits].parse().ok()?;
    // APRS may blank low digits with spaces for position ambiguity.
    let min: f64 = v[deg_digits..].replace(' ', "0").parse().ok()?;
    if min >= 60.0 {
        return None;
    }
    let x = deg + min / 60.0;
    match hemi.trim() {
        "N" | "E" => Some(x),
        "S" | "W" => Some(-x),
        _ => None,
    }
}

/// A position from one NMEA sentence ($GPRMC, $GPGGA, $GNRMC ...), when
/// it reports a valid fix. The checksum is checked when present.
pub fn parse_nmea(line: &str) -> Option<Position> {
    let line = line.trim();
    let body = line.strip_prefix('$')?;
    let body = match body.split_once('*') {
        Some((b, sum)) => {
            let want = u8::from_str_radix(sum.get(..2)?, 16).ok()?;
            if b.bytes().fold(0u8, |a, x| a ^ x) != want {
                return None;
            }
            b
        }
        None => body,
    };
    let f: Vec<&str> = body.split(',').collect();
    let kind = f.first()?.get(2..)?;
    match kind {
        "RMC" if f.len() >= 7 && f[2] == "A" => {
            Position::new(dm(f[3], f[4], 2)?, dm(f[5], f[6], 3)?)
        }
        "GGA" if f.len() >= 7 && f[6] != "0" && !f[6].is_empty() => {
            Position::new(dm(f[2], f[3], 2)?, dm(f[4], f[5], 3)?)
        }
        "GLL" if f.len() >= 5 && f.get(6).is_none_or(|s| *s != "V") => {
            Position::new(dm(f[1], f[2], 2)?, dm(f[3], f[4], 3)?)
        }
        _ => None,
    }
}

/// A position from a D-PRS / APRS report such as
/// `$$CRC6F5E,KQ4WLR>API970,DSTAR*:!3854.47N/07702.00W>`.
/// Only the plain (uncompressed) position format is read.
pub fn parse_aprs(line: &str) -> Option<Position> {
    let (_, info) = line.split_once(':')?;
    let b = info.as_bytes();
    let start = match b.first()? {
        b'!' | b'=' => 1,
        b'/' | b'@' => 8,
        _ => return None,
    };
    let p = info.get(start..start + 19)?;
    if !p.is_ascii() {
        return None;
    }
    Position::new(dm(&p[0..7], &p[7..8], 2)?, dm(&p[9..17], &p[17..18], 3)?)
}

/// A position from one line of D-STAR GPS data, whichever format it is.
pub fn parse_gps_line(line: &str) -> Option<Position> {
    let l = line.trim();
    if l.starts_with("$$CRC") || l.contains('>') && l.contains(':') {
        parse_aprs(l)
    } else if l.starts_with('$') {
        parse_nmea(l)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn distance_and_bearing() {
        // Washington DC to London: about 5,900 km, heading north-east.
        let dc = Position::new(38.9072, -77.0369).unwrap();
        let london = Position::new(51.5074, -0.1278).unwrap();
        assert!(near(distance_km(dc, london), 5900.0, 20.0));
        assert!(near(bearing_deg(dc, london), 49.0, 1.5));
        assert!(near(distance_km(dc, dc), 0.0, 1e-9));
        // Due east along the equator.
        let a = Position::new(0.0, 10.0).unwrap();
        let b = Position::new(0.0, 11.0).unwrap();
        assert!(near(bearing_deg(a, b), 90.0, 1e-6));
    }

    #[test]
    fn grid_squares() {
        let p = grid_to_position("FM18lv").unwrap();
        assert!(near(p.lat, 38.896, 0.03) && near(p.lon, -77.04, 0.05));
        assert_eq!(position_to_grid(p), "FM18lv");
        assert_eq!(
            position_to_grid(grid_to_position("IO91wm").unwrap()),
            "IO91wm"
        );
        assert!(grid_to_position("FM18").is_some());
        assert!(grid_to_position("FM18lv22").is_some());
        assert!(grid_to_position("ZZ99").is_none());
        assert!(grid_to_position("FM1").is_none());
        assert!(grid_to_position("FM18zz").is_none());
    }

    #[test]
    fn typed_locations() {
        assert!(parse_location("FM18lv").is_some());
        let p = parse_location("38.9, -77.03").unwrap();
        assert!(near(p.lat, 38.9, 1e-9) && near(p.lon, -77.03, 1e-9));
        assert!(parse_location("38.9 -77.03").is_some());
        assert!(parse_location("95, 10").is_none());
        assert!(parse_location("hello").is_none());
        assert!(parse_location("").is_none());
    }

    #[test]
    fn nmea_sentences() {
        let rmc = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";
        let p = parse_nmea(rmc).unwrap();
        assert!(near(p.lat, 48.1173, 1e-4) && near(p.lon, 11.5167, 1e-4));
        let gga = "$GPGGA,123519,4807.038,N,01131.000,W,1,08,0.9,545.4,M,46.9,M,,";
        let p = parse_nmea(gga).unwrap();
        assert!(near(p.lon, -11.5167, 1e-4));
        // Bad checksum, no fix, void RMC.
        assert!(
            parse_nmea("$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*00")
                .is_none()
        );
        assert!(parse_nmea("$GPGGA,123519,4807.038,N,01131.000,W,0,00,,,M,,M,,").is_none());
        assert!(parse_nmea("$GPRMC,123519,V,4807.038,N,01131.000,E,,,230394,,").is_none());
        assert!(parse_nmea("$GPRMC,1").is_none());
    }

    #[test]
    fn aprs_reports() {
        let p = parse_aprs("$$CRC6F5E,N0CALL>API970,DSTAR*:!3854.47N/07702.00W>Test").unwrap();
        assert!(near(p.lat, 38.9078, 1e-4) && near(p.lon, -77.0333, 1e-4));
        let p = parse_aprs("N0CALL>API970:/092345z3854.47S/07702.00E-").unwrap();
        assert!(p.lat < 0.0 && p.lon > 0.0);
        assert!(parse_aprs("N0CALL>API970:>status only").is_none());
        assert!(parse_aprs("N0CALL>API:!38").is_none());
        assert!(parse_gps_line("$$CRC6F5E,N0CALL>API970,DSTAR*:!3854.47N/07702.00W>").is_some());
        assert!(parse_gps_line(
            "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A"
        )
        .is_some());
        assert!(parse_gps_line("hello").is_none());
    }

    #[test]
    fn no_fix_is_not_a_place() {
        assert!(Position::new(0.0, 0.0).is_none());
        assert!(Position::new(f64::NAN, 1.0).is_none());
        assert!(Position::new(91.0, 1.0).is_none());
    }
}
