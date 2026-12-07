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
    /// Send contacts to a logging program over UDP (the Log button).
    pub logger_enabled: bool,
    /// The logger's IPv4 address (127.0.0.1 when it runs on this computer).
    pub logger_host: String,
    pub logger_port: u16,
    /// "wsjtx" (WSJT-X Logged ADIF message) or "adif" (plain ADIF record).
    pub logger_format: String,
    /// Where you are, for distances: a grid square ("FM18lv") or
    /// "lat, lon". Blank means use your callsign's QRZ or HamDB location.
    pub my_location: String,
    /// "mi" or "km".
    pub distance_units: String,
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
            logger_enabled: false,
            logger_host: "127.0.0.1".into(),
            logger_port: 2237,
            logger_format: "wsjtx".into(),
            my_location: String::new(),
            distance_units: "mi".into(),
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
        self.logger_host = self.logger_host.trim().to_string();
        if self.logger_format != "adif" {
            self.logger_format = "wsjtx".into();
        }
        self.my_location = self.my_location.trim().to_string();
        if self.distance_units != "km" {
            self.distance_units = "mi".into();
        }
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

const QRZ_USER_KEY: &str = "qrz-user";
const QRZ_PASSWORD_KEY: &str = "qrz-password";

/// Saves the QRZ.com login, or removes it when the user name is blank.
/// A blank password keeps the saved one.
pub fn store_qrz_login(user: &str, password: &str) -> Result<(), String> {
    if user.is_empty() {
        for k in [QRZ_USER_KEY, QRZ_PASSWORD_KEY] {
            if let Some(e) = entry(k) {
                let _ = e.delete_credential();
            }
        }
        return Ok(());
    }
    store(QRZ_USER_KEY, "QRZ user name", user)?;
    if !password.is_empty() {
        store(QRZ_PASSWORD_KEY, "QRZ password", password)?;
    }
    Ok(())
}

/// The saved QRZ.com user name and password, if both are there.
pub fn load_qrz_login() -> Option<(String, String)> {
    let user = entry(QRZ_USER_KEY)?.get_password().ok()?;
    let password = entry(QRZ_PASSWORD_KEY)
        .and_then(|e| e.get_password().ok())
        .unwrap_or_default();
    Some((user, password))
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

    /// A credential store in memory, shared by every entry, standing in for
    /// Credential Manager / Keychain / Secret Service.
    mod memstore {
        use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
        use std::any::Any;
        use std::collections::HashMap;
        use std::sync::Mutex;

        pub static STORE: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);
        pub static BROKEN: Mutex<bool> = Mutex::new(false);

        struct Cred(String);
        impl CredentialApi for Cred {
            fn set_secret(&self, s: &[u8]) -> keyring::Result<()> {
                if *BROKEN.lock().unwrap() {
                    return Err(keyring::Error::NoStorageAccess("test".into()));
                }
                STORE
                    .lock()
                    .unwrap()
                    .get_or_insert_with(HashMap::new)
                    .insert(self.0.clone(), s.to_vec());
                Ok(())
            }
            fn get_secret(&self) -> keyring::Result<Vec<u8>> {
                STORE
                    .lock()
                    .unwrap()
                    .get_or_insert_with(HashMap::new)
                    .get(&self.0)
                    .cloned()
                    .ok_or(keyring::Error::NoEntry)
            }
            fn delete_credential(&self) -> keyring::Result<()> {
                STORE
                    .lock()
                    .unwrap()
                    .get_or_insert_with(HashMap::new)
                    .remove(&self.0)
                    .map(|_| ())
                    .ok_or(keyring::Error::NoEntry)
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
        }
        pub struct Builder;
        impl CredentialBuilderApi for Builder {
            fn build(
                &self,
                _: Option<&str>,
                service: &str,
                user: &str,
            ) -> keyring::Result<Box<Credential>> {
                Ok(Box::new(Cred(format!("{service}|{user}"))))
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
        }
    }

    #[test]
    fn moves_an_old_user_name_and_password_into_the_credential_store() {
        keyring::set_default_credential_builder(Box::new(memstore::Builder));
        let dir = std::env::temp_dir().join(format!("ic9700-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(FILE);

        // A store that refuses: nothing is lost, the file stays as it was.
        *memstore::BROKEN.lock().unwrap() = true;
        let old = r#"{"radio_ip":"192.168.1.5","radio_user":"OLDUSER","callsign":"N0CALL"}"#;
        std::fs::write(&file, old).unwrap();
        let s = Settings::load(&dir);
        assert_eq!(s.radio_user, "OLDUSER");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), old);
        *memstore::BROKEN.lock().unwrap() = false;

        // The old version's password key.
        old_entry("OLDUSER").unwrap().set_password("oldpw").unwrap();
        let s = Settings::load(&dir);
        assert_eq!(s.radio_user, "OLDUSER");
        assert_eq!(s.callsign, "N0CALL");
        assert_eq!(load_user().as_deref(), Some("OLDUSER"));
        assert_eq!(load_password().as_deref(), Some("oldpw"));
        assert!(
            old_entry("OLDUSER").unwrap().get_password().is_err(),
            "old key removed"
        );
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            !text.contains("OLDUSER"),
            "user name gone from the file: {text}"
        );
        assert!(text.contains("192.168.1.5"), "everything else kept");

        // Next start: the name comes from the store.
        let s = Settings::load(&dir);
        assert_eq!(s.radio_user, "OLDUSER");
        assert_eq!(password_for().as_deref(), Some("oldpw"));

        // Saving keeps it out of the file.
        s.save(&dir).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("OLDUSER"));

        // Forgetting the password removes it; clearing the name removes it.
        forget_password();
        assert!(load_password().is_none());
        store_user("").unwrap();
        assert!(load_user().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
