use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use serde_json::Value;

use crate::core::constants::{APP_NAME, APP_VERSION};
use crate::core::paths;
use crate::core::utils::{get_youtube_video_id, is_youtube_url};
use crate::network::{account, innertube, stream_proxy};

pub use crate::network::innertube::{select_audio_track, url_expires_within_secs, AudioKind, AudioTrackOption};

const DEFAULT_TRACK_PROXY_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct ChapterInfo {
    pub title: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone)]
pub struct ResolvedStream {
    pub stream_url: String,
    pub video_audio_url: Option<String>,
    pub title: String,
    pub uploader: String,
    pub duration_secs: u64,
    pub chapters: Vec<ChapterInfo>,
    pub fetched_at: Instant,
    pub audio_tracks: Vec<AudioTrackOption>,
    pub active_audio_track_id: String,
    pub user_agent: String,
}

#[derive(Debug, Clone)]
pub struct CommentItem {
    pub author: String,
    pub text: String,
    pub likes: u64,
}

const TURBOSTREAM_TTL: Duration = Duration::from_secs(15 * 60);

type InFlightSlot<T> = Arc<(Mutex<Option<Result<T, String>>>, Condvar)>;

struct SingleFlight<T> {
    in_flight: Mutex<HashMap<String, InFlightSlot<T>>>,
}

impl<T: Clone> SingleFlight<T> {
    fn new() -> Self {
        Self {
            in_flight: Mutex::new(HashMap::new()),
        }
    }

    fn run<F>(&self, key: &str, f: F) -> Result<T, String>
    where
        F: FnOnce() -> Result<T, String>,
    {
        let (slot, is_leader) = {
            let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(key) {
                (Arc::clone(existing), false)
            } else {
                let created = Arc::new((Mutex::new(None), Condvar::new()));
                map.insert(key.to_string(), Arc::clone(&created));
                (created, true)
            }
        };

        if !is_leader {
            let (lock, cvar) = &*slot;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            while guard.is_none() {
                guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            return guard
                .as_ref()
                .cloned()
                .unwrap_or_else(|| Err("In-flight stream resolution aborted".to_string()));
        }

        struct FlightGuard<'a, T> {
            map: &'a Mutex<HashMap<String, InFlightSlot<T>>>,
            key: String,
            slot: InFlightSlot<T>,
            completed: bool,
        }
        impl<T> Drop for FlightGuard<'_, T> {
            fn drop(&mut self) {
                if !self.completed {
                    if let Ok(mut map) = self.map.lock() {
                        map.remove(&self.key);
                    }
                    let (lock, cvar) = &*self.slot;
                    if let Ok(mut guard) = lock.lock() {
                        if guard.is_none() {
                            *guard = Some(Err("Stream resolution interrupted".to_string()));
                        }
                    }
                    cvar.notify_all();
                }
            }
        }

        let mut guard = FlightGuard {
            map: &self.in_flight,
            key: key.to_string(),
            slot: Arc::clone(&slot),
            completed: false,
        };

        let result = f();

        if let Ok(mut map) = self.in_flight.lock() {
            map.remove(key);
        }
        let (lock, cvar) = &*slot;
        {
            let mut res_guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            *res_guard = Some(result.clone());
        }
        cvar.notify_all();
        guard.completed = true;
        result
    }
}

/// Latest-wins 1-slot queue so rapid browsing drops stale prebuffer requests instead of piling up.
struct PrebufferQueue {
    pending: Mutex<Option<(String, bool, String)>>,
    notify: Condvar,
}

impl PrebufferQueue {
    fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            notify: Condvar::new(),
        }
    }

    fn enqueue(&self, url: String, prefer_high_bitrate: bool, preferred_lang: String) {
        if let Ok(mut guard) = self.pending.lock() {
            *guard = Some((url, prefer_high_bitrate, preferred_lang));
            self.notify.notify_one();
        }
    }

    fn take_blocking(&self) -> (String, bool, String) {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(item) = guard.take() {
                return item;
            }
            guard = self.notify.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    }
}

static STREAM_CACHE: OnceLock<Mutex<HashMap<String, ResolvedStream>>> = OnceLock::new();
static FAST_FLIGHT: OnceLock<SingleFlight<ResolvedStream>> = OnceLock::new();
static RESOLVE_FLIGHT: OnceLock<SingleFlight<ResolvedStream>> = OnceLock::new();
static YTDLP_EXEC_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static PREBUFFER_WORKER: OnceLock<Arc<PrebufferQueue>> = OnceLock::new();
static JS_RUNTIME_ARGS: OnceLock<Vec<String>> = OnceLock::new();
static PROBE_CLIENT: OnceLock<Client> = OnceLock::new();
static AUTO_UPDATED_YTDLP: AtomicBool = AtomicBool::new(false);

fn cache() -> &'static Mutex<HashMap<String, ResolvedStream>> {
    STREAM_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn fast_flight() -> &'static SingleFlight<ResolvedStream> {
    FAST_FLIGHT.get_or_init(SingleFlight::new)
}

fn resolve_flight() -> &'static SingleFlight<ResolvedStream> {
    RESOLVE_FLIGHT.get_or_init(SingleFlight::new)
}

fn ytdlp_exec_lock() -> &'static Mutex<()> {
    YTDLP_EXEC_LOCK.get_or_init(|| Mutex::new(()))
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Detects installed JS runtimes (deno, node, bun, quickjs) for yt-dlp EJS challenge solving.
/// Does NOT include `--remote-components ejs:github` by default so fast attempts avoid GitHub fetches.
fn js_runtime_base_args() -> &'static [String] {
    JS_RUNTIME_ARGS.get_or_init(|| {
        let mut args = Vec::new();
        #[cfg(windows)]
        let runtimes: &[(&str, &[&str])] = &[
            ("deno", &["deno.exe"]),
            ("node", &["node.exe"]),
            ("bun", &["bun.exe"]),
            ("quickjs", &["qjs.exe", "quickjs.exe"]),
        ];
        #[cfg(not(windows))]
        let runtimes: &[(&str, &[&str])] = &[
            ("deno", &["deno"]),
            ("node", &["node"]),
            ("bun", &["bun"]),
            ("quickjs", &["qjs", "quickjs"]),
        ];

        for (runtime, candidates) in runtimes {
            if let Some(path) = find_in_path(candidates) {
                args.push("--js-runtimes".to_string());
                args.push(format!("{}:{}", runtime, path.display()));
            }
        }
        args
    })
}

fn append_js_runtime_args(cmd: &mut Command, include_remote_components: bool) {
    let base = js_runtime_base_args();
    if base.is_empty() {
        return;
    }
    cmd.args(base);
    if include_remote_components {
        cmd.args(["--remote-components", "ejs:github"]);
    }
}

fn replace_file_atomic(tmp: &Path, dest: &Path) -> Result<(), String> {
    if dest.exists() {
        let backup = dest.with_extension("exe.old");
        let _ = fs::remove_file(&backup);
        if fs::rename(dest, &backup).is_ok() {
            if let Err(e) = fs::rename(tmp, dest) {
                let _ = fs::rename(&backup, dest);
                return Err(e.to_string());
            }
            let _ = fs::remove_file(&backup);
            return Ok(());
        }
        let _ = fs::remove_file(dest);
    }
    fs::rename(tmp, dest).map_err(|e| e.to_string())
}

