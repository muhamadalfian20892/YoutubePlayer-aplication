#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod core;
mod network;
mod ui;

fn main() {
    if let Err(e) = ui::run() {
        eprintln!("Tunevia startup error: {}", e);
        std::process::exit(1);
    }
}
