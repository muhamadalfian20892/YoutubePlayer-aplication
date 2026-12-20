use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use super::constants::PLAYLISTS_FILE_NAME;
use super::paths;
use super::settings::TrackItem;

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
        let playlists = fs::read_to_string(&file_path)
            .ok()
            .and_then(|s| serde_json::from_str::<BTreeMap<String, Vec<TrackItem>>>(&s).ok())
            .unwrap_or_default();
        Self { file_path, playlists }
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

pub fn top_played_from_history(history: &[TrackItem], limit: usize) -> Vec<(TrackItem, usize)> {
    let mut counts: HashMap<String, (TrackItem, usize)> = HashMap::new();
    for item in history {
        if item.url.is_empty() {
            continue;
        }
        counts
            .entry(item.url.clone())
            .and_modify(|(_, c)| *c += 1)
            .or_insert_with(|| (item.clone(), 1));
    }
    let mut rows: Vec<(TrackItem, usize)> = counts.into_values().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.title.cmp(&b.0.title)));
    rows.truncate(limit);
    rows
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
}
