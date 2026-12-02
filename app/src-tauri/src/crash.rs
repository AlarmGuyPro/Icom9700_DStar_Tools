//! Start-up and crash reporting. Release builds on Windows have no console,
//! so a failure would otherwise be silent: everything is written to
//! `startup.log` next to the program (or in the temp folder if that isn't
//! writable) and shown in a message box.

use std::io::Write;
use std::path::PathBuf;

pub fn log_path() -> PathBuf {
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("startup.log")));
    if let Some(p) = beside_exe {
        if std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
            .is_ok()
        {
            return p;
        }
    }
    std::env::temp_dir().join("ic9700-dstar-startup.log")
}

/// Appends a line to the start-up log.
pub fn log(line: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{t}] {line}");
    }
}

/// Shows an error to the user, in a message box on Windows.
pub fn show(message: &str) {
    log(message);
    let text = format!(
        "{message}\n\nDetails were written to:\n{}",
        log_path().display()
    );
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let body = wide(&text);
        let title = wide("IC-9700 D-STAR");
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                body.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(not(windows))]
    eprintln!("{text}");
}

pub fn install() {
    log(&format!(
        "starting IC-9700 D-STAR {} on {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        log(&format!("PANIC: {info}\n{bt}"));
        show(&format!("The app stopped because of an error:\n\n{info}"));
    }));
}
