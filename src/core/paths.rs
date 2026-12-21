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

/// Safely removes a legacy PyInstaller `_internal/` directory left behind after
/// upgrading from Tunevia 1.7.x to 2.0.0+.
///
/// Only deletes `_internal/` when:
/// 1. `base_dir/_internal` exists and is a real directory (not a symlink).
/// 2. New root resources (`libs/libvlc.dll`, `locales/id/LC_MESSAGES/messages.mo`,
///    and `sound/startup.mp3`) already exist directly under `base_dir`.
/// 3. At least 2 PyInstaller/Python Tunevia fingerprints exist inside `_internal/`.
pub fn cleanup_legacy_pyinstaller_internal_in(base_dir: &Path) -> bool {
    let internal_dir = base_dir.join("_internal");
    let Ok(meta) = fs::symlink_metadata(&internal_dir) else {
        return false;
    };
    if !meta.file_type().is_dir() {
        return false;
    }

    let required_root_files = [
        base_dir.join("libs").join("libvlc.dll"),
        base_dir
            .join("locales")
            .join("id")
            .join("LC_MESSAGES")
            .join("messages.mo"),
        base_dir.join("sound").join("startup.mp3"),
    ];
    if !required_root_files.iter().all(|p| p.is_file()) {
        return false;
    }

    let mut fingerprints = 0usize;
    if internal_dir.join("base_library.zip").is_file() {
        fingerprints += 1;
    }
    for dir_name in ["wx", "yt_dlp", "pygame", "certifi"] {
        if internal_dir.join(dir_name).is_dir() {
            fingerprints += 1;
        }
    }
    let has_python3_dll = fs::read_dir(&internal_dir)
        .ok()
        .map(|entries| {
            entries.flatten().any(|entry| {
                let path = entry.path();
                if !path.is_file() {
                    return false;
                }
                entry
                    .file_name()
                    .to_str()
                    .map(|name| {
                        let low = name.to_ascii_lowercase();
                        low.starts_with("python3") && low.ends_with(".dll")
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    if has_python3_dll {
        fingerprints += 1;
    }
    if fingerprints < 2 {
        return false;
    }

    fs::remove_dir_all(&internal_dir).is_ok()
}

pub fn cleanup_legacy_pyinstaller_internal() -> bool {
    cleanup_legacy_pyinstaller_internal_in(&exe_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tunevia_paths_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn populate_new_root_resources(base: &Path) {
        fs::create_dir_all(base.join("libs")).unwrap();
        fs::write(base.join("libs").join("libvlc.dll"), b"vlc").unwrap();
        fs::create_dir_all(base.join("locales").join("id").join("LC_MESSAGES")).unwrap();
        fs::write(
            base.join("locales")
                .join("id")
                .join("LC_MESSAGES")
                .join("messages.mo"),
            b"mo",
        )
        .unwrap();
        fs::create_dir_all(base.join("sound")).unwrap();
        fs::write(base.join("sound").join("startup.mp3"), b"mp3").unwrap();
    }

    #[test]
    fn removes_genuine_pyinstaller_internal_when_new_root_resources_exist() {
        let base = make_temp_dir("removes_genuine");
        populate_new_root_resources(&base);

        let internal = base.join("_internal");
        fs::create_dir_all(internal.join("wx")).unwrap();
        fs::write(internal.join("base_library.zip"), b"zip").unwrap();
        fs::write(internal.join("python312.dll"), b"py").unwrap();

        assert!(cleanup_legacy_pyinstaller_internal_in(&base));
        assert!(!internal.exists());
        assert!(base.join("libs").join("libvlc.dll").is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn refuses_to_delete_internal_when_root_libvlc_is_missing() {
        let base = make_temp_dir("missing_libvlc");
        populate_new_root_resources(&base);
        fs::remove_file(base.join("libs").join("libvlc.dll")).unwrap();

        let internal = base.join("_internal");
        fs::create_dir_all(internal.join("wx")).unwrap();
        fs::write(internal.join("base_library.zip"), b"zip").unwrap();
        fs::write(internal.join("python312.dll"), b"py").unwrap();

        assert!(!cleanup_legacy_pyinstaller_internal_in(&base));
        assert!(internal.is_dir());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn refuses_to_delete_internal_without_pyinstaller_fingerprints() {
        let base = make_temp_dir("user_folder");
        populate_new_root_resources(&base);

        let internal = base.join("_internal");
        fs::create_dir_all(&internal).unwrap();
        fs::write(internal.join("notes.txt"), b"personal data").unwrap();

        assert!(!cleanup_legacy_pyinstaller_internal_in(&base));
        assert!(internal.is_dir());
        assert!(internal.join("notes.txt").is_file());

        let _ = fs::remove_dir_all(&base);
    }
}
