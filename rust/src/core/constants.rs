pub const APP_NAME: &str = "Tunevia";
pub const APP_AUTHOR: &str = "Technokers Lab";
pub const APP_VERSION: &str = "2.0.0";

pub const UPDATE_RELEASE_API_URL: &str =
    "https://api.github.com/repos/muhamadalfian20892/YoutubePlayer-aplication/releases/latest";
pub const UPDATE_RELEASES_PAGE_URL: &str =
    "https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases/latest";

pub const SETTINGS_FILE_NAME: &str = "youtube_player_settings.json";
pub const PLAYLISTS_FILE_NAME: &str = "playlists.json";

pub const DEFAULT_UI_LANGUAGE: &str = "en";
pub const AVAILABLE_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("id", "Bahasa Indonesia"),
];

pub const THEME_LIGHT: &str = "light";
pub const THEME_DARK: &str = "dark";
pub const DEFAULT_THEME: &str = THEME_LIGHT;

pub const NVDA_VERBOSITY_OFF: &str = "off";
pub const NVDA_VERBOSITY_QUIET: &str = "quiet";
pub const NVDA_VERBOSITY_DEFAULT: &str = "default";
pub const NVDA_VERBOSITY_VERBOSE: &str = "verbose";
pub const DEFAULT_NVDA_VERBOSITY: &str = NVDA_VERBOSITY_DEFAULT;

pub fn nvda_verbosity_level(name: &str) -> i32 {
    match name {
        NVDA_VERBOSITY_OFF => -1,
        NVDA_VERBOSITY_QUIET => 0,
        NVDA_VERBOSITY_DEFAULT => 1,
        NVDA_VERBOSITY_VERBOSE => 2,
        _ => 1,
    }
}

pub const DEFAULT_SEEK_INTERVAL_SECONDS: i32 = 10;
pub const MIN_SEEK_INTERVAL_SECONDS: i32 = 1;
pub const MAX_SEEK_INTERVAL_SECONDS: i32 = 3600;
pub const DEFAULT_VOLUME_PERCENT: i32 = 100;
pub const MIN_VOLUME_PERCENT: i32 = 0;
pub const MAX_VOLUME_PERCENT: i32 = 100;
pub const VOLUME_ADJUST_STEP_PERCENT: i32 = 5;
pub const MAX_PLAY_HISTORY_ITEMS: usize = 100;
pub const MAX_SAVED_POSITIONS: usize = 200;
pub const MAX_YT_SEARCH_HISTORY_ITEMS: usize = 50;
pub const MAX_BOOKMARKS_PER_VIDEO: usize = 50;
pub const MAX_TOTAL_BOOKMARKS: usize = 500;
pub const DEFAULT_COMMENT_FETCH_LIMIT: usize = 20;

pub const MIN_PLAYBACK_RATE: f32 = 0.25;
pub const MAX_PLAYBACK_RATE: f32 = 2.00;
pub const DEFAULT_PLAYBACK_RATE: f32 = 1.00;

pub const REPEAT_MODE_NONE: u8 = 0;
pub const REPEAT_MODE_ONE: u8 = 1;
pub const REPEAT_MODE_ALL: u8 = 2;

pub const DSP_SAMPLE_RATE: u32 = 48_000;
pub const BASS_BOOST_MIN: i32 = 0;
pub const BASS_BOOST_MAX: i32 = 100;
pub const DEFAULT_BASS_BOOST: i32 = 0;

pub const EQUALIZER_BANDS: usize = 10;
pub const EQUALIZER_FREQUENCIES: [u32; EQUALIZER_BANDS] =
    [60, 170, 310, 600, 1000, 3000, 6000, 12000, 14000, 16000];
pub const EQUALIZER_MIN_GAIN: f32 = -20.0;
pub const EQUALIZER_MAX_GAIN: f32 = 20.0;
pub const PREAMP_MIN_PERCENT: i32 = 0;
pub const PREAMP_MAX_PERCENT: i32 = 200;
pub const DEFAULT_PREAMP_PERCENT: i32 = 100;

