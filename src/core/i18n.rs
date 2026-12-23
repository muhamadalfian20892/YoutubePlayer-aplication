use std::collections::HashMap;
use std::fs;
use std::sync::{OnceLock, RwLock};

use super::paths;

struct I18nState {
    lang: String,
    catalog: HashMap<String, String>,
}

static STATE: OnceLock<RwLock<I18nState>> = OnceLock::new();

fn state() -> &'static RwLock<I18nState> {
    STATE.get_or_init(|| {
        RwLock::new(I18nState {
            lang: "en".to_string(),
            catalog: HashMap::new(),
        })
    })
}

pub fn set_language(lang_code: &str) {
    let code = if lang_code.trim().is_empty() { "en" } else { lang_code.trim() };
    let mut map = HashMap::new();
    if code != "en" {
        let mo_path = paths::get_resource_path(&format!("locales/{}/LC_MESSAGES/messages.mo", code));
        if let Ok(bytes) = fs::read(&mo_path) {
            if let Some(parsed) = parse_mo(&bytes) {
                map = parsed;
            }
        }
    }
    if let Ok(mut guard) = state().write() {
        guard.lang = code.to_string();
        guard.catalog = map;
    }
}

pub fn current_language() -> String {
    state()
        .read()
        .map(|g| g.lang.clone())
        .unwrap_or_else(|_| "en".to_string())
}

pub fn t(msgid: &str) -> String {
    if let Ok(guard) = state().read() {
        if let Some(val) = guard.catalog.get(msgid) {
            if !val.is_empty() {
                return val.clone();
            }
        }
    }
    msgid.to_string()
}

/// Translates `msgid` and fills each `{}` in order. Values are never scanned for placeholders.
pub fn tf(msgid: &str, args: &[&dyn std::fmt::Display]) -> String {
    let template = t(msgid);
    let mut parts = template.split("{}");
    let mut out = parts.next().unwrap_or_default().to_string();
    let mut args = args.iter();
    for part in parts {
        if let Some(arg) = args.next() {
            out.push_str(&arg.to_string());
        }
        out.push_str(part);
    }
    out
}

