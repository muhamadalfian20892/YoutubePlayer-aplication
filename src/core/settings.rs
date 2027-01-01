use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::constants::*;
use super::paths;

static SETTINGS_LOCK: Mutex<()> = Mutex::new(());
const DEBOUNCE_SAVE_DELAY: Duration = Duration::from_millis(350);

struct DebounceInner {
    pending: Option<(PathBuf, AppSettings, u64)>,
    deadline: Option<Instant>,
    running: bool,
}

struct SettingsDebouncer {
    state: Mutex<DebounceInner>,
    cond: Condvar,
    next_gen: AtomicU64,
    min_valid_gen: AtomicU64,
    writes_completed: AtomicU64,
    delay: Duration,
}

impl SettingsDebouncer {
    fn spawn(delay: Duration) -> Arc<Self> {
        let debouncer = Arc::new(Self {
            state: Mutex::new(DebounceInner {
                pending: None,
                deadline: None,
                running: true,
            }),
            cond: Condvar::new(),
            next_gen: AtomicU64::new(1),
            min_valid_gen: AtomicU64::new(0),
            writes_completed: AtomicU64::new(0),
            delay,
        });
        let bg = Arc::clone(&debouncer);
        let _ = std::thread::Builder::new()
            .name("settings-save-debounce".to_string())
            .spawn(move || bg.worker_loop());
        debouncer
    }

    fn enqueue(&self, path: PathBuf, settings: &AppSettings) {
        let save_gen = self.next_gen.fetch_add(1, Ordering::AcqRel);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.running {
            return;
        }
        guard.pending = Some((path, settings.clone(), save_gen));
        guard.deadline = Some(Instant::now() + self.delay);
        self.cond.notify_one();
    }

    fn cancel_pending_and_supersede(&self) {
        let supersede_gen = self.next_gen.fetch_add(1, Ordering::AcqRel);
        self.min_valid_gen.store(supersede_gen, Ordering::Release);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending = None;
        guard.deadline = None;
        self.cond.notify_one();
    }

    #[cfg(test)]
    fn shutdown(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.running = false;
        guard.pending = None;
        guard.deadline = None;
        self.cond.notify_all();
    }

    fn worker_loop(&self) {
        loop {
            let job = {
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if !guard.running {
                        return;
                    }
                    match guard.deadline {
                        None => {
                            guard = self.cond.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        Some(dl) => {
                            let now = Instant::now();
                            if now >= dl {
                                guard.deadline = None;
                                break guard.pending.take();
                            }
                            let wait_dur = dl.saturating_duration_since(now);
                            let (g2, _) = self
                                .cond
                                .wait_timeout(guard, wait_dur)
                                .unwrap_or_else(|e| e.into_inner());
                            guard = g2;
                        }
                    }
                }
            };
            if let Some((path, snapshot, save_gen)) = job {
                if matches!(
                    save_settings_to_if_fresh(&path, &snapshot, save_gen, &self.min_valid_gen),
                    Ok(true)
                ) {
                    self.writes_completed.fetch_add(1, Ordering::AcqRel);
                }
            }
        }
    }
}

