#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod core;
mod network;
mod ui;

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let log_path = core::paths::get_app_data_dir().join("tunevia_rust_crash.log");
        let _ = std::fs::write(&log_path, format!("Tunevia panic: {}\n", info));
    }));
    if let Err(e) = ui::run() {
        eprintln!("Tunevia startup error: {}", e);
        std::process::exit(1);
    }
}
