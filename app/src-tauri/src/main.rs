// Hides the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    ic9700_dstar_app::crash::install();
    ic9700_dstar_app::run();
}
