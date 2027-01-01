use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::constants::PLAYLISTS_FILE_NAME;
use super::paths;
use super::settings::{backup_damaged_file, strip_nulls, TrackItem};

pub struct PlaylistManager {
    file_path: PathBuf,
    playlists: BTreeMap<String, Vec<TrackItem>>,
}

impl PlaylistManager {
    pub fn load_default() -> Self {
        let dir = paths::get_settings_path()
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(paths::get_app_data_dir);
        Self::load_from(dir.join(PLAYLISTS_FILE_NAME))
    }

    pub fn load_from(file_path: PathBuf) -> Self {
        if !file_path.exists() {
            return Self { file_path, playlists: BTreeMap::new() };
        }
        let text = fs::read(&file_path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let text = text.trim_start_matches('\u{feff}');
        let playlists = match serde_json::from_str(text) {
            Ok(playlists) => playlists,
            Err(_) => {
                backup_damaged_file(&file_path);
                Self::salvage(text)
            }
        };
        Self { file_path, playlists }
    }

    /// Keeps every track that can be read from a file that does not parse as a whole.
    fn salvage(text: &str) -> BTreeMap<String, Vec<TrackItem>> {
        let Ok(Value::Object(lists)) = serde_json::from_str::<Value>(text) else {
            return BTreeMap::new();
        };
        lists
            .into_iter()
            .filter_map(|(name, list)| {
                let Value::Array(items) = list else {
                    return None;
                };
                let tracks = items
                    .into_iter()
                    .filter(Value::is_object)
                    .filter_map(|mut item| {
                        strip_nulls(&mut item);
                        serde_json::from_value::<TrackItem>(item).ok()
                    })
                    .collect();
                Some((name, tracks))
            })
            .collect()
    }

    pub fn save(&self) -> std::io::Result<()> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.file_path.with_extension("json.tmp");
        let data = serde_json::to_string_pretty(&self.playlists)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(&tmp, data)?;
        fs::rename(&tmp, &self.file_path)
    }

    pub fn names(&self) -> Vec<String> {
        self.playlists.keys().cloned().collect()
    }

    pub fn tracks(&self, name: &str) -> Vec<TrackItem> {
        self.playlists.get(name).cloned().unwrap_or_default()
    }

    pub fn create(&mut self, name: &str) -> bool {
        let clean = name.trim();
        if clean.is_empty() || self.playlists.contains_key(clean) {
            return false;
        }
        self.playlists.insert(clean.to_string(), Vec::new());
        let _ = self.save();
        true
    }

    pub fn delete(&mut self, name: &str) -> bool {
        if self.playlists.remove(name).is_some() {
            let _ = self.save();
            return true;
        }
        false
    }

    pub fn rename(&mut self, old_name: &str, new_name: &str) -> bool {
        let clean = new_name.trim();
        if clean.is_empty() || self.playlists.contains_key(clean) {
            return false;
        }
        if let Some(tracks) = self.playlists.remove(old_name) {
            self.playlists.insert(clean.to_string(), tracks);
            let _ = self.save();
            return true;
        }
        false
    }

    pub fn add_track(&mut self, playlist_name: &str, track: TrackItem) -> bool {
        let Some(list) = self.playlists.get_mut(playlist_name) else {
            return false;
        };
        if list.iter().any(|t| !t.url.is_empty() && t.url == track.url) {
            return false;
        }
        list.push(track);
        let _ = self.save();
        true
    }

    pub fn remove_track(&mut self, playlist_name: &str, index: usize) -> bool {
        let Some(list) = self.playlists.get_mut(playlist_name) else {
            return false;
        };
        if index >= list.len() {
            return false;
        }
        list.remove(index);
        let _ = self.save();
        true
    }

    pub fn move_track(&mut self, playlist_name: &str, from: usize, to: usize) -> bool {
        let Some(list) = self.playlists.get_mut(playlist_name) else {
            return false;
        };
        if from >= list.len() || to >= list.len() {
            return false;
        }
        let item = list.remove(from);
        list.insert(to, item);
        let _ = self.save();
        true
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_crud_deduplicates_tracks() {
        let path = std::env::temp_dir().join("tunevia_playlists_test.json");
        let _ = fs::remove_file(&path);
        let mut mgr = PlaylistManager::load_from(path.clone());
        assert!(mgr.create("Road Trip"));
        let track = TrackItem {
            id: "abc12345678".into(),
            title: "Song".into(),
            uploader: "Artist".into(),
            url: "https://www.youtube.com/watch?v=abc12345678".into(),
            duration: 180,
            duration_string: "03:00".into(),
            channel_id: String::new(),
            channel_url: String::new(),
            timestamp: String::new(),
            source: "youtube".into(),
        };
        assert!(mgr.add_track("Road Trip", track.clone()));
        assert!(!mgr.add_track("Road Trip", track));
        assert_eq!(mgr.tracks("Road Trip").len(), 1);
        assert!(mgr.rename("Road Trip", "Favorites Mix"));
        assert!(mgr.delete("Favorites Mix"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn keeps_readable_tracks_from_older_or_damaged_files() {
        let path = std::env::temp_dir().join(format!("tunevia_playlists_damaged_{}.json", std::process::id()));
        let backup = path.with_extension("json.corrupt.bak");
        let _ = fs::remove_file(&backup);

        fs::write(&path, r#"{ "Mix": [
            { "title": "Live", "url": "https://youtu.be/1", "duration": null },
            { "title": "Song", "url": "https://youtu.be/2", "duration": 180 }
        ] }"#).unwrap();
        let mgr = PlaylistManager::load_from(path.clone());
        assert_eq!(mgr.tracks("Mix").len(), 2);
        assert!(!backup.exists());

        fs::write(&path, r#"{ "Mix": [
            { "title": "Live", "uploader": null, "url": "https://youtu.be/1" },
            { "title": ["bad"], "url": "https://youtu.be/2" }
        ], "Empty": [] }"#).unwrap();
        let mgr = PlaylistManager::load_from(path.clone());
        assert_eq!(mgr.names(), ["Empty", "Mix"]);
        assert_eq!(mgr.tracks("Mix").len(), 1);
        assert!(backup.exists());

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&backup);
    }
}
