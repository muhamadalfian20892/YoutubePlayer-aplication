use super::constants::DEFAULT_TAB_ORDER;
use super::settings::AppSettings;

pub const FEATURE_YOUTUBE_SEARCH: &str = "youtube_search";
pub const FEATURE_AUDIO_PLAYER: &str = "audio_player";
pub const FEATURE_ACCOUNT: &str = "youtube_account";
pub const FEATURE_SHORTS: &str = "shorts";
pub const FEATURE_HISTORY: &str = "history";
pub const FEATURE_FAVORITES: &str = "favorites";
pub const FEATURE_PLAYLISTS: &str = "playlists";
pub const FEATURE_DISCOVER: &str = "discover";
pub const FEATURE_RADAR: &str = "radar";
pub const FEATURE_RADIO_MODE: &str = "radio_mode";
pub const FEATURE_SEARCH_SUGGESTIONS: &str = "search_suggestions";
pub const FEATURE_CHANNEL_BROWSER: &str = "channel_browser";
pub const FEATURE_LYRICS_SEARCH: &str = "lyrics_search";
pub const FEATURE_AUTO_LYRICS: &str = "auto_lyrics";
pub const FEATURE_SAVE_LYRICS: &str = "save_lyrics";
pub const FEATURE_DOWNLOADER: &str = "downloader";
pub const FEATURE_MP3_CONVERSION: &str = "mp3_conversion";
pub const FEATURE_CLIPBOARD_DETECTION: &str = "clipboard_detection";
pub const FEATURE_DOWNLOAD_NOTIFICATIONS: &str = "download_notifications";
pub const FEATURE_SOUND_EFFECTS: &str = "sound_effects";
pub const FEATURE_EQUALIZER: &str = "equalizer";
pub const FEATURE_SPATIAL_AUDIO: &str = "spatial_audio";
pub const FEATURE_AUDIO_NORMALIZATION: &str = "audio_normalization";
pub const FEATURE_MONO_AUDIO: &str = "mono_audio";
pub const FEATURE_BOOKMARKS: &str = "bookmarks";
pub const FEATURE_SPONSORBLOCK: &str = "sponsorblock";
pub const FEATURE_VIDEO_PLAYER: &str = "video_player";
pub const FEATURE_VIDEO_COMMENTS: &str = "video_comments";
pub const FEATURE_SYSTEM_TRAY: &str = "system_tray";
pub const FEATURE_GLOBAL_HOTKEYS: &str = "global_hotkeys";

pub struct FeatureDef {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub default_enabled: bool,
    pub dependencies: &'static [&'static str],
    pub tab_key: Option<&'static str>,
    pub is_core: bool,
}

