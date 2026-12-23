use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

use regex::Regex;
use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::constants::{APP_NAME, APP_VERSION, UPDATE_RELEASE_API_URL};
use super::i18n::t;

#[derive(Debug, Clone)]
pub struct UpdateCheckResult {
    pub status: UpdateStatus,
    pub latest_version: String,
    pub notes: String,
    pub download_url: String,
    pub asset_name: String,
    pub asset_size: u64,
    pub sha256_url: Option<String>,
    pub user_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Available,
    UpToDate,
    Error,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: Option<String>,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub fn normalize_version(tag: &str) -> String {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']).trim();
    if trimmed.is_empty() {
        "0.0.0".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn is_newer_version(remote: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        normalize_version(s)
            .split(['.', '-', '+'])
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    };
    let r = parse(remote);
    let c = parse(current);
    let max_len = r.len().max(c.len());
    for i in 0..max_len {
        let rv = *r.get(i).unwrap_or(&0);
        let cv = *c.get(i).unwrap_or(&0);
        if rv != cv {
            return rv > cv;
        }
    }
    false
}

pub fn sanitize_release_notes(body: &str, max_len: usize) -> String {
    let mut text = body.replace("\r\n", "\n");
    if let Ok(re_md) = Regex::new(r"\[([^\]]+)\]\([^)]*\)") {
        text = re_md.replace_all(&text, "$1").to_string();
    }
    if let Ok(re_url) = Regex::new(r"https?://\S+") {
        text = re_url.replace_all(&text, "").to_string();
    }
    if let Ok(re_hdr) = Regex::new(r"(?m)^#{1,6}\s*") {
        text = re_hdr.replace_all(&text, "").to_string();
    }
    text = text.replace("**", "").replace("__", "").replace('`', "");
    text = text.trim().to_string();
    if text.len() > max_len {
        let mut clipped: String = text.chars().take(max_len.saturating_sub(3)).collect();
        clipped.push_str("...");
        clipped
    } else {
        text
    }
}

fn is_partial_asset(name: &str) -> bool {
    name.ends_with("-patch.zip") || name.ends_with("-binary-patch.exe")
}

fn pick_release_asset<'a>(
    assets: &'a [GitHubAsset],
    current: &str,
    latest: &str,
    allow_partial: bool,
) -> Option<(&'a GitHubAsset, Option<String>)> {
    let mut sha_map = std::collections::HashMap::new();
    let mut valid_assets: Vec<&GitHubAsset> = Vec::new();
    for a in assets {
        if a.name.trim().is_empty() || a.browser_download_url.trim().is_empty() {
            continue;
        }
        let low = a.name.to_ascii_lowercase();
        if let Some(base) = low.strip_suffix(".sha256") {
            sha_map.insert(base.to_string(), a.browser_download_url.clone());
        } else {
            valid_assets.push(a);
        }
    }

    if allow_partial {
        let prefix = format!("update-v{latest}-from-v{current}").to_ascii_lowercase();
        for suffix in ["-binary-patch.exe", "-patch.zip"] {
            let expected = format!("{prefix}{suffix}");
            if let Some(sha_url) = sha_map.get(&expected) {
                if let Some(asset) = valid_assets.iter().find(|a| a.name.eq_ignore_ascii_case(&expected)) {
                    return Some((*asset, Some(sha_url.clone())));
                }
            }
        }
    }

    valid_assets.retain(|asset| !is_partial_asset(&asset.name.to_ascii_lowercase()));
    let chosen: &GitHubAsset = valid_assets
        .iter()
        .copied()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.ends_with(".zip") && low.contains("tunevia") && low.contains("win")
        })
        .or_else(|| {
            valid_assets.iter().copied().find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.ends_with(".zip") && (low.contains("tunevia") || low.contains("win"))
            })
        })
        .or_else(|| {
            valid_assets
                .iter()
                .copied()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".zip"))
        })
        .or_else(|| {
            valid_assets.iter().copied().find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.ends_with(".exe") && low.contains("tunevia")
            })
        })
        .or_else(|| {
            valid_assets
                .iter()
                .copied()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        })?;

    let sha256_url = sha_map.get(&chosen.name.to_ascii_lowercase()).cloned();
    Some((chosen, sha256_url))
}

