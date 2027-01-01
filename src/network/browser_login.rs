//! Google sign-in through the browser that is already installed (Chrome, Edge, or Brave).
//!
//! The browser opens with a profile of its own, so the user's normal browser data is never touched and
//! Tunevia carries no browser component. After sign-in the window closes, and the youtube.com cookies
//! are read from that profile with a short, windowless run of the same browser.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Once sign-in is complete, Google continues to this small page. Its title is the same in every
/// language, which is how Tunevia knows that it can close the window.
const DONE_PAGE: &str = "youtube.com/robots.txt";
const SIGN_IN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26app%3Ddesktop%26next%3D%252Frobots.txt";
const PORT_FILE: &str = "DevToolsActivePort";
const MAX_MESSAGE_BYTES: u64 = 8 * 1024 * 1024;

pub const ERR_NO_BROWSER: &str = "Google Chrome, Microsoft Edge, or Brave is needed to sign in. You can also import a cookies.txt file.";
pub const ERR_NOT_FINISHED: &str = "The sign-in window closed before sign-in was finished.";
const ERR_READ: &str = "Tunevia could not read the sign-in from the browser. Close the sign-in window and try again.";

/// Only one browser may use the profile at a time.
static PROFILE_IN_USE: Mutex<()> = Mutex::new(());

/// Programs that can be used for sign-in, and the name of their profile folder.
const BROWSERS: [(&str, &str); 3] = [("chrome.exe", "chrome"), ("msedge.exe", "edge"), ("brave.exe", "brave")];

/// Browsers cannot share a profile, so each one gets a folder of its own.
fn profile_name(exe: &Path) -> Option<&'static str> {
    let file = exe.file_name()?.to_str()?;
    BROWSERS.iter().find(|(name, _)| name.eq_ignore_ascii_case(file)).map(|(_, profile)| *profile)
}

/// The program Windows opens web links with.
#[cfg(windows)]
fn default_browser() -> Option<PathBuf> {
    use windows::core::{w, PWSTR};
    use windows::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE};

    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let result = unsafe {
        AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, w!("https"), w!("open"), PWSTR(buf.as_mut_ptr()), &mut len)
    };
    if !result.is_ok() {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
}

#[cfg(not(windows))]
fn default_browser() -> Option<PathBuf> {
    None
}

/// The user's own browser if it can be used for sign-in, or else another one that is installed.
fn find_browser() -> Option<PathBuf> {
    default_browser().filter(|exe| profile_name(exe).is_some() && exe.is_file()).or_else(|| installed_browsers().next())
}

fn installed_browsers() -> impl Iterator<Item = PathBuf> {
    static PATHS: [&str; 3] = [
        r"Google\Chrome\Application\chrome.exe",
        r"Microsoft\Edge\Application\msedge.exe",
        r"BraveSoftware\Brave-Browser\Application\brave.exe",
    ];
    let roots: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432", "LOCALAPPDATA"]
        .iter()
        .filter_map(|key| std::env::var_os(key).map(PathBuf::from))
        .collect();
    PATHS
        .iter()
        .flat_map(move |path| roots.iter().map(|root| root.join(path)).collect::<Vec<_>>())
        .filter(|path| path.is_file())
}

/// A browser process that never outlives the code that started it.
struct Browser(Child);

