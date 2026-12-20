pub mod state;

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod dialogs;
#[cfg(windows)]
pub mod win32_helpers;

#[cfg(windows)]
pub fn run() -> Result<(), String> {
    app::run_app()
}

#[cfg(not(windows))]
pub fn run() -> Result<(), String> {
    Err("Tunevia native Win32 GUI requires Windows.".to_string())
}
