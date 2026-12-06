//! "Download diagnostics": everything useful for troubleshooting in one zip.
//!
//! The zip holds the log folder (logs and the rolling packet recording),
//! the start-up log, settings.json (which has no password: that lives in
//! the keychain), the current status, heard list, notes, reflector list
//! sources, and a system summary. Packet recordings already have the radio
//! login redacted.

use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use dstar_engine::net::local_ipv4_toward;
use zip::write::SimpleFileOptions;

/// The subnet warning shown on Setup and logged on connect: the radio must
/// be reachable on the local network, and nearly every home network is a
/// /24, so different first three numbers almost always mean a typo.
pub fn subnet_warning(radio_ip: &str) -> Option<String> {
    let ip: Ipv4Addr = radio_ip.parse().ok()?;
    let pc = local_ipv4_toward(ip).ok()?;
    let (a, b) = (ip.octets(), pc.octets());
    if a[..3] == b[..3] {
        return None;
    }
    Some(format!(
        "The radio's address {ip} is not on the same network as this computer ({pc}). \
         Check the radio's IP on the radio: MENU > SET > Network > IP Address. \
         Usually only the last number differs, e.g. {}.{}.{}.x.",
        b[0], b[1], b[2]
    ))
}

pub struct Parts {
    pub log_dir: PathBuf,
    pub startup_log: PathBuf,
    pub settings_json: PathBuf,
    pub extra_file: PathBuf,
    pub json: Vec<(&'static str, String)>,
    pub system: String,
}

/// Writes the zip to `out_dir` and returns its path.
pub fn export(parts: &Parts, out_dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let stamp = chrono_stamp();
    let path = out_dir.join(format!("ic9700-dstar-diagnostics-{stamp}.zip"));
    let file = std::fs::File::create(&path)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let err = |e: zip::result::ZipError| std::io::Error::other(e.to_string());

    zip.start_file("system.txt", opts).map_err(err)?;
    zip.write_all(parts.system.as_bytes())?;
    for (name, body) in &parts.json {
        zip.start_file(*name, opts).map_err(err)?;
        zip.write_all(body.as_bytes())?;
    }
    for (name, src) in [
        ("startup.log", &parts.startup_log),
        ("settings.json", &parts.settings_json),
        ("reflectors-extra.txt", &parts.extra_file),
    ] {
        if let Ok(data) = std::fs::read(src) {
            zip.start_file(name, opts).map_err(err)?;
            zip.write_all(&data)?;
        }
    }
    if let Ok(entries) = std::fs::read_dir(&parts.log_dir) {
        let mut files: Vec<_> = entries.flatten().filter(|e| e.path().is_file()).collect();
        files.sort_by_key(|e| e.file_name());
        for e in files {
            // Files being written can change while read; take what is there.
            if let Ok(data) = std::fs::read(e.path()) {
                let name = format!("logs/{}", e.file_name().to_string_lossy());
                zip.start_file(name, opts).map_err(err)?;
                zip.write_all(&data)?;
            }
        }
    }
    zip.finish().map_err(err)?;
    Ok(path)
}

/// System summary for system.txt.
pub fn system_text(app_version: &str, radio_ip: &str, firmware: &str) -> String {
    let mut s = String::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    s += &format!("IC-9700 D-STAR app {app_version}\n");
    s += &format!("Created: {} (Unix {now})\n", chrono_stamp());
    s += &format!(
        "OS: {} {} ({})\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::consts::FAMILY
    );
    s += &format!("Radio IP: {radio_ip}\n");
    s += &format!("Radio firmware (as entered): {firmware}\n");
    match radio_ip.parse::<Ipv4Addr>() {
        Ok(ip) => match local_ipv4_toward(ip) {
            Ok(pc) => {
                s += &format!("This computer's address toward the radio: {pc}\n");
                s += &match subnet_warning(radio_ip) {
                    Some(w) => format!("Subnet check: WARNING: {w}\n"),
                    None => "Subnet check: same network\n".to_string(),
                };
            }
            Err(e) => s += &format!("No route to the radio: {e}\n"),
        },
        Err(_) => s += "Radio IP is not set or not valid\n",
    }
    s
}

/// Local-time-free UTC stamp, e.g. 2026-12-02_211913Z (no extra crates).
fn chrono_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days as i64);
    format!(
        "{y:04}-{m:02}-{d:02}_{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::civil_from_days(0), (1970, 1, 1));
        assert_eq!(super::civil_from_days(20_789), (2026, 12, 2));
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;

    #[test]
    fn writes_a_readable_zip_with_everything() {
        let root = std::env::temp_dir().join(format!("ic9700-diag-test-{}", std::process::id()));
        let logs = root.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("app.log"), "a log line\n").unwrap();
        std::fs::write(root.join("settings.json"), "{\"callsign\":\"N0CALL\"}").unwrap();
        let parts = Parts {
            log_dir: logs,
            startup_log: root.join("missing-startup.log"),
            settings_json: root.join("settings.json"),
            extra_file: root.join("missing-extra.txt"),
            json: vec![("status.json", "{}".into())],
            system: system_text("1.0.0", "", ""),
        };
        let path = export(&parts, &root.join("out")).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut names: Vec<String> = (0..z.len())
            .map(|i| z.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["logs/app.log", "settings.json", "status.json", "system.txt"]
        );
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name("logs/app.log").unwrap(), &mut s).unwrap();
        assert_eq!(s, "a log line\n");
        let _ = std::fs::remove_dir_all(&root);
    }
}