pub fn find_yt_dlp_exe() -> Option<PathBuf> {
    let app_bin = paths::get_app_data_dir().join("yt-dlp.exe");
    if app_bin.is_file() {
        return Some(app_bin);
    }
    let bundled = paths::get_resource_path("libs/yt-dlp.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("yt-dlp.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn find_ffmpeg_exe() -> Option<PathBuf> {
    let bundled = paths::get_resource_path("libs/ffmpeg.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("ffmpeg.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

const YTDLP_RELEASE_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
const MIN_YTDLP_BINARY_BYTES: u64 = 5 * 1024 * 1024;

fn validate_pe_binary_header_and_size(header: &[u8], size: u64) -> Result<(), String> {
    if size < MIN_YTDLP_BINARY_BYTES {
        return Err(format!(
            "Downloaded yt-dlp binary is unexpectedly small ({} bytes)",
            size
        ));
    }
    if header.len() < 2 || header[0] != b'M' || header[1] != b'Z' {
        return Err("Downloaded yt-dlp binary is not a valid Windows executable".to_string());
    }
    Ok(())
}

fn validate_ytdlp_binary(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("Could not stat yt-dlp download: {}", e))?;
    let mut f = fs::File::open(path).map_err(|e| format!("Could not open yt-dlp download: {}", e))?;
    let mut hdr = [0u8; 2];
    f.read_exact(&mut hdr)
        .map_err(|e| format!("Could not read yt-dlp header: {}", e))?;
    validate_pe_binary_header_and_size(&hdr, meta.len())
}

/// Downloads or updates standalone yt-dlp.exe into %APPDATA%/tunevia/yt-dlp.exe
/// with identity encoding, up to 3 retry/resume attempts, and PE header + size validation.
pub fn ensure_or_update_yt_dlp(force_update: bool) -> Result<PathBuf, String> {
    if !force_update {
        if let Some(existing) = find_yt_dlp_exe() {
            return Ok(existing);
        }
    }
    let dest = paths::get_app_data_dir().join("yt-dlp.exe");
    let tmp = dest.with_extension("exe.tmp");
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::remove_file(&tmp);

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(600))
        .no_gzip()
        .user_agent(format!("{}/{}", APP_NAME, APP_VERSION))
        .build()
        .map_err(|e| e.to_string())?;

    let mut downloaded: u64 = 0;
    let mut expected_total: Option<u64> = None;
    let mut last_err = String::from("Could not download yt-dlp.");

    for attempt in 0..3u32 {
        let mut req = client
            .get(YTDLP_RELEASE_URL)
            .header("Accept-Encoding", "identity");
        if downloaded > 0 {
            req = req.header("Range", format!("bytes={}-", downloaded));
        }

        let mut resp = match req.send() {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("Could not download yt-dlp: {}", e);
                std::thread::sleep(Duration::from_millis(500 * (attempt as u64 + 1)));
                continue;
            }
        };

        let status = resp.status().as_u16();
        let append_mode = if status == 206 && downloaded > 0 {
            if expected_total.is_none() {
                if let Some(rem) = resp.content_length() {
                    expected_total = Some(downloaded.saturating_add(rem));
                }
            }
            true
        } else if status == 200 {
            downloaded = 0;
            expected_total = resp.content_length();
            false
        } else {
            last_err = format!("yt-dlp download HTTP error: status {}", status);
            downloaded = 0;
            expected_total = None;
            let _ = fs::remove_file(&tmp);
            std::thread::sleep(Duration::from_millis(500 * (attempt as u64 + 1)));
            continue;
        };

        let mut file = if append_mode {
            match fs::OpenOptions::new().create(true).append(true).open(&tmp) {
                Ok(f) => f,
                Err(e) => return Err(e.to_string()),
            }
        } else {
            match fs::File::create(&tmp) {
                Ok(f) => f,
                Err(e) => return Err(e.to_string()),
            }
        };

        let mut buf = [0u8; 65_536];
        let mut read_failed = false;
        loop {
            match resp.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        let _ = fs::remove_file(&tmp);
                        return Err(e.to_string());
                    }
                    downloaded = downloaded.saturating_add(n as u64);
                }
                Err(e) => {
                    last_err = format!("yt-dlp stream interrupted: {}", e);
                    read_failed = true;
                    break;
                }
            }
        }
        let _ = file.flush();
        drop(file);

        if read_failed {
            std::thread::sleep(Duration::from_millis(600 * (attempt as u64 + 1)));
            continue;
        }
        if let Some(total) = expected_total {
            if downloaded < total {
                last_err = format!(
                    "yt-dlp download incomplete ({} of {} bytes)",
                    downloaded, total
                );
                std::thread::sleep(Duration::from_millis(600 * (attempt as u64 + 1)));
                continue;
            }
        }

        match validate_ytdlp_binary(&tmp) {
            Ok(()) => {
                replace_file_atomic(&tmp, &dest)?;
                return Ok(dest);
            }
            Err(e) => {
                last_err = e;
                downloaded = 0;
                expected_total = None;
                let _ = fs::remove_file(&tmp);
                std::thread::sleep(Duration::from_millis(500 * (attempt as u64 + 1)));
            }
        }
    }

    let _ = fs::remove_file(&tmp);
    Err(last_err)
}

fn probe_client() -> Option<&'static Client> {
    if let Some(c) = PROBE_CLIENT.get() {
        return Some(c);
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent("VLC/3.0.21 LibVLC/3.0.21")
        .build()
        .ok()?;
    let _ = PROBE_CLIENT.set(client);
    PROBE_CLIENT.get()
}

/// Checks that an HTTP(S) fallback stream URL is reachable using a bounded 16 KiB probe
/// (never open-ended `Range: bytes=0-` which triggers YouTube GVS throttling).
fn probe_stream_url(url: &str, user_agent: &str, content_length: Option<u64>) -> bool {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return true;
    }
    let Some(client) = probe_client() else {
        return true;
    };
    if stream_proxy::is_proxyable_youtube_stream(url, content_length) {
        return innertube::probe_candidate_bounded(client, url, user_agent, content_length);
    }
    let req = if url.contains("googlevideo.com") && url.contains("/videoplayback") {
        client.get(stream_proxy::with_range_param(url, 0, 16_383))
    } else {
        client.get(url).header("Range", "bytes=0-16383")
    };
    let req = if user_agent.is_empty() { req } else { req.header("User-Agent", user_agent) };
    match req.send() {
        Ok(resp) => {
            let code = resp.status().as_u16();
            code != 401 && code != 403 && code != 404 && code != 410
        }
        Err(_) => true,
    }
}

fn has_audio_codec(fmt: &Value) -> bool {
    fmt.get("acodec")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty() && s != "none")
        .unwrap_or(false)
}

