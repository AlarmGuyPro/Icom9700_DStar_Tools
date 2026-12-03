//! Settings saved in the app's config folder, and the radio's network user
//! name and password, which go in the system credential store (Windows
//! Credential Manager, the macOS Keychain, or the Secret Service on Linux),
//! never in the settings file.

use std::path::Path;
use std::sync::Mutex;

use dstar_engine::service::RadioMode;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

pub const FILE: &str = "settings.json";
const KEYRING_SERVICE: &str = "io.github.alarmguypro.ic9700dstar";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub radio_ip: String,
    /// The radio's network user name (Network User1 ID). Kept in the
    /// credential store: read from the file only to move an old one out.
    #[serde(skip_serializing)]
    pub radio_user: String,
    /// Your callsign, used to link reflectors.
    pub callsign: String,
    /// The module you appear as on XRF/XLX reflectors.
    pub local_module: char,
    /// Switch the radio to DV when connecting.
    pub set_dv: bool,
    pub remember_password: bool,
    pub auto_connect: bool,
    /// Days between automatic reflector list downloads (0 = never).
    pub list_refresh_days: u32,
    /// Entered by hand: the radio's firmware version (not readable over CI-V).
    pub firmware: String,
    /// Write every packet to a capture file in the log folder.
    pub record_packets: bool,
    pub last_reflector: Option<String>,
    /// Entries like "REF030 C".
    pub favourites: Vec<String>,
    /// The radio's mode from before the app switched it to DV, kept until
    /// it has been put back (so a crash can be put right next time).
    pub restore_mode: Option<RadioMode>,
    /// Look up where heard stations are (city, state) in public callsign
    /// databases. The country always comes from the callsign, offline.
    pub lookup_online: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            radio_ip: String::new(),
            radio_user: String::new(),
            callsign: String::new(),
            local_module: 'B',
            set_dv: true,
            remember_password: true,
            auto_connect: false,
            list_refresh_days: 7,
            firmware: String::new(),
            record_packets: false,
            last_reflector: None,
            favourites: vec![],
            restore_mode: None,
            lookup_online: true,
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        let mut s: Settings = match std::fs::read_to_string(dir.join(FILE)) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                warn!("settings file unreadable, using defaults: {e}");
                Settings::default()
            }),
            Err(_) => Settings::default(),
        };
        if s.radio_user.is_empty() {
            s.radio_user = load_user().unwrap_or_default();
        } else {
            // An older version kept the user name in the settings file and
            // the password under a key named after it. Move both into the
            // credential store, then rewrite the file without the name.
            match store_user(&s.radio_user) {
                Ok(()) => {
                    if let Some(old) = old_entry(&s.radio_user) {
                        if let Ok(p) = old.get_password() {
                            if store_password(&p).is_ok() {
                                let _ = old.delete_credential();
                            }
                        }
                    }
                    match s.save(dir) {
                        Ok(()) => {
                            info!("moved the radio user name into the system credential store")
                        }
                        Err(e) => warn!("could not rewrite the settings file: {e}"),
                    }
                }
                Err(e) => warn!("{e}"),
            }
        }
        s
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(dir.join(FILE), text)
    }

    pub fn normalise(&mut self) {
        self.radio_ip = self.radio_ip.trim().to_string();
        self.radio_user = self.radio_user.trim().to_string();
        self.callsign = self.callsign.trim().to_ascii_uppercase();
        self.local_module = self.local_module.to_ascii_uppercase();
        if !self.local_module.is_ascii_alphabetic() {
            self.local_module = 'B';
        }
        self.firmware = self.firmware.trim().to_string();
    }
}

/// The password typed this session, used when not remembered.
static SESSION_PASSWORD: Mutex<Option<String>> = Mutex::new(None);

pub fn set_session_password(p: String) {
    *SESSION_PASSWORD.lock().unwrap() = Some(p);
}

const USER_KEY: &str = "radio-user";
const PASSWORD_KEY: &str = "radio-password";

fn entry(key: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, key).ok()
}

/// Where older versions kept the password.
fn old_entry(user: &str) -> Option<keyring::Entry> {
    entry(&format!("radio:{user}"))
}

fn store(key: &str, what: &str, value: &str) -> Result<(), String> {
    entry(key)
        .ok_or("the system credential store is not available")?
        .set_password(value)
        .map_err(|e| format!("could not save the {what} in the system credential store: {e}"))
}

/// Saves the radio's user name, or removes it when blank.
pub fn store_user(user: &str) -> Result<(), String> {
    if user.is_empty() {
        if let Some(e) = entry(USER_KEY) {
            let _ = e.delete_credential();
        }
        return Ok(());
    }
    store(USER_KEY, "radio user name", user)
}

pub fn load_user() -> Option<String> {
    entry(USER_KEY)?.get_password().ok()
}

pub fn store_password(password: &str) -> Result<(), String> {
    store(PASSWORD_KEY, "password", password)
}

pub fn load_password() -> Option<String> {
    entry(PASSWORD_KEY)?.get_password().ok()
}

pub fn forget_password() {
    if let Some(e) = entry(PASSWORD_KEY) {
        let _ = e.delete_credential();
    }
}

/// This session's password if one was typed, else the saved one.
pub fn password_for() -> Option<String> {
    SESSION_PASSWORD
        .lock()
        .unwrap()
        .clone()
        .or_else(load_password)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_name_is_never_written_to_the_file() {
        let s = Settings {
            radio_user: "secret-user".into(),
            ..Settings::default()
        };
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("secret-user"));
        assert!(!text.contains("radio_user"));
        // An old file that still has it can be read (to move it out).
        let old: Settings = serde_json::from_str(r#"{"radio_user":"old"}"#).unwrap();
        assert_eq!(old.radio_user, "old");
    }
}