pub fn check_for_update() -> UpdateCheckResult {
    let client = match Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("{}/{}", APP_NAME, APP_VERSION))
        .build()
    {
        Ok(c) => c,
        Err(_) => return error_result(),
    };

    let Ok(resp) = client
        .get(UPDATE_RELEASE_API_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
    else {
        return error_result();
    };
    let Ok(resp) = resp.error_for_status() else {
        return error_result();
    };
    let Ok(rel) = resp.json::<GitHubRelease>() else {
        return error_result();
    };

    let latest = normalize_version(rel.tag_name.as_deref().unwrap_or(""));
    if latest == "0.0.0" {
        return error_result();
    }
    let notes = sanitize_release_notes(rel.body.as_deref().unwrap_or(""), 1200);

    if is_newer_version(&latest, APP_VERSION) {
        let app_dir = super::paths::exe_dir();
        let allow_partial = [
            "libs/libvlc.dll", "libs/libvlccore.dll", "libs/ffmpeg.exe",
            "locales/id/LC_MESSAGES/messages.mo",
        ].iter().all(|path| app_dir.join(path).is_file()) && app_dir.join("libs/plugins").is_dir();
        let (download_url, asset_name, asset_size, sha256_url) = match
            pick_release_asset(&rel.assets, APP_VERSION, &latest, allow_partial) {
            Some((a, sha_url)) => (
                a.browser_download_url.clone(),
                a.name.clone(),
                a.size,
                sha_url,
            ),
            None => (String::new(), String::new(), 0, None),
        };
        let msg = t("A new version of Tunevia ({version}) is available.").replace("{version}", &latest);
        UpdateCheckResult {
            status: UpdateStatus::Available,
            latest_version: latest,
            notes,
            download_url,
            asset_name,
            asset_size,
            sha256_url,
            user_message: msg,
        }
    } else {
        let msg = t("You are using the latest version of Tunevia ({version}).").replace("{version}", APP_VERSION);
        UpdateCheckResult {
            status: UpdateStatus::UpToDate,
            latest_version: latest,
            notes,
            download_url: String::new(),
            asset_name: String::new(),
            asset_size: 0,
            sha256_url: None,
            user_message: msg,
        }
    }
}

fn error_result() -> UpdateCheckResult {
    UpdateCheckResult {
        status: UpdateStatus::Error,
        latest_version: String::new(),
        notes: String::new(),
        download_url: String::new(),
        asset_name: String::new(),
        asset_size: 0,
        sha256_url: None,
        user_message: t("Could not check for updates right now. Please try again later."),
    }
}

pub fn verify_sha256(path: &Path, expected_hex: &str) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = format!("{:x}", hasher.finalize());
    let clean = expected_hex.split_whitespace().next().unwrap_or("").trim();
    Ok(digest.eq_ignore_ascii_case(clean))
}

pub fn safe_extract_zip(zip_path: &Path, dest_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest_dir)?;
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let rel_path = PathBuf::from(entry.name());
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Unsafe zip member path: {}", entry.name()),
            ));
        }
        let out_path = dest_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&out_path)?;
            let mut buf = [0u8; 32_768];
            loop {
                let n = entry.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
            }
        }
    }
    Ok(())
}