pub const FEATURE_REGISTRY: &[FeatureDef] = &[
    FeatureDef { id: FEATURE_YOUTUBE_SEARCH, name: "YouTube Search", category: "core", description: "Search YouTube for tracks and videos.", default_enabled: true, dependencies: &[], tab_key: Some("youtube"), is_core: true },
    FeatureDef { id: FEATURE_AUDIO_PLAYER, name: "Audio Player", category: "core", description: "Main playback engine and controls.", default_enabled: true, dependencies: &[], tab_key: Some("audio_player"), is_core: true },
    FeatureDef { id: FEATURE_ACCOUNT, name: "YouTube Account", category: "core", description: "Sign in to see your recommendations, subscriptions, playlists, and history.", default_enabled: true, dependencies: &[], tab_key: Some("account"), is_core: false },
    FeatureDef { id: FEATURE_SHORTS, name: "Shorts", category: "core", description: "Scroll through an endless feed of YouTube Shorts.", default_enabled: true, dependencies: &[], tab_key: Some("shorts"), is_core: false },
    FeatureDef { id: FEATURE_HISTORY, name: "History", category: "core", description: "Track playback history and replay past songs.", default_enabled: true, dependencies: &[], tab_key: Some("history"), is_core: false },
    FeatureDef { id: FEATURE_FAVORITES, name: "Favorites", category: "core", description: "Save favorite tracks for quick access.", default_enabled: true, dependencies: &[], tab_key: Some("favorites"), is_core: false },
    FeatureDef { id: FEATURE_PLAYLISTS, name: "Playlists", category: "core", description: "Create and manage playlists, with M3U and PLS import/export.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_DISCOVER, name: "Discover", category: "discovery", description: "Browse trending releases and popular music.", default_enabled: true, dependencies: &[], tab_key: Some("discovery"), is_core: false },
    FeatureDef { id: FEATURE_RADAR, name: "Radar Recommendations", category: "discovery", description: "Discover tracks based on your listening habits.", default_enabled: true, dependencies: &[], tab_key: Some("radar"), is_core: false },
    FeatureDef { id: FEATURE_RADIO_MODE, name: "Radio Mode", category: "discovery", description: "Keep playing similar tracks when your current queue ends.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_SEARCH_SUGGESTIONS, name: "Live Search Suggestions", category: "discovery", description: "Show suggestions as you type in search.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_CHANNEL_BROWSER, name: "Channel and Artist Navigation", category: "discovery", description: "Browse channel uploads and open artist pages.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_LYRICS_SEARCH, name: "Lyrics Search", category: "lyrics", description: "Search for song lyrics manually.", default_enabled: true, dependencies: &[], tab_key: Some("lyrics"), is_core: false },
    FeatureDef { id: FEATURE_AUTO_LYRICS, name: "Automatic Lyrics", category: "lyrics", description: "Look up lyrics automatically when a track plays.", default_enabled: true, dependencies: &[FEATURE_LYRICS_SEARCH], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_SAVE_LYRICS, name: "Save Lyrics", category: "lyrics", description: "Save lyrics to text files.", default_enabled: true, dependencies: &[FEATURE_LYRICS_SEARCH], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_DOWNLOADER, name: "YouTube Downloader", category: "downloads", description: "Download videos, audio, or playlists for offline listening.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_MP3_CONVERSION, name: "Audio Format Conversion", category: "downloads", description: "Convert downloaded tracks to MP3, M4A, Opus, FLAC, or WAV.", default_enabled: true, dependencies: &[FEATURE_DOWNLOADER], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_CLIPBOARD_DETECTION, name: "Clipboard URL Detection", category: "downloads", description: "Detect copied YouTube URLs automatically.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_DOWNLOAD_NOTIFICATIONS, name: "Download Notifications", category: "downloads", description: "Announce download milestones via NVDA and earcons.", default_enabled: true, dependencies: &[FEATURE_DOWNLOADER], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_SOUND_EFFECTS, name: "UI Sound Effects", category: "audio", description: "Play audio feedback for navigation and events.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_EQUALIZER, name: "10-Band Equalizer", category: "audio", description: "Adjust 10 frequency bands and preamp.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_SPATIAL_AUDIO, name: "Spatial Audio DSP", category: "audio", description: "48 kHz 32-bit float stereo widener and room processor.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_AUDIO_NORMALIZATION, name: "Loudness Normalization", category: "audio", description: "Smooth peak-safe RMS loudness leveler.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_MONO_AUDIO, name: "Mono Audio", category: "audio", description: "Sum stereo channels for single-ear listening.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_BOOKMARKS, name: "Playback Bookmarks", category: "audio", description: "Save and jump to timestamps inside tracks.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_SPONSORBLOCK, name: "SponsorBlock Auto-Skip", category: "audio", description: "Skip sponsor segments automatically on YouTube tracks.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_VIDEO_PLAYER, name: "Video Player Window", category: "advanced", description: "Open a dedicated video playback window.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_VIDEO_COMMENTS, name: "Video Comments", category: "advanced", description: "Read YouTube comments in an accessible dialog.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_SYSTEM_TRAY, name: "System Tray", category: "advanced", description: "Minimize Tunevia to the Windows notification area.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
    FeatureDef { id: FEATURE_GLOBAL_HOTKEYS, name: "Global Hotkeys", category: "advanced", description: "Control playback from anywhere with Alt+Shift shortcuts.", default_enabled: true, dependencies: &[], tab_key: None, is_core: false },
];

pub fn find_feature(id: &str) -> Option<&'static FeatureDef> {
    FEATURE_REGISTRY.iter().find(|f| f.id == id)
}

pub fn sync_all_features(settings: &mut AppSettings) {
    for def in FEATURE_REGISTRY {
        if def.is_core {
            settings.enabled_features.insert(def.id.to_string(), true);
        } else {
            settings
                .enabled_features
                .entry(def.id.to_string())
                .or_insert(def.default_enabled);
        }
    }
}

pub fn is_feature_enabled(settings: &AppSettings, feature_id: &str) -> bool {
    let Some(def) = find_feature(feature_id) else {
        return false;
    };
    if def.is_core {
        return true;
    }
    if !settings.enabled_features.get(feature_id).copied().unwrap_or(def.default_enabled) {
        return false;
    }
    def.dependencies
        .iter()
        .all(|dep| is_feature_enabled(settings, dep))
}

pub const PRESET_MUSIC_PLAYER: &str = "music_player";
pub const PRESET_MUSIC_DISCOVERY: &str = "music_discovery";
pub const PRESET_POWER_USER: &str = "power_user";
pub const PRESET_RECOMMENDED: &str = "recommended";

fn sync_legacy_setting(settings: &mut AppSettings, feature_id: &str, enabled: bool) {
    match feature_id {
        FEATURE_SEARCH_SUGGESTIONS => settings.enable_search_suggestions = enabled,
        FEATURE_CLIPBOARD_DETECTION if !enabled => settings.monitor_clipboard_for_urls = false,
        FEATURE_AUTO_LYRICS => settings.auto_fetch_lyrics = enabled,
        FEATURE_AUDIO_NORMALIZATION if !enabled => settings.audio_normalization = false,
        FEATURE_SPONSORBLOCK => settings.enable_sponsorblock = enabled,
        FEATURE_MONO_AUDIO if !enabled => settings.mono_audio = false,
        FEATURE_EQUALIZER if !enabled => settings.equalizer_enabled = false,
        FEATURE_SPATIAL_AUDIO if !enabled => settings.spatial_audio_enabled = false,
        FEATURE_SOUND_EFFECTS => settings.sound_effects_enabled = enabled,
        FEATURE_SYSTEM_TRAY if !enabled => settings.minimize_to_tray = false,
        _ => {}
    }
}

pub fn set_feature_enabled(settings: &mut AppSettings, feature_id: &str, enabled: bool) {
    let Some(def) = find_feature(feature_id) else {
        return;
    };
    let effective = if def.is_core { true } else { enabled };
    settings
        .enabled_features
        .insert(feature_id.to_string(), effective);
    if effective {
        for dep in def.dependencies {
            if !settings.enabled_features.get(*dep).copied().unwrap_or(false) {
                set_feature_enabled(settings, dep, true);
            }
        }
    } else {
        for other in FEATURE_REGISTRY {
            if !other.is_core && other.dependencies.contains(&feature_id) {
                if settings
                    .enabled_features
                    .get(other.id)
                    .copied()
                    .unwrap_or(other.default_enabled)
                {
                    set_feature_enabled(settings, other.id, false);
                }
            }
        }
    }
    sync_legacy_setting(settings, feature_id, effective);
}

pub fn apply_preset(settings: &mut AppSettings, preset_id: &str) {
    let normalized = match preset_id {
        PRESET_MUSIC_PLAYER | PRESET_MUSIC_DISCOVERY | PRESET_POWER_USER | PRESET_RECOMMENDED => {
            preset_id
        }
        _ => PRESET_RECOMMENDED,
    };

    for def in FEATURE_REGISTRY {
        let enabled = match normalized {
            PRESET_POWER_USER => true,
            PRESET_MUSIC_PLAYER => matches!(
                def.id,
                FEATURE_YOUTUBE_SEARCH
                    | FEATURE_AUDIO_PLAYER
                    | FEATURE_ACCOUNT
                    | FEATURE_HISTORY
                    | FEATURE_FAVORITES
                    | FEATURE_PLAYLISTS
                    | FEATURE_SEARCH_SUGGESTIONS
                    | FEATURE_CHANNEL_BROWSER
                    | FEATURE_LYRICS_SEARCH
                    | FEATURE_SPATIAL_AUDIO
                    | FEATURE_AUDIO_NORMALIZATION
                    | FEATURE_MONO_AUDIO
                    | FEATURE_SOUND_EFFECTS
                    | FEATURE_SPONSORBLOCK
                    | FEATURE_GLOBAL_HOTKEYS
            ),
            PRESET_MUSIC_DISCOVERY => matches!(
                def.id,
                FEATURE_YOUTUBE_SEARCH
                    | FEATURE_AUDIO_PLAYER
                    | FEATURE_ACCOUNT
                    | FEATURE_SHORTS
                    | FEATURE_HISTORY
                    | FEATURE_FAVORITES
                    | FEATURE_PLAYLISTS
                    | FEATURE_DISCOVER
                    | FEATURE_RADAR
                    | FEATURE_RADIO_MODE
                    | FEATURE_SEARCH_SUGGESTIONS
                    | FEATURE_CHANNEL_BROWSER
                    | FEATURE_LYRICS_SEARCH
                    | FEATURE_AUTO_LYRICS
                    | FEATURE_SPATIAL_AUDIO
                    | FEATURE_AUDIO_NORMALIZATION
                    | FEATURE_MONO_AUDIO
                    | FEATURE_SOUND_EFFECTS
                    | FEATURE_SPONSORBLOCK
                    | FEATURE_GLOBAL_HOTKEYS
            ),
            _ => matches!(
                def.id,
                FEATURE_YOUTUBE_SEARCH
                    | FEATURE_AUDIO_PLAYER
                    | FEATURE_ACCOUNT
                    | FEATURE_SHORTS
                    | FEATURE_HISTORY
                    | FEATURE_FAVORITES
                    | FEATURE_PLAYLISTS
                    | FEATURE_RADIO_MODE
                    | FEATURE_SEARCH_SUGGESTIONS
                    | FEATURE_CHANNEL_BROWSER
                    | FEATURE_LYRICS_SEARCH
                    | FEATURE_AUTO_LYRICS
                    | FEATURE_SAVE_LYRICS
                    | FEATURE_CLIPBOARD_DETECTION
                    | FEATURE_EQUALIZER
                    | FEATURE_SPATIAL_AUDIO
                    | FEATURE_AUDIO_NORMALIZATION
                    | FEATURE_MONO_AUDIO
                    | FEATURE_SOUND_EFFECTS
                    | FEATURE_SPONSORBLOCK
                    | FEATURE_BOOKMARKS
                    | FEATURE_SYSTEM_TRAY
                    | FEATURE_GLOBAL_HOTKEYS
            ),
        };
        set_feature_enabled(settings, def.id, enabled);
    }
}

pub fn enabled_tab_keys(settings: &AppSettings) -> Vec<String> {
    let order = if settings.tab_order.is_empty() {
        DEFAULT_TAB_ORDER.iter().map(|s| s.to_string()).collect::<Vec<_>>()
    } else {
        settings.tab_order.clone()
    };

    order
        .into_iter()
        .filter(|tab| {
            if tab == "settings" || tab == "help" {
                return true;
            }
            if !settings.visible_tabs.is_empty() && !settings.visible_tabs.contains(tab) {
                return false;
            }
            match FEATURE_REGISTRY.iter().find(|f| f.tab_key == Some(tab.as_str())) {
                Some(def) => is_feature_enabled(settings, def.id),
                None => false,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disables_dependent_feature_and_hides_gated_tab() {
        let mut settings = AppSettings::default();
        set_feature_enabled(&mut settings, FEATURE_LYRICS_SEARCH, false);
        assert_eq!(settings.enabled_features.get(FEATURE_AUTO_LYRICS), Some(&false));
        assert_eq!(settings.enabled_features.get(FEATURE_SAVE_LYRICS), Some(&false));
        assert!(!is_feature_enabled(&settings, FEATURE_AUTO_LYRICS));
        assert!(!is_feature_enabled(&settings, FEATURE_SAVE_LYRICS));
        assert!(!enabled_tab_keys(&settings).contains(&"lyrics".to_string()));
        assert!(enabled_tab_keys(&settings).contains(&"youtube".to_string()));
    }

    #[test]
    fn cascade_disables_downloader_dependents_and_keeps_core_enabled() {
        let mut settings = AppSettings::default();
        set_feature_enabled(&mut settings, FEATURE_DOWNLOADER, false);
        assert_eq!(settings.enabled_features.get(FEATURE_MP3_CONVERSION), Some(&false));
        assert_eq!(settings.enabled_features.get(FEATURE_DOWNLOAD_NOTIFICATIONS), Some(&false));

        set_feature_enabled(&mut settings, FEATURE_MP3_CONVERSION, true);
        assert!(is_feature_enabled(&settings, FEATURE_DOWNLOADER));
        assert!(is_feature_enabled(&settings, FEATURE_MP3_CONVERSION));

        set_feature_enabled(&mut settings, FEATURE_YOUTUBE_SEARCH, false);
        assert!(is_feature_enabled(&settings, FEATURE_YOUTUBE_SEARCH));
    }

    #[test]
    fn apply_preset_configures_all_four_presets_and_fallback() {
        let mut settings = AppSettings::default();

        apply_preset(&mut settings, PRESET_MUSIC_PLAYER);
        assert!(is_feature_enabled(&settings, FEATURE_YOUTUBE_SEARCH));
        assert!(is_feature_enabled(&settings, FEATURE_LYRICS_SEARCH));
        assert!(!is_feature_enabled(&settings, FEATURE_DISCOVER));
        assert!(!is_feature_enabled(&settings, FEATURE_RADAR));
        assert!(!is_feature_enabled(&settings, FEATURE_DOWNLOADER));
        assert!(!is_feature_enabled(&settings, FEATURE_EQUALIZER));
        assert!(!is_feature_enabled(&settings, FEATURE_VIDEO_PLAYER));

        apply_preset(&mut settings, PRESET_MUSIC_DISCOVERY);
        assert!(is_feature_enabled(&settings, FEATURE_DISCOVER));
        assert!(is_feature_enabled(&settings, FEATURE_RADAR));
        assert!(is_feature_enabled(&settings, FEATURE_RADIO_MODE));
        assert!(is_feature_enabled(&settings, FEATURE_AUTO_LYRICS));
        assert!(!is_feature_enabled(&settings, FEATURE_DOWNLOADER));

        apply_preset(&mut settings, PRESET_POWER_USER);
        for def in FEATURE_REGISTRY {
            assert!(
                is_feature_enabled(&settings, def.id),
                "power_user should enable {}",
                def.id
            );
        }

        apply_preset(&mut settings, "unknown_preset_falls_back_to_recommended");
        assert!(is_feature_enabled(&settings, FEATURE_EQUALIZER));
        assert!(is_feature_enabled(&settings, FEATURE_SYSTEM_TRAY));
        assert!(!is_feature_enabled(&settings, FEATURE_DISCOVER));
        assert!(!is_feature_enabled(&settings, FEATURE_DOWNLOADER));
        assert!(!enabled_tab_keys(&settings).contains(&"stats".to_string()));
    }
}
