//! Runs the Chrome, Edge, or Brave that is already installed. Tunevia carries no browser component, and
//! every run uses a profile folder of its own, so the user's normal browser data is never touched.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PORT_FILE: &str = "DevToolsActivePort";
/// The largest answers contain a whole YouTube player script.
const MAX_MESSAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Programs Tunevia can use, and the name of their profile folder.
const BROWSERS: [(&str, &str); 3] = [("chrome.exe", "chrome"), ("msedge.exe", "edge"), ("brave.exe", "brave")];

/// Browsers cannot share a profile, so each one gets a folder of its own.
pub fn profile_name(exe: &Path) -> Option<&'static str> {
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

/// The user's own browser if it can be used, or else another one that is installed.
pub fn find_browser() -> Option<PathBuf> {
    default_browser().filter(|exe| profile_name(exe).is_some() && exe.is_file()).or_else(|| installed_browsers().next())
}

pub fn installed_browsers() -> impl Iterator<Item = PathBuf> {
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
pub struct Browser(Child);

impl Browser {
    pub fn start(exe: &Path, profile: &Path, args: &[&str]) -> Option<Self> {
        Command::new(exe)
            .arg(format!("--user-data-dir={}", profile.display()))
            .args(["--no-first-run", "--no-default-browser-check", "--disable-background-mode"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
            .map(Browser)
    }

    pub fn id(&self) -> u32 {
        self.0.id()
    }

    pub fn has_exited(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }

    pub fn wait_exit(&mut self, limit: Duration) -> bool {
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

/// A browser without a window, controlled over its DevTools connection. It is closed when dropped.
pub struct Hidden {
    browser: Browser,
    stream: TcpStream,
    reader: BufReader<TcpStream>,
    last_id: u64,
    #[cfg(windows)]
    _closes_with_tunevia: Option<std::os::windows::io::OwnedHandle>,
}

/// Makes Windows end the browser when Tunevia ends, however that happens. Nobody could see or close a
/// hidden browser that stays behind.
#[cfg(windows)]
fn close_with_tunevia(browser: &Browser) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
        let owned = OwnedHandle::from_raw_handle(job.0);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .ok()?;
        AssignProcessToJobObject(job, HANDLE(browser.0.as_raw_handle())).ok()?;
        Some(owned)
    }
}

impl Hidden {
    pub fn start(exe: &Path, profile: &Path, args: &[&str]) -> Option<Self> {
        let port_file = profile.join(PORT_FILE);
        let _ = std::fs::remove_file(&port_file);
        // Port 0 lets the browser pick a free port. It only listens on this computer, for a few seconds.
        let mut all_args = vec!["--headless=new", "--remote-debugging-port=0"];
        all_args.extend(args);
        let mut browser = Browser::start(exe, profile, &all_args)?;
        #[cfg(windows)]
        let job = close_with_tunevia(&browser);
        let deadline = Instant::now() + Duration::from_secs(25);
        let (port, path) = loop {
            if let Some(found) = std::fs::read_to_string(&port_file).ok().as_deref().and_then(parse_port_file) {
                break found;
            }
            if browser.has_exited() || Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let (stream, reader) = connect(port, &path).ok()?;
        Some(Self {
            browser,
            stream,
            reader,
            last_id: 0,
            #[cfg(windows)]
            _closes_with_tunevia: job,
        })
    }

    /// Runs one DevTools command, in the page that `session` belongs to if there is one.
    pub fn call(&mut self, method: &str, params: Value, session: Option<&str>) -> std::io::Result<Value> {
        self.last_id += 1;
        let mut command = json!({ "id": self.last_id, "method": method, "params": params });
        if let Some(session) = session {
            command["sessionId"] = json!(session);
        }
        self.stream.write_all(&text_frame(&command.to_string()))?;
        drop(command);
        loop {
            let mut message: Value = serde_json::from_slice(&read_message(&mut self.reader)?).unwrap_or(Value::Null);
            if message.get("id").and_then(Value::as_u64) != Some(self.last_id) {
                continue;
            }
            return match message.get_mut("result") {
                Some(result) => Ok(result.take()),
                None => Err(std::io::ErrorKind::InvalidInput.into()),
            };
        }
    }

    /// Lets the browser save its profile before it closes.
    pub fn close(mut self) {
        let _ = self.stream.write_all(&text_frame(&json!({ "id": 0, "method": "Browser.close" }).to_string()));
        self.browser.wait_exit(Duration::from_secs(8));
    }
}

fn parse_port_file(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with("/devtools/browser/").then(|| (port, path.to_string()))
}

fn connect(port: u16, path: &str) -> std::io::Result<(TcpStream, BufReader<TcpStream>)> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(20)))?;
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
    Ok((stream, reader))
}

/// Builds a WebSocket text frame. Clients must mask their frames, and any mask is valid.
fn text_frame(text: &str) -> Vec<u8> {
    const MASK: [u8; 4] = [0x54, 0x75, 0x6e, 0x65];
    let len = text.len();
    let mut frame = Vec::with_capacity(len + 14);
    frame.push(0x81);
    if len < 126 {
        frame.push(0x80 | len as u8);
    } else if let Ok(len) = u16::try_from(len) {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&len.to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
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

        assert_eq!(&text_frame(&"x".repeat(70_000))[1..10], &[0xff, 0, 0, 0, 0, 0, 1, 0x11, 0x70]);

        let mut incoming: &[u8] = &[0x01, 2, b'h', b'e', 0x89, 1, b'p', 0x80, 3, b'l', b'l', b'o'];
        assert_eq!(read_message(&mut incoming).unwrap(), b"hello");
        let mut too_big: &[u8] = &[0x81, 127, 0xff, 0, 0, 0, 0, 0, 0, 0];
        assert!(read_message(&mut too_big).is_err());
    }
}
