use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use serde_json::Value;

use crate::core::constants::{APP_NAME, APP_VERSION};
use crate::core::paths;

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

fn cache() -> &'static Mutex<HashMap<String, ResolvedStream>> {
    STREAM_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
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
    fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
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

    let exe = ensure_or_update_yt_dlp(false)?;
    let fmt = if video_mode {
        "best[ext=mp4]/best"
    } else if prefer_high_bitrate {
        "bestaudio[abr>=128]/bestaudio/best"
    } else {
        "bestaudio[abr<=96]/bestaudio/best"
    };

    let mut cmd = Command::new(&exe);
    cmd.args(["--dump-single-json", "--no-playlist", "--no-warnings", "-f", fmt]);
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

    let stream_url = val
        .get("url")
        .and_then(|v| v.as_str())
        .or_else(|| {
            val.get("requested_formats")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first())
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

    let resolved = ResolvedStream {
        stream_url,
        title,
        uploader,
        duration_secs,
        chapters,
        fetched_at: Instant::now(),
    };

    if let Ok(mut guard) = cache().lock() {
        if guard.len() > 40 {
            guard.retain(|_, v| v.fetched_at.elapsed() < TURBOSTREAM_TTL);
        }
        guard.insert(cache_key, resolved.clone());
    }
    Ok(resolved)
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