impl Browser {
    fn start(exe: &Path, profile: &Path, args: &[&str]) -> Result<Self, String> {
        Command::new(exe)
            .arg(format!("--user-data-dir={}", profile.display()))
            .args(["--no-first-run", "--no-default-browser-check", "--disable-background-mode"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(Browser)
            .map_err(|_| ERR_NO_BROWSER.to_string())
    }

    fn has_exited(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }

    fn wait_exit(&mut self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while !self.has_exited() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if !self.has_exited() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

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
    let mut browser = Browser::start(&exe, profile, &["--new-window", SIGN_IN_URL])?;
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

    let pid = browser.0.id();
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
    let port_file = profile.join(PORT_FILE);
    let _ = std::fs::remove_file(&port_file);
    // Port 0 lets the browser pick a free port. It only listens on this computer, for a few seconds.
    let mut browser = Browser::start(
        exe,
        profile,
        &["--headless=new", "--remote-debugging-port=0", "--disable-extensions", page],
    )?;
    let deadline = Instant::now() + Duration::from_secs(25);
    let (port, path) = loop {
        if let Some(found) = std::fs::read_to_string(&port_file).ok().as_deref().and_then(parse_port_file) {
            break found;
        }
        if browser.has_exited() || Instant::now() >= deadline {
            return Err(ERR_READ.to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    std::thread::sleep(settle);

    let cookies = request_cookies(port, &path).map_err(|_| ERR_READ.to_string())?;
    browser.wait_exit(Duration::from_secs(8));
    Ok(cookies)
}

fn parse_port_file(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with("/devtools/browser/").then(|| (port, path.to_string()))
}

fn request_cookies(port: u16, path: &str) -> std::io::Result<BTreeMap<String, String>> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dHVuZXZpYS1zaWduLWluIQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if !line.contains(" 101 ") {
        return Err(std::io::ErrorKind::ConnectionRefused.into());
    }
    while line.trim_end() != "" {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
    }

    stream.write_all(&text_frame(&json!({ "id": 1, "method": "Storage.getCookies" }).to_string()))?;
    let cookies = loop {
        let message: Value = serde_json::from_slice(&read_message(&mut reader)?).unwrap_or(Value::Null);
        if message.get("id").and_then(Value::as_u64) == Some(1) {
            break youtube_cookies(&message);
        }
    };
    let _ = stream.write_all(&text_frame(&json!({ "id": 2, "method": "Browser.close" }).to_string()));
    Ok(cookies)
}

fn youtube_cookies(message: &Value) -> BTreeMap<String, String> {
    let text = |cookie: &Value, key: &str| cookie.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    message
        .pointer("/result/cookies")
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

/// Builds a WebSocket text frame. Clients must mask their frames, and any mask is valid.
fn text_frame(text: &str) -> Vec<u8> {
    const MASK: [u8; 4] = [0x54, 0x75, 0x6e, 0x65];
    let len = text.len();
    debug_assert!(len <= u16::MAX as usize);
    let mut frame = vec![0x81];
    if len < 126 {
        frame.push(0x80 | len as u8);
    } else {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    }
    frame.extend_from_slice(&MASK);
    frame.extend(text.bytes().enumerate().map(|(i, b)| b ^ MASK[i % 4]));
    frame
}

/// Reads one whole WebSocket message, which may arrive in several frames.
fn read_message(reader: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut message = Vec::new();
    loop {
        let mut head = [0u8; 2];
        reader.read_exact(&mut head)?;
        let len = match head[1] & 0x7f {
            126 => {
                let mut buf = [0u8; 2];
                reader.read_exact(&mut buf)?;
                u16::from_be_bytes(buf) as u64
            }
            127 => {
                let mut buf = [0u8; 8];
                reader.read_exact(&mut buf)?;
                u64::from_be_bytes(buf)
            }
            short => short as u64,
        };
        if len + message.len() as u64 > MAX_MESSAGE_BYTES {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut payload = vec![0u8; len as usize];
        reader.read_exact(&mut payload)?;
        match head[0] & 0x0f {
            0x0 | 0x1 | 0x2 => message.extend_from_slice(&payload),
            0x8 => return Err(std::io::ErrorKind::ConnectionAborted.into()),
            _ => continue,
        }
        if head[0] & 0x80 != 0 {
            return Ok(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_port_file_only_when_it_is_complete() {
        assert_eq!(
            parse_port_file("54321\n/devtools/browser/ab-cd\n"),
            Some((54321, "/devtools/browser/ab-cd".to_string()))
        );
        assert_eq!(parse_port_file("54321"), None);
        assert_eq!(parse_port_file("54321\n/other"), None);
    }

    #[test]
    fn masks_outgoing_frames_and_joins_incoming_ones() {
        let frame = text_frame("hello");
        assert_eq!(&frame[..2], &[0x81, 0x85]);
        let plain: Vec<u8> = frame[6..].iter().enumerate().map(|(i, b)| b ^ frame[2 + i % 4]).collect();
        assert_eq!(plain, b"hello");
        assert_eq!(&text_frame(&"x".repeat(300))[1..4], &[0xfe, 0x01, 0x2c]);

        let mut incoming: &[u8] = &[0x01, 2, b'h', b'e', 0x89, 1, b'p', 0x80, 3, b'l', b'l', b'o'];
        assert_eq!(read_message(&mut incoming).unwrap(), b"hello");
        let mut too_big: &[u8] = &[0x81, 127, 0xff, 0, 0, 0, 0, 0, 0, 0];
        assert!(read_message(&mut too_big).is_err());
    }

    #[test]
    fn keeps_only_youtube_cookies() {
        let message = json!({ "id": 1, "result": { "cookies": [
            { "domain": ".youtube.com", "name": "SAPISID", "value": "a" },
            { "domain": ".google.com", "name": "SAPISID", "value": "b" },
            { "domain": "evil-youtube.com", "name": "SID", "value": "c" }
        ] } });
        let cookies = youtube_cookies(&message);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies["SAPISID"], "a");
    }
}
