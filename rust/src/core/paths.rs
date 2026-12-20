use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn get_resource_path(relative: &str) -> PathBuf {
    let base = exe_dir();
    let cwd = std::env::current_dir().unwrap_or_else(|_| base.clone());
    let mut bases = vec![base.clone()];
    if let Some(parent) = base.parent() {
        bases.push(parent.to_path_buf());
    }
    if cwd != base {
        bases.push(cwd);
    }

    let rel_path = Path::new(relative);
    let mut candidates = vec![rel_path.to_path_buf()];
    if let Ok(stripped) = rel_path.strip_prefix("libs") {
        candidates.push(stripped.to_path_buf());
    } else {
        candidates.push(Path::new("libs").join(rel_path));
    }

    for b in &bases {
        for c in &candidates {
            let full = b.join(c);
            if full.exists() {
                return full;
            }
        }
    }
    for b in &bases {
        for c in &candidates {
            let internal = b.join("_internal").join(c);
            if internal.exists() {
                return internal;
            }
        }
    }
    base.join(relative)
}

pub fn is_portable_mode() -> bool {
    let base = exe_dir();
    base.join("portable.dat").exists() || base.join("portable.txt").exists()
}

pub fn get_app_data_dir() -> PathBuf {
    if is_portable_mode() {
        let dir = exe_dir().join("data");
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    if let Ok(appdata) = std::env::var("APPDATA").or_else(|_| std::env::var("LOCALAPPDATA")) {
        let dir = PathBuf::from(appdata).join("tunevia");
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    let dir = exe_dir().join("data");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn get_settings_path() -> PathBuf {
    if is_portable_mode() {
        return get_app_data_dir().join(super::constants::SETTINGS_FILE_NAME);
    }
    let local = exe_dir().join(super::constants::SETTINGS_FILE_NAME);
    if local.exists() {
        return local;
    }
    get_app_data_dir().join(super::constants::SETTINGS_FILE_NAME)
}

/// Syncs recorded plugin DLL mtimes inside VLC's plugins.dat with disk mtimes
/// when file sizes match, avoiding cold rescans after ZIP extraction.
pub fn sync_vlc_plugins_cache(plugins_dir: &Path) -> (usize, usize) {
    let dat_path = plugins_dir.join("plugins.dat");
    let mut buf = match fs::read(&dat_path) {
        Ok(b) => b,
        Err(_) => return (0, 0),
    };

    let mut matched = 0usize;
    let mut patched = 0usize;
    let mut stack = vec![plugins_dir.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let is_dll = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("dll"))
                .unwrap_or(false);
            if !is_dll {
                continue;
            }
            let Ok(rel) = path.strip_prefix(plugins_dir) else { continue };
            let rel_str = rel.to_string_lossy().replace('/', "\\");
            let rel_b = rel_str.as_bytes();
            let mut needle = Vec::with_capacity(rel_b.len() + 3);
            needle.extend_from_slice(&((rel_b.len() + 1) as u16).to_le_bytes());
            needle.extend_from_slice(rel_b);
            needle.push(0);

            let Some(pos) = find_subslice(&buf, &needle) else { continue };
            let meta_off = pos + needle.len();
            if meta_off + 17 > buf.len() || buf[meta_off] != 1 {
                continue;
            }
            let stored_mtime = i64::from_le_bytes(buf[meta_off + 1..meta_off + 9].try_into().unwrap());
            let stored_size = i64::from_le_bytes(buf[meta_off + 9..meta_off + 17].try_into().unwrap());

            let Ok(meta) = fs::metadata(&path) else { continue };
            if stored_size != meta.len() as i64 {
                continue;
            }
            matched += 1;
            let disk_mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(stored_mtime);
            if stored_mtime != disk_mtime {
                buf[meta_off + 1..meta_off + 9].copy_from_slice(&disk_mtime.to_le_bytes());
                patched += 1;
            }
        }
    }

    if patched > 0 {
        let tmp = plugins_dir.join("plugins.dat.tmp");
        if fs::write(&tmp, &buf).is_ok() {
            let _ = fs::rename(&tmp, &dat_path);
        }
    }
    (matched, patched)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}