/// Parses a GNU gettext .mo binary catalog (little-endian or big-endian).
pub fn parse_mo(data: &[u8]) -> Option<HashMap<String, String>> {
    if data.len() < 28 {
        return None;
    }
    let magic = u32::from_le_bytes(data[0..4].try_into().ok()?);
    let le = match magic {
        0x9504_12de => true,
        0xde12_0495 => false,
        _ => return None,
    };
    let read_u32 = |off: usize| -> Option<u32> {
        let slice: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(slice) } else { u32::from_be_bytes(slice) })
    };

    let count = read_u32(8)? as usize;
    let orig_table = read_u32(12)? as usize;
    let trans_table = read_u32(16)? as usize;

    let mut out = HashMap::with_capacity(count);
    for i in 0..count {
        let o_len = read_u32(orig_table + i * 8)? as usize;
        let o_off = read_u32(orig_table + i * 8 + 4)? as usize;
        let t_len = read_u32(trans_table + i * 8)? as usize;
        let t_off = read_u32(trans_table + i * 8 + 4)? as usize;

        let orig = std::str::from_utf8(data.get(o_off..o_off + o_len)?).ok()?;
        let trans = std::str::from_utf8(data.get(t_off..t_off + t_len)?).ok()?;
        if !orig.is_empty() && !trans.is_empty() {
            out.insert(orig.to_string(), trans.to_string());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_mo_catalog() {
        let orig = b"Play";
        let trans = b"Putar";
        let orig_table_off: u32 = 28;
        let trans_table_off: u32 = 36;
        let orig_str_off: u32 = 44;
        let trans_str_off: u32 = orig_str_off + orig.len() as u32 + 1;

        let mut buf = Vec::new();
        buf.extend_from_slice(&0x9504_12deu32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&orig_table_off.to_le_bytes());
        buf.extend_from_slice(&trans_table_off.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&(orig.len() as u32).to_le_bytes());
        buf.extend_from_slice(&orig_str_off.to_le_bytes());
        buf.extend_from_slice(&(trans.len() as u32).to_le_bytes());
        buf.extend_from_slice(&trans_str_off.to_le_bytes());
        buf.extend_from_slice(orig);
        buf.push(0);
        buf.extend_from_slice(trans);
        buf.push(0);

        let map = parse_mo(&buf).expect("valid mo");
        assert_eq!(map.get("Play").map(String::as_str), Some("Putar"));
    }

    #[test]
    fn fills_placeholders_in_order_without_scanning_values() {
        assert_eq!(tf("Added {} to {}", &[&"a {} b", &2]), "Added a {} b to 2");
        assert_eq!(tf("50% of {}", &[&"x"]), "50% of x");
    }

    #[test]
    fn indonesian_translations_keep_every_placeholder() {
        let mo_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("locales/id/LC_MESSAGES/messages.mo");
        let map = parse_mo(&fs::read(mo_path).unwrap()).unwrap();
        assert_eq!(map.get("Now playing {}").map(String::as_str), Some("Sekarang memutar {}"));
        for (msgid, translated) in &map {
            assert_eq!(msgid.matches("{}").count(), translated.matches("{}").count(), "{msgid}");
        }
    }

    #[test]
    fn loads_indonesian_mo_catalog_and_translates_ui_strings() {
        let mo_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("locales")
            .join("id")
            .join("LC_MESSAGES")
            .join("messages.mo");
        let bytes = fs::read(&mo_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {}", mo_path.display(), e));
        let map = parse_mo(&bytes).expect("valid Indonesian messages.mo");

        // Menu items (including real 0x09 tab shortcuts and & mnemonics)
        assert_eq!(map.get("&File").map(String::as_str), Some("&Berkas"));
        assert_eq!(map.get("&Playback").map(String::as_str), Some("&Pemutaran"));
        assert_eq!(map.get("&Tools").map(String::as_str), Some("&Alat"));
        assert_eq!(map.get("&Help").map(String::as_str), Some("&Bantuan"));
        assert_eq!(
            map.get("10-Band Equalizer...\tCtrl+E").map(String::as_str),
            Some("Equalizer 10-Band...\tCtrl+E")
        );
        assert_eq!(
            map.get("Command Palette...\tCtrl+K").map(String::as_str),
            Some("Palet Perintah...\tCtrl+K")
        );
        assert_eq!(
            map.get("YouTube Downloader...\tCtrl+D").map(String::as_str),
            Some("Pengunduh YouTube...\tCtrl+D")
        );

        // Tabs
        assert_eq!(map.get("Settings").map(String::as_str), Some("Pengaturan"));
        assert_eq!(map.get("Help").map(String::as_str), Some("Bantuan"));
        assert_eq!(map.get("Lyrics").map(String::as_str), Some("Lirik"));
        assert_eq!(map.get("History").map(String::as_str), Some("Riwayat"));
        assert_eq!(map.get("Favorites").map(String::as_str), Some("Favorit"));
        assert_eq!(map.get("Audio Player").map(String::as_str), Some("Pemutar Audio"));

        // Dialogs & controls
        assert_eq!(
            map.get("10-Band Equalizer").map(String::as_str),
            Some("Equalizer 10-Band")
        );
        assert_eq!(
            map.get("Enable Equalizer").map(String::as_str),
            Some("Aktifkan Equalizer")
        );
        assert_eq!(map.get("Search").map(String::as_str), Some("Cari"));
        assert_eq!(map.get("Save Settings").map(String::as_str), Some("Simpan Pengaturan"));
        assert_eq!(
            map.get("Language Changed").map(String::as_str),
            Some("Bahasa Diubah")
        );
    }
}
