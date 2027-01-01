//! Google sign-in through the browser that is already installed (Chrome, Edge, or Brave).
//!
//! The browser opens with a profile of its own, so the user's normal browser data is never touched and
//! Tunevia carries no browser component. After sign-in the window closes, and the youtube.com cookies
//! are read from that profile with a short, windowless run of the same browser.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::browser::{find_browser, installed_browsers, profile_name, Browser, Hidden};

/// Once sign-in is complete, Google continues to this small page. Its title is the same in every
/// language, which is how Tunevia knows that it can close the window.
const DONE_PAGE: &str = "youtube.com/robots.txt";
const SIGN_IN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26app%3Ddesktop%26next%3D%252Frobots.txt";
pub const ERR_NO_BROWSER: &str = "Google Chrome, Microsoft Edge, or Brave is needed to sign in. You can also import a cookies.txt file.";
pub const ERR_NOT_FINISHED: &str = "The sign-in window closed before sign-in was finished.";
const ERR_READ: &str = "Tunevia could not read the sign-in from the browser. Close the sign-in window and try again.";

/// Only one browser may use the profile at a time.
static PROFILE_IN_USE: Mutex<()> = Mutex::new(());

/// Opens Google's sign-in page, waits for the user, and returns the youtube.com cookies.
pub fn sign_in(profile: &Path) -> Result<BTreeMap<String, String>, String> {
    let exe = find_browser().ok_or(ERR_NO_BROWSER)?;
    let Ok(_guard) = PROFILE_IN_USE.try_lock() else {
        return Err("The sign-in window is already open.".to_string());
    };
    // Start clean, so a sign-in that was never finished or used another browser cannot get in the way.
    let _ = std::fs::remove_dir_all(profile);
    let profile = &profile.join(profile_name(&exe).ok_or(ERR_NO_BROWSER)?);
    std::fs::create_dir_all(profile).map_err(|e| e.to_string())?;
    let mut browser = Browser::start(&exe, profile, &["--new-window", SIGN_IN_URL]).ok_or(ERR_NO_BROWSER)?;
    wait_for_user(&mut browser);
    drop(browser);

    let cookies = read_cookies(&exe, profile, "about:blank", Duration::ZERO)?;
    if super::account::has_login_cookies(&cookies) {
        Ok(cookies)
    } else {
        Err(ERR_NOT_FINISHED.to_string())
    }
}

/// Lets the sign-in profile renew an expired session without showing a window.
pub fn renew(profile: &Path) -> Result<BTreeMap<String, String>, String> {
    // The default browser may have changed since, but only the one used for sign-in knows the account.
    let (exe, profile) = find_browser()
        .into_iter()
        .chain(installed_browsers())
        .filter_map(|exe| profile_name(&exe).map(|name| (exe, profile.join(name))))
        .find(|(_, profile)| profile.is_dir())
        .ok_or(ERR_NOT_FINISHED)?;
    let Ok(_guard) = PROFILE_IN_USE.try_lock() else {
        return Err(ERR_NOT_FINISHED.to_string());
    };
    let cookies = read_cookies(&exe, &profile, "https://www.youtube.com/", Duration::from_secs(6))?;
    super::account::has_login_cookies(&cookies).then_some(cookies).ok_or_else(|| ERR_NOT_FINISHED.to_string())
}

/// Returns once the browser is gone, either because sign-in finished or because the user closed it.
#[cfg(windows)]
fn wait_for_user(browser: &mut Browser) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    let pid = browser.id();
    let mut seen_window = false;
    let mut without_window: Option<Instant> = None;
    while !browser.has_exited() {
        std::thread::sleep(Duration::from_millis(400));
        let windows = visible_windows(pid);
        if windows.iter().any(|(_, title)| title.contains(DONE_PAGE)) {
            // Closing the window normally makes the browser write its cookies to disk.
            std::thread::sleep(Duration::from_millis(800));
            for (hwnd, _) in visible_windows(pid) {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            browser.wait_exit(Duration::from_secs(10));
            return;
        }
        if !windows.is_empty() {
            seen_window = true;
            without_window = None;
        } else if seen_window {
            // Some setups keep the browser running in the background after its last window closes.
            if without_window.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(8) {
                return;
            }
        }
    }
}

#[cfg(not(windows))]
fn wait_for_user(browser: &mut Browser) {
    while !browser.has_exited() {
        std::thread::sleep(Duration::from_millis(400));
    }
}

#[cfg(windows)]
fn visible_windows(pid: u32) -> Vec<(windows::Win32::Foundation::HWND, String)> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    struct Search {
        pid: u32,
        found: Vec<(HWND, String)>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        let mut owner = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner == search.pid && IsWindowVisible(hwnd).as_bool() {
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
            if len > 0 {
                search.found.push((hwnd, String::from_utf16_lossy(&buf[..len])));
            }
        }
        true.into()
    }

    let mut search = Search { pid, found: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

/// Runs the browser without a window on the sign-in profile and asks it for its cookies.
fn read_cookies(
    exe: &Path,
    profile: &Path,
    page: &str,
    settle: Duration,
) -> Result<BTreeMap<String, String>, String> {
    let mut browser = Hidden::start(exe, profile, &["--disable-extensions", page]).ok_or(ERR_READ)?;
    std::thread::sleep(settle);
    let result = browser.call("Storage.getCookies", json!({}), None).map_err(|_| ERR_READ)?;
    browser.close();
    Ok(youtube_cookies(&result))
}

fn youtube_cookies(result: &Value) -> BTreeMap<String, String> {
    let text = |cookie: &Value, key: &str| cookie.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    result
        .get("cookies")
        .and_then(Value::as_array)
        .map(|cookies| {
            cookies
                .iter()
                .filter(|c| matches!(text(c, "domain").trim_start_matches('.'), "youtube.com" | "www.youtube.com"))
                .map(|c| (text(c, "name"), text(c, "value")))
                .filter(|(name, _)| !name.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_youtube_cookies() {
        let result = json!({ "cookies": [
            { "domain": ".youtube.com", "name": "SAPISID", "value": "a" },
            { "domain": ".google.com", "name": "SAPISID", "value": "b" },
            { "domain": "evil-youtube.com", "name": "SID", "value": "c" }
        ] });
        let cookies = youtube_cookies(&result);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies["SAPISID"], "a");
    }
}