static SETTINGS_DEBOUNCER: OnceLock<Arc<SettingsDebouncer>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundEventSetting {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_volume")]
    pub volume: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub uploader: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub duration_string: String,
    #[serde(default)]
    pub channel_id: String,
    #[serde(default)]
    pub channel_url: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookmarkItem {
    pub time: i64,
    pub desc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_download_dir")]
    pub download_dir: String,
    #[serde(default = "default_download_format")]
    pub download_audio_format: String,
    #[serde(default = "default_volume")]
    pub volume: i32,
    #[serde(default = "default_seek_interval")]
    pub seek_interval: i32,
    #[serde(default)]
    pub autoplay_enabled: bool,
    #[serde(default = "default_playback_rate")]
    pub playback_rate: f32,
    #[serde(default)]
    pub auto_fetch_lyrics: bool,
    #[serde(default)]
    pub remember_playback_position: bool,
    #[serde(default = "default_true")]
    pub enable_player_shortcuts: bool,
    #[serde(default)]
    pub preferred_audio_language: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_search_mode")]
    pub search_mode: String,
    #[serde(default)]
    pub audio_output_device: String,
    #[serde(default = "default_window_size")]
    pub window_size: [i32; 2],
    #[serde(default = "default_window_pos")]
    pub window_position: [i32; 2],
    #[serde(default)]
    pub play_history: Vec<TrackItem>,
    #[serde(default)]
    pub playback_positions: HashMap<String, i64>,
    #[serde(default)]
    pub youtube_search_history: Vec<String>,
    #[serde(default = "default_true")]
    pub sound_effects_enabled: bool,
    #[serde(default = "default_volume")]
    pub sound_effects_volume: i32,
    #[serde(default = "default_sound_settings")]
    pub sound_settings: HashMap<String, SoundEventSetting>,
    #[serde(default)]
    pub audio_normalization: bool,
    #[serde(default)]
    pub mono_audio: bool,
    #[serde(default)]
    pub spatial_audio_enabled: bool,
    #[serde(default = "default_spatial_preset")]
    pub spatial_audio_preset: String,
    #[serde(default = "default_spatial_width")]
    pub spatial_audio_width: i32,
    #[serde(default = "default_spatial_room")]
    pub spatial_audio_room_size: i32,
    #[serde(default = "default_spatial_depth")]
    pub spatial_audio_depth: i32,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub lossless_mode: bool,
    #[serde(default = "default_true")]
    pub prefer_high_bitrate_audio: bool,
    #[serde(default)]
    pub bass_boost: i32,
    #[serde(default)]
    pub vocal_clarity_enabled: bool,
    #[serde(default)]
    pub equalizer_enabled: bool,
    #[serde(default = "default_preamp")]
    pub equalizer_preamp: i32,
    #[serde(default = "default_eq_bands")]
    pub equalizer_bands: Vec<f32>,
    #[serde(default)]
    pub equalizer_presets: HashMap<String, Vec<f32>>,
    #[serde(default = "default_eq_preset_name")]
    pub equalizer_preset_name: String,
    #[serde(default)]
    pub playback_bookmarks: HashMap<String, Vec<BookmarkItem>>,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub always_on_top: bool,
    #[serde(default)]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub shuffle_mode: bool,
    #[serde(default)]
    pub repeat_mode: u8,
    #[serde(default = "default_nvda_verbosity")]
    pub nvda_verbosity: String,
    #[serde(default = "default_last_run_version")]
    pub last_run_version: String,
    #[serde(default)]
    pub monitor_clipboard_for_urls: bool,
    #[serde(default = "default_comment_limit")]
    pub comment_fetch_limit: usize,
    #[serde(default)]
    pub first_launch_completed: bool,
    #[serde(default)]
    pub enabled_features: HashMap<String, bool>,
    #[serde(default = "default_true")]
    pub enable_search_suggestions: bool,
    #[serde(default)]
    pub favorites: Vec<TrackItem>,
    #[serde(default = "default_tab_order")]
    pub tab_order: Vec<String>,
    #[serde(default = "default_tab_order")]
    pub visible_tabs: Vec<String>,
    #[serde(default)]
    pub cookies_file_path: String,
    #[serde(default)]
    pub cookies_disabled: bool,
    #[serde(default = "default_true")]
    pub enable_sponsorblock: bool,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

fn default_true() -> bool { true }
fn default_volume() -> i32 { DEFAULT_VOLUME_PERCENT }
fn default_seek_interval() -> i32 { DEFAULT_SEEK_INTERVAL_SECONDS }
fn default_playback_rate() -> f32 { DEFAULT_PLAYBACK_RATE }
fn default_language() -> String { DEFAULT_UI_LANGUAGE.to_string() }
fn default_search_mode() -> String { "youtube".to_string() }
fn default_download_format() -> String { "mp3".to_string() }
fn default_window_size() -> [i32; 2] { [920, 720] }
fn default_window_pos() -> [i32; 2] { [-1, -1] }
fn default_spatial_preset() -> String { DEFAULT_SPATIAL_PRESET.to_string() }
fn default_spatial_width() -> i32 { DEFAULT_SPATIAL_WIDTH }
fn default_spatial_room() -> i32 { DEFAULT_SPATIAL_ROOM }
fn default_spatial_depth() -> i32 { DEFAULT_SPATIAL_DEPTH }
fn default_preamp() -> i32 { DEFAULT_PREAMP_PERCENT }
fn default_eq_bands() -> Vec<f32> { vec![0.0; EQUALIZER_BANDS] }
fn default_eq_preset_name() -> String { "Flat".to_string() }
fn default_theme() -> String { DEFAULT_THEME.to_string() }
fn default_nvda_verbosity() -> String { DEFAULT_NVDA_VERBOSITY.to_string() }
fn default_last_run_version() -> String { "0.0.0".to_string() }
fn default_comment_limit() -> usize { DEFAULT_COMMENT_FETCH_LIMIT }
fn default_tab_order() -> Vec<String> {
    DEFAULT_TAB_ORDER.iter().map(|s| s.to_string()).collect()
}
fn default_download_dir() -> String {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string())
}

pub fn default_sound_settings() -> HashMap<String, SoundEventSetting> {
    SOUND_EVENTS
        .iter()
        .map(|ev| {
            (
                ev.key.to_string(),
                SoundEventSetting {
                    enabled: true,
                    volume: 100,
                },
            )
        })
        .collect()
}

impl Default for AppSettings {
    fn default() -> Self {
        let mut s = Self {
            download_dir: default_download_dir(),
            download_audio_format: default_download_format(),
            volume: DEFAULT_VOLUME_PERCENT,
            seek_interval: DEFAULT_SEEK_INTERVAL_SECONDS,
            autoplay_enabled: false,
            playback_rate: DEFAULT_PLAYBACK_RATE,
            auto_fetch_lyrics: false,
            remember_playback_position: false,
            enable_player_shortcuts: true,
            preferred_audio_language: String::new(),
            language: DEFAULT_UI_LANGUAGE.to_string(),
            search_mode: "youtube".to_string(),
            audio_output_device: String::new(),
            window_size: default_window_size(),
            window_position: default_window_pos(),
            play_history: Vec::new(),
            playback_positions: HashMap::new(),
            youtube_search_history: Vec::new(),
            sound_effects_enabled: true,
            sound_effects_volume: 100,
            sound_settings: default_sound_settings(),
            audio_normalization: false,
            mono_audio: false,
            spatial_audio_enabled: false,
            spatial_audio_preset: DEFAULT_SPATIAL_PRESET.to_string(),
            spatial_audio_width: DEFAULT_SPATIAL_WIDTH,
            spatial_audio_room_size: DEFAULT_SPATIAL_ROOM,
            spatial_audio_depth: DEFAULT_SPATIAL_DEPTH,
            auto_check_updates: true,
            lossless_mode: false,
            prefer_high_bitrate_audio: true,
            bass_boost: DEFAULT_BASS_BOOST,
            vocal_clarity_enabled: false,
            equalizer_enabled: false,
            equalizer_preamp: DEFAULT_PREAMP_PERCENT,
            equalizer_bands: default_eq_bands(),
            equalizer_presets: HashMap::new(),
            equalizer_preset_name: "Flat".to_string(),
            playback_bookmarks: HashMap::new(),
            theme: DEFAULT_THEME.to_string(),
            always_on_top: false,
            minimize_to_tray: false,
            shuffle_mode: false,
            repeat_mode: REPEAT_MODE_NONE,
            nvda_verbosity: DEFAULT_NVDA_VERBOSITY.to_string(),
            last_run_version: "0.0.0".to_string(),
            monitor_clipboard_for_urls: false,
            comment_fetch_limit: DEFAULT_COMMENT_FETCH_LIMIT,
            first_launch_completed: false,
            enabled_features: HashMap::new(),
            enable_search_suggestions: true,
            favorites: Vec::new(),
            tab_order: default_tab_order(),
            visible_tabs: default_tab_order(),
            cookies_file_path: String::new(),
            cookies_disabled: false,
            enable_sponsorblock: true,
            extra: HashMap::new(),
        };
        super::features::sync_all_features(&mut s);
        s
    }
}

impl AppSettings {
    pub fn clamp_and_normalize(&mut self) {
        self.volume = self.volume.clamp(MIN_VOLUME_PERCENT, MAX_VOLUME_PERCENT);
        self.seek_interval = self.seek_interval.clamp(MIN_SEEK_INTERVAL_SECONDS, MAX_SEEK_INTERVAL_SECONDS);
        self.playback_rate = self.playback_rate.clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE);
        self.sound_effects_volume = self.sound_effects_volume.clamp(0, 100);
        self.bass_boost = self.bass_boost.clamp(BASS_BOOST_MIN, BASS_BOOST_MAX);
        self.spatial_audio_width = self.spatial_audio_width.clamp(SPATIAL_WIDTH_MIN, SPATIAL_WIDTH_MAX);
        self.spatial_audio_room_size = self.spatial_audio_room_size.clamp(SPATIAL_ROOM_MIN, SPATIAL_ROOM_MAX);
        self.spatial_audio_depth = self.spatial_audio_depth.clamp(SPATIAL_DEPTH_MIN, SPATIAL_DEPTH_MAX);
        self.equalizer_preamp = self.equalizer_preamp.clamp(PREAMP_MIN_PERCENT, PREAMP_MAX_PERCENT);
        if self.equalizer_bands.len() != EQUALIZER_BANDS {
            self.equalizer_bands.resize(EQUALIZER_BANDS, 0.0);
        }
        for g in &mut self.equalizer_bands {
            *g = g.clamp(EQUALIZER_MIN_GAIN, EQUALIZER_MAX_GAIN);
        }
        if self.search_mode != "youtube" && self.search_mode != "ytmusic" {
            self.search_mode = "youtube".to_string();
        }
        if !matches!(self.download_audio_format.as_str(), "mp3" | "m4a" | "opus" | "flac" | "wav") {
            self.download_audio_format = "mp3".to_string();
        }
        if self.theme != THEME_LIGHT && self.theme != THEME_DARK {
            self.theme = DEFAULT_THEME.to_string();
        }
        if self.repeat_mode > REPEAT_MODE_ALL {
            self.repeat_mode = REPEAT_MODE_NONE;
        }
        if !matches!(
            self.nvda_verbosity.as_str(),
            NVDA_VERBOSITY_OFF | NVDA_VERBOSITY_QUIET | NVDA_VERBOSITY_DEFAULT | NVDA_VERBOSITY_VERBOSE
        ) {
            self.nvda_verbosity = DEFAULT_NVDA_VERBOSITY.to_string();
        }
        if self.play_history.len() > MAX_PLAY_HISTORY_ITEMS {
            let drain_count = self.play_history.len() - MAX_PLAY_HISTORY_ITEMS;
            self.play_history.drain(0..drain_count);
        }
        if self.youtube_search_history.len() > MAX_YT_SEARCH_HISTORY_ITEMS {
            let drain_count = self.youtube_search_history.len() - MAX_YT_SEARCH_HISTORY_ITEMS;
            self.youtube_search_history.drain(0..drain_count);
        }
        for ev in SOUND_EVENTS {
            let entry = self
                .sound_settings
                .entry(ev.key.to_string())
                .or_insert(SoundEventSetting {
                    enabled: true,
                    volume: 100,
                });
            entry.volume = entry.volume.clamp(0, 100);
        }
        self.window_size[0] = self.window_size[0].max(500);
        self.window_size[1] = self.window_size[1].max(420);
        self.tab_order.retain(|t| t != "stats");
        self.visible_tabs.retain(|t| t != "stats");
        self.enabled_features.remove("stats");
        self.extra.remove("night_mode_enabled");
        self.extra.remove("nvda_ducking_enabled");
        super::features::sync_all_features(self);
    }

    pub fn effective_cookies_path(&self) -> Option<PathBuf> {
        if self.cookies_disabled {
            return None;
        }
        let configured = self.cookies_file_path.trim();
        if !configured.is_empty() {
            let p = PathBuf::from(configured);
            if p.is_file() {
                return Some(p);
            }
        }
        let settings_dir = paths::get_settings_path()
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(paths::exe_dir);
        let candidates = [
            paths::get_resource_path("cookies.txt"),
            paths::get_resource_path("www.youtube.com_cookies.txt"),
            settings_dir.join("cookies.txt"),
            settings_dir.join("www.youtube.com_cookies.txt"),
        ];
        candidates
            .into_iter()
            .find(|p| p.is_file() && fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false))
    }
}