fn parse_resolved_stream(val: &Value, video_mode: bool) -> Result<ResolvedStream, String> {
    if video_mode && val.get("vcodec").and_then(Value::as_str) == Some("none") {
        return Err("The resolved stream does not contain video".to_string());
    }
    let stream_url = val
        .get("url")
        .and_then(|v| v.as_str())
        .or_else(|| {
            val.get("requested_formats")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    if !video_mode {
                        arr.iter()
                            .find(|f| has_audio_codec(f) && f.get("url").and_then(|u| u.as_str()).is_some())
                            .or_else(|| arr.first())
                    } else {
                        arr.iter().find(|f| {
                            f.get("vcodec").and_then(Value::as_str).is_some_and(|codec| codec != "none")
                        })
                    }
                })
                .and_then(|f| f.get("url"))
                .and_then(|u| u.as_str())
        })
        .ok_or_else(|| "No playable stream URL returned".to_string())?
        .to_string();

    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Title")
        .to_string();
    let uploader = val
        .get("uploader")
        .or_else(|| val.get("channel"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Artist")
        .to_string();
    let duration_secs = val
        .get("duration")
        .and_then(|v| v.as_f64())
        .map(|d| d.max(0.0) as u64)
        .unwrap_or(0);

    let chapters = val
        .get("chapters")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let title = c.get("title")?.as_str()?.to_string();
                    let start_ms = (c.get("start_time")?.as_f64()? * 1000.0) as i64;
                    let end_ms = (c.get("end_time")?.as_f64()? * 1000.0) as i64;
                    Some(ChapterInfo {
                        title,
                        start_ms,
                        end_ms,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let default_agent = format_user_agent(val, "");
    let user_agent = if video_mode {
        format_user_agent(resolved_format(val, &stream_url), default_agent)
    } else {
        default_agent
    };
    Ok(ResolvedStream {
        stream_url,
        video_audio_url: if video_mode {
            val.get("requested_formats").and_then(Value::as_array).and_then(|formats| {
                formats.iter().find(|format| {
                    has_audio_codec(format) && format.get("vcodec").and_then(Value::as_str) == Some("none")
                })
            }).and_then(|format| format.get("url")).and_then(Value::as_str).map(str::to_owned)
        } else {
            None
        },
        title,
        uploader,
        duration_secs,
        chapters,
        fetched_at: Instant::now(),
        audio_tracks: Vec::new(),
        active_audio_track_id: String::new(),
        user_agent: user_agent.to_string(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct YtDlpAttempt<'a> {
    fmt: &'a str,
    use_cookies: bool,
    extractor_args: Option<&'a str>,
    use_js_runtime: bool,
    include_remote_components: bool,
}

fn build_ytdlp_fallback_attempts<'a>(fmt: &'a str, fallback_fmt: &'a str) -> [YtDlpAttempt<'a>; 3] {
    [
        // Attempt 1: try visionos/web_safari/ios WITHOUT JS runtimes (avoids Node startup + 360 MB RAM).
        YtDlpAttempt {
            fmt,
            use_cookies: false,
            extractor_args: Some("youtube:player_client=visionos,web_safari,ios"),
            use_js_runtime: false,
            include_remote_components: false,
        },
        // Attempt 2: cookies + default clients without JS runtime.
        YtDlpAttempt {
            fmt,
            use_cookies: true,
            extractor_args: None,
            use_js_runtime: false,
            include_remote_components: false,
        },
        // Attempt 3 (final): full JS runtime + remote EJS components + cookies.
        YtDlpAttempt {
            fmt: fallback_fmt,
            use_cookies: true,
            extractor_args: Some("youtube:player_client=web,web_safari,mweb"),
            use_js_runtime: true,
            include_remote_components: true,
        },
    ]
}

/// The address yt-dlp gets for a signed-in request. It sends the cookies only to the host in it.
fn account_url(url: &str) -> String {
    match get_youtube_video_id(url) {
        Some(id) => format!("https://www.youtube.com/watch?v={id}"),
        None => url.to_string(),
    }
}

/// Whether yt-dlp can sign in by itself. This is only the second choice, because it needs cookies and a
/// JavaScript runtime. Tunevia's own way (`player_script.rs`) works for every user.
fn can_use_account(url: &str) -> bool {
    (is_youtube_url(url) || url.trim().len() == 11)
        && reqwest::Url::parse(&account_url(url)).is_ok_and(|parsed| {
            parsed.scheme() == "https"
                && parsed.host_str().is_some_and(|host| host == "youtube.com" || host.ends_with(".youtube.com"))
        })
        && account::has_browser_session()
}

/// Starts yt-dlp, passing the account through its standard input when there is one.
fn spawn_yt_dlp(cmd: &mut Command, login: Option<&str>) -> std::io::Result<Child> {
    let Some(login) = login else {
        return cmd.stdin(Stdio::null()).spawn();
    };
    let mut child = cmd.args(["--config-locations", "-"]).stdin(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // When this fails yt-dlp has already stopped, and its own error says more.
        let _ = stdin.write_all(login.as_bytes());
    }
    Ok(child)
}

/// The reason yt-dlp gives, without its video ID prefix and command-line advice.
fn yt_dlp_error(stderr: &str) -> String {
    let line = stderr
        .lines()
        .rev()
        .find(|line| line.starts_with("ERROR:"))
        .or_else(|| stderr.lines().last())
        .unwrap_or("unknown error");
    let text = line.trim_start_matches("ERROR:").trim();
    let text = match text.strip_prefix("[youtube] ").and_then(|rest| rest.split_once(": ")) {
        Some((_, reason)) => reason,
        None => text,
    };
    text.split(" Use --").next().unwrap_or(text).trim().to_string()
}

fn run_yt_dlp_resolve(
    exe: &Path,
    url: &str,
    fmt: &str,
    cookies: Option<&Path>,
    login: Option<&str>,
    extractor_args: Option<&str>,
    video_mode: bool,
    use_js_runtime: bool,
    include_remote_components: bool,
) -> Result<ResolvedStream, String> {
    // Global lock guarantees at most 1 yt-dlp.exe resolve process runs at any time.
    let _exec_guard = ytdlp_exec_lock().lock().unwrap_or_else(|e| e.into_inner());

    let mut cmd = Command::new(exe);
    cmd.args([
        "--dump-single-json",
        "--no-playlist",
        "--no-warnings",
        "--no-cache-dir",
        "-f",
        fmt,
    ]);
    if use_js_runtime {
        append_js_runtime_args(&mut cmd, include_remote_components);
    }
    if video_mode {
        cmd.args(["--socket-timeout", "10", "--retries", "1", "--extractor-retries", "1"]);
    }
    if let Some(ea) = extractor_args {
        cmd.arg("--extractor-args").arg(ea);
    }
    if let Some(c) = cookies {
        cmd.arg("--cookies").arg(c);
    }
    cmd.arg(url);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = spawn_yt_dlp(&mut cmd, login)
        .and_then(Child::wait_with_output)
        .map_err(|e| format!("Failed to start yt-dlp: {}", e))?;
    if !output.status.success() {
        return Err(format!("yt-dlp error: {}", yt_dlp_error(&String::from_utf8_lossy(&output.stderr))));
    }

    let val: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Failed to parse yt-dlp metadata: {}", e))?;
    let mut resolved = parse_resolved_stream(&val, video_mode)?;
    let video_format = resolved_format(&val, &resolved.stream_url);
    let video_size = video_mode
        .then(|| video_component_size(video_format, &resolved.stream_url))
        .flatten();
    if !probe_stream_url(&resolved.stream_url, &resolved.user_agent, video_size) {
        return Err("Stream URL rejected HTTP playback".to_string());
    }
    if video_mode {
        if let Some(audio) = resolved.video_audio_url.as_deref() {
            let audio_format = resolved_format(&val, audio);
            let audio_agent = format_user_agent(audio_format, format_user_agent(&val, ""));
            let audio_size = video_component_size(audio_format, audio);
            if !probe_stream_url(audio, audio_agent, audio_size) {
                return Err("The video audio stream could not be opened".to_string());
            }
            resolved.video_audio_url = Some(proxy_video_component(audio_format, audio, "audio", audio_agent, audio_size));
        }
        resolved.stream_url = proxy_video_component(video_format, &resolved.stream_url, "video", &resolved.user_agent, video_size);
    } else {
        // Without the proxy LibVLC keeps one open-ended request open, which YouTube slows down and drops.
        let format = resolved_format(&val, &resolved.stream_url);
        let size = video_component_size(format, &resolved.stream_url);
        let container = if format.get("ext").and_then(Value::as_str) == Some("webm") { "webm" } else { "mp4" };
        if let Some(local_url) = innertube::proxy_stream(
            &get_youtube_video_id(url).unwrap_or_default(),
            &resolved.stream_url,
            size,
            &format!("audio/{container}"),
            &resolved.user_agent,
        ) {
            resolved.stream_url = local_url;
        }
    }
    Ok(resolved)
}

fn resolved_format<'a>(metadata: &'a Value, url: &str) -> &'a Value {
    metadata.get("requested_formats").and_then(Value::as_array)
        .and_then(|formats| formats.iter().find(|f| f.get("url").and_then(Value::as_str) == Some(url)))
        .unwrap_or(metadata)
}

fn format_user_agent<'a>(format: &'a Value, fallback: &'a str) -> &'a str {
    format.pointer("/http_headers/User-Agent").and_then(Value::as_str)
        .filter(|agent| !agent.trim().is_empty()).unwrap_or(fallback)
}

fn video_component_size(format: &Value, url: &str) -> Option<u64> {
    format.get("filesize").and_then(Value::as_u64).or_else(|| {
        reqwest::Url::parse(url).ok()?.query_pairs().find(|(key, _)| key == "clen")?.1.parse().ok()
    })
}

fn proxy_video_component(format: &Value, url: &str, kind: &str, user_agent: &str, size: Option<u64>) -> String {
    if stream_proxy::is_proxyable_youtube_stream(url, size) {
        let container = if format.get("ext").and_then(Value::as_str) == Some("webm") { "webm" } else { "mp4" };
        if let Ok(local_url) = stream_proxy::register_stream(
            url.to_string(), size.unwrap_or(0), format!("{kind}/{container}"), user_agent.to_string(),
        ) {
            return local_url;
        }
    }
    url.to_string()
}

fn get_cached_stream(cache_key: &str) -> Option<ResolvedStream> {
    let guard = cache().lock().ok()?;
    let hit = guard.get(cache_key)?;
    if hit.fetched_at.elapsed() >= TURBOSTREAM_TTL {
        return None;
    }
    if std::iter::once(hit.stream_url.as_str()).chain(hit.video_audio_url.as_deref()).any(|source| {
        stream_proxy::extract_token_from_proxy_url(source).is_some()
            && !stream_proxy::is_proxy_url_registered(source)
    }) {
        return None;
    }
    Some(hit.clone())
}

fn cache_resolved(cache_key: String, resolved: &ResolvedStream) {
    if let Ok(mut guard) = cache().lock() {
        if guard.len() > 40 {
            guard.retain(|_, v| v.fetched_at.elapsed() < TURBOSTREAM_TTL);
        }
        guard.insert(cache_key, resolved.clone());
    }
}

/// Removes cached stream entries for `url` (e.g. when StreamGuard needs a fresh upstream URL).
pub fn invalidate_cached_stream(url: &str) {
    let prefix = format!("{}|", url);
    if let Ok(mut guard) = cache().lock() {
        guard.retain(|k, _| !k.starts_with(&prefix));
    }
}

fn normalize_lang_key(preferred_lang: &str) -> String {
    let trimmed = preferred_lang.trim().to_ascii_lowercase();
    if trimmed == "default" || trimmed == "original" {
        String::new()
    } else {
        trimmed
    }
}

/// Registers an individual `AudioTrackOption` through the local loopback Range proxy when eligible,
/// allowing sub-200ms in-place audio language switching without re-querying InnerTube.
pub fn proxy_audio_track(track: &AudioTrackOption, user_agent: &str, video_id: &str) -> String {
    let user_agent = if user_agent.trim().is_empty() { DEFAULT_TRACK_PROXY_UA } else { user_agent };
    innertube::proxy_stream(video_id, &track.url, track.content_length, &track.mime_type, user_agent)
        .unwrap_or_else(|| track.url.clone())
}

fn proxied_url(video_id: &str, stream: &innertube::FastAudioStream) -> String {
    innertube::proxy_stream(
        video_id,
        &stream.stream_url,
        stream.content_length,
        &stream.mime_type,
        &stream.user_agent,
    )
    .unwrap_or_else(|| stream.stream_url.clone())
}

/// Pure-Rust InnerTube + local chunked proxy resolution (never spawns yt-dlp.exe).
fn resolve_youtube_audio_fast_cached(
    url: &str,
    prefer_high_bitrate: bool,
    preferred_lang: &str,
) -> Result<ResolvedStream, String> {
    if !is_youtube_url(url) && url.trim().len() != 11 {
        return Err("Not a YouTube URL".to_string());
    }
    let video_id = get_youtube_video_id(url)
        .ok_or_else(|| "Could not extract YouTube video ID".to_string())?;
    let lang_key = normalize_lang_key(preferred_lang);
    let cache_key = format!("{}|{}|false|{}", url, prefer_high_bitrate, lang_key);
    if let Some(hit) = get_cached_stream(&cache_key) {
        return Ok(hit);
    }

    fast_flight().run(&cache_key, || {
        if let Some(hit) = get_cached_stream(&cache_key) {
            return Ok(hit);
        }
        let fast =
            innertube::resolve_audio_stream_fast_with_lang(&video_id, prefer_high_bitrate, &lang_key)?;
        let stream_url = proxied_url(&video_id, &fast);

        let resolved = ResolvedStream {
            video_audio_url: None,
            stream_url,
            title: fast.title,
            uploader: fast.uploader,
            duration_secs: fast.duration_secs,
            chapters: Vec::new(),
            fetched_at: Instant::now(),
            audio_tracks: fast.audio_tracks,
            active_audio_track_id: fast.active_audio_track_id,
            user_agent: fast.user_agent,
        };
        cache_resolved(cache_key.clone(), &resolved);
        Ok(resolved)
    })
}

/// Resolves only what YouTube serves directly. Anything slower counts as an error.
pub fn resolve_directly(url: &str, prefer_high_bitrate: bool, preferred_lang: &str) -> Result<ResolvedStream, String> {
    resolve_youtube_audio_fast_cached(url, prefer_high_bitrate, preferred_lang)
}

/// Opens a restricted video with the signed-in account.
fn resolve_youtube_with_account(
    url: &str,
    prefer_high_bitrate: bool,
    video_mode: bool,
    lang_key: &str,
) -> Result<ResolvedStream, String> {
    let video_id = get_youtube_video_id(url).ok_or("Could not extract YouTube video ID")?;
    let (main, audio) = if video_mode {
        let found = innertube::resolve_video_with_account(&video_id)?;
        (found.video, found.audio)
    } else {
        (innertube::resolve_audio_with_account(&video_id, prefer_high_bitrate, lang_key)?, None)
    };
    Ok(ResolvedStream {
        video_audio_url: audio.as_ref().map(|audio| proxied_url(&video_id, audio)),
        stream_url: proxied_url(&video_id, &main),
        title: main.title,
        uploader: main.uploader,
        duration_secs: main.duration_secs,
        chapters: Vec::new(),
        fetched_at: Instant::now(),
        // The sound of a separate video stream can be changed too.
        audio_tracks: audio.as_ref().map_or(main.audio_tracks, |audio| audio.audio_tracks.clone()),
        active_audio_track_id: audio.map_or(main.active_audio_track_id, |audio| audio.active_audio_track_id),
        user_agent: main.user_agent,
    })
}

/// Pure-Rust InnerTube video resolver (separate `VISIONOS` streams or muxed MP4).
fn resolve_youtube_video_fast_cached(url: &str) -> Result<ResolvedStream, String> {
    if !is_youtube_url(url) && url.trim().len() != 11 {
        return Err("Not a YouTube URL".to_string());
    }
    let video_id = get_youtube_video_id(url)
        .ok_or_else(|| "Could not extract YouTube video ID".to_string())?;
    let cache_key = format!("{}|true|true|", url);
    if let Some(hit) = get_cached_stream(&cache_key) {
        return Ok(hit);
    }

    fast_flight().run(&cache_key, || {
        if let Some(hit) = get_cached_stream(&cache_key) {
            return Ok(hit);
        }
        let found = innertube::resolve_video_stream_fast(&video_id)?;
        let fast = found.video;
        let stream_url = proxied_url(&video_id, &fast);
        let resolved = ResolvedStream {
            video_audio_url: found.audio.as_ref().map(|audio| proxied_url(&video_id, audio)),
            stream_url,
            title: fast.title,
            uploader: fast.uploader,
            duration_secs: fast.duration_secs,
            chapters: Vec::new(),
            fetched_at: Instant::now(),
            // The sound can be changed when YouTube sends it separately.
            audio_tracks: found.audio.as_ref().map(|audio| audio.audio_tracks.clone()).unwrap_or_default(),
            active_audio_track_id: found.audio.map(|audio| audio.active_audio_track_id).unwrap_or_default(),
            user_agent: fast.user_agent,
        };
        cache_resolved(cache_key.clone(), &resolved);
        Ok(resolved)
    })
}

pub fn resolve_stream_with_lang(
    url: &str,
    cookies: Option<&Path>,
    prefer_high_bitrate: bool,
    video_mode: bool,
    preferred_lang: &str,
) -> Result<ResolvedStream, String> {
    resolve_stream_notify(url, cookies, prefer_high_bitrate, video_mode, preferred_lang, || {})
}

/// Like [`resolve_stream_with_lang`]. `on_account` runs before a video is opened with the signed-in
/// account, which takes much longer than usual.
pub fn resolve_stream_notify(
    url: &str,
    cookies: Option<&Path>,
    prefer_high_bitrate: bool,
    video_mode: bool,
    preferred_lang: &str,
    on_account: impl Fn(),
) -> Result<ResolvedStream, String> {
    let lang_key = normalize_lang_key(preferred_lang);
    let cache_key = format!("{}|{}|{}|{}", url, prefer_high_bitrate, video_mode, lang_key);
    if let Some(hit) = get_cached_stream(&cache_key) {
        return Ok(hit);
    }

    resolve_flight().run(&cache_key, || {
        if let Some(hit) = get_cached_stream(&cache_key) {
            return Ok(hit);
        }

        // Fast pure-Rust InnerTube resolution for YouTube audio AND video playback.
        let mut needs_account = false;
        if is_youtube_url(url) || url.trim().len() == 11 {
            if video_mode {
                if prefer_high_bitrate {
                    match resolve_youtube_video_fast_cached(url) {
                        Ok(resolved) => {
                            cache_resolved(cache_key.clone(), &resolved);
                            return Ok(resolved);
                        }
                        Err(e) => needs_account = e == innertube::ERR_NEEDS_ACCOUNT,
                    }
                }
            } else {
                match resolve_youtube_audio_fast_cached(url, prefer_high_bitrate, &lang_key) {
                    Ok(resolved) => return Ok(resolved),
                    Err(e) => needs_account = e == innertube::ERR_NEEDS_ACCOUNT,
                }
            }
        }
        let use_account = can_use_account(url) && !js_runtime_base_args().is_empty();
        if needs_account {
            let result = if account::is_signed_in() {
                on_account();
                resolve_youtube_with_account(url, prefer_high_bitrate, video_mode, &lang_key)
            } else {
                Err(innertube::ERR_NEEDS_ACCOUNT.to_string())
            };
            match result {
                Ok(resolved) => {
                    cache_resolved(cache_key.clone(), &resolved);
                    return Ok(resolved);
                }
                Err(e) if !use_account && cookies.is_none() => return Err(e),
                Err(e) if account::is_signed_in() && !innertube::is_worth_another_try(&e) => return Err(e),
                Err(_) => {}
            }
        }

        let exe = ensure_or_update_yt_dlp(false)?;
        let fmt = if video_mode {
            // InnerTube has already tried muxed video. Many VODs only offer separate MP4 tracks.
            "bestvideo[height<=240][ext=mp4]+bestaudio[ext=m4a][abr<=64]/bestvideo[height<=240]+bestaudio[abr<=64]/best[height<=360]/best"
        } else if prefer_high_bitrate {
            "bestaudio[abr>=128]/bestaudio/best"
        } else {
            "bestaudio[abr<=96]/bestaudio/best"
        };
        let fallback_fmt = if video_mode {
            fmt
        } else {
            "bestaudio/best"
        };

        let mut last_err = None;
        let mut attempts = build_ytdlp_fallback_attempts(fmt, fallback_fmt);
        if video_mode && !use_account {
            // Let the installed yt-dlp select its current clients before trying legacy clients.
            attempts.swap(0, 1);
        }
        let resolve_with_account = |exe: &Path| {
            if !needs_account {
                on_account();
            }
            let login = account::yt_dlp_login()?;
            run_yt_dlp_resolve(exe, &account_url(url), fmt, None, Some(&login), None, video_mode, true, true)
        };
        let mut account_tried = false;
        for attempt in attempts {
            if needs_account && !attempt.use_cookies {
                continue;
            }
            if use_account && attempt.use_cookies {
                // The signed-in account takes the place of a cookies file.
                if !account_tried {
                    account_tried = true;
                    match resolve_with_account(&exe) {
                        Ok(resolved) => {
                            cache_resolved(cache_key.clone(), &resolved);
                            return Ok(resolved);
                        }
                        Err(e) => last_err = Some(e),
                    }
                }
                continue;
            }
            let attempt_cookies = if attempt.use_cookies { cookies } else { None };
            match run_yt_dlp_resolve(
                &exe,
                url,
                attempt.fmt,
                attempt_cookies,
                None,
                attempt.extractor_args,
                video_mode,
                attempt.use_js_runtime,
                attempt.include_remote_components,
            ) {
                Ok(resolved) => {
                    cache_resolved(cache_key.clone(), &resolved);
                    return Ok(resolved);
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }

        // If an outdated yt-dlp binary failed or returned only 403 streams, download latest once and retry.
        if !AUTO_UPDATED_YTDLP.swap(true, Ordering::SeqCst) {
            if let Ok(fresh_exe) = ensure_or_update_yt_dlp(true) {
                let retried = if use_account {
                    resolve_with_account(&fresh_exe)
                } else {
                    run_yt_dlp_resolve(&fresh_exe, url, fmt, cookies, None, None, video_mode, true, true)
                };
                if let Ok(resolved) = retried {
                    cache_resolved(cache_key.clone(), &resolved);
                    return Ok(resolved);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| "Could not resolve a playable stream URL.".to_string()))
    })
}

pub fn resolve_stream(
    url: &str,
    cookies: Option<&Path>,
    prefer_high_bitrate: bool,
    video_mode: bool,
) -> Result<ResolvedStream, String> {
    resolve_stream_with_lang(url, cookies, prefer_high_bitrate, video_mode, "")
}

fn ensure_prebuffer_worker() -> &'static Arc<PrebufferQueue> {
    PREBUFFER_WORKER.get_or_init(|| {
        let queue = Arc::new(PrebufferQueue::new());
        let worker_q = Arc::clone(&queue);
        let _ = std::thread::Builder::new()
            .name("tunevia-prebuffer".to_string())
            .spawn(move || loop {
                let (url, prefer_hi, pref_lang) = worker_q.take_blocking();
                if let Ok(resolved) =
                    resolve_youtube_audio_fast_cached(&url, prefer_hi, &pref_lang)
                {
                    if let Some(token) =
                        stream_proxy::extract_token_from_proxy_url(&resolved.stream_url)
                    {
                        let _ = stream_proxy::prewarm_head(&token);
                    }
                }
            });
        queue
    })
}

/// Pure-Rust InnerTube + head-cache prewarmer with preferred audio language on a single serial worker thread.
/// Never spawns `yt-dlp.exe` and overwrites any unstarted older queued URL.
pub fn prebuffer_async_with_lang(
    url: String,
    _cookies: Option<PathBuf>,
    prefer_high_bitrate: bool,
    preferred_lang: String,
) {
    if !is_youtube_url(&url) && url.trim().len() != 11 {
        return;
    }
    ensure_prebuffer_worker().enqueue(url, prefer_high_bitrate, preferred_lang);
}

/// Pure-Rust InnerTube + head-cache prewarmer on a single serial worker thread.
/// Never spawns `yt-dlp.exe` and overwrites any unstarted older queued URL.
pub fn prebuffer_async(url: String, cookies: Option<PathBuf>, prefer_high_bitrate: bool) {
    prebuffer_async_with_lang(url, cookies, prefer_high_bitrate, String::new());
}

fn supports_embedded_thumbnail(audio_format: &str) -> bool {
    matches!(
        audio_format.trim().to_ascii_lowercase().as_str(),
        "mp3" | "m4a" | "opus" | "flac"
    )
}

fn build_download_format_args(video_mode: bool, audio_format: &str) -> Vec<String> {
    let mut args = vec!["--newline".to_string(), "--no-warnings".to_string()];
    if video_mode {
        args.extend([
            "-f".to_string(),
            "bestvideo[ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/best".to_string(),
            "--merge-output-format".to_string(),
            "mp4".to_string(),
        ]);
    } else {
        args.extend([
            "-x".to_string(),
            "--audio-format".to_string(),
            audio_format.to_string(),
            "--audio-quality".to_string(),
            "0".to_string(),
        ]);
        if supports_embedded_thumbnail(audio_format) {
            args.push("--embed-thumbnail".to_string());
        }
    }
    args
}

/// Forwards a child's output line by line. File names can arrive in the Windows code page, and
/// stopping at the first line that is not UTF-8 would close the pipe and make yt-dlp fail.
fn forward_output_lines(mut reader: impl BufRead, tx: &mpsc::Sender<String>) {
    let mut raw = Vec::new();
    while reader.read_until(b'\n', &mut raw).is_ok_and(|read| read > 0) {
        let line = String::from_utf8_lossy(&raw).trim_end().to_string();
        raw.clear();
        if tx.send(line).is_err() {
            break;
        }
    }
}

/// Stops a child and everything it started. yt-dlp.exe runs as two processes and starts FFmpeg, and
/// killing only the first one leaves the rest working.
fn kill_process_tree(child: &mut Child) {
    // The process ID stays reserved for this child while its handle is open.
    #[cfg(windows)]
    if matches!(child.try_wait(), Ok(None)) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let _ = Command::new(Path::new(&root).join("System32").join("taskkill.exe"))
            .args(["/T", "/F", "/PID"])
            .arg(child.id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A video opened from a playlist or mix carries the list in its URL, which yt-dlp would download whole.
fn is_single_video_url(url: &str) -> bool {
    get_youtube_video_id(url).is_some()
}

fn run_child_with_cancel(
    child: &mut Child,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str),
) -> Result<ExitStatus, String> {
    let (tx, rx) = mpsc::channel::<String>();
    let reader_handle = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            forward_output_lines(BufReader::new(stdout), &tx);
        })
    });

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(rx);
            kill_process_tree(child);
            return Err("Download cancelled".to_string());
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => on_line(&line),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if cancel.load(Ordering::Relaxed) {
        drop(rx);
        kill_process_tree(child);
        return Err("Download cancelled".to_string());
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    if let Some(h) = reader_handle {
        let _ = h.join();
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Download cancelled".to_string());
    }
    Ok(status)
}

pub fn download_media_cancellable(
    url: &str,
    output_dir: &Path,
    video_mode: bool,
    audio_format: &str,
    cookies: Option<&Path>,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(&str),
) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Download cancelled".to_string());
    }
    let exe = ensure_or_update_yt_dlp(false)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("Download cancelled".to_string());
    }
    fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;

    let first =
        run_download(&exe, Source::Url(url), output_dir, video_mode, audio_format, cookies, None, cancel, &mut on_progress);
    if first.is_ok() || cancel.load(Ordering::Relaxed) || !account::is_signed_in() {
        return first;
    }
    // It may be a video or playlist that only the account can open.
    let video_id = get_youtube_video_id(url).filter(|_| is_youtube_url(url) || url.trim().len() == 11);
    if let Some(info) = video_id.and_then(|id| innertube::account_download_info(&id).ok()) {
        let file = DownloadInfo::write(&info)?;
        let second = run_download(
            &exe,
            Source::Info(&file.0),
            output_dir,
            video_mode,
            audio_format,
            None,
            None,
            cancel,
            &mut on_progress,
        );
        if second.is_ok() || cancel.load(Ordering::Relaxed) {
            return second;
        }
    }
    if !can_use_account(url) || js_runtime_base_args().is_empty() {
        return first;
    }
    let login = account::yt_dlp_login()?;
    let url = account_url(url);
    let source = Source::Url(&url);
    run_download(&exe, source, output_dir, video_mode, audio_format, None, Some(&login), cancel, &mut on_progress)
}

