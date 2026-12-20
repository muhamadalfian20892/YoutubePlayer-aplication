use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::constants::{APP_NAME, APP_VERSION, UPDATE_RELEASES_PAGE_URL, UPDATE_RELEASE_API_URL};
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
    if let Ok(re_url) = Regex::new(r"https?://\S+") {
        text = re_url.replace_all(&text, "").to_string();
    }
    if let Ok(re_md) = Regex::new(r"\[([^\]]+)\]\([^)]*\)") {
        text = re_md.replace_all(&text, "$1").to_string();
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
        let mut sha_map = std::collections::HashMap::new();
        for a in &rel.assets {
            let low = a.name.to_ascii_lowercase();
            if let Some(base) = low.strip_suffix(".sha256") {
                sha_map.insert(base.to_string(), a.browser_download_url.clone());
            }
        }
        let chosen = rel
            .assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".zip") && a.name.to_ascii_lowercase().contains("tunevia"))
            .or_else(|| rel.assets.iter().find(|a| a.name.to_ascii_lowercase().ends_with(".zip")))
            .or_else(|| rel.assets.iter().find(|a| a.name.to_ascii_lowercase().ends_with(".exe")));

        let (download_url, asset_name, asset_size, sha256_url) = match chosen {
            Some(a) => (
                a.browser_download_url.clone(),
                a.name.clone(),
                a.size,
                sha_map.get(&a.name.to_ascii_lowercase()).cloned(),
            ),
            None => (
                UPDATE_RELEASES_PAGE_URL.to_string(),
                format!("Tunevia-{}.zip", latest),
                0,
                None,
            ),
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
    fn sanitizes_markdown_notes() {
        let clean = sanitize_release_notes("## Release\n**Fixed** [bug](https://example.com)", 200);
        assert_eq!(clean, "Release\nFixed bug");
    }
}
