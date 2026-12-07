//! The desktop app: a Tauri shell around `dstar_engine::service`.
//!
//! The web UI (in `app/ui`) calls the commands below and listens for the
//! `status`, `heard` and `note` events.

pub mod crash;
mod diag;
mod logger;
mod logs;
mod settings;
mod update;

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dstar_engine::capture::Capture;
use dstar_engine::directory::{Directory, ReflectorEntry, SourceStatus, EXTRA_FILE};
use dstar_engine::guide::GuideView;
use dstar_engine::linker::LinkRequest;
use dstar_engine::net::local_ipv4_toward;
use dstar_engine::service::{self, Command, Heard, RadioSettings, ServiceEvent, Status};
use serde::Serialize;
use tauri::{Emitter, Manager, State};
use tokio::sync::mpsc;
use tracing::{info, warn};

use settings::Settings;

const HEARD_KEEP: usize = 100;
const NOTES_KEEP: usize = 300;

struct Shared {
    status: Status,
    heard: VecDeque<Heard>,
    notes: VecDeque<String>,
}

struct AppState {
    commands: mpsc::Sender<Command>,
    shared: Arc<Mutex<Shared>>,
    directory: Arc<Mutex<Directory>>,
    settings: Mutex<Settings>,
    config_dir: PathBuf,
    cache_dir: PathBuf,
    log_dir: PathBuf,
    capture: Capture,
    lookup: Arc<dstar_engine::lookup::Lookup>,
}

/// The rolling packet recording in the log folder: two files of at most
/// half this size each, always the most recent traffic.
const CAPTURE_FILE: &str = "packets.jsonl";
const CAPTURE_MAX_BYTES: u64 = 60 * 1024 * 1024;

type Res<T> = Result<T, String>;

#[derive(Serialize)]
struct Snapshot {
    app_version: &'static str,
    status: Status,
    heard: Vec<Heard>,
    notes: Vec<String>,
    log_lines: Vec<String>,
    log_dir: String,
}

#[tauri::command]
fn get_snapshot(state: State<'_, AppState>) -> Snapshot {
    let sh = state.shared.lock().unwrap();
    Snapshot {
        app_version: env!("CARGO_PKG_VERSION"),
        status: sh.status.clone(),
        heard: sh.heard.iter().cloned().collect(),
        notes: sh.notes.iter().cloned().collect(),
        log_lines: logs::recent(),
        log_dir: state.log_dir.display().to_string(),
    }
}