/// What yt-dlp downloads: an address it looks up itself, or a file that describes the video already.
#[derive(Clone, Copy)]
enum Source<'a> {
    Url(&'a str),
    Info(&'a Path),
}

/// A description file for yt-dlp. It is deleted when the download is over.
struct DownloadInfo(PathBuf);

impl DownloadInfo {
    fn write(info: &Value) -> Result<Self, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("download-{}-{number}.json", std::process::id());
        let file = Self(paths::get_app_data_dir().join(name));
        fs::write(&file.0, info.to_string()).map_err(|e| e.to_string())?;
        Ok(file)
    }
}

impl Drop for DownloadInfo {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn run_download(
    exe: &Path,
    source: Source,
    output_dir: &Path,
    video_mode: bool,
    audio_format: &str,
    cookies: Option<&Path>,
    login: Option<&str>,
    cancel: &AtomicBool,
    on_progress: &mut impl FnMut(&str),
) -> Result<String, String> {
    let template = output_dir.join("%(title)s.%(ext)s");

    let mut cmd = Command::new(exe);
    cmd.args(build_download_format_args(video_mode, audio_format));
    cmd.args(["--encoding", "utf-8"]);
    if matches!(source, Source::Url(url) if is_single_video_url(url)) {
        cmd.arg("--no-playlist");
    }
    cmd.arg("-o").arg(template);
    append_js_runtime_args(&mut cmd, true);

    if let Some(ff) = find_ffmpeg_exe() {
        if let Some(ff_dir) = ff.parent() {
            cmd.arg("--ffmpeg-location").arg(ff_dir);
        }
    }
    if let Some(c) = cookies {
        cmd.arg("--cookies").arg(c);
    }
    match source {
        Source::Url(url) => cmd.arg(url),
        Source::Info(file) => cmd.arg("--load-info-json").arg(file),
    };
    cmd.stdout(Stdio::piped())
        // Nothing reads errors here, and a full pipe would stop the download.
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = spawn_yt_dlp(&mut cmd, login)
        .map_err(|e| format!("Failed to start download: {}", e))?;

    let status = run_child_with_cancel(&mut child, cancel, |line| {
        if let Some(human) = humanize_progress_line(line) {
            on_progress(&human);
        }
    })?;

    if status.success() {
        Ok("Download complete".to_string())
    } else {
        Err("Download failed. Check your connection or URL and try again.".to_string())
    }
}

pub fn download_media(
    url: &str,
    output_dir: &Path,
    video_mode: bool,
    audio_format: &str,
    cookies: Option<&Path>,
    on_progress: impl FnMut(&str),
) -> Result<String, String> {
    let cancel = AtomicBool::new(false);
    download_media_cancellable(
        url,
        output_dir,
        video_mode,
        audio_format,
        cookies,
        &cancel,
        on_progress,
    )
}

pub fn download_audio(
    url: &str,
    output_dir: &Path,
    format: &str,
    cookies: Option<&Path>,
    on_progress: impl FnMut(&str),
) -> Result<String, String> {
    download_media(url, output_dir, false, format, cookies, on_progress)
}

pub fn humanize_progress_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix("[download]") {
        let rest = rest.trim();
        if let Some(pct_idx) = rest.find('%') {
            let pct = rest[..=pct_idx].trim();
            return Some(format!("Downloading, {} complete", pct));
        }
    } else if trimmed.starts_with("[ExtractAudio]") {
        return Some("Converting audio format, please wait.".to_string());
    }
    None
}

