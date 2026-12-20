use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use serde_json::Value;

use crate::core::constants::{APP_NAME, APP_VERSION};
use crate::core::paths;
use crate::core::utils::{get_youtube_video_id, is_youtube_url};
use crate::network::innertube;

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
}

#[derive(Debug, Clone)]
pub struct CommentItem {
    pub author: String,
    pub text: String,
    pub likes: u64,
}

const TURBOSTREAM_TTL: Duration = Duration::from_secs(15 * 60);

static STREAM_CACHE: OnceLock<Mutex<HashMap<String, ResolvedStream>>> = OnceLock::new();
static JS_RUNTIME_ARGS: OnceLock<Vec<String>> = OnceLock::new();
static PROBE_CLIENT_FAST: OnceLock<Client> = OnceLock::new();
static PROBE_CLIENT_FALLBACK: OnceLock<Client> = OnceLock::new();
static AUTO_UPDATED_YTDLP: AtomicBool = AtomicBool::new(false);

fn cache() -> &'static Mutex<HashMap<String, ResolvedStream>> {
    STREAM_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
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

fn probe_client(fast: bool) -> Option<&'static Client> {
    let slot = if fast {
        &PROBE_CLIENT_FAST
    } else {
        &PROBE_CLIENT_FALLBACK
    };
    if let Some(c) = slot.get() {
        return Some(c);
    }
    let timeout = if fast {
        Duration::from_secs(3)
    } else {
        Duration::from_secs(6)
    };
    let client = Client::builder()
        .timeout(timeout)
        .user_agent("VLC/3.0.21 LibVLC/3.0.21")
        .build()
        .ok()?;
    let _ = slot.set(client);
    slot.get()
}

/// Fast strict probe (3s timeout) used for direct InnerTube URLs: requires HTTP 200 or 206.
fn probe_stream_url_fast(url: &str) -> bool {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return false;
    }
    let Some(client) = probe_client(true) else {
        return false;
    };
    match client.get(url).header("Range", "bytes=0-").send() {
        Ok(resp) => {
            let code = resp.status().as_u16();
            code == 200 || code == 206
        }
        Err(_) => false,
    }
}

/// Checks that an HTTP(S) stream URL accepts VLC's open-ended Range request
/// (catching clients such as ANDROID_VR that return HTTP 403 Forbidden to VLC).
fn probe_stream_url(url: &str) -> bool {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return true;
    }
    let Some(client) = probe_client(false) else {
        return true;
    };
    match client.get(url).header("Range", "bytes=0-").send() {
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
    })
}

fn run_yt_dlp_resolve(
    exe: &Path,
    url: &str,
    fmt: &str,
    cookies: Option<&Path>,
    extractor_args: Option<&str>,
    video_mode: bool,
    include_remote_components: bool,
) -> Result<ResolvedStream, String> {
    let mut cmd = Command::new(exe);
    cmd.args([
        "--dump-single-json",
        "--no-playlist",
        "--no-warnings",
        "--no-cache-dir",
        "-f",
        fmt,
    ]);
    append_js_runtime_args(&mut cmd, include_remote_components);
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

fn cache_resolved(cache_key: String, resolved: &ResolvedStream) {
    if let Ok(mut guard) = cache().lock() {
        if guard.len() > 40 {
            guard.retain(|_, v| v.fetched_at.elapsed() < TURBOSTREAM_TTL);
        }
        guard.insert(cache_key, resolved.clone());
    }
}

pub fn resolve_stream(
    url: &str,
    cookies: Option<&Path>,
    prefer_high_bitrate: bool,
    video_mode: bool,
) -> Result<ResolvedStream, String> {
    let cache_key = format!("{}|{}|{}", url, prefer_high_bitrate, video_mode);
    if let Ok(guard) = cache().lock() {
        if let Some(hit) = guard.get(&cache_key) {
            if hit.fetched_at.elapsed() < TURBOSTREAM_TTL {
                return Ok(hit.clone());
            }
        }
    }

    // Fast pure-Rust InnerTube path for YouTube audio playback (sub-second, no yt-dlp.exe startup).
    if !video_mode && (is_youtube_url(url) || url.trim().len() == 11) {
        if let Some(video_id) = get_youtube_video_id(url) {
            if let Ok(fast) = innertube::resolve_audio_stream_fast(&video_id, prefer_high_bitrate) {
                if probe_stream_url_fast(&fast.stream_url) {
                    let resolved = ResolvedStream {
                        stream_url: fast.stream_url,
                        title: fast.title,
                        uploader: fast.uploader,
                        duration_secs: fast.duration_secs,
                        chapters: Vec::new(),
                        fetched_at: Instant::now(),
                    };
                    cache_resolved(cache_key, &resolved);
                    return Ok(resolved);
                }
            }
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

    // First try yt-dlp without `--remote-components ejs:github` to avoid slow GitHub network fetches;
    // only enable remote EJS components on the final fallback attempt.
    let attempts: [(&str, Option<&Path>, Option<&str>, bool); 3] = [
        (fmt, cookies, None, false),
        (
            fallback_fmt,
            None,
            Some("youtube:player_client=android,ios,tv_simply"),
            false,
        ),
        (
            fallback_fmt,
            cookies,
            Some("youtube:player_client=web,web_safari,mweb"),
            true,
        ),
    ];

    let mut last_err = None;
    for (attempt_fmt, attempt_cookies, attempt_ea, use_remote) in attempts {
        match run_yt_dlp_resolve(
            &exe,
            url,
            attempt_fmt,
            attempt_cookies,
            attempt_ea,
            video_mode,
            use_remote,
        ) {
            Ok(resolved) => {
                if probe_stream_url(&resolved.stream_url) {
                    cache_resolved(cache_key, &resolved);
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
                run_yt_dlp_resolve(&fresh_exe, url, fmt, cookies, None, video_mode, true)
            {
                if probe_stream_url(&resolved.stream_url) {
                    cache_resolved(cache_key, &resolved);
                    return Ok(resolved);
                }
            }
        }
    }

    Err(last_err.unwrap_or_else(|| "Could not resolve a playable stream URL.".to_string()))
}

pub fn prebuffer_async(url: String, cookies: Option<PathBuf>, prefer_high_bitrate: bool) {
    std::thread::spawn(move || {
        let _ = resolve_stream(&url, cookies.as_deref(), prefer_high_bitrate, false);
    });
}

pub fn download_audio(
    url: &str,
    output_dir: &Path,
    format: &str,
    cookies: Option<&Path>,
    mut on_progress: impl FnMut(&str),
) -> Result<String, String> {
    let exe = ensure_or_update_yt_dlp(false)?;
    fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;
    let template = output_dir.join("%(title)s.%(ext)s");

    let mut cmd = Command::new(&exe);
    cmd.args([
        "--newline",
        "--no-warnings",
        "-x",
        "--audio-format",
        format,
        "--audio-quality",
        "0",
        "-o",
    ])
    .arg(template);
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
}