pub fn load_settings() -> AppSettings {
    let path = paths::get_settings_path();
    load_settings_from(&path)
}

pub fn load_settings_from(path: &std::path::Path) -> AppSettings {
    if !path.exists() {
        return AppSettings::default();
    }
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<AppSettings>(&text) {
            Ok(mut settings) => {
                settings.clamp_and_normalize();
                settings
            }
            Err(_) => {
                let backup = path.with_extension("json.corrupt.bak");
                let _ = fs::copy(path, backup);
                AppSettings::default()
            }
        },
        Err(_) => AppSettings::default(),
    }
}

pub fn save_settings(settings: &AppSettings) {
    if let Some(debouncer) = SETTINGS_DEBOUNCER.get() {
        debouncer.cancel_pending_and_supersede();
    }
    let path = paths::get_settings_path();
    let _ = save_settings_to(&path, settings);
}

/// Non-blocking settings persistence that coalesces rapid updates over 350 ms on a single
/// lazy background thread before writing atomically to disk.
pub fn save_settings_debounced(settings: &AppSettings) {
    let path = paths::get_settings_path();
    let debouncer = SETTINGS_DEBOUNCER.get_or_init(|| SettingsDebouncer::spawn(DEBOUNCE_SAVE_DELAY));
    debouncer.enqueue(path, settings);
}