pub fn fetch_comments(url: &str, limit: usize, cookies: Option<&Path>) -> Result<Vec<CommentItem>, String> {
    let exe = ensure_or_update_yt_dlp(false)?;
    let first = run_fetch_comments(&exe, url, limit, cookies, None);
    if first.is_ok() || !can_use_account(url) {
        return first;
    }
    let login = account::yt_dlp_login()?;
    run_fetch_comments(&exe, &account_url(url), limit, None, Some(&login))
}

fn run_fetch_comments(
    exe: &Path,
    url: &str,
    limit: usize,
    cookies: Option<&Path>,
    login: Option<&str>,
) -> Result<Vec<CommentItem>, String> {
    let mut cmd = Command::new(exe);
    cmd.args([
        "--dump-single-json",
        "--skip-download",
        "--write-comments",
        "--no-playlist",
        "--no-warnings",
        "--extractor-args",
        &format!("youtube:max_comments={},all,0,0", limit.clamp(5, 200)),
    ]);
    append_js_runtime_args(&mut cmd, true);
    if let Some(c) = cookies {
        cmd.arg("--cookies").arg(c);
    }
    cmd.arg(url);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = spawn_yt_dlp(&mut cmd, login).and_then(Child::wait_with_output).map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("Could not load video comments.".to_string());
    }
    let val: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let items = val
        .get("comments")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .take(limit)
                .map(|c| CommentItem {
                    author: c
                        .get("author")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown")
                        .to_string(),
                    text: c
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    likes: c.get("like_count").and_then(|v| v.as_u64()).unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn output_lines_after_a_non_utf8_file_name_still_arrive() {
        let (tx, rx) = mpsc::channel();
        let output: &[u8] = b"[download] Destination: Beyonc\xe9.webm\r\n[download]  42.5% of 3MiB\nlast";
        forward_output_lines(output, &tx);
        drop(tx);
        let lines: Vec<String> = rx.iter().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].ends_with(".webm"));
        assert_eq!(humanize_progress_line(&lines[1]), Some("Downloading, 42.5% complete".to_string()));
        assert_eq!(lines[2], "last");
    }

    #[test]
    fn account_requests_always_go_to_youtube_itself() {
        assert_eq!(account_url("https://youtu.be/dQw4w9WgXcQ"), "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        // Without a sign-in there is never an account to use.
        assert!(!can_use_account("https://example.com/?u=youtube.com/"));
    }

    #[test]
    fn yt_dlp_errors_are_shortened_to_the_reason() {
        assert_eq!(
            yt_dlp_error("WARNING: a\nERROR: [youtube] HtVdAasjOgU: Sign in to confirm your age. Use --cookies for it\n"),
            "Sign in to confirm your age."
        );
        assert_eq!(yt_dlp_error("something else"), "something else");
        assert_eq!(yt_dlp_error(""), "unknown error");
    }

    #[test]
    fn only_links_to_one_video_skip_the_rest_of_the_list() {
        assert!(is_single_video_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDdQw4w9WgXcQ"));
        assert!(!is_single_video_url("https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"));
    }

    #[test]
    fn parse_resolved_stream_prefers_audio_in_requested_formats() {
        let val = json!({
            "title": "Demo Track",
            "uploader": "Demo Artist",
            "duration": 185.4,
            "requested_formats": [
                {"url": "https://example.invalid/video.mp4", "acodec": "none", "vcodec": "avc1"},
                {"url": "https://example.invalid/audio.webm", "acodec": "opus", "vcodec": "none"}
            ],
            "chapters": [
                {"title": "Intro", "start_time": 0.0, "end_time": 12.5}
            ]
        });
        let audio = parse_resolved_stream(&val, false).expect("should parse audio");
        assert_eq!(audio.stream_url, "https://example.invalid/audio.webm");
        assert_eq!(audio.title, "Demo Track");
        assert_eq!(audio.uploader, "Demo Artist");
        assert_eq!(audio.duration_secs, 185);
        assert_eq!(audio.chapters.len(), 1);
        assert_eq!(audio.chapters[0].end_ms, 12_500);

        let video = parse_resolved_stream(&val, true).expect("should parse video");
        assert_eq!(video.stream_url, "https://example.invalid/video.mp4");
        assert_eq!(video.video_audio_url.as_deref(), Some("https://example.invalid/audio.webm"));
        assert!(audio.video_audio_url.is_none());
    }

    #[test]
    fn video_fallback_rejects_audio_only_and_preserves_user_agent() {
        let audio = json!({"url": "https://example.invalid/audio.m4a", "vcodec": "none"});
        assert!(parse_resolved_stream(&audio, true).is_err());
        let video = json!({
            "url": "https://example.invalid/video.mp4",
            "vcodec": "avc1",
            "http_headers": {"User-Agent": "Fixture Browser"}
        });
        assert_eq!(parse_resolved_stream(&video, true).unwrap().user_agent, "Fixture Browser");
    }

    #[test]
    fn split_video_uses_each_formats_user_agent() {
        let metadata = json!({
            "requested_formats": [
                {
                    "url": "https://example.invalid/video.mp4", "acodec": "none", "vcodec": "avc1",
                    "http_headers": {"User-Agent": "Video Browser"}
                },
                {
                    "url": "https://example.invalid/audio.m4a", "acodec": "mp4a", "vcodec": "none",
                    "http_headers": {"User-Agent": "Audio Browser"}
                }
            ]
        });
        let video = parse_resolved_stream(&metadata, true).unwrap();
        assert_eq!(video.user_agent, "Video Browser");
        let audio = resolved_format(&metadata, video.video_audio_url.as_deref().unwrap());
        assert_eq!(format_user_agent(audio, ""), "Audio Browser");
    }

    #[test]
    fn humanize_progress_formats_download_and_extract() {
        assert_eq!(
            humanize_progress_line("[download]  42.5% of 3.20MiB at 1.2MiB/s"),
            Some("Downloading, 42.5% complete".to_string())
        );
        assert_eq!(
            humanize_progress_line("[ExtractAudio] Destination: song.mp3"),
            Some("Converting audio format, please wait.".to_string())
        );
        assert_eq!(humanize_progress_line("random line"), None);
    }

    #[test]
    fn replace_file_atomic_overwrites_existing_dest() {
        let dir = std::env::temp_dir().join(format!("tunevia_ytdlp_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let dest = dir.join("yt-dlp.exe");
        let tmp = dir.join("yt-dlp.exe.tmp");
        fs::write(&dest, b"old").unwrap();
        fs::write(&tmp, b"new").unwrap();
        replace_file_atomic(&tmp, &dest).expect("replace should succeed");
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_flight_deduplicates_concurrent_callers_for_same_key() {
        use std::sync::atomic::AtomicUsize;

        let sf = Arc::new(SingleFlight::<String>::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let sf_c = Arc::clone(&sf);
            let calls_c = Arc::clone(&calls);
            handles.push(std::thread::spawn(move || {
                sf_c.run("same-key", || {
                    calls_c.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(40));
                    Ok("http://127.0.0.1:9999/stream/s1.m4a".to_string())
                })
            }));
        }
        for h in handles {
            assert_eq!(
                h.join().unwrap().unwrap(),
                "http://127.0.0.1:9999/stream/s1.m4a"
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn prebuffer_queue_keeps_only_latest_pending_url() {
        let q = PrebufferQueue::new();
        q.enqueue(
            "https://www.youtube.com/watch?v=first111111".to_string(),
            true,
            "en".to_string(),
        );
        q.enqueue(
            "https://www.youtube.com/watch?v=second22222".to_string(),
            false,
            "id".to_string(),
        );
        assert_eq!(
            q.take_blocking(),
            (
                "https://www.youtube.com/watch?v=second22222".to_string(),
                false,
                "id".to_string()
            )
        );
    }

    #[test]
    fn proxy_audio_track_proxies_googlevideo_and_passes_through_others() {
        let direct = AudioTrackOption {
            id: "id.3".to_string(),
            display_name: "Indonesian".to_string(),
            lang_code: "id".to_string(),
            kind: innertube::AudioKind::Unknown,
            is_default: false,
            url: "https://example.invalid/direct.m4a".to_string(),
            content_length: Some(1_000_000),
            mime_type: "audio/mp4".to_string(),
        };
        assert_eq!(proxy_audio_track(&direct, "", ""), direct.url);

        let yt = AudioTrackOption {
            id: "en.4".to_string(),
            display_name: "English original".to_string(),
            lang_code: "en".to_string(),
            kind: innertube::AudioKind::Unknown,
            is_default: true,
            url: "https://rr1---sn-demo.googlevideo.com/videoplayback?itag=140&id=abc".to_string(),
            content_length: Some(4_500_000),
            mime_type: "audio/mp4".to_string(),
        };
        let proxied = proxy_audio_track(&yt, "", "dQw4w9WgXcQ");
        assert!(proxied.starts_with("http://127.0.0.1:"));
        assert!(proxied.ends_with(".m4a"));
        assert!(stream_proxy::is_proxy_url_registered(&proxied));

        let hls = AudioTrackOption {
            id: "id.hls".to_string(),
            display_name: "Indonesian".to_string(),
            lang_code: "id".to_string(),
            kind: innertube::AudioKind::Unknown,
            is_default: false,
            url: "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/index.m3u8"
                .to_string(),
            content_length: None,
            mime_type: "application/vnd.apple.mpegurl".to_string(),
        };
        assert_eq!(proxy_audio_track(&hls, "", ""), hls.url);
    }

    #[test]
    fn fallback_attempts_try_no_js_visionos_before_js_runtime() {
        let attempts = build_ytdlp_fallback_attempts("bestaudio", "bestaudio/best");
        assert_eq!(
            attempts[0].extractor_args,
            Some("youtube:player_client=visionos,web_safari,ios")
        );
        assert!(!attempts[0].use_js_runtime);
        assert!(!attempts[0].include_remote_components);
        assert!(!attempts[1].use_js_runtime);
        assert!(attempts[2].use_js_runtime);
        assert!(attempts[2].include_remote_components);
    }

    #[test]
    fn download_args_embed_thumbnail_for_supported_audio_formats() {
        for fmt in ["mp3", "m4a", "opus", "flac", "MP3"] {
            let args = build_download_format_args(false, fmt);
            assert!(
                args.iter().any(|a| a == "--embed-thumbnail"),
                "expected --embed-thumbnail for {}",
                fmt
            );
        }
        let wav_args = build_download_format_args(false, "wav");
        assert!(!wav_args.iter().any(|a| a == "--embed-thumbnail"));

        let video_args = build_download_format_args(true, "mp3");
        assert!(!video_args.iter().any(|a| a == "--embed-thumbnail"));
        assert!(video_args.iter().any(|a| a == "--merge-output-format"));
    }

    #[test]
    fn download_media_cancellable_stops_immediately_when_cancelled() {
        let cancel = AtomicBool::new(true);
        let dir = std::env::temp_dir();
        let res = download_media_cancellable(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            &dir,
            false,
            "mp3",
            None,
            &cancel,
            |_| {},
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().to_ascii_lowercase().contains("cancel"));
    }

    #[test]
    fn run_child_with_cancel_kills_running_process_promptly() {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);

        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("ping.exe");
            c.args(["-n", "10", "127.0.0.1"]);
            c.creation_flags(CREATE_NO_WINDOW);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sleep");
            c.arg("10");
            c
        };

        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sleeper");

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            cancel_bg.store(true, Ordering::Relaxed);
        });

        let started = Instant::now();
        let res = run_child_with_cancel(&mut child, &cancel, |_| {});
        assert!(res.is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn validates_ytdlp_pe_header_and_minimum_size() {
        assert!(validate_pe_binary_header_and_size(b"MZ", MIN_YTDLP_BINARY_BYTES).is_ok());
        assert!(validate_pe_binary_header_and_size(b"MZ", 23_676_803).is_ok());
        assert!(validate_pe_binary_header_and_size(b"MZ", MIN_YTDLP_BINARY_BYTES - 1).is_err());
        assert!(validate_pe_binary_header_and_size(b"PK", MIN_YTDLP_BINARY_BYTES).is_err());
        assert!(validate_pe_binary_header_and_size(b"<h", MIN_YTDLP_BINARY_BYTES).is_err());
        assert!(validate_pe_binary_header_and_size(b"M", MIN_YTDLP_BINARY_BYTES).is_err());

        let dir = std::env::temp_dir().join(format!("tunevia_pe_val_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let bad = dir.join("tiny.exe");
        fs::write(&bad, b"MZtiny").unwrap();
        assert!(validate_ytdlp_binary(&bad).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
