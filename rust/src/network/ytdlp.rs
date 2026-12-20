use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use serde_json::Value;

use crate::core::constants::{APP_NAME, APP_VERSION};
use crate::core::paths;
use crate::core::utils::{get_youtube_video_id, is_youtube_url};
use crate::network::{innertube, stream_proxy};

pub use crate::network::innertube::AudioTrackOption;

const DEFAULT_TRACK_PROXY_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";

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

/// Downloads or updates standalone yt-dlp.exe into %APPDATA%/tunevia/yt-dlp.exe.
pub fn ensure_or_update_yt_dlp(force_update: bool) -> Result<PathBuf, String> {
    if !force_update {
        if let Some(existing) = find_yt_dlp_exe() {
            return Ok(existing);
        }
    }
    let dest = paths::get_app_data_dir().join("yt-dlp.exe");
    let tmp = dest.with_extension("exe.tmp");
    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(format!("{}/{}", APP_NAME, APP_VERSION))
        .build()
        .map_err(|e| e.to_string())?;

    let mut resp = client
        .get("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe")
        .send()
        .map_err(|e| format!("Could not download yt-dlp: {}", e))?
        .error_for_status()
        .map_err(|e| format!("yt-dlp download HTTP error: {}", e))?;

    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 65_536];
    loop {
        let n = resp.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);
    replace_file_atomic(&tmp, &dest)?;
    Ok(dest)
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
fn probe_stream_url(url: &str) -> bool {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return true;
    }
    let Some(client) = probe_client() else {
        return true;
    };
    let req = if url.contains("googlevideo.com") && url.contains("/videoplayback") {
        client.get(stream_proxy::with_range_param(url, 0, 16_383))
    } else {
        client.get(url).header("Range", "bytes=0-16383")
    };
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
                        arr.first()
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

    Ok(ResolvedStream {
        stream_url,
        title,
        uploader,
        duration_secs,
        chapters,
        fetched_at: Instant::now(),
        audio_tracks: Vec::new(),
        active_audio_track_id: String::new(),
        user_agent: String::new(),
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

fn run_yt_dlp_resolve(
    exe: &Path,
    url: &str,
    fmt: &str,
    cookies: Option<&Path>,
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
    if let Some(ea) = extractor_args {
        cmd.arg("--extractor-args").arg(ea);
    }
    if let Some(c) = cookies {
        cmd.arg("--cookies").arg(c);
    }
    cmd.arg(url);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .map_err(|e| format!("Failed to start yt-dlp: {}", e))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("yt-dlp error: {}", err.lines().last().unwrap_or("unknown error")));
    }

    let val: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Failed to parse yt-dlp metadata: {}", e))?;
    parse_resolved_stream(&val, video_mode)
}