fn verify_zip_integrity(zip_path: &Path) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("Could not open update archive: {}", e))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("Invalid update zip archive: {}", e))?;
    let mut buf = [0u8; 32_768];
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Corrupt zip entry: {}", e))?;
        let rel_path = PathBuf::from(entry.name());
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(format!("Unsafe zip member path: {}", entry.name()));
        }
        if !entry.is_dir() {
            loop {
                let n = entry
                    .read(&mut buf)
                    .map_err(|e| format!("Corrupt zip member {}: {}", entry.name(), e))?;
                if n == 0 {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Longest a single request may take. A slow download continues in the next request.
const DOWNLOAD_REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_DOWNLOAD_FAILURES: u32 = 5;

/// Downloads `url` to `dest`, continuing from the last received byte whenever a request times out
/// or the connection drops. Gives up after several requests in a row bring nothing.
fn download_resumable(
    client: &Client,
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &mut impl FnMut(u8),
) -> Result<(), String> {
    let cancelled = || t("Update download cancelled.");
    let failed = || t("Could not download the update right now. Please check your connection and try again.");
    let mut out = File::create(dest).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 65_536];
    let mut downloaded: u64 = 0;
    let mut last_pct: i16 = -1;
    let mut failures: u32 = 0;

    loop {
        if failures > 0 {
            if failures >= MAX_DOWNLOAD_FAILURES {
                return Err(failed());
            }
            std::thread::sleep(Duration::from_millis(500 * u64::from(failures)));
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let mut request = client.get(url);
        if downloaded > 0 {
            request = request.header("Range", format!("bytes={downloaded}-"));
        }
        let Ok(mut resp) = request.send() else {
            failures += 1;
            continue;
        };
        match resp.status().as_u16() {
            206 if downloaded > 0 => {}
            200 => {
                if downloaded > 0 {
                    // The server ignored the range, so this response starts over.
                    out = File::create(dest).map_err(|e| e.to_string())?;
                    downloaded = 0;
                }
            }
            408 | 429 | 500..=599 => {
                failures += 1;
                continue;
            }
            _ => return Err(failed()),
        }
        let total = resp.content_length().map(|len| downloaded + len);
        let started_at = downloaded;
        let finished = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            match resp.read(&mut buf) {
                Ok(0) => break total.is_none_or(|total| downloaded >= total),
                Ok(n) => {
                    out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                    downloaded += n as u64;
                    if let Some(total) = total.filter(|&total| total > 0) {
                        let pct = (downloaded.saturating_mul(100) / total).min(99) as u8;
                        if i16::from(pct) != last_pct {
                            last_pct = i16::from(pct);
                            on_progress(pct);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break false,
            }
        };
        if finished {
            return out.flush().map_err(|e| e.to_string());
        }
        failures = if downloaded > started_at { 1 } else { failures + 1 };
    }
}

/// Downloads an update package in 64 KB chunks with cancellation, optional SHA-256 verification,
/// and zip integrity + Zip-Slip validation.
pub fn download_and_verify_update(
    download_url: &str,
    asset_name: &str,
    sha256_url: Option<&str>,
    dest_dir: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u8),
) -> Result<PathBuf, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(t("Update download cancelled."));
    }
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let safe_name = Path::new(asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("tunevia_update.zip");
    if is_partial_asset(&safe_name.to_ascii_lowercase())
        && sha256_url.map(str::trim).filter(|url| !url.is_empty()).is_none()
    {
        return Err(t("The downloaded update file could not be verified. Please try again."));
    }
    let dest_path = dest_dir.join(safe_name);

    let cleanup = |p: &Path| {
        let _ = fs::remove_file(p);
    };

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(DOWNLOAD_REQUEST_TIMEOUT)
        .user_agent(format!("{}/{}", APP_NAME, normalize_version(APP_VERSION)))
        .build()
        .map_err(|e| format!("Could not start download client: {}", e))?;

    if let Err(message) = download_resumable(&client, download_url, &dest_path, cancel, &mut on_progress) {
        cleanup(&dest_path);
        return Err(message);
    }

    if let Some(sha_url) = sha256_url.map(str::trim).filter(|s| !s.is_empty()) {
        let sha_text = client
            .get(sha_url)
            .timeout(Duration::from_secs(15))
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.text())
            .map_err(|_| {
                cleanup(&dest_path);
                t("The downloaded update file could not be verified. Please try again.")
            })?;
        let expected = sha_text.split_whitespace().next().unwrap_or("").trim();
        let valid_hex = expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit());
        let matches = valid_hex && verify_sha256(&dest_path, expected).unwrap_or(false);
        if !matches {
            cleanup(&dest_path);
            return Err(t("The downloaded update file could not be verified. Please try again."));
        }
    }

    if safe_name.to_ascii_lowercase().ends_with(".zip") {
        if verify_zip_integrity(&dest_path).is_err() {
            cleanup(&dest_path);
            return Err(t("The downloaded update package was incomplete. Please try again."));
        }
    }

    on_progress(100);
    Ok(dest_path)
}

fn escape_batch_value(val: &str) -> Result<String, String> {
    if val.chars().any(|ch| matches!(ch, '\r' | '\n' | '\0' | '"')) {
        return Err("Invalid characters in path for batch script".to_string());
    }
    Ok(val.replace('%', "%%"))
}

fn build_staged_update_batch_script(
    pid: u32,
    app_dir: &Path,
    source_dir: &Path,
    stage_root: &Path,
    package_path: &Path,
    exe_name: &str,
    binary_patch: bool,
) -> Result<String, String> {
    let app_str = escape_batch_value(&app_dir.to_string_lossy())?;
    let src_str = escape_batch_value(&source_dir.to_string_lossy())?;
    let stage_str = escape_batch_value(&stage_root.to_string_lossy())?;
    let pkg_str = escape_batch_value(&package_path.to_string_lossy())?;
    let target_exe = escape_batch_value(&app_dir.join(exe_name).to_string_lossy())?;

    let mut lines = vec![
        "@echo off".to_string(),
        "chcp 65001 >nul".to_string(),
        "setlocal".to_string(),
        format!("set \"APP_DIR={}\"", app_str),
        format!("set \"SRC_DIR={}\"", src_str),
        format!("set \"STAGE_ROOT={}\"", stage_str),
        format!("set \"PKG_FILE={}\"", pkg_str),
        format!("set \"TARGET_EXE={}\"", target_exe),
        ":waitloop".to_string(),
        format!("tasklist /FI \"PID eq {pid}\" 2>nul | find \"{pid}\" >nul"),
        "if not errorlevel 1 (".to_string(),
        "    timeout /t 1 /nobreak >nul".to_string(),
        "    goto waitloop".to_string(),
        ")".to_string(),
    ];
    if binary_patch {
        let staged_exe = escape_batch_value(&source_dir.join(exe_name).to_string_lossy())?;
        lines.extend([
            format!("set \"NEW_EXE=%TARGET_EXE%.update-{pid}\""),
            format!("copy /b /y \"{staged_exe}\" \"%NEW_EXE%\" >nul || exit /b 1"),
            "move /y \"%NEW_EXE%\" \"%TARGET_EXE%\" >nul || exit /b 1".to_string(),
        ]);
    } else {
        lines.extend([
            "robocopy \"%SRC_DIR%\" \"%APP_DIR%\" /E /IS /IT /R:5 /W:1 /XF portable.dat portable.txt youtube_player_settings.json playlists.json www.youtube.com_cookies.txt cookies.txt /XD data >nul".to_string(),
            "if errorlevel 8 exit /b 1".to_string(),
        ]);
    }
    lines.extend([
        "start \"\" \"%TARGET_EXE%\"".to_string(),
        "del \"%PKG_FILE%\" >nul 2>&1".to_string(),
        "rmdir /s /q \"%STAGE_ROOT%\" >nul 2>&1".to_string(),
        "(goto) 2>nul & del \"%~f0\"".to_string(),
    ]);
    Ok(format!("{}\r\n", lines.join("\r\n")))
}

fn is_dir_writable(target_dir: &Path) -> bool {
    let probe = target_dir.join(format!(".tunevia_write_probe_{}", std::process::id()));
    match fs::write(&probe, b"1") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn unwrap_single_root_dir(source_dir: &Path, exe_name: &str) -> PathBuf {
    if let Ok(entries) = fs::read_dir(source_dir) {
        let items: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        if items.len() == 1
            && items[0].is_dir()
            && (items[0].join(exe_name).is_file() || items[0].join("Tunevia.exe").is_file())
        {
            return items[0].clone();
        }
    }
    source_dir.to_path_buf()
}

/// Stages a verified partial binary or archive in a temp directory and launches
/// a detached Windows `.bat` swapper that waits for this process to exit, copies files, and relaunches.
pub fn launch_staged_update_installer(package_path: &Path, app_dir: &Path) -> Result<(), String> {
    let pkg_low = package_path.to_string_lossy().to_ascii_lowercase();
    let binary_patch = pkg_low.ends_with("-binary-patch.exe");
    if pkg_low.ends_with(".exe") && !binary_patch {
        Command::new(package_path)
            .spawn()
            .map_err(|e| format!("Could not launch update installer: {}", e))?;
        return Ok(());
    }
    if !pkg_low.ends_with(".zip") && !binary_patch {
        return Err(t("Unsupported update package format."));
    }

    let pid = std::process::id();
    let stage_root = std::env::temp_dir().join(format!("tunevia_update_stage_{}", pid));
    if stage_root.exists() {
        let _ = fs::remove_dir_all(&stage_root);
    }
    let source_dir = stage_root.join("payload");
    let exe_name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
        .filter(|s| s.to_ascii_lowercase().ends_with(".exe"))
        .unwrap_or_else(|| "Tunevia.exe".to_string());

    let source_dir = if binary_patch {
        fs::create_dir_all(&source_dir).map_err(|e| e.to_string())?;
        fs::copy(package_path, source_dir.join(&exe_name)).map_err(|e| e.to_string())?;
        source_dir
    } else {
        safe_extract_zip(package_path, &source_dir)
            .map_err(|e| format!("Could not extract update archive: {}", e))?;
        let source_dir = unwrap_single_root_dir(&source_dir, &exe_name);
        let canonical = source_dir.join("Tunevia.exe");
        if !exe_name.eq_ignore_ascii_case("Tunevia.exe") && canonical.is_file() {
            fs::rename(canonical, source_dir.join(&exe_name)).map_err(|e| e.to_string())?;
        }
        source_dir
    };

    let bat_path = std::env::temp_dir().join(format!("apply_tunevia_update_{}.bat", pid));
    let script = build_staged_update_batch_script(
        pid,
        app_dir,
        &source_dir,
        &stage_root,
        package_path,
        &exe_name,
        binary_patch,
    )?;
    fs::write(&bat_path, script).map_err(|e| format!("Could not write update script: {}", e))?;

    if is_dir_writable(app_dir) {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/c"]).arg(&bat_path);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.spawn()
            .map_err(|e| format!("Could not start update script: {}", e))?;
    } else {
        let ps_bat = bat_path.to_string_lossy().replace('\'', "''");
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-Command",
            &format!(
                "Start-Process -FilePath 'cmd.exe' -ArgumentList '/c', '{}' -Verb RunAs -WindowStyle Hidden",
                ps_bat
            ),
        ]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.spawn()
            .map_err(|e| format!("Could not start elevated update script: {}", e))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_accurately() {
        assert!(is_newer_version("v2.0.1", "2.0.0"));
        assert!(is_newer_version("2.1.0", "2.0.9"));
        assert!(!is_newer_version("2.0.0", "2.0.0"));
        assert!(!is_newer_version("1.7.5", "2.0.0"));
    }

    #[test]
    fn continues_an_interrupted_update_download() {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update.zip", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (range, response) in [
                (None, "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123"),
                (Some("bytes=4-"), "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                (Some("bytes=4-"), "HTTP/1.1 206 Partial Content\r\nContent-Length: 6\r\nConnection: close\r\n\r\n456789"),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut seen = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("range") {
                            seen = Some(value.trim().to_string());
                        }
                    }
                }
                assert_eq!(seen.as_deref(), range);
                socket.write_all(response.as_bytes()).unwrap();
            }
        });
        let dest = std::env::temp_dir().join(format!("tunevia_resume_test_{}.bin", std::process::id()));
        let client = Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
        let mut progress = Vec::new();
        download_resumable(&client, &url, &dest, &AtomicBool::new(false), &mut |pct| progress.push(pct)).unwrap();
        let body = fs::read(&dest).unwrap();
        let _ = fs::remove_file(&dest);
        assert_eq!(body, b"0123456789");
        assert_eq!(progress, [40, 99]);
        server.join().unwrap();
    }

    #[test]
    fn sanitizes_markdown_notes() {
        let clean = sanitize_release_notes("## Release\n**Fixed** [bug](https://example.com)", 200);
        assert_eq!(clean, "Release\nFixed bug");
    }

    #[test]
    fn escapes_batch_paths_and_rejects_injection_chars() {
        assert_eq!(
            escape_batch_value(r"C:\Users\100% Real\Tunevia").unwrap(),
            r"C:\Users\100%% Real\Tunevia"
        );
        assert!(escape_batch_value("C:\\bad\"quote").is_err());
        assert!(escape_batch_value("C:\\bad\nline").is_err());
        assert!(escape_batch_value("C:\\bad\0nul").is_err());
    }

    #[test]
    fn builds_staged_update_batch_script_safely() {
        let script = build_staged_update_batch_script(
            4242,
            Path::new(r"C:\Apps\Tunevia 100%"),
            Path::new(r"C:\Temp\stage\payload"),
            Path::new(r"C:\Temp\stage"),
            Path::new(r"C:\Temp\Tunevia-2.1.0.zip"),
            "Tunevia.exe",
            false,
        )
        .expect("should build script");
        assert!(script.contains("set \"APP_DIR=C:\\Apps\\Tunevia 100%%\""));
        assert!(script.contains("PID eq 4242"));
        assert!(script.contains(
            "robocopy \"%SRC_DIR%\" \"%APP_DIR%\" /E /IS /IT /R:5 /W:1 /XF portable.dat portable.txt youtube_player_settings.json playlists.json www.youtube.com_cookies.txt cookies.txt /XD data >nul"
        ));
        assert!(script.contains("start \"\" \"%TARGET_EXE%\""));
        assert!(script.contains("del \"%PKG_FILE%\" >nul 2>&1"));
        assert!(script.contains("rmdir /s /q \"%STAGE_ROOT%\" >nul 2>&1"));
    }

    #[test]
    fn selects_only_a_checksummed_patch_for_the_installed_version() {
        let names = [
            "Update-v2.1.0-From-v2.0.1-Binary-Patch.exe",
            "Update-v2.1.0-From-v2.0.1-Binary-Patch.EXE.sha256",
            "Update-v2.1.0-From-v2.0.0-Patch.zip",
            "Update-v2.1.0-From-v2.0.0-Patch.zip.sha256",
            "Update-v2.1.0-From-v1.9.0-Patch.zip",
            "Tunevia-v2.1.0-Windows.zip",
        ];
        let assets = names.map(|name| GitHubAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.invalid/{name}"),
            size: 200,
        });
        for (base, allow_partial, expected) in [
            ("2.0.1", true, 0),
            ("2.0.0", true, 2),
            ("1.9.0", true, 5),
            ("2.0.1", false, 5),
        ] {
            let (asset, _) = pick_release_asset(&assets, base, "2.1.0", allow_partial).unwrap();
            assert_eq!(asset.name, names[expected]);
        }
        assert!(pick_release_asset(&assets[..5], "1.9.0", "2.1.0", true).is_none());
    }

    #[test]
    fn binary_patch_replaces_only_the_running_executable() {
        let script = build_staged_update_batch_script(
            42, Path::new(r"C:\Apps"), Path::new(r"C:\Stage\payload"),
            Path::new(r"C:\Stage"), Path::new(r"C:\Downloads\patch.exe"), "Player.exe", true,
        ).unwrap();
        assert!(script.contains(r#"copy /b /y "C:\Stage\payload\Player.exe" "%NEW_EXE%""#));
        assert!(script.contains(r#"move /y "%NEW_EXE%" "%TARGET_EXE%""#));
        assert!(!script.contains("robocopy"));
    }

    #[test]
    fn prefers_windows_zip_over_setup_exe_and_matches_sha256() {
        let assets = vec![
            GitHubAsset {
                name: "Tunevia-v2.0.0-Setup.exe".to_string(),
                browser_download_url: "https://example.invalid/Tunevia-v2.0.0-Setup.exe".to_string(),
                size: 50_000_000,
            },
            GitHubAsset {
                name: "Tunevia-v2.0.0-Setup.exe.sha256".to_string(),
                browser_download_url: "https://example.invalid/Tunevia-v2.0.0-Setup.exe.sha256".to_string(),
                size: 96,
            },
            GitHubAsset {
                name: "extra-bundle.zip".to_string(),
                browser_download_url: "https://example.invalid/extra-bundle.zip".to_string(),
                size: 1_000,
            },
            GitHubAsset {
                name: "Tunevia-v2.0.0-Windows.zip".to_string(),
                browser_download_url: "https://example.invalid/Tunevia-v2.0.0-Windows.zip".to_string(),
                size: 60_000_000,
            },
            GitHubAsset {
                name: "Tunevia-v2.0.0-Windows.zip.sha256".to_string(),
                browser_download_url: "https://example.invalid/Tunevia-v2.0.0-Windows.zip.sha256".to_string(),
                size: 98,
            },
        ];

        let (chosen, sha_url) = pick_release_asset(&assets, "2.0.0", "2.0.1", true).expect("should pick windows zip");
        assert_eq!(chosen.name, "Tunevia-v2.0.0-Windows.zip");
        assert_eq!(chosen.size, 60_000_000);
        assert_eq!(
            sha_url.as_deref(),
            Some("https://example.invalid/Tunevia-v2.0.0-Windows.zip.sha256")
        );
    }

    #[test]
    fn falls_back_to_tunevia_exe_with_case_insensitive_sha256() {
        let assets = vec![
            GitHubAsset {
                name: "helper.exe".to_string(),
                browser_download_url: "https://example.invalid/helper.exe".to_string(),
                size: 100_000,
            },
            GitHubAsset {
                name: "Tunevia-v2.0.0-Setup.exe".to_string(),
                browser_download_url: "https://example.invalid/Tunevia-v2.0.0-Setup.exe".to_string(),
                size: 50_000_000,
            },
            GitHubAsset {
                name: "TUNEVIA-V2.0.0-SETUP.EXE.SHA256".to_string(),
                browser_download_url: "https://example.invalid/Tunevia-v2.0.0-Setup.exe.sha256".to_string(),
                size: 96,
            },
        ];

        let (chosen, sha_url) = pick_release_asset(&assets, "2.0.0", "2.0.1", true).expect("should fall back to tunevia exe");
        assert_eq!(chosen.name, "Tunevia-v2.0.0-Setup.exe");
        assert_eq!(
            sha_url.as_deref(),
            Some("https://example.invalid/Tunevia-v2.0.0-Setup.exe.sha256")
        );

        let sha_only = vec![GitHubAsset {
            name: "Tunevia-v2.0.0-Setup.exe.sha256".to_string(),
            browser_download_url: "https://example.invalid/Tunevia-v2.0.0-Setup.exe.sha256".to_string(),
            size: 96,
        }];
        assert!(pick_release_asset(&sha_only, "2.0.0", "2.0.1", true).is_none());
    }

    #[test]
    fn unwraps_single_top_level_tunevia_folder() {
        let root = std::env::temp_dir().join(format!("tunevia_unwrap_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let wrapped = root.join("Tunevia");
        fs::create_dir_all(&wrapped).unwrap();
        fs::write(wrapped.join("Tunevia.exe"), b"MZ").unwrap();

        assert_eq!(unwrap_single_root_dir(&root, "Tunevia.exe"), wrapped);

        // Flat layout stays unchanged.
        assert_eq!(unwrap_single_root_dir(&wrapped, "Tunevia.exe"), wrapped);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verifies_zip_integrity_and_rejects_zip_slip() {
        use zip::write::SimpleFileOptions;

        let dir = std::env::temp_dir().join(format!("tunevia_upd_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);

        let good_zip = dir.join("good.zip");
        {
            let f = File::create(&good_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            zw.start_file("Tunevia.exe", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"MZ_FAKE_BINARY").unwrap();
            zw.finish().unwrap();
        }
        assert!(verify_zip_integrity(&good_zip).is_ok());

        let bad_zip = dir.join("slip.zip");
        {
            let f = File::create(&bad_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            zw.start_file("../evil.exe", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        assert!(verify_zip_integrity(&bad_zip).is_err());

        let cancel = AtomicBool::new(true);
        let res = download_and_verify_update(
            "https://example.invalid/Tunevia.zip",
            "Tunevia.zip",
            None,
            &dir,
            &cancel,
            |_| {},
        );
        assert!(res.is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