pub fn save_settings_to(path: &std::path::Path, settings: &AppSettings) -> std::io::Result<()> {
    let _guard = SETTINGS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    write_settings_atomic_locked(path, settings)
}

fn save_settings_to_if_fresh(
    path: &std::path::Path,
    settings: &AppSettings,
    save_gen: u64,
    min_valid_gen: &AtomicU64,
) -> std::io::Result<bool> {
    let _guard = SETTINGS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if save_gen < min_valid_gen.load(Ordering::Acquire) {
        return Ok(false);
    }
    write_settings_atomic_locked(path, settings)?;
    Ok(true)
}

fn write_settings_atomic_locked(
    path: &std::path::Path,
    settings: &AppSettings,
) -> std::io::Result<()> {
    let mut normalized = settings.clone();
    normalized.clamp_and_normalize();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    for attempt in 0..10 {
        if fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20 * (attempt + 1)));
    }
    fs::copy(&tmp, path)?;
    let _ = fs::remove_file(&tmp);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_invalid_values_and_preserves_extra_keys() {
        let dir = std::env::temp_dir();
        let path = dir.join("tunevia_settings_test.json");
        let raw = r#"{
            "volume": 999,
            "bass_boost": -50,
            "nvda_verbosity": "invalid",
            "equalizer_bands": [40.0, -50.0],
            "custom_legacy_key": "kept"
        }"#;
        fs::write(&path, raw).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded.volume, 100);
        assert_eq!(loaded.bass_boost, 0);
        assert_eq!(loaded.nvda_verbosity, NVDA_VERBOSITY_DEFAULT);
        assert_eq!(loaded.equalizer_bands.len(), EQUALIZER_BANDS);
        assert_eq!(loaded.equalizer_bands[0], EQUALIZER_MAX_GAIN);
        assert_eq!(loaded.equalizer_bands[1], EQUALIZER_MIN_GAIN);
        assert_eq!(loaded.extra.get("custom_legacy_key").and_then(|v| v.as_str()), Some("kept"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn migrates_legacy_stats_settings_compatibly() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("tunevia_legacy_stats_test_{}.json", std::process::id()));
        let raw = r#"{
            "tab_order": ["youtube", "stats", "audio_player", "settings", "help"],
            "visible_tabs": ["youtube", "stats", "audio_player"],
            "enabled_features": { "stats": true },
            "play_counts": { "dQw4w9WgXcQ": 7 },
            "total_listening_seconds": 3665,
            "video_listening_seconds": 420
        }"#;
        fs::write(&path, raw).unwrap();

        let loaded = load_settings_from(&path);
        assert!(!loaded.tab_order.iter().any(|t| t == "stats"));
        assert!(!loaded.visible_tabs.iter().any(|t| t == "stats"));
        assert!(!loaded.enabled_features.contains_key("stats"));
        assert!(loaded.extra.contains_key("play_counts"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn strips_removed_night_mode_and_ducking_keys() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("tunevia_removed_keys_test_{}.json", std::process::id()));
        let raw = r#"{
            "night_mode_enabled": true,
            "nvda_ducking_enabled": true,
            "custom_legacy_key": "kept"
        }"#;
        fs::write(&path, raw).unwrap();

        let loaded = load_settings_from(&path);
        assert!(!loaded.extra.contains_key("night_mode_enabled"));
        assert!(!loaded.extra.contains_key("nvda_ducking_enabled"));
        assert!(loaded.extra.contains_key("custom_legacy_key"));

        save_settings_to(&path, &loaded).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("night_mode_enabled"));
        assert!(!saved.contains("nvda_ducking_enabled"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn debounced_save_coalesces_rapid_updates_and_respects_sync_override() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("tunevia_debounce_test_{}.json", std::process::id()));
        let _ = fs::remove_file(&path);

        let debouncer = SettingsDebouncer::spawn(Duration::from_millis(80));
        let mut settings = AppSettings::default();
        for vol in (10..=80).step_by(5) {
            settings.volume = vol;
            debouncer.enqueue(path.clone(), &settings);
            std::thread::sleep(Duration::from_millis(4));
        }

        // Immediately after rapid enqueues, the write should still be pending (non-blocking).
        assert_eq!(debouncer.writes_completed.load(Ordering::Acquire), 0);

        // Wait for the single coalesced atomic write to complete.
        let wait_start = Instant::now();
        while debouncer.writes_completed.load(Ordering::Acquire) == 0
            && wait_start.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(debouncer.writes_completed.load(Ordering::Acquire), 1);
        let loaded = load_settings_from(&path);
        assert_eq!(loaded.volume, 80);

        // A synchronous save must supersede any pending debounced update.
        settings.volume = 25;
        debouncer.enqueue(path.clone(), &settings);
        debouncer.cancel_pending_and_supersede();
        settings.volume = 95;
        save_settings_to(&path, &settings).unwrap();

        std::thread::sleep(Duration::from_millis(140));
        assert_eq!(debouncer.writes_completed.load(Ordering::Acquire), 1);
        let loaded_after = load_settings_from(&path);
        assert_eq!(loaded_after.volume, 95);

        debouncer.shutdown();
        let _ = fs::remove_file(&path);
    }
}