fn get_cached_stream(cache_key: &str) -> Option<ResolvedStream> {
    let guard = cache().lock().ok()?;
    let hit = guard.get(cache_key)?;
    if hit.fetched_at.elapsed() >= TURBOSTREAM_TTL {
        return None;
    }
    if stream_proxy::extract_token_from_proxy_url(&hit.stream_url).is_some()
        && !stream_proxy::is_proxy_url_registered(&hit.stream_url)
    {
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
pub fn proxy_audio_track(track: &AudioTrackOption, user_agent: &str) -> String {
    if stream_proxy::is_proxyable_youtube_stream(&track.url, track.content_length) {
        let ua = if user_agent.trim().is_empty() {
            DEFAULT_TRACK_PROXY_UA
        } else {
            user_agent
        };
        if let Ok(local_url) = stream_proxy::register_stream(
            track.url.clone(),
            track.content_length.unwrap_or(0),
            track.mime_type.clone(),
            ua.to_string(),
        ) {
            return local_url;
        }
    }
    track.url.clone()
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
        let stream_url = if stream_proxy::is_proxyable_youtube_stream(
            &fast.stream_url,
            fast.content_length,
        ) {
            match stream_proxy::register_stream(
                fast.stream_url.clone(),
                fast.content_length.unwrap_or(0),
                fast.mime_type.clone(),
                fast.user_agent.clone(),
            ) {
                Ok(local_url) => local_url,
                Err(_) => fast.stream_url,
            }
        } else {
            fast.stream_url
        };

        let resolved = ResolvedStream {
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

pub fn resolve_stream_with_lang(
    url: &str,
    cookies: Option<&Path>,
    prefer_high_bitrate: bool,
    video_mode: bool,
    preferred_lang: &str,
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

        // Fast pure-Rust InnerTube + local chunked proxy path for YouTube audio playback.
        if !video_mode && (is_youtube_url(url) || url.trim().len() == 11) {
            if let Ok(resolved) =
                resolve_youtube_audio_fast_cached(url, prefer_high_bitrate, &lang_key)
            {
                return Ok(resolved);
            }
        }

        let exe = ensure_or_update_yt_dlp(false)?;
        let fmt = if video_mode {
            "best[ext=mp4]/best"
        } else if prefer_high_bitrate {
            "bestaudio[abr>=128]/bestaudio/best"
        } else {
            "bestaudio[abr<=96]/bestaudio/best"
        };
        let fallback_fmt = if video_mode {
            "best[ext=mp4]/best"
        } else {
            "bestaudio/best"
        };

        let mut last_err = None;
        for attempt in build_ytdlp_fallback_attempts(fmt, fallback_fmt) {
            let attempt_cookies = if attempt.use_cookies { cookies } else { None };
            match run_yt_dlp_resolve(
                &exe,
                url,
                attempt.fmt,
                attempt_cookies,
                attempt.extractor_args,
                video_mode,
                attempt.use_js_runtime,
                attempt.include_remote_components,
            ) {
                Ok(resolved) => {
                    if probe_stream_url(&resolved.stream_url) {
                        cache_resolved(cache_key.clone(), &resolved);
                        return Ok(resolved);
                    }
                    last_err = Some("Stream URL rejected HTTP playback (403 Forbidden)".to_string());
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }

        // If an outdated yt-dlp binary failed or returned only 403 streams, download latest once and retry.
        if !AUTO_UPDATED_YTDLP.swap(true, Ordering::SeqCst) {
            if let Ok(fresh_exe) = ensure_or_update_yt_dlp(true) {
                if let Ok(resolved) =
                    run_yt_dlp_resolve(&fresh_exe, url, fmt, cookies, None, video_mode, true, true)
                {
                    if probe_stream_url(&resolved.stream_url) {
                        cache_resolved(cache_key.clone(), &resolved);
                        return Ok(resolved);
                    }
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

/// Pure-Rust InnerTube + 256 KiB head-cache prewarmer with preferred audio language on a single serial worker thread.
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

/// Pure-Rust InnerTube + 256 KiB head-cache prewarmer on a single serial worker thread.
/// Never spawns `yt-dlp.exe` and overwrites any unstarted older queued URL.
pub fn prebuffer_async(url: String, cookies: Option<PathBuf>, prefer_high_bitrate: bool) {
    prebuffer_async_with_lang(url, cookies, prefer_high_bitrate, String::new());
}

pub fn download_media(
    url: &str,
    output_dir: &Path,
    video_mode: bool,
    audio_format: &str,
    cookies: Option<&Path>,
    mut on_progress: impl FnMut(&str),
) -> Result<String, String> {
    let exe = ensure_or_update_yt_dlp(false)?;
    fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;
    let template = output_dir.join("%(title)s.%(ext)s");

    let mut cmd = Command::new(&exe);
    cmd.args(["--newline", "--no-warnings"]);
    if video_mode {
        cmd.args([
            "-f",
            "bestvideo[ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/best",
            "--merge-output-format",
            "mp4",
        ]);
    } else {
        cmd.args([
            "-x",
            "--audio-format",
            audio_format,
            "--audio-quality",
            "0",
        ]);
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
    cmd.arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start download: {}", e))?;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(human) = humanize_progress_line(&line) {
                on_progress(&human);
            }
        }
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok("Download complete".to_string())
    } else {
        Err("Download failed. Check your connection or URL and try again.".to_string())
    }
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
    let mut cmd = Command::new(&exe);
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

    let out = cmd.output().map_err(|e| e.to_string())?;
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
            is_default: false,
            url: "https://example.invalid/direct.m4a".to_string(),
            content_length: Some(1_000_000),
            mime_type: "audio/mp4".to_string(),
        };
        assert_eq!(proxy_audio_track(&direct, ""), direct.url);

        let yt = AudioTrackOption {
            id: "en.4".to_string(),
            display_name: "English original".to_string(),
            lang_code: "en".to_string(),
            is_default: true,
            url: "https://rr1---sn-demo.googlevideo.com/videoplayback?itag=140&id=abc".to_string(),
            content_length: Some(4_500_000),
            mime_type: "audio/mp4".to_string(),
        };
        let proxied = proxy_audio_track(&yt, "");
        assert!(proxied.starts_with("http://127.0.0.1:"));
        assert!(proxied.ends_with(".m4a"));
        assert!(stream_proxy::is_proxy_url_registered(&proxied));

        let hls = AudioTrackOption {
            id: "id.hls".to_string(),
            display_name: "Indonesian".to_string(),
            lang_code: "id".to_string(),
            is_default: false,
            url: "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/index.m3u8"
                .to_string(),
            content_length: None,
            mime_type: "application/vnd.apple.mpegurl".to_string(),
        };
        assert_eq!(proxy_audio_track(&hls, ""), hls.url);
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
}