#[derive(Serialize)]
struct SettingsView {
    settings: Settings,
    /// Sent apart from the settings, which never serialise it.
    radio_user: String,
    password_saved: bool,
    /// The saved QRZ.com user name (the password is never sent back).
    qrz_user: String,
    qrz_password_saved: bool,
    pc_ip: Option<String>,
    subnet_warning: Option<String>,
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> SettingsView {
    let s = state.settings.lock().unwrap().clone();
    let pc_ip = s
        .radio_ip
        .parse::<Ipv4Addr>()
        .ok()
        .and_then(|ip| local_ipv4_toward(ip).ok())
        .map(|ip| ip.to_string());
    let password_saved = s.remember_password && settings::load_password().is_some();
    let subnet_warning = diag::subnet_warning(&s.radio_ip);
    let qrz = settings::load_qrz_login();
    SettingsView {
        qrz_user: qrz.as_ref().map(|q| q.0.clone()).unwrap_or_default(),
        qrz_password_saved: qrz.is_some_and(|q| !q.1.is_empty()),
        radio_user: s.radio_user.clone(),
        settings: s,
        password_saved,
        pc_ip,
        subnet_warning,
    }
}

#[tauri::command]
fn save_settings(
    state: State<'_, AppState>,
    settings: Settings,
    password: Option<String>,
) -> Res<Option<String>> {
    let mut s = settings;
    s.normalise();
    if s.radio_ip.parse::<Ipv4Addr>().is_err() {
        return Err(format!("\"{}\" is not an IPv4 address", s.radio_ip));
    }
    let call_ok = s.callsign.is_empty()
        || ((3..=8).contains(&s.callsign.len())
            && s.callsign.chars().all(|c| c.is_ascii_alphanumeric()));
    if !call_ok {
        return Err(
            "enter your callsign alone, 3 to 8 letters and digits (no /P or suffix)".into(),
        );
    }
    let printable = |v: &str| v.chars().all(|c| c == ' ' || c.is_ascii_graphic());
    if s.radio_user.len() > 16 || !printable(&s.radio_user) {
        return Err(
            "the radio's network user name is at most 16 characters, with no accents or other special letters"
                .into(),
        );
    }
    if let Some(p) = password.as_deref() {
        if p.len() > 16 || !printable(p) {
            return Err(
                "the radio's network password is at most 16 characters, with no accents or other special letters"
                    .into(),
            );
        }
    }
    if !s.my_location.is_empty() && dstar_engine::geo::parse_location(&s.my_location).is_none() {
        return Err(format!(
            "\"{}\" isn't a location: enter a grid square such as FM18lv, or latitude, longitude such as 38.9, -77.04",
            s.my_location
        ));
    }
    if s.logger_enabled
        && s.logger_host != "localhost"
        && s.logger_host.parse::<Ipv4Addr>().is_err()
    {
        return Err(format!(
            "the logger address \"{}\" must be an IPv4 address, such as 127.0.0.1",
            s.logger_host
        ));
    }
    settings::store_user(&s.radio_user)?;
    if let Some(p) = password.filter(|p| !p.is_empty()) {
        if s.remember_password {
            settings::store_password(&p)?;
        }
        settings::set_session_password(p);
    }
    if !s.remember_password {
        settings::forget_password();
    }
    s.save(&state.config_dir).map_err(|e| e.to_string())?;
    let warning = diag::subnet_warning(&s.radio_ip);
    *state.settings.lock().unwrap() = s;
    Ok(warning)
}

#[tauri::command]
async fn connect_radio(state: State<'_, AppState>, password: Option<String>) -> Res<()> {
    let s = state.settings.lock().unwrap().clone();
    let ip: Ipv4Addr = s
        .radio_ip
        .parse()
        .map_err(|_| "set the radio's IP address on the Setup page first".to_string())?;
    if let Some(w) = diag::subnet_warning(&s.radio_ip) {
        warn!("{w}");
    }
    if let Some(p) = password.clone().filter(|p| !p.is_empty()) {
        settings::set_session_password(p);
    }
    let password =
        settings::password_for().ok_or_else(|| "enter the radio's network password".to_string())?;
    state
        .commands
        .send(Command::ConnectRadio(RadioSettings {
            ip,
            user: s.radio_user.clone(),
            password,
            callsign: s.callsign.clone(),
            set_dv: s.set_dv,
            restore_mode: s.restore_mode,
        }))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn disconnect_radio(state: State<'_, AppState>) -> Res<()> {
    state
        .commands
        .send(Command::DisconnectRadio)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn link(state: State<'_, AppState>, name: String, module: String) -> Res<()> {
    let module = module
        .trim()
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic())
        .ok_or("choose a module letter")?
        .to_ascii_uppercase();
    let name = name.trim().to_ascii_uppercase();
    let (callsign, local_module) = {
        let mut s = state.settings.lock().unwrap();
        s.last_reflector = Some(format!("{name} {module}"));
        let _ = s.save(&state.config_dir);
        (s.callsign.clone(), s.local_module)
    };
    if callsign.is_empty() {
        return Err("enter your callsign on the Setup page first".into());
    }
    let hosts = state.directory.lock().unwrap().candidates(&name);
    state
        .commands
        .send(Command::Link(LinkRequest {
            name,
            module,
            callsign,
            local_module,
            hosts,
        }))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn unlink(state: State<'_, AppState>) -> Res<()> {
    state
        .commands
        .send(Command::Unlink)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn replay_last(state: State<'_, AppState>) -> Res<()> {
    state
        .commands
        .send(Command::ReplayLast)
        .await
        .map_err(|e| e.to_string())
}

/// Where a station is: country from the callsign, city and state from
/// public callsign databases when allowed.
#[tauri::command]
async fn lookup_call(
    state: State<'_, AppState>,
    callsign: String,
) -> Res<dstar_engine::lookup::CallInfo> {
    let online = state.settings.lock().unwrap().lookup_online;
    let lookup = state.lookup.clone();
    tokio::task::spawn_blocking(move || lookup.lookup(&callsign, online))
        .await
        .map_err(|e| e.to_string())
}

/// Saves (or with a blank user name, removes) the QRZ.com login. A blank
/// password keeps the saved one.
#[tauri::command]
fn save_qrz_login(state: State<'_, AppState>, user: String, password: String) -> Res<()> {
    let user = user.trim().to_ascii_uppercase();
    if user.len() > 32
        || !user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' || c == '@')
    {
        return Err("enter your QRZ user name (normally your callsign)".into());
    }
    if password.len() > 128 || password.chars().any(|c| c.is_control()) {
        return Err("that QRZ password can't be right".into());
    }
    settings::store_qrz_login(&user, &password)?;
    let (u, p) = settings::load_qrz_login().unwrap_or_default();
    state.lookup.set_qrz_login(&u, &p);
    Ok(())
}

/// Signs in to QRZ.com with the saved login and says what it gives.
#[tauri::command]
async fn test_qrz(state: State<'_, AppState>) -> Res<String> {
    let lookup = state.lookup.clone();
    tokio::task::spawn_blocking(move || lookup.qrz_test())
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize, Clone, Copy)]
struct MyPosition {
    lat: f64,
    lon: f64,
    /// "setup" (typed on the Setup page) or "lookup" (your callsign's record).
    from_lookup: bool,
}

/// Where you are: the location on the Setup page, else your callsign's
/// QRZ or HamDB record (when online lookups are on).
fn my_position_blocking(s: &Settings, lookup: &dstar_engine::lookup::Lookup) -> Option<MyPosition> {
    if let Some(p) = dstar_engine::geo::parse_location(&s.my_location) {
        return Some(MyPosition {
            lat: p.lat,
            lon: p.lon,
            from_lookup: false,
        });
    }
    if s.callsign.is_empty() || !s.lookup_online {
        return None;
    }
    let i = lookup.lookup(&s.callsign, true);
    let p = match (i.lat, i.lon) {
        (Some(a), Some(o)) => dstar_engine::geo::Position::new(a, o),
        _ => None,
    }
    .or_else(|| {
        i.grid
            .as_deref()
            .and_then(dstar_engine::geo::grid_to_position)
    })?;
    Some(MyPosition {
        lat: p.lat,
        lon: p.lon,
        from_lookup: true,
    })
}

#[tauri::command]
async fn my_position(state: State<'_, AppState>) -> Res<Option<MyPosition>> {
    let s = state.settings.lock().unwrap().clone();
    let lookup = state.lookup.clone();
    tokio::task::spawn_blocking(move || my_position_blocking(&s, &lookup))
        .await
        .map_err(|e| e.to_string())
}

/// Sends a test contact to the logger settings on the form (saved or not).
#[tauri::command]
async fn test_logger(
    state: State<'_, AppState>,
    host: String,
    port: u16,
    format: String,
) -> Res<String> {
    let my_call = state.settings.lock().unwrap().callsign.clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    tokio::task::spawn_blocking(move || logger::test(&host, port, &format, &my_call, now))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn log_contact(state: State<'_, AppState>, contact: logger::Contact) -> Res<String> {
    let s = state.settings.lock().unwrap().clone();
    if !s.logger_enabled {
        return Err("turn on sending to a logger on the Setup page first".into());
    }
    let lookup = state.lookup.clone();
    tokio::task::spawn_blocking(move || {
        let me = my_position_blocking(&s, &lookup)
            .and_then(|p| dstar_engine::geo::Position::new(p.lat, p.lon));
        logger::send(
            &contact,
            &s.callsign,
            &s.logger_host,
            s.logger_port,
            &s.logger_format,
            me,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_radio_to(state: State<'_, AppState>, to: String) -> Res<()> {
    state
        .commands
        .send(Command::SetRadioTo(to))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_echo(state: State<'_, AppState>, on: bool) -> Res<()> {
    state
        .commands
        .send(Command::SetEcho(on))
        .await
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct DirectoryView {
    reflectors: Vec<ReflectorEntry>,
    sources: Vec<SourceStatus>,
    extra_file: String,
    guide: GuideView,
}

fn directory_view(state: &AppState) -> DirectoryView {
    let d = state.directory.lock().unwrap();
    DirectoryView {
        reflectors: d.list(),
        sources: d.sources.clone(),
        extra_file: state.cache_dir.join(EXTRA_FILE).display().to_string(),
        guide: d.guide.view.clone(),
    }
}

#[tauri::command]
fn get_directory(state: State<'_, AppState>) -> DirectoryView {
    directory_view(&state)
}

#[tauri::command]
async fn refresh_directory(state: State<'_, AppState>) -> Res<DirectoryView> {
    let cache = state.cache_dir.clone();
    let fresh = tokio::task::spawn_blocking(move || {
        let mut d = Directory::load(&cache);
        d.refresh();
        d
    })
    .await
    .map_err(|e| e.to_string())?;
    *state.directory.lock().unwrap() = fresh;
    Ok(directory_view(&state))
}

#[tauri::command]
fn set_favourite(state: State<'_, AppState>, entry: String, on: bool) -> Res<Vec<String>> {
    let mut s = state.settings.lock().unwrap();
    let entry = entry.trim().to_ascii_uppercase();
    s.favourites.retain(|f| *f != entry);
    if on {
        s.favourites.push(entry);
    }
    s.save(&state.config_dir).map_err(|e| e.to_string())?;
    Ok(s.favourites.clone())
}

/// A newer release on GitHub, if there is one.
#[tauri::command]
async fn check_update() -> Option<update::Update> {
    tauri::async_runtime::spawn_blocking(|| update::check(env!("CARGO_PKG_VERSION")))
        .await
        .ok()
        .flatten()
}

/// Opens a release page (only GitHub links to this project).
#[tauri::command]
fn open_release(app: tauri::AppHandle, url: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    if !url.starts_with("https://github.com/AlarmGuyPro/Icom9700_DStar_Tools/") {
        return Err("not a release link".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_qrz(app: tauri::AppHandle, callsign: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    let call: String = callsign
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if call.is_empty() {
        return Ok(());
    }
    app.opener()
        .open_url(format!("https://www.qrz.com/db/{call}"), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_log_folder(app: tauri::AppHandle, state: State<'_, AppState>) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_path(state.log_dir.display().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Zips everything useful for troubleshooting into the Downloads folder
/// and shows it in the file manager. Returns the zip's path.
#[tauri::command]
async fn export_diagnostics(app: tauri::AppHandle, state: State<'_, AppState>) -> Res<String> {
    use tauri_plugin_opener::OpenerExt;
    state.capture.flush();
    let s = state.settings.lock().unwrap().clone();
    info!("exporting diagnostics");
    let json = {
        let sh = state.shared.lock().unwrap();
        let d = state.directory.lock().unwrap();
        let notes: Vec<&String> = sh.notes.iter().collect();
        let heard: Vec<&Heard> = sh.heard.iter().collect();
        vec![
            (
                "status.json",
                serde_json::to_string_pretty(&sh.status).unwrap_or_default(),
            ),
            (
                "heard.json",
                serde_json::to_string_pretty(&heard).unwrap_or_default(),
            ),
            (
                "notes.json",
                serde_json::to_string_pretty(&notes).unwrap_or_default(),
            ),
            (
                "reflector-sources.json",
                serde_json::to_string_pretty(&d.sources).unwrap_or_default(),
            ),
            ("recent-log.txt", logs::recent().join("\n")),
        ]
    };
    let parts = diag::Parts {
        log_dir: state.log_dir.clone(),
        startup_log: crash::log_path(),
        settings_json: state.config_dir.join(settings::FILE),
        extra_file: state.cache_dir.join(EXTRA_FILE),
        json,
        system: diag::system_text(env!("CARGO_PKG_VERSION"), &s.radio_ip, &s.firmware),
    };
    let out_dir = app
        .path()
        .download_dir()
        .unwrap_or_else(|_| state.log_dir.clone());
    let path = tokio::task::spawn_blocking(move || diag::export(&parts, &out_dir))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("could not write the zip: {e}"))?;
    info!("diagnostics written to {}", path.display());
    let _ = app.opener().reveal_item_in_dir(&path);
    Ok(path.display().to_string())
}

/// Unlinks, puts the radio back to how it was, logs out, then exits.
#[tauri::command]
async fn quit_app(app: tauri::AppHandle, state: State<'_, AppState>) -> Res<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if state
        .commands
        .send(Command::Shutdown(Some(tx)))
        .await
        .is_ok()
    {
        let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
    }
    info!("closing");
    app.exit(0);
    Ok(())
}

fn start_service(app: &tauri::AppHandle, capture: Capture) -> mpsc::Sender<Command> {
    // The service spawns its tasks on Tauri's tokio runtime.
    let handle = tauri::async_runtime::block_on(async { service::start(capture) });
    let mut events = handle.events;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(ev) = events.recv().await {
            // The service starts before the app state is registered, so the
            // first events can arrive before it exists.
            let state = loop {
                match app.try_state::<AppState>() {
                    Some(s) => break s,
                    None => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            };
            match ev {
                ServiceEvent::Status(s) => {
                    state.shared.lock().unwrap().status = (*s).clone();
                    let _ = app.emit("status", s);
                }
                ServiceEvent::Heard(h) => {
                    {
                        let mut sh = state.shared.lock().unwrap();
                        sh.heard
                            .retain(|x| !(x.source == h.source && x.stream_id == h.stream_id));
                        sh.heard.push_front((*h).clone());
                        sh.heard.truncate(HEARD_KEEP);
                    }
                    let _ = app.emit("heard", h);
                }
                ServiceEvent::RestoreMode(m) => {
                    let mut s = state.settings.lock().unwrap();
                    s.restore_mode = m;
                    let _ = s.save(&state.config_dir);
                }
                ServiceEvent::Note(n) => {
                    {
                        let mut sh = state.shared.lock().unwrap();
                        sh.notes.push_front(n.clone());
                        sh.notes.truncate(NOTES_KEEP);
                    }
                    let _ = app.emit("note", n);
                }
            }
        }
    });
    handle.commands
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let cache_dir = app.path().app_cache_dir()?.join("reflectors");
            let log_dir = app.path().app_log_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            std::fs::create_dir_all(&cache_dir)?;
            logs::init(&log_dir);
            crash::log(&format!("log folder: {}", log_dir.display()));
            info!("IC-9700 D-STAR {} starting", env!("CARGO_PKG_VERSION"));

            let settings = Settings::load(&config_dir);
            // Always keep a rolling recording of the latest packets (the
            // radio login is redacted); it is size-capped, see CAPTURE_*.
            let capture = Capture::rotating(&log_dir.join(CAPTURE_FILE), CAPTURE_MAX_BYTES)
                .unwrap_or_else(|e| {
                    warn!("cannot record packets: {e}");
                    Capture::disabled()
                });
            let directory = Arc::new(Mutex::new(Directory::load(&cache_dir)));
            let refresh_days = settings.list_refresh_days;
            let auto_connect = settings.auto_connect;
            let commands = start_service(app.handle(), capture.clone());
            app.manage(AppState {
                commands,
                shared: Arc::new(Mutex::new(Shared {
                    status: Status::default(),
                    heard: VecDeque::new(),
                    notes: VecDeque::new(),
                })),
                directory: directory.clone(),
                settings: Mutex::new(settings),
                config_dir,
                cache_dir: cache_dir.clone(),
                log_dir: log_dir.clone(),
                capture,
                lookup: {
                    let l = dstar_engine::lookup::Lookup::new();
                    if let Some((u, p)) = settings::load_qrz_login() {
                        l.set_qrz_login(&u, &p);
                    }
                    Arc::new(l)
                },
            });

            // Keep the log folder trimmed while the app runs for days.
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    let dir = log_dir.clone();
                    let _ =
                        tokio::task::spawn_blocking(move || logs::prune(&dir, &["packets"])).await;
                }
            });

            // Refresh the reflector lists in the background when they are old.
            if refresh_days > 0 {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let stale = directory
                        .lock()
                        .unwrap()
                        .is_stale(Duration::from_secs(refresh_days as u64 * 86_400));
                    if stale {
                        info!("reflector lists are older than {refresh_days} days, refreshing");
                        let fresh = tokio::task::spawn_blocking(move || {
                            let mut d = Directory::load(&cache_dir);
                            d.refresh();
                            d
                        })
                        .await;
                        if let Ok(fresh) = fresh {
                            *directory.lock().unwrap() = fresh;
                            let _ = handle.emit("directory", ());
                        }
                    }
                });
            }

            if auto_connect {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle.state::<AppState>();
                    if let Err(e) = connect_radio(state, None).await {
                        warn!("auto connect: {e}");
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_settings,
            save_settings,
            connect_radio,
            disconnect_radio,
            link,
            unlink,
            get_directory,
            refresh_directory,
            set_favourite,
            quit_app,
            open_qrz,
            check_update,
            open_release,
            open_log_folder,
            export_diagnostics,
            replay_last,
            set_echo,
            set_radio_to,
            log_contact,
            lookup_call,
            save_qrz_login,
            test_logger,
            test_qrz,
            my_position,
        ])
        .build(tauri::generate_context!());
    let app = match app {
        Ok(a) => a,
        Err(e) => {
            let hint = if e.to_string().to_lowercase().contains("webview") {
                "\n\nThe app needs Microsoft Edge WebView2. It comes with Windows 10 and 11; if it is missing, install the \"Evergreen Runtime\" from Microsoft's WebView2 page."
            } else {
                ""
            };
            crash::show(&format!("The app could not start: {e}{hint}"));
            std::process::exit(1);
        }
    };
    crash::log("window created");
    app.run(|app, event| {
        // Closing the window goes through quit_app (from the UI) so the
        // radio is put back first. This catches other ways out.
        if let tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit();
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                let _ = quit_app(handle.clone(), state).await;
            });
        }
    });
}
