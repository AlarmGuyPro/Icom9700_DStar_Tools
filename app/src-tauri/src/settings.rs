//! Settings saved in the app's config folder, and the radio password,
//! which goes in the system keychain (never in the settings file).

use std::path::Path;
use std::sync::Mutex;

use dstar_engine::service::RadioMode;
use serde::{Deserialize, Serialize};
use tracing::warn;

pub const FILE: &str = "settings.json";
const KEYRING_SERVICE: &str = "io.github.alarmguypro.ic9700dstar";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub radio_ip: String,
    /// The radio's network user name (Network User1 ID).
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
        match std::fs::read_to_string(dir.join(FILE)) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                warn!("settings file unreadable, using defaults: {e}");
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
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

fn entry(user: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, &format!("radio:{user}")).ok()
}

pub fn store_password(user: &str, password: &str) -> Result<(), String> {
    entry(user)
        .ok_or("the system keychain is not available")?
        .set_password(password)
        .map_err(|e| format!("could not save the password in the system keychain: {e}"))
}

pub fn load_password(user: &str) -> Option<String> {
    entry(user)?.get_password().ok()
}

pub fn forget_password(user: &str) {
    if let Some(e) = entry(user) {
        let _ = e.delete_credential();
    }
}

/// This session's password if one was typed, else the saved one.
pub fn password_for(user: &str) -> Option<String> {
    SESSION_PASSWORD
        .lock()
        .unwrap()
        .clone()
        .or_else(|| load_password(user))
}