pub const EQUALIZER_PRESETS: &[(&str, [f32; EQUALIZER_BANDS])] = &[
    ("Flat", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Rock", [5.0, 3.0, -2.0, -4.0, -1.0, 2.0, 4.0, 5.0, 6.0, 7.0]),
    ("Pop", [-1.0, 2.0, 4.0, 5.0, 3.0, -1.0, -2.0, -2.0, -1.0, 0.0]),
    ("Jazz", [4.0, 2.0, -2.0, -2.0, 0.0, 3.0, 2.0, 1.0, 3.0, 4.0]),
    ("Classical", [5.0, 4.0, 3.0, 2.0, -2.0, -3.0, -2.0, 2.0, 3.0, 4.0]),
    ("Vocal Boost", [-3.0, -2.0, -1.0, 2.0, 5.0, 5.0, 3.0, 1.0, 0.0, -2.0]),
    ("Bass Boost", [8.0, 6.0, 4.0, 2.0, 0.0, -2.0, -3.0, -4.0, -4.0, -5.0]),
    ("Treble Boost", [-5.0, -4.0, -3.0, -2.0, 0.0, 2.0, 4.0, 6.0, 7.0, 8.0]),
];

pub const SPATIAL_WIDTH_MIN: i32 = 100;
pub const SPATIAL_WIDTH_MAX: i32 = 250;
pub const DEFAULT_SPATIAL_WIDTH: i32 = 175;
pub const SPATIAL_ROOM_MIN: i32 = 0;
pub const SPATIAL_ROOM_MAX: i32 = 100;
pub const DEFAULT_SPATIAL_ROOM: i32 = 35;
pub const SPATIAL_DEPTH_MIN: i32 = 0;
pub const SPATIAL_DEPTH_MAX: i32 = 100;
pub const DEFAULT_SPATIAL_DEPTH: i32 = 45;
pub const DEFAULT_SPATIAL_PRESET: &str = "Concert Hall";

pub const SPATIAL_AUDIO_PRESETS: &[(&str, i32, i32, i32)] = &[
    ("Subtle Air", 125, 15, 15),
    ("Studio Wide", 145, 18, 25),
    ("Concert Hall", 175, 55, 45),
    ("3D Headphones", 190, 35, 65),
    ("Ultra Wide", 225, 45, 55),
];

pub const LOCAL_AUDIO_EXTENSIONS: &[&str] = &[
    "flac", "wav", "aiff", "aif", "wv", "ape", "alac", "m4a", "mp3", "ogg", "opus", "aac", "wma",
];
pub const LOSSLESS_AUDIO_EXTENSIONS: &[&str] = &["flac", "wav", "aiff", "aif", "wv", "ape", "alac"];

pub const DISCOVERY_CHARTS_URL: &str =
    "https://www.youtube.com/playlist?list=PL4fGSI1pDJn6t3TXLGiiJdD-sZbrG3tG0";
pub const DISCOVERY_NEW_RELEASES_URL: &str =
    "https://www.youtube.com/playlist?list=PL4fGSI1pDJn5kI81J1dP15Uuk7wReDkVl";

pub struct SoundEventDef {
    pub key: &'static str,
    pub description: &'static str,
    pub file: &'static str,
}

pub const SOUND_EVENTS: &[SoundEventDef] = &[
    SoundEventDef { key: "app_startup", description: "Application startup", file: "startup.mp3" },
    SoundEventDef { key: "load_complete", description: "Audio stream loaded successfully", file: "notification_complete_Load.mp3" },
    SoundEventDef { key: "list_navigate", description: "Navigating items in lists (search results, history)", file: "ui-click.mp3" },
    SoundEventDef { key: "radio_start", description: "Radio mode starts", file: "radio_enable.wav" },
    SoundEventDef { key: "bookmark_added", description: "Bookmark added to a track", file: "bookmark-add.mp3" },
    SoundEventDef { key: "download_item_complete", description: "A single download item finishes", file: "download-complete.mp3" },
    SoundEventDef { key: "error", description: "Error occurred", file: "error.wav" },
    SoundEventDef { key: "tab_navigation", description: "Switching between tabs", file: "tab_navigation.wav" },
    SoundEventDef { key: "popup_open", description: "Popup or dialog opens", file: "Hover Options.wav" },
    SoundEventDef { key: "popup_navigate", description: "Navigating within a popup", file: "hover_navigation.wav" },
    SoundEventDef { key: "click", description: "Any click action", file: "click.wav" },
    SoundEventDef { key: "confirm_prompt", description: "Confirmation (Yes/No) prompt", file: "Confirm.wav" },
];

pub const DEFAULT_TAB_ORDER: &[&str] = &[
    "youtube",
    "discovery",
    "radar",
    "audio_player",
    "history",
    "favorites",
    "lyrics",
    "stats",
    "settings",
    "help",
];

pub fn tab_display_name(key: &str) -> &'static str {
    match key {
        "youtube" => "YouTube",
        "discovery" => "Discovery",
        "radar" => "Radar",
        "audio_player" => "Audio Player",
        "history" => "History",
        "favorites" => "Favorites",
        "lyrics" => "Lyrics",
        "stats" => "Stats",
        "settings" => "Settings",
        "help" => "Help",
        _ => "Unknown",
    }
}

pub const HK_GLOBAL_PLAY_PAUSE: i32 = 1;
pub const HK_GLOBAL_REWIND: i32 = 2;
pub const HK_GLOBAL_FFWD: i32 = 3;
pub const HK_GLOBAL_VOL_UP: i32 = 4;
pub const HK_GLOBAL_VOL_DOWN: i32 = 5;
pub const HK_GLOBAL_SHOW_WINDOW: i32 = 6;
pub const HK_GLOBAL_PLAY_NEXT: i32 = 7;
pub const HK_GLOBAL_PLAY_PREV: i32 = 8;
