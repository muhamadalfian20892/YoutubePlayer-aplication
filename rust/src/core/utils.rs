use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use super::i18n::t;

pub fn format_duration(seconds: Option<u64>) -> String {
    let Some(secs) = seconds else {
        return "N/A".to_string();
    };
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let rem = secs % 60;
    if hours > 0 {
        format!("{}:{:02}:{:02}", hours, mins, rem)
    } else {
        format!("{:02}:{:02}", mins, rem)
    }
}

pub fn format_time_ms(ms: i64) -> String {
    if ms < 0 {
        return t("Time not available");
    }
    format_duration(Some((ms / 1000) as u64))
}

pub fn parse_duration_str(text: &str) -> u64 {
    let parts: Vec<u64> = text
        .trim()
        .split(':')
        .filter_map(|p| p.trim().parse::<u64>().ok())
        .collect();
    match parts.as_slice() {
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        [s] => *s,
        _ => 0,
    }
}

pub fn format_filesize(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "untitled".to_string()
    } else {
        trimmed.chars().take(180).collect()
    }
}

pub fn clean_title_for_lyrics(title: &str) -> String {
    static RE_BRACKETS: OnceLock<Regex> = OnceLock::new();
    static RE_FEAT: OnceLock<Regex> = OnceLock::new();
    let re_brackets = RE_BRACKETS.get_or_init(|| {
        Regex::new(r"(?i)[\(\[][^\)\]]*(official|video|audio|lyric|mv|hd|4k|remaster|live|visualizer)[^\)\]]*[\)\]]")
            .unwrap()
    });
    let re_feat = RE_FEAT.get_or_init(|| Regex::new(r"(?i)\b(ft\.?|feat\.?)\s+.*$").unwrap());
    let step1 = re_brackets.replace_all(title, "");
    let step2 = re_feat.replace_all(&step1, "");
    step2.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn get_youtube_video_id(url: &str) -> Option<String> {
    static RE_ID: OnceLock<Regex> = OnceLock::new();
    let re = RE_ID.get_or_init(|| {
        Regex::new(r"(?:v=|youtu\.be/|/embed/|/shorts/|/live/)([0-9A-Za-z_-]{11})").unwrap()
    });
    if let Some(caps) = re.captures(url) {
        return caps.get(1).map(|m| m.as_str().to_string());
    }
    let trimmed = url.trim();
    if trimmed.len() == 11
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Some(trimmed.to_string());
    }
    None
}

pub fn is_youtube_url(text: &str) -> bool {
    let low = text.trim().to_ascii_lowercase();
    (low.starts_with("http://") || low.starts_with("https://"))
        && (low.contains("youtube.com/") || low.contains("youtu.be/") || low.contains("music.youtube.com/"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPlaylistEntry {
    pub title: String,
    pub url: String,
}

pub fn parse_playlist_file(path: &Path) -> Vec<ParsedPlaylistEntry> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "pls" {
        let mut files = std::collections::HashMap::<String, String>::new();
        let mut titles = std::collections::HashMap::<String, String>::new();
        for line in content.lines() {
            let line = line.trim();
            if let Some((k, v)) = line.split_once('=') {
                let k_low = k.trim().to_ascii_lowercase();
                if let Some(num) = k_low.strip_prefix("file") {
                    files.insert(num.to_string(), v.trim().to_string());
                } else if let Some(num) = k_low.strip_prefix("title") {
                    titles.insert(num.to_string(), v.trim().to_string());
                }
            }
        }
        let mut keys: Vec<u32> = files.keys().filter_map(|k| k.parse().ok()).collect();
        keys.sort_unstable();
        return keys
            .into_iter()
            .filter_map(|n| {
                let k = n.to_string();
                let url = files.remove(&k)?;
                let title = titles.remove(&k).unwrap_or_else(|| url.clone());
                Some(ParsedPlaylistEntry { title, url })
            })
            .collect();
    }

    let mut out = Vec::new();
    let mut pending_title: Option<String> = None;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            if let Some((_, title)) = rest.split_once(',') {
                pending_title = Some(title.trim().to_string());
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let title = pending_title.take().unwrap_or_else(|| line.to_string());
        out.push(ParsedPlaylistEntry {
            title,
            url: line.to_string(),
        });
    }
    out
}

pub fn save_playlist_file(path: &Path, entries: &[ParsedPlaylistEntry]) -> std::io::Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut out = String::new();
    if ext == "pls" {
        out.push_str("[playlist]\n");
        for (idx, item) in entries.iter().enumerate() {
            let n = idx + 1;
            out.push_str(&format!("File{}={}\nTitle{}={}\n", n, item.url, n, item.title));
        }
        out.push_str(&format!("NumberOfEntries={}\nVersion=2\n", entries.len()));
    } else {
        out.push_str("#EXTM3U\n");
        for item in entries {
            out.push_str(&format!("#EXTINF:-1,{}\n{}\n", item.title, item.url));
        }
    }
    fs::write(path, out)
}

#[cfg(windows)]
pub fn copy_text_to_clipboard(text: &str) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(not(windows))]
pub fn copy_text_to_clipboard(_text: &str) -> bool {
    false
}

#[cfg(windows)]
pub fn read_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = GetClipboardData(CF_UNICODETEXT).ok().and_then(|handle| {
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(s)
        });
        let _ = CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
pub fn read_clipboard_text() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_parses_durations() {
        assert_eq!(format_duration(Some(65)), "01:05");
        assert_eq!(format_duration(Some(3661)), "1:01:01");
        assert_eq!(format_duration(None), "N/A");
        assert_eq!(parse_duration_str("04:12"), 252);
        assert_eq!(parse_duration_str("1:02:03"), 3723);
    }

    #[test]
    fn extracts_youtube_ids() {
        assert_eq!(
            get_youtube_video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            get_youtube_video_id("https://youtu.be/dQw4w9WgXcQ?t=10"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            get_youtube_video_id("https://www.youtube.com/shorts/dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ".into())
        );
    }

    #[test]
    fn cleans_titles_for_lyrics() {
        assert_eq!(
            clean_title_for_lyrics("Song Name (Official Music Video) feat. Guest"),
            "Song Name"
        );
    }

    #[test]
    fn roundtrips_m3u_and_pls() {
        let dir = std::env::temp_dir();
        let entries = vec![
            ParsedPlaylistEntry {
                title: "Track One".into(),
                url: "https://www.youtube.com/watch?v=aaaaaaaaaaa".into(),
            },
            ParsedPlaylistEntry {
                title: "Track Two".into(),
                url: "https://www.youtube.com/watch?v=bbbbbbbbbbb".into(),
            },
        ];
        let m3u = dir.join("tunevia_test_roundtrip.m3u8");
        save_playlist_file(&m3u, &entries).unwrap();
        assert_eq!(parse_playlist_file(&m3u), entries);
        let _ = fs::remove_file(&m3u);

        let pls = dir.join("tunevia_test_roundtrip.pls");
        save_playlist_file(&pls, &entries).unwrap();
        assert_eq!(parse_playlist_file(&pls), entries);
        let _ = fs::remove_file(&pls);
    }
}
