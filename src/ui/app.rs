use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use rand::Rng;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateSolidBrush, DeleteObject, FillRect, InvalidateRect, ScreenToClient,
    SetBkColor, SetTextColor, UpdateWindow, HBRUSH, HDC, HFONT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_STANDARD_CLASSES, ICC_TAB_CLASSES, NMHDR, TBM_SETPOS, TCIF_TEXT,
    TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW, TCM_SETCURSEL, TCN_SELCHANGE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, GetKeyState, RegisterHotKey, SetFocus, UnregisterHotKey,
    HOT_KEY_MODIFIERS, IsWindowEnabled, MOD_ALT, MOD_NOREPEAT, MOD_SHIFT, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_ESCAPE, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_UP, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateAcceleratorTableW, CreateMenu, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyAcceleratorTable, DestroyMenu, DestroyWindow, DispatchMessageW,
    DrawMenuBar, GetClassNameW, GetClientRect, GetCursorPos, GetDlgCtrlID, GetMenu, GetMessageW,
    GetParent, GetSystemMetrics, GetWindowLongW, GetWindowRect, IsChild, IsDialogMessageW, IsIconic,
    IsWindow, IsWindowVisible, KillTimer, LoadCursorW, LoadIconW, MoveWindow, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetMenu, SetTimer,
    SetWindowLongW, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateAcceleratorW,
    TranslateMessage, ACCEL,
    BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL,
    CB_GETDROPPEDSTATE, CB_RESETCONTENT, CB_SETCURSEL, CBS_DROPDOWNLIST, CS_HREDRAW, CS_VREDRAW,
    DLGC_WANTMESSAGE, ES_AUTOHSCROLL, ES_MULTILINE, ES_READONLY, FCONTROL, FSHIFT, FVIRTKEY,
    GWL_EXSTYLE, HACCEL, HMENU, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION,
    LBN_DBLCLK, LBN_SELCHANGE, LBN_SETFOCUS, LBS_NOTIFY, LB_GETITEMRECT, LB_ITEMFROMPOINT, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CHAR, WM_CLOSE,
    WM_COMMAND, WM_CONTEXTMENU, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_ERASEBKGND, WM_GETDLGCODE, WM_HOTKEY, WM_HSCROLL,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_NOTIFY, WM_NULL, WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSCOMMAND,
    WM_TIMER, WM_VSCROLL, WNDCLASSW, WS_BORDER, WS_CHILD, WS_CLIPCHILDREN, WS_DISABLED,
    WS_EX_CONTROLPARENT, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use super::dialogs::{
    notify_downloader_dialog, show_bookmarks_manager_dialog, show_command_palette,
    show_comments_dialog, show_downloader_dialog, show_equalizer_dialog, show_input_dialog,
    show_list_picker, show_onboarding_dialog, show_queue_manager_dialog,
    show_search_history_dialog, show_sound_settings_dialog, show_spatial_dialog,
    show_tab_management_dialog, show_text_viewer, show_update_prompt, SearchHistoryAction,
};
use super::state::{extract_download_milestone, AppState, DownloadState, SharedState, UiEvent};
use super::win32_helpers::{
    add_or_update_tray, ask_yes_no, browse_folder_dialog, checkbox_get, checkbox_set,
    combobox_add, combobox_clear, combobox_get_sel, combobox_set_sel, create_control,
    create_ui_font, get_text, listbox_add, listbox_clear, listbox_get_sel, listbox_set_sel,
    open_file_dialog, open_url_in_browser, remove_tray, save_file_dialog,
    set_text, show_error, show_info, subclass_readonly_multiline_edit, trackbar_get_pos,
    trackbar_set_pos, trackbar_setup, wide, TBM_GETPOS, WM_APP_EVENT, WM_TRAY_ICON,
};
use crate::audio::sound_fx;
use crate::audio::vlc::{PlayerState, VlcEngine};
use crate::core::constants::*;
use crate::core::features;
use crate::core::i18n::{self, t, tf};
use crate::core::nvda;
use crate::core::paths;
use crate::core::settings::{
    load_settings, save_settings, save_settings_debounced, BookmarkItem, TrackItem,
};
use crate::core::updater::{self, UpdateStatus};
use crate::core::utils::{
    copy_text_to_clipboard, format_duration, format_time_ms, get_youtube_video_id, is_youtube_url,
    parse_playlist_file, read_clipboard_text, sanitize_filename, save_playlist_file,
    ParsedPlaylistEntry,
};
use crate::network::ytdlp::{AudioKind, AudioTrackOption};
use crate::network::{innertube, lyrics, sponsorblock, stream_proxy, ytdlp};

mod account_tab;
mod shorts_panel;
use account_tab::AccountTab;
use shorts_panel::ShortsPanel;

const TIMER_TICK_ID: usize = 1;
const TIMER_CLIPBOARD_ID: usize = 2;
const TIMER_SUGGESTIONS_ID: usize = 3;
const TIMER_ACCOUNT_ID: usize = 4;
const TIMER_SHORTS_ID: usize = 5;
const TIMER_SHORTS_START_ID: usize = 6;
const TIMER_ACCOUNT_PRELOAD_ID: usize = 7;
const EN_CHANGE_CODE: u32 = 0x0300;
const SC_MINIMIZE_CMD: usize = 0xF020;

// Menu & Accelerator Command IDs
const CMD_COMMAND_PALETTE: usize = 1002;
const CMD_OPEN_DOWNLOADER: usize = 1003;
const CMD_EXIT: usize = 1004;
const CMD_PLAY_PAUSE: usize = 1010;
const CMD_STOP: usize = 1011;
const CMD_REWIND: usize = 1012;
const CMD_FFWD: usize = 1013;
const CMD_VOL_UP: usize = 1014;
const CMD_VOL_DOWN: usize = 1015;
const CMD_NEXT_TRACK: usize = 1016;
const CMD_PREV_TRACK: usize = 1017;
const CMD_TOGGLE_REPEAT: usize = 1018;
const CMD_TOGGLE_SHUFFLE: usize = 1019;
const CMD_TOGGLE_MONO: usize = 1020;
const CMD_TOGGLE_SPATIAL: usize = 1021;
const CMD_OPEN_SPATIAL: usize = 1022;
const CMD_OPEN_EQ: usize = 1023;
const CMD_TOGGLE_LOSSLESS: usize = 1024;
const CMD_CYCLE_BASS: usize = 1025;
const CMD_TOGGLE_VOCAL: usize = 1026;
const CMD_TOGGLE_AB_LOOP: usize = 1028;
const CMD_SLEEP_TIMER: usize = 1029;
const CMD_OPEN_QUEUE: usize = 1030;
const CMD_ADD_BOOKMARK: usize = 1032;
const CMD_OPEN_BOOKMARKS: usize = 1033;
const CMD_OPEN_CHAPTERS: usize = 1034;
const CMD_NEXT_CHAPTER: usize = 1035;
const CMD_PREV_CHAPTER: usize = 1036;
const CMD_SPEAK_TIME: usize = 1037;
const CMD_SPEAK_INFO: usize = 1038;
const CMD_VIDEO_WINDOW: usize = 1039;
const CMD_CHECK_UPDATES: usize = 1040;
const CMD_UPDATE_YTDLP: usize = 1041;
const CMD_SHOW_SHORTCUTS: usize = 1042;
const CMD_SHOW_ABOUT: usize = 1043;
const CMD_SHOW_README: usize = 1044;
const CMD_SHOW_CHANGELOG: usize = 1045;
const CMD_CHANGE_AUDIO_TRACK: usize = 1046;
const CMD_SEARCH_HISTORY: usize = 1047;
const CMD_YT_LIKE: usize = 1048;
const CMD_YT_DISLIKE: usize = 1049;
const CMD_YT_WATCH_LATER: usize = 1050;
const CMD_YT_SAVE_TO: usize = 1051;
const CMD_YT_SUBSCRIBE: usize = 1052;
const CMD_YT_OPEN: usize = 1053;
const CMD_SHORTS_OPEN: usize = 1054;
const CMD_TAB_BASE: usize = 1100; // 1100..1109 for Ctrl+1..Ctrl+9 and Ctrl+0
const MAX_TAB_SHORTCUTS: usize = 10;

// Context menu items for the signed-in account
const MENU_YT_LIKE: usize = 20;
const MENU_YT_DISLIKE: usize = 21;
const MENU_YT_UNRATE: usize = 22;
const MENU_YT_WATCH_LATER: usize = 23;
const MENU_YT_SAVE_TO: usize = 24;
const MENU_YT_SUBSCRIBE: usize = 25;
const MENU_YT_UNSUBSCRIBE: usize = 26;
const MENU_YT_REMOVE: usize = 27;

const SEEK_INTERVAL_OPTIONS: &[(&str, i32)] = &[
    ("3 Seconds", 3),
    ("5 Seconds", 5),
    ("10 Seconds", 10),
    ("15 Seconds", 15),
    ("30 Seconds", 30),
    ("1 Minute", 60),
    ("5 Minutes", 300),
    ("10 Minutes", 600),
    ("15 Minutes", 900),
    ("30 Minutes", 1800),
    ("1 Hour", 3600),
];

const PLAYBACK_RATE_OPTIONS: &[(&str, f32)] = &[
    ("0.5x", 0.5),
    ("0.75x", 0.75),
    ("1.0x", 1.0),
    ("1.25x", 1.25),
    ("1.5x", 1.5),
    ("1.75x", 1.75),
    ("2.0x", 2.0),
];

const COMMENT_LIMIT_OPTIONS: &[usize] = &[20, 50, 100, 200];

const PREFERRED_AUDIO_LANG_OPTIONS: &[(&str, &str)] = &[
    ("", "Original Audio"),
    ("en", "English (en)"),
    ("id", "Indonesian (id)"),
    ("ja", "Japanese (ja)"),
    ("es", "Spanish (es)"),
    ("ko", "Korean (ko)"),
    ("fr", "French (fr)"),
    ("de", "German (de)"),
    ("pt", "Portuguese (pt)"),
    ("zh", "Chinese (zh)"),
    ("ar", "Arabic (ar)"),
    ("hi", "Hindi (hi)"),
    ("ru", "Russian (ru)"),
];

/// The name of a track, and whether it is the original audio or a dub.
fn audio_track_label(track: &AudioTrackOption) -> String {
    let name = track.display_name.trim();
    let name = [" - original", " original", " - dubbed-auto", " - dubbed"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name);
    match track.kind {
        AudioKind::Original if name != "Original" => tf("{} (original)", &[&name]),
        AudioKind::Dubbed => tf("{} (dubbed)", &[&name]),
        AudioKind::AutoDubbed => tf("{} (automatic dub)", &[&name]),
        _ => t(name),
    }
}

/// Finds a track again after YouTube sent a new list, where its ID can be different.
fn find_same_track<'a>(tracks: &'a [AudioTrackOption], wanted: &AudioTrackOption) -> Option<&'a AudioTrackOption> {
    tracks
        .iter()
        .find(|track| track.id == wanted.id)
        .or_else(|| tracks.iter().find(|track| track.lang_code == wanted.lang_code && track.kind == wanted.kind))
}

// Control IDs
const IDC_TAB: isize = 2000;
const IDC_YT_QUERY: isize = 2010;
const IDC_YT_MODE: isize = 2011;
const IDC_YT_SEARCH_BTN: isize = 2012;
const IDC_YT_RESULTS: isize = 2013;
const IDC_YT_MORE_BTN: isize = 2021;
const IDC_YT_RELATED: isize = 2022;
const IDC_YT_DOWNLOADER_BTN: isize = 2024;
const IDC_YT_HISTORY_BTN: isize = 2025;
const IDC_YT_SUGGEST_BTN: isize = 2026;
const IDC_YT_EXIT_BTN: isize = 2027;

const IDC_DISC_CHARTS_BTN: isize = 2030;
const IDC_DISC_NEW_BTN: isize = 2031;
const IDC_DISC_LIST: isize = 2032;
const IDC_DISC_PLAY_BTN: isize = 2033;
const IDC_DISC_QUEUE_BTN: isize = 2034;

const IDC_RADAR_REFRESH_BTN: isize = 2040;
const IDC_RADAR_LIST: isize = 2041;
const IDC_RADAR_PLAY_BTN: isize = 2042;
const IDC_RADAR_QUEUE_BTN: isize = 2043;

const IDC_PL_SEEK: isize = 2050;
const IDC_PL_PLAY_PAUSE: isize = 2051;
const IDC_PL_STOP: isize = 2052;
const IDC_PL_REWIND: isize = 2053;
const IDC_PL_FFWD: isize = 2054;
const IDC_PL_PREV: isize = 2055;
const IDC_PL_NEXT: isize = 2056;
const IDC_PL_VOL: isize = 2057;
const IDC_PL_RATE: isize = 2058;
const IDC_PL_DEVICE: isize = 2059;
const IDC_PL_EQ: isize = 2060;
const IDC_PL_SPATIAL: isize = 2061;
const IDC_PL_QUEUE: isize = 2062;
const IDC_PL_BOOKMARKS: isize = 2063;
const IDC_PL_CHAPTERS: isize = 2064;
const IDC_PL_VIDEO: isize = 2066;
const IDC_PL_AUDIO_TRACK: isize = 2067;
const IDC_PL_CHANGE_TRACK: isize = 2068;
const IDC_PL_FAVORITE: isize = 2069;
const IDC_PL_SHARE: isize = 2074;
const IDC_PL_AUTOPLAY: isize = 2075;

const IDC_HIST_LIST: isize = 2070;
const IDC_HIST_PLAY: isize = 2071;
const IDC_HIST_COPY: isize = 2072;
const IDC_HIST_CLEAR: isize = 2073;
const IDC_HIST_FILTER: isize = 2076;
const IDC_HIST_REMOVE: isize = 2077;
const IDC_HIST_EXPORT: isize = 2078;

const IDC_FAV_LIST: isize = 2080;
const IDC_FAV_PLAY: isize = 2081;
const IDC_FAV_REMOVE: isize = 2082;
const IDC_FAV_NEW_PL: isize = 2083;
const IDC_FAV_IMPORT_M3U: isize = 2084;
const IDC_FAV_EXPORT_M3U: isize = 2085;
const IDC_FAV_PL_COMBO: isize = 2086;
const IDC_FAV_PLAY_ALL: isize = 2087;
const IDC_FAV_RENAME_PL: isize = 2088;
const IDC_FAV_DELETE_PL: isize = 2089;
const IDC_FAV_MOVE_UP: isize = 2098;
const IDC_FAV_MOVE_DOWN: isize = 2099;

const IDC_LYR_TITLE: isize = 2090;
const IDC_LYR_ARTIST: isize = 2091;
const IDC_LYR_SEARCH: isize = 2092;
const IDC_LYR_TEXT: isize = 2093;
const IDC_LYR_COPY: isize = 2094;
const IDC_LYR_SAVE: isize = 2095;
const IDC_LYR_NO_ARTIST: isize = 2096;
const IDC_LYR_AUTO_FETCH: isize = 2097;

const IDC_SET_SIDEBAR: isize = 2109;
const IDC_SET_LANG: isize = 2110;
const IDC_SET_THEME: isize = 2111;
const IDC_SET_VERBOSITY: isize = 2112;
const IDC_SET_DL_FMT: isize = 2113;
const IDC_SET_SPONSORBLOCK: isize = 2115;
const IDC_SET_SFX: isize = 2116;
const IDC_SET_AUTO_LYRICS: isize = 2117;
const IDC_SET_REMEMBER_POS: isize = 2118;
const IDC_SET_TRAY: isize = 2119;
const IDC_SET_TOP: isize = 2120;
const IDC_SET_CLIPBOARD: isize = 2121;
const IDC_SET_SAVE: isize = 2122;
const IDC_SET_SEARCH_MODE: isize = 2123;
const IDC_SET_PREF_AUDIO_LANG: isize = 2124;
const IDC_SET_COMMENT_LIMIT: isize = 2125;
const IDC_SET_AUTO_UPDATES: isize = 2126;
const IDC_SET_SEARCH_SUGGEST: isize = 2127;
const IDC_SET_SEEK_INTERVAL: isize = 2128;
const IDC_SET_VOLUME: isize = 2129;
const IDC_SET_PLAYBACK_RATE: isize = 2140;
const IDC_SET_AUTOPLAY: isize = 2141;
const IDC_SET_HIGH_BITRATE: isize = 2142;
const IDC_SET_SPATIAL: isize = 2143;
const IDC_SET_EQ: isize = 2144;
const IDC_SET_LOSSLESS: isize = 2145;
const IDC_SET_MONO: isize = 2146;
const IDC_SET_NORMALIZE: isize = 2147;
const IDC_SET_VOCAL: isize = 2148;
const IDC_SET_BASS: isize = 2150;
const IDC_SET_OPEN_EQ: isize = 2151;
const IDC_SET_OPEN_SPATIAL: isize = 2152;
const IDC_SET_PLAYER_SHORTCUTS: isize = 2153;
const IDC_SET_SFX_VOL: isize = 2154;
const IDC_SET_SFX_TEST: isize = 2155;
const IDC_SET_DL_DIR: isize = 2156;
const IDC_SET_DL_DIR_BROWSE: isize = 2157;
const IDC_SET_COOKIES_PATH: isize = 2158;
const IDC_SET_COOKIES_BROWSE: isize = 2159;
const IDC_SET_COOKIES_CLEAR: isize = 2160;
const IDC_SET_OPEN_DOWNLOADER: isize = 2161;
const IDC_SET_UPDATE_YTDLP: isize = 2162;
const IDC_SET_SFX_EVENTS: isize = 2163;
const IDC_SET_PRESET_REC: isize = 2164;
const IDC_SET_PRESET_MUSIC: isize = 2165;
const IDC_SET_PRESET_DISC: isize = 2166;
const IDC_SET_PRESET_POWER: isize = 2167;
const IDC_SET_MANAGE_TABS: isize = 2168;

const IDC_ACC_SECTION: isize = 2170;
const IDC_ACC_REFRESH: isize = 2171;
const IDC_ACC_BACK: isize = 2172;
const IDC_ACC_SIGN_IN: isize = 2173;
const IDC_ACC_COOKIES: isize = 2174;
const IDC_ACC_LIST: isize = 2175;
const IDC_ACC_PLAY_ALL: isize = 2176;
const IDC_ACC_MORE: isize = 2177;
const IDC_ACC_SYNC: isize = 2178;

const IDC_SH_LIST: isize = 2180;
const IDC_SH_AUTO: isize = 2181;
const IDC_SH_LIKE: isize = 2182;
const IDC_SH_COMMENTS: isize = 2183;
const IDC_SH_REFRESH: isize = 2184;

const IDC_SET_FEAT_BASE: isize = 2200; // 2200..2239

const IDC_HELP_SHORTCUTS: isize = 2130;
const IDC_HELP_README: isize = 2131;
const IDC_HELP_UPDATES: isize = 2132;
const IDC_HELP_CHANGELOG: isize = 2133;
const IDC_HELP_ABOUT: isize = 2134;
const IDC_HELP_TEXT: isize = 2135;
const IDC_HELP_COPY: isize = 2136;

struct MainUi {
    hwnd: HWND,
    font: HFONT,
    state: SharedState,
    tx: mpsc::Sender<UiEvent>,
    rx: mpsc::Receiver<UiEvent>,
    tab_ctrl: HWND,
    tab_keys: Vec<String>,
    tab_panels: Vec<HWND>,
    status_bar: HWND,
    video_hwnd: Cell<Option<HWND>>,
    is_dark: Cell<bool>,
    player_shortcuts_enabled: Cell<bool>,
    dark_bg: HBRUSH,
    light_bg: HBRUSH,

    // YouTube tab
    yt_query: HWND,
    yt_mode: HWND,
    yt_results: HWND,
    yt_related: HWND,
    yt_status: HWND,
    yt_suggest_btn: HWND,

    // Discovery tab
    disc_list: HWND,
    disc_status: HWND,
    discovery_loaded: Cell<bool>,

    // Radar tab
    radar_list: HWND,
    radar_status: HWND,
    radar_loaded: Cell<bool>,

    // Audio Player tab
    pl_title: HWND,
    pl_time: HWND,
    pl_seek: HWND,
    pl_play_pause: HWND,
    pl_favorite: HWND,
    pl_autoplay: HWND,
    pl_vol: HWND,
    pl_rate: HWND,
    pl_device: HWND,
    pl_audio_track: HWND,
    /// Tracks the user chose, by the address of the video. They last until Tunevia closes.
    audio_track_choices: RefCell<HashMap<String, AudioTrackOption>>,
    pl_flags: HWND,

    // History tab
    hist_filter: HWND,
    hist_list: HWND,
    hist_filtered_indices: RefCell<Vec<usize>>,

    // Favorites & Playlists tab
    fav_pl_combo: HWND,
    fav_list: HWND,

    // My YouTube tab
    acc: AccountTab,

    // Shorts on the My YouTube tab
    shorts: ShortsPanel,

    // Runtime guards & trackers (UI thread only)
    /// The control that had the focus when the window became inactive.
    last_focus: Cell<HWND>,
    clipboard_prompt_open: Cell<bool>,
    url_refresh_in_flight: Cell<bool>,
    stream_request_id: Cell<u64>,
    url_check_tick: Cell<u32>,
    /// A resolved track that was picked before the audio engine finished starting.
    waiting_for_engine: RefCell<Option<UiEvent>>,
    /// Tracks to go back to, oldest first. Starts with the saved history.
    previous_tracks: RefCell<Vec<TrackItem>>,
    update_last_milestone: Cell<u8>,
    last_window_title: RefCell<String>,

    // Lyrics tab
    lyr_title: HWND,
    lyr_artist: HWND,
    lyr_no_artist: HWND,
    lyr_auto_fetch: HWND,
    lyr_text: HWND,

    // Settings tab (category sidebar + 7 pages)
    set_sidebar: HWND,
    set_pages: Vec<HWND>,
    set_page_first_ctrl: Vec<HWND>,
    set_active_page: Cell<usize>,
    set_lang: HWND,
    set_theme: HWND,
    set_search_mode: HWND,
    set_pref_audio_lang: HWND,
    set_comment_limit: HWND,
    set_top: HWND,
    set_tray: HWND,
    set_clipboard: HWND,
    set_auto_updates: HWND,
    set_search_suggestions: HWND,
    set_seek_interval: HWND,
    set_volume: HWND,
    set_volume_lbl: HWND,
    set_playback_rate: HWND,
    set_autoplay: HWND,
    set_auto_lyrics: HWND,
    set_remember_pos: HWND,
    set_sponsorblock: HWND,
    set_high_bitrate: HWND,
    set_spatial: HWND,
    set_eq: HWND,
    set_lossless: HWND,
    set_mono: HWND,
    set_normalize: HWND,
    set_vocal: HWND,
    set_bass: HWND,
    set_bass_lbl: HWND,
    set_verbosity: HWND,
    set_player_shortcuts: HWND,
    set_sfx: HWND,
    set_sfx_vol: HWND,
    set_sfx_vol_lbl: HWND,
    set_feat_checks: Vec<(&'static str, HWND)>,
    set_dl_dir: HWND,
    set_dl_fmt: HWND,
    set_cookies_path: HWND,

    // Help tab
    help_text: HWND,
}

thread_local! {
    static APP: RefCell<Option<Rc<MainUi>>> = const { RefCell::new(None) };
}

fn current_ui() -> Option<Rc<MainUi>> {
    APP.with(|c| c.borrow().clone())
}

pub fn run_app() -> Result<(), String> {
    let settings = load_settings();
    i18n::set_language(&settings.language);
    nvda::init(&settings.nvda_verbosity);
    sound_fx::init_async();

    let state = Arc::new(Mutex::new(AppState::new(settings.clone())));

    unsafe {
        let icc = windows::Win32::UI::Controls::INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<windows::Win32::UI::Controls::INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_TAB_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    let hinst = unsafe { GetModuleHandleW(None).map_err(|e| e.to_string())? };
    let class_name = wide("TuneviaMainWindow");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(main_wnd_proc),
        hInstance: hinst.into(),
        hIcon: unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() },
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        hbrBackground: HBRUSH(6 as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }
    ensure_tab_panel_class();
    ensure_video_window_class();

    let title = format!("{} v{}", APP_NAME, APP_VERSION);
    let title_w = wide(&title);
    let (w, h) = (settings.window_size[0].max(780), settings.window_size[1].max(560));
    let (x, y) = clamp_window_position(settings.window_position);
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            x,
            y,
            w,
            h,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| e.to_string())?
    };

    let font = create_ui_font();
    let (tx, rx) = mpsc::channel::<UiEvent>();

    build_menus(hwnd);
    let ui = build_ui(hwnd, font, state.clone(), tx.clone(), rx);
    let dark_theme = ui.state.lock().unwrap().settings.theme == THEME_DARK;
    let always_on_top = ui.state.lock().unwrap().settings.always_on_top;
    let minimize_to_tray = ui.state.lock().unwrap().settings.minimize_to_tray;
    let auto_check_updates = ui.state.lock().unwrap().settings.auto_check_updates;
    let global_hk = features::is_feature_enabled(&ui.state.lock().unwrap().settings, features::FEATURE_GLOBAL_HOTKEYS);

    APP.with(|cell| {
        *cell.borrow_mut() = Some(Rc::new(ui));
    });

    if always_on_top {
        unsafe {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        }
    }
    if minimize_to_tray {
        add_or_update_tray(hwnd, "Tunevia - Ready", true);
        if let Ok(mut st) = state.lock() {
            st.tray_active = true;
        }
    }
    if global_hk {
        register_global_hotkeys(hwnd);
    }
    if dark_theme {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(hwnd, None, true);
        }
    }

    // Start VLC engine off the UI thread so window appears instantaneously.
    let dsp_for_vlc = state.lock().unwrap().dsp.clone();
    let tx_vlc = tx.clone();
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let res = VlcEngine::init(dsp_for_vlc);
        let _ = tx_vlc.send(UiEvent::VlcReady(res));
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_EVENT, WPARAM(0), LPARAM(0));
        }
    });

    // Silent update check if enabled.
    if auto_check_updates {
        let tx_upd = tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            let res = updater::check_for_update();
            let _ = tx_upd.send(UiEvent::UpdateChecked { result: res, silent: true });
            unsafe {
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_EVENT, WPARAM(0), LPARAM(0));
            }
        });
    }

    // Startup sound & announcement.
    {
        let st = state.lock().unwrap();
        sound_fx::play(&st.settings, "app_startup");
    }
    nvda::speak(&format!("{} {}", APP_NAME, t("ready")));

    unsafe {
        SetTimer(hwnd, TIMER_TICK_ID, 500, None);
        SetTimer(hwnd, TIMER_CLIPBOARD_ID, 2000, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    // Remove leftover 1.7.5 PyInstaller _internal/ directory off the UI thread after upgrade.
    std::thread::spawn(|| {
        let _ = paths::cleanup_legacy_pyinstaller_internal();
    });

    // Get a working YouTube session ready, so the first track does not have to wait for it.
    {
        let (last_played, prefer_hi, preferred_lang) = {
            let st = state.lock().unwrap();
            (
                st.settings.play_history.last().map(|track| track.url.clone()),
                st.settings.prefer_high_bitrate_audio,
                st.settings.preferred_audio_language.clone(),
            )
        };
        std::thread::spawn(move || {
            innertube::prewarm_session();
            if let Some(url) = last_played {
                ytdlp::prebuffer_async_with_lang(url, None, prefer_hi, preferred_lang);
            }
        });
    }
    if let Some(ui_rc) = current_ui() {
        ui_rc.on_resize();
        if let Some(&first_panel) = ui_rc.tab_panels.first() {
            unsafe {
                let _ = SetWindowPos(first_panel, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                let _ = InvalidateRect(first_panel, None, true);
                let _ = UpdateWindow(first_panel);
            }
        }
        if !ui_rc.yt_query.0.is_null() {
            unsafe {
                let _ = SetFocus(ui_rc.yt_query);
            }
        }

        // First-launch onboarding wizard
        let needs_onboarding = !state.lock().unwrap().settings.first_launch_completed;
        if needs_onboarding {
            show_onboarding_dialog(hwnd, font, state.clone());
            ui_rc.sync_settings_to_ui();
        }

        // Post-update What's New check
        let upgraded_from = {
            let mut st = state.lock().unwrap();
            let prev = st.settings.last_run_version.clone();
            if prev != APP_VERSION {
                st.settings.last_run_version = APP_VERSION.to_string();
                save_settings(&st.settings);
                if !prev.is_empty()
                    && prev != "0.0.0"
                    && updater::is_newer_version(APP_VERSION, &prev)
                {
                    Some(prev)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(prev_ver) = upgraded_from {
            let msg = tf("Tunevia has been updated from v{} to v{}.\n\nWould you like to view What's New / Changelog?", &[&prev_ver, &APP_VERSION]);
            nvda::speak(&tf("Tunevia updated to version {}", &[&APP_VERSION]));
            if ask_yes_no(hwnd, &t("What's New"), &msg) {
                ui_rc.handle_command(CMD_SHOW_CHANGELOG);
            }
        }
        if !ui_rc.yt_query.0.is_null() {
            unsafe {
                let _ = SetFocus(ui_rc.yt_query);
            }
        }
    }

    let accel = create_accelerators();
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !accel.0.is_null() && TranslateAcceleratorW(hwnd, accel, &msg) != 0 {
                continue;
            }
            if msg.message == WM_KEYDOWN {
                if let Some(ui_rc) = current_ui() {
                    if ui_rc.handle_player_keydown(msg.wParam.0) {
                        continue;
                    }
                }
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !accel.0.is_null() {
            let _ = DestroyAcceleratorTable(accel);
        }
    }
    Ok(())
}

fn create_accelerators() -> HACCEL {
    let entries = [
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'K' as u16, cmd: CMD_COMMAND_PALETTE as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'D' as u16, cmd: CMD_OPEN_DOWNLOADER as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'P' as u16, cmd: CMD_PLAY_PAUSE as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'E' as u16, cmd: CMD_OPEN_EQ as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'M' as u16, cmd: CMD_TOGGLE_MONO as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'B' as u16, cmd: CMD_ADD_BOOKMARK as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'H' as u16, cmd: CMD_OPEN_CHAPTERS as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'R' as u16, cmd: CMD_TOGGLE_REPEAT as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'S' as u16, cmd: CMD_TOGGLE_SHUFFLE as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: 0xDB, cmd: CMD_PREV_CHAPTER as u16 }, // Ctrl+[
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: 0xDD, cmd: CMD_NEXT_CHAPTER as u16 }, // Ctrl+]
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'S' as u16, cmd: CMD_TOGGLE_SPATIAL as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'E' as u16, cmd: CMD_OPEN_SPATIAL as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'L' as u16, cmd: CMD_TOGGLE_LOSSLESS as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'B' as u16, cmd: CMD_CYCLE_BASS as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'V' as u16, cmd: CMD_TOGGLE_VOCAL as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'A' as u16, cmd: CMD_TOGGLE_AB_LOOP as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'Z' as u16, cmd: CMD_SLEEP_TIMER as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'Q' as u16, cmd: CMD_OPEN_QUEUE as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'T' as u16, cmd: CMD_CHANGE_AUDIO_TRACK as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'H' as u16, cmd: CMD_SEARCH_HISTORY as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'1' as u16, cmd: (CMD_TAB_BASE) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'2' as u16, cmd: (CMD_TAB_BASE + 1) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'3' as u16, cmd: (CMD_TAB_BASE + 2) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'4' as u16, cmd: (CMD_TAB_BASE + 3) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'5' as u16, cmd: (CMD_TAB_BASE + 4) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'6' as u16, cmd: (CMD_TAB_BASE + 5) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'7' as u16, cmd: (CMD_TAB_BASE + 6) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'8' as u16, cmd: (CMD_TAB_BASE + 7) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'9' as u16, cmd: (CMD_TAB_BASE + 8) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'0' as u16, cmd: (CMD_TAB_BASE + 9) as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'L' as u16, cmd: CMD_YT_LIKE as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'W' as u16, cmd: CMD_YT_WATCH_LATER as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'J' as u16, cmd: CMD_SHORTS_OPEN as u16 },
    ];
    unsafe { CreateAcceleratorTableW(&entries).unwrap_or_default() }
}

fn register_global_hotkeys(hwnd: HWND) {
    let mods = HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0);
    let pairs = [
        (HK_GLOBAL_PLAY_PAUSE, b'P' as u32),
        (HK_GLOBAL_REWIND, 0x25u32),
        (HK_GLOBAL_FFWD, 0x27u32),
        (HK_GLOBAL_VOL_UP, 0x26u32),
        (HK_GLOBAL_VOL_DOWN, 0x28u32),
        (HK_GLOBAL_SHOW_WINDOW, b'W' as u32),
        (HK_GLOBAL_PLAY_NEXT, b'N' as u32),
        (HK_GLOBAL_PLAY_PREV, b'B' as u32),
    ];
    unsafe {
        for (id, vk) in pairs {
            let _ = RegisterHotKey(hwnd, id, mods, vk);
        }
    }
}

fn unregister_global_hotkeys(hwnd: HWND) {
    unsafe {
        for id in 1..=8 {
            let _ = UnregisterHotKey(hwnd, id);
        }
    }
}

fn build_menus(hwnd: HWND) {
    unsafe {
        let old_menu = GetMenu(hwnd);
        let bar = CreateMenu().unwrap();

        let m_file = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_file, MF_STRING, CMD_COMMAND_PALETTE, PCWSTR(wide(&t("Command Palette...\tCtrl+K")).as_ptr()));
        let _ = AppendMenuW(m_file, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m_file, MF_STRING, CMD_EXIT, PCWSTR(wide(&t("Exit\tAlt+F4")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_file.0 as usize, PCWSTR(wide(&t("&File")).as_ptr()));

        let m_play = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_play, MF_STRING, CMD_PLAY_PAUSE, PCWSTR(wide(&t("Play / Pause\tCtrl+P")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_STOP, PCWSTR(wide(&t("Stop")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_REWIND, PCWSTR(wide(&t("Rewind")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_FFWD, PCWSTR(wide(&t("Fast Forward")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_PREV_TRACK, PCWSTR(wide(&t("Previous Track")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_NEXT_TRACK, PCWSTR(wide(&t("Next Track")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m_play, MF_STRING, CMD_TOGGLE_REPEAT, PCWSTR(wide(&t("Cycle Repeat Mode\tCtrl+R")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_TOGGLE_SHUFFLE, PCWSTR(wide(&t("Toggle Shuffle\tCtrl+S")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_TOGGLE_AB_LOOP, PCWSTR(wide(&t("Set / Clear A-B Loop\tCtrl+Shift+A")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_SLEEP_TIMER, PCWSTR(wide(&t("Sleep Timer...\tCtrl+Shift+Z")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_OPEN_QUEUE, PCWSTR(wide(&t("Up-Next Queue...\tCtrl+Shift+Q")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_OPEN_CHAPTERS, PCWSTR(wide(&t("Chapters...\tCtrl+H")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_ADD_BOOKMARK, PCWSTR(wide(&t("Add Bookmark...\tCtrl+B")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_OPEN_BOOKMARKS, PCWSTR(wide(&t("Bookmarks List...")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_CHANGE_AUDIO_TRACK, PCWSTR(wide(&t("Change Audio Track...\tCtrl+Shift+T")).as_ptr()));
        let _ = AppendMenuW(m_play, MF_STRING, CMD_VIDEO_WINDOW, PCWSTR(wide(&t("Video Player Window")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_play.0 as usize, PCWSTR(wide(&t("&Playback")).as_ptr()));

        let m_audio = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_OPEN_EQ, PCWSTR(wide(&t("10-Band Equalizer...\tCtrl+E")).as_ptr()));
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_TOGGLE_SPATIAL, PCWSTR(wide(&t("Toggle Spatial Audio\tCtrl+Shift+S")).as_ptr()));
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_OPEN_SPATIAL, PCWSTR(wide(&t("Spatial Audio & DSP Settings...\tCtrl+Shift+E")).as_ptr()));
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_TOGGLE_MONO, PCWSTR(wide(&t("Toggle Mono Audio\tCtrl+M")).as_ptr()));
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_TOGGLE_LOSSLESS, PCWSTR(wide(&t("Toggle Lossless Bit-Perfect\tCtrl+Shift+L")).as_ptr()));
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_CYCLE_BASS, PCWSTR(wide(&t("Cycle Bass Boost\tCtrl+Shift+B")).as_ptr()));
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_TOGGLE_VOCAL, PCWSTR(wide(&t("Toggle Vocal Clarity\tCtrl+Shift+V")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_audio.0 as usize, PCWSTR(wide(&t("&Audio")).as_ptr()));

        let m_youtube = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_youtube, MF_STRING, CMD_YT_OPEN, PCWSTR(wide(&t("Open My YouTube")).as_ptr()));
        let _ = AppendMenuW(m_youtube, MF_STRING, CMD_SHORTS_OPEN, PCWSTR(wide(&t("Open Shorts\tCtrl+J")).as_ptr()));
        let _ = AppendMenuW(m_youtube, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m_youtube, MF_STRING, CMD_YT_LIKE, PCWSTR(wide(&t("Like Current Video\tCtrl+L")).as_ptr()));
        let _ = AppendMenuW(m_youtube, MF_STRING, CMD_YT_DISLIKE, PCWSTR(wide(&t("Dislike Current Video")).as_ptr()));
        let _ = AppendMenuW(m_youtube, MF_STRING, CMD_YT_WATCH_LATER, PCWSTR(wide(&t("Save Current Video to Watch Later\tCtrl+Shift+W")).as_ptr()));
        let _ = AppendMenuW(m_youtube, MF_STRING, CMD_YT_SAVE_TO, PCWSTR(wide(&t("Save Current Video to YouTube Playlist...")).as_ptr()));
        let _ = AppendMenuW(m_youtube, MF_STRING, CMD_YT_SUBSCRIBE, PCWSTR(wide(&t("Subscribe to Current Channel")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_youtube.0 as usize, PCWSTR(wide(&t("&YouTube")).as_ptr()));

        let m_tools = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_tools, MF_STRING, CMD_OPEN_DOWNLOADER, PCWSTR(wide(&t("YouTube Downloader...\tCtrl+D")).as_ptr()));
        let _ = AppendMenuW(m_tools, MF_STRING, CMD_SEARCH_HISTORY, PCWSTR(wide(&t("Search History...\tCtrl+Shift+H")).as_ptr()));
        let _ = AppendMenuW(m_tools, MF_STRING, CMD_UPDATE_YTDLP, PCWSTR(wide(&t("Update yt-dlp Component")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_tools.0 as usize, PCWSTR(wide(&t("&Tools")).as_ptr()));

        let m_help = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_help, MF_STRING, CMD_SHOW_README, PCWSTR(wide(&t("User Guide (Readme)")).as_ptr()));
        let _ = AppendMenuW(m_help, MF_STRING, CMD_SHOW_CHANGELOG, PCWSTR(wide(&t("What's New / Changelog")).as_ptr()));
        let _ = AppendMenuW(m_help, MF_STRING, CMD_SHOW_SHORTCUTS, PCWSTR(wide(&t("Keyboard Shortcuts")).as_ptr()));
        let _ = AppendMenuW(m_help, MF_STRING, CMD_CHECK_UPDATES, PCWSTR(wide(&t("Check for Updates...")).as_ptr()));
        let _ = AppendMenuW(m_help, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m_help, MF_STRING, CMD_SHOW_ABOUT, PCWSTR(wide(&t("About Tunevia")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_help.0 as usize, PCWSTR(wide(&t("&Help")).as_ptr()));

        let _ = SetMenu(hwnd, bar);
        if !old_menu.0.is_null() {
            let _ = DestroyMenu(old_menu);
        }
        let _ = DrawMenuBar(hwnd);
    }
}

const TAB_PANEL_CLASS: &str = "TuneviaTabPanel";
const VIDEO_WINDOW_CLASS: &str = "TuneviaVideoWindow";

fn clamp_window_position(pos: [i32; 2]) -> (i32, i32) {
    if pos[0] == -1 && pos[1] == -1 {
        return (100, 80);
    }
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(800);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(600);
        let max_x = (vx + vw - 200).max(vx);
        let max_y = (vy + vh - 120).max(vy);
        (pos[0].clamp(vx, max_x), pos[1].clamp(vy, max_y))
    }
}

fn ensure_tab_panel_class() {
    let cls = wide(TAB_PANEL_CLASS);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(panel_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(6 as *mut _),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    }
}

fn ensure_video_window_class() {
    let cls = wide(VIDEO_WINDOW_CLASS);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(video_wnd_proc),
            hInstance: hinst.into(),
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    }
}

unsafe extern "system" fn video_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            if let Some(ui) = current_ui() {
                let vk = wparam.0;
                if vk == VK_SPACE.0 as usize {
                    ui.handle_command(CMD_PLAY_PAUSE);
                    return LRESULT(0);
                } else if vk == VK_ESCAPE.0 as usize {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    return LRESULT(0);
                } else if vk == VK_LEFT.0 as usize {
                    ui.handle_command(CMD_REWIND);
                    return LRESULT(0);
                } else if vk == VK_RIGHT.0 as usize {
                    ui.handle_command(CMD_FFWD);
                    return LRESULT(0);
                } else if vk == VK_UP.0 as usize {
                    ui.handle_command(CMD_VOL_UP);
                    return LRESULT(0);
                } else if vk == VK_DOWN.0 as usize {
                    ui.handle_command(CMD_VOL_DOWN);
                    return LRESULT(0);
                }
            }
        }
        WM_CLOSE => {
            if let Some(ui) = current_ui() {
                ui.close_video_window(hwnd);
            } else {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            if let Some(ui) = current_ui() {
                if ui.video_hwnd.get() == Some(hwnd) {
                    ui.video_hwnd.set(None);
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn panel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND
        | WM_HSCROLL
        | WM_VSCROLL
        | WM_NOTIFY
        | WM_CONTEXTMENU
        | WM_CTLCOLORSTATIC
        | WM_CTLCOLOREDIT
        | WM_CTLCOLORLISTBOX
        | WM_CTLCOLORBTN => {
            if let Ok(parent) = GetParent(hwnd) {
                if !parent.0.is_null() {
                    return SendMessageW(parent, msg, wparam, lparam);
                }
            }
        }
        WM_ERASEBKGND => {
            if let Some(ui) = current_ui() {
                let hdc = HDC(wparam.0 as *mut _);
                let mut rc = RECT::default();
                if GetClientRect(hwnd, &mut rc).is_ok() {
                    let brush = if ui.is_dark.get() { ui.dark_bg } else { ui.light_bg };
                    FillRect(hdc, &rc, brush);
                    return LRESULT(1);
                }
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn track_listbox_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    _ref_data: usize,
) -> LRESULT {
    match msg {
        WM_GETDLGCODE => {
            if wparam.0 == VK_RETURN.0 as usize {
                return LRESULT(DLGC_WANTMESSAGE as isize);
            }
            if lparam.0 != 0 {
                let m = &*(lparam.0 as *const MSG);
                if m.message == WM_KEYDOWN && m.wParam.0 == VK_RETURN.0 as usize {
                    return LRESULT(DLGC_WANTMESSAGE as isize);
                }
            }
        }
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize => {
            let id = GetDlgCtrlID(hwnd) as usize;
            if let Ok(parent) = GetParent(hwnd) {
                if !parent.0.is_null() {
                    let wp = WPARAM(((LBN_DBLCLK as usize) << 16) | (id & 0xFFFF));
                    SendMessageW(parent, WM_COMMAND, wp, LPARAM(hwnd.0 as isize));
                    return LRESULT(0);
                }
            }
        }
        WM_KEYDOWN if wparam.0 == VK_DELETE.0 as usize => {
            let id = GetDlgCtrlID(hwnd) as isize;
            if let Some(ui) = current_ui() {
                if id == IDC_FAV_LIST {
                    ui.handle_control_click(IDC_FAV_REMOVE, 0);
                    return LRESULT(0);
                } else if id == IDC_HIST_LIST {
                    ui.handle_control_click(IDC_HIST_REMOVE, 0);
                    return LRESULT(0);
                } else if id == IDC_ACC_LIST {
                    ui.remove_selected_account_track();
                    return LRESULT(0);
                }
            }
        }
        WM_KEYDOWN if wparam.0 == VK_BACK.0 as usize && GetDlgCtrlID(hwnd) as isize == IDC_ACC_LIST => {
            if let Some(ui) = current_ui() {
                ui.account_go_back();
            }
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == b'C' as usize => {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            if ctrl && !alt {
                if let Some(ui) = current_ui() {
                    if ui.copy_selected_track_link(hwnd) {
                        return LRESULT(0);
                    }
                }
            }
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn enter_action_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid: usize,
    _ref_data: usize,
) -> LRESULT {
    match msg {
        WM_GETDLGCODE => {
            if wparam.0 == VK_RETURN.0 as usize {
                return LRESULT(DLGC_WANTMESSAGE as isize);
            }
            if lparam.0 != 0 {
                let m = &*(lparam.0 as *const MSG);
                if m.message == WM_KEYDOWN && m.wParam.0 == VK_RETURN.0 as usize {
                    return LRESULT(DLGC_WANTMESSAGE as isize);
                }
            }
        }
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize => {
            if let Some(ui) = current_ui() {
                match uid {
                    1 => ui.start_search(false),
                    2 => ui.search_lyrics_from_ui(),
                    3 => ui.focus_active_settings_page(),
                    _ => {}
                }
                return LRESULT(0);
            }
        }
        WM_KEYDOWN if uid == 1 && wparam.0 == VK_DOWN.0 as usize => {
            if let Some(ui) = current_ui() {
                let has_suggestions = !ui.state.lock().unwrap().search_suggestions.is_empty();
                if has_suggestions {
                    ui.open_suggestions_picker();
                    return LRESULT(0);
                }
            }
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

fn subclass_track_listbox(hwnd: HWND) {
    if !hwnd.0.is_null() {
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(track_listbox_subclass_proc), 1, 0);
        }
    }
}

fn subclass_enter_action(hwnd: HWND, uid: usize) {
    if !hwnd.0.is_null() {
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(enter_action_subclass_proc), uid, 0);
        }
    }
}

fn set_panel_active(panel: HWND, active: bool) {
    if panel.0.is_null() {
        return;
    }
    unsafe {
        let ex = GetWindowLongW(panel, GWL_EXSTYLE) as u32;
        let next_ex = if active {
            ex | WS_EX_CONTROLPARENT.0
        } else {
            ex & !WS_EX_CONTROLPARENT.0
        };
        if next_ex != ex {
            SetWindowLongW(panel, GWL_EXSTYLE, next_ex as i32);
        }
        let _ = EnableWindow(panel, active);
        let _ = ShowWindow(panel, if active { SW_SHOW } else { SW_HIDE });
    }
}

fn make_panel(parent: HWND, font: HFONT, visible: bool) -> HWND {
    let (style, ex_style) = if visible {
        (WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN, WS_EX_CONTROLPARENT)
    } else {
        (WS_CHILD | WS_CLIPCHILDREN | WS_DISABLED, WINDOW_EX_STYLE(0))
    };
    create_control(
        TAB_PANEL_CLASS,
        "",
        style,
        ex_style,
        14,
        40,
        860,
        560,
        parent,
        0,
        font,
    )
}

fn make_sub_panel(parent: HWND, font: HFONT, visible: bool, x: i32, y: i32, w: i32, h: i32) -> HWND {
    let (style, ex_style) = if visible {
        (WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN, WS_EX_CONTROLPARENT)
    } else {
        (WS_CHILD | WS_CLIPCHILDREN | WS_DISABLED, WINDOW_EX_STYLE(0))
    };
    create_control(TAB_PANEL_CLASS, "", style, ex_style, x, y, w, h, parent, 0, font)
}

fn build_ui(
    hwnd: HWND,
    font: HFONT,
    state: SharedState,
    tx: mpsc::Sender<UiEvent>,
    rx: mpsc::Receiver<UiEvent>,
) -> MainUi {
    let settings = state.lock().unwrap().settings.clone();
    let tab_keys = features::enabled_tab_keys(&settings);

    let tab_ctrl = create_control(
        "SysTabControl32",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        8,
        8,
        880,
        610,
        hwnd,
        IDC_TAB,
        font,
    );

    for (idx, key) in tab_keys.iter().enumerate() {
        let hint = if idx < MAX_TAB_SHORTCUTS {
            format!(" (Ctrl+{})", (idx + 1) % 10)
        } else {
            String::new()
        };
        let mut label = wide(&format!("{}{}", t(tab_display_name(key)), hint));
        let item = TCITEMW {
            mask: TCIF_TEXT,
            pszText: windows::core::PWSTR(label.as_mut_ptr()),
            ..Default::default()
        };
        unsafe {
            SendMessageW(tab_ctrl, TCM_INSERTITEMW, WPARAM(idx), LPARAM(&item as *const _ as isize));
        }
    }

    let status_bar = create_control(
        "STATIC",
        &t("Ready. Press Ctrl+K for Command Palette."),
        WS_CHILD | WS_VISIBLE | WS_BORDER,
        WINDOW_EX_STYLE(0),
        8,
        622,
        880,
        24,
        hwnd,
        0,
        font,
    );

    // Create panels for each enabled tab.
    let mut tab_panels = Vec::with_capacity(tab_keys.len());

    // Placeholders updated when each tab is built.
    let mut yt_query = HWND::default();
    let mut yt_mode = HWND::default();
    let mut yt_results = HWND::default();
    let mut yt_related = HWND::default();
    let mut yt_status = HWND::default();
    let mut yt_suggest_btn = HWND::default();

    let mut disc_list = HWND::default();
    let mut disc_status = HWND::default();

    let mut radar_list = HWND::default();
    let mut radar_status = HWND::default();

    let mut pl_title = HWND::default();
    let mut pl_time = HWND::default();
    let mut pl_seek = HWND::default();
    let mut pl_play_pause = HWND::default();
    let mut pl_favorite = HWND::default();
    let mut pl_autoplay = HWND::default();
    let mut pl_vol = HWND::default();
    let mut pl_rate = HWND::default();
    let mut pl_device = HWND::default();
    let mut pl_audio_track = HWND::default();
    let mut pl_flags = HWND::default();

    let mut hist_filter = HWND::default();
    let mut hist_list = HWND::default();
    let mut fav_pl_combo = HWND::default();
    let mut fav_list = HWND::default();
    let mut acc = AccountTab::hidden();
    let mut shorts = ShortsPanel::hidden();
    let mut lyr_title = HWND::default();
    let mut lyr_artist = HWND::default();
    let mut lyr_no_artist = HWND::default();
    let mut lyr_auto_fetch = HWND::default();
    let mut lyr_text = HWND::default();

    let mut set_sidebar = HWND::default();
    let mut set_pages: Vec<HWND> = Vec::new();
    let mut set_page_first_ctrl: Vec<HWND> = Vec::new();
    let mut set_lang = HWND::default();
    let mut set_theme = HWND::default();
    let mut set_search_mode = HWND::default();
    let mut set_pref_audio_lang = HWND::default();
    let mut set_comment_limit = HWND::default();
    let mut set_top = HWND::default();
    let mut set_tray = HWND::default();
    let mut set_clipboard = HWND::default();
    let mut set_auto_updates = HWND::default();
    let mut set_search_suggestions = HWND::default();
    let mut set_seek_interval = HWND::default();
    let mut set_volume = HWND::default();
    let mut set_volume_lbl = HWND::default();
    let mut set_playback_rate = HWND::default();
    let mut set_autoplay = HWND::default();
    let mut set_auto_lyrics = HWND::default();
    let mut set_remember_pos = HWND::default();
    let mut set_sponsorblock = HWND::default();
    let mut set_high_bitrate = HWND::default();
    let mut set_spatial = HWND::default();
    let mut set_eq = HWND::default();
    let mut set_lossless = HWND::default();
    let mut set_mono = HWND::default();
    let mut set_normalize = HWND::default();
    let mut set_vocal = HWND::default();
    let mut set_bass = HWND::default();
    let mut set_bass_lbl = HWND::default();
    let mut set_verbosity = HWND::default();
    let mut set_player_shortcuts = HWND::default();
    let mut set_sfx = HWND::default();
    let mut set_sfx_vol = HWND::default();
    let mut set_sfx_vol_lbl = HWND::default();
    let mut set_feat_checks: Vec<(&'static str, HWND)> = Vec::new();
    let mut set_dl_dir = HWND::default();
    let mut set_dl_fmt = HWND::default();
    let mut set_cookies_path = HWND::default();

    let mut help_text = HWND::default();

    for (idx, key) in tab_keys.iter().enumerate() {
        let p = make_panel(hwnd, font, idx == 0);
        match key.as_str() {
            "youtube" => {
                create_control("STATIC", &t("Search YouTube or paste a URL:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 8, 220, 22, p, 0, font);
                yt_query = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 8, 32, 470, 26, p, IDC_YT_QUERY, font);
                subclass_enter_action(yt_query, 1);
                yt_mode = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 488, 32, 130, 120, p, IDC_YT_MODE, font);
                combobox_add(yt_mode, "YouTube");
                combobox_add(yt_mode, "YT Music");
                combobox_set_sel(yt_mode, if settings.search_mode == "ytmusic" { 1 } else { 0 });
                create_control("BUTTON", &t("Search"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 628, 31, 95, 28, p, IDC_YT_SEARCH_BTN, font);
                create_control("BUTTON", &t("Load More"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 730, 31, 100, 28, p, IDC_YT_MORE_BTN, font);

                yt_status = create_control("STATIC", &t("Enter a search query and press Enter."), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 66, 820, 22, p, 0, font);
                yt_results = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 92, 822, 240, p, IDC_YT_RESULTS, font);
                subclass_track_listbox(yt_results);

                create_control("STATIC", &t("Related Videos:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 340, 200, 22, p, 0, font);
                yt_related = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 364, 822, 136, p, IDC_YT_RELATED, font);
                subclass_track_listbox(yt_related);
                create_control("BUTTON", &t("Open YouTube Downloader"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 508, 195, 28, p, IDC_YT_DOWNLOADER_BTN, font);
                create_control("BUTTON", &t("Exit"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 211, 508, 95, 28, p, IDC_YT_EXIT_BTN, font);
                create_control("BUTTON", &t("Search History"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 314, 508, 145, 28, p, IDC_YT_HISTORY_BTN, font);
                yt_suggest_btn = create_control("BUTTON", &t("Suggestions"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 467, 508, 175, 28, p, IDC_YT_SUGGEST_BTN, font);
            }
            "discovery" => {
                create_control("BUTTON", &t("Load Top Charts"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 10, 150, 30, p, IDC_DISC_CHARTS_BTN, font);
                create_control("BUTTON", &t("Load New Releases"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 168, 10, 160, 30, p, IDC_DISC_NEW_BTN, font);
                disc_status = create_control("STATIC", &t("Choose Charts or New Releases to browse trending music."), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 48, 820, 22, p, 0, font);
                disc_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 76, 822, 410, p, IDC_DISC_LIST, font);
                subclass_track_listbox(disc_list);
                create_control("BUTTON", &t("Play Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 496, 120, 30, p, IDC_DISC_PLAY_BTN, font);
                create_control("BUTTON", &t("Add to Queue"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 138, 496, 120, 30, p, IDC_DISC_QUEUE_BTN, font);
            }
            "radar" => {
                create_control("BUTTON", &t("Refresh Radar Recommendations"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 10, 240, 30, p, IDC_RADAR_REFRESH_BTN, font);
                radar_status = create_control("STATIC", &t("Radar suggests tracks based on your recent listening history."), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 48, 820, 22, p, 0, font);
                radar_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 76, 822, 410, p, IDC_RADAR_LIST, font);
                subclass_track_listbox(radar_list);
                create_control("BUTTON", &t("Play Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 496, 120, 30, p, IDC_RADAR_PLAY_BTN, font);
                create_control("BUTTON", &t("Add to Queue"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 138, 496, 120, 30, p, IDC_RADAR_QUEUE_BTN, font);
            }
            "audio_player" => {
                pl_title = create_control("STATIC", &t("Nothing playing"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 14, 810, 28, p, 0, font);
                pl_time = create_control("STATIC", "00:00 / 00:00", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 48, 810, 24, p, 0, font);
                pl_seek = create_control("msctls_trackbar32", &t("Playback Position"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 12, 78, 810, 32, p, IDC_PL_SEEK, font);
                trackbar_setup(pl_seek, 0, 1000, 0);

                pl_play_pause = create_control("BUTTON", &t("Play / Pause"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 122, 110, 32, p, IDC_PL_PLAY_PAUSE, font);
                create_control("BUTTON", &t("Stop"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 130, 122, 75, 32, p, IDC_PL_STOP, font);
                create_control("BUTTON", &t("Rewind"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 213, 122, 80, 32, p, IDC_PL_REWIND, font);
                create_control("BUTTON", &t("Forward"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 301, 122, 80, 32, p, IDC_PL_FFWD, font);
                create_control("BUTTON", &t("Previous"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 389, 122, 85, 32, p, IDC_PL_PREV, font);
                create_control("BUTTON", &t("Next"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 482, 122, 75, 32, p, IDC_PL_NEXT, font);
                pl_favorite = create_control("BUTTON", &t("Favorite"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 565, 122, 105, 32, p, IDC_PL_FAVORITE, font);
                create_control("BUTTON", &t("Share"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 678, 122, 85, 32, p, IDC_PL_SHARE, font);

                create_control("STATIC", &t("Volume (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 172, 130, 22, p, 0, font);
                pl_vol = create_control("msctls_trackbar32", &t("Volume"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 148, 168, 250, 28, p, IDC_PL_VOL, font);
                trackbar_setup(pl_vol, 0, 100, settings.volume);

                create_control("STATIC", &t("Speed:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 410, 172, 55, 22, p, 0, font);
                pl_rate = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 470, 168, 95, 180, p, IDC_PL_RATE, font);
                for (i, (label, val)) in PLAYBACK_RATE_OPTIONS.iter().enumerate() {
                    combobox_add(pl_rate, label);
                    if (*val - settings.playback_rate).abs() < 0.05 {
                        combobox_set_sel(pl_rate, i);
                    }
                }
                pl_autoplay = create_control("BUTTON", &t("Autoplay Next Track"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 580, 170, 225, 24, p, IDC_PL_AUTOPLAY, font);
                checkbox_set(pl_autoplay, settings.autoplay_enabled);

                create_control("STATIC", &t("Audio Output Device:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 214, 150, 22, p, 0, font);
                pl_device = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 168, 210, 447, 180, p, IDC_PL_DEVICE, font);
                combobox_add(pl_device, &t("System Default"));
                combobox_set_sel(pl_device, 0);

                create_control("STATIC", &t("Audio Track:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 254, 150, 22, p, 0, font);
                pl_audio_track = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 168, 250, 290, 180, p, IDC_PL_AUDIO_TRACK, font);
                combobox_add(pl_audio_track, &t("Default"));
                combobox_set_sel(pl_audio_track, 0);
                create_control("BUTTON", &t("Change Audio Track..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 466, 249, 175, 28, p, IDC_PL_CHANGE_TRACK, font);

                create_control("BUTTON", &t("Equalizer (Ctrl+E)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 292, 150, 30, p, IDC_PL_EQ, font);
                create_control("BUTTON", &t("Spatial & DSP (Ctrl+Shift+E)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 170, 292, 200, 30, p, IDC_PL_SPATIAL, font);
                create_control("BUTTON", &t("Queue (Ctrl+Shift+Q)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 378, 292, 160, 30, p, IDC_PL_QUEUE, font);
                create_control("BUTTON", &t("Bookmarks"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 546, 292, 110, 30, p, IDC_PL_BOOKMARKS, font);

                create_control("BUTTON", &t("Chapters (Ctrl+H)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 332, 150, 30, p, IDC_PL_CHAPTERS, font);
                create_control("BUTTON", &t("Video Window"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 170, 332, 140, 30, p, IDC_PL_VIDEO, font);

                pl_flags = create_control("STATIC", "", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 376, 810, 64, p, 0, font);
            }
            "history" => {
                create_control("STATIC", &t("Filter History:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 9, 100, 22, p, 0, font);
                hist_filter = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 112, 6, 360, 24, p, IDC_HIST_FILTER, font);
                hist_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 36, 822, 445, p, IDC_HIST_LIST, font);
                subclass_track_listbox(hist_list);
                create_control("BUTTON", &t("Replay Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 492, 125, 30, p, IDC_HIST_PLAY, font);
                create_control("BUTTON", &t("Remove Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 141, 492, 135, 30, p, IDC_HIST_REMOVE, font);
                create_control("BUTTON", &t("Copy Link"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 284, 492, 100, 30, p, IDC_HIST_COPY, font);
                create_control("BUTTON", &t("Export M3U/PLS"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 392, 492, 130, 30, p, IDC_HIST_EXPORT, font);
                create_control("BUTTON", &t("Clear History"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 530, 492, 120, 30, p, IDC_HIST_CLEAR, font);
            }
            "favorites" => {
                create_control("STATIC", &t("Collection:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 9, 80, 22, p, 0, font);
                fav_pl_combo = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 92, 5, 255, 220, p, IDC_FAV_PL_COMBO, font);
                create_control("BUTTON", &t("New Playlist"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 355, 5, 110, 26, p, IDC_FAV_NEW_PL, font);
                create_control("BUTTON", &t("Rename Playlist"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 473, 5, 120, 26, p, IDC_FAV_RENAME_PL, font);
                create_control("BUTTON", &t("Delete Playlist"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 601, 5, 120, 26, p, IDC_FAV_DELETE_PL, font);

                fav_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 38, 822, 443, p, IDC_FAV_LIST, font);
                subclass_track_listbox(fav_list);
                create_control("BUTTON", &t("Play Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 492, 110, 30, p, IDC_FAV_PLAY, font);
                create_control("BUTTON", &t("Play All"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 124, 492, 82, 30, p, IDC_FAV_PLAY_ALL, font);
                create_control("BUTTON", &t("Move Up"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 212, 492, 82, 30, p, IDC_FAV_MOVE_UP, font);
                create_control("BUTTON", &t("Move Down"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 300, 492, 95, 30, p, IDC_FAV_MOVE_DOWN, font);
                create_control("BUTTON", &t("Remove"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 401, 492, 82, 30, p, IDC_FAV_REMOVE, font);
                create_control("BUTTON", &t("Import M3U/PLS"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 489, 492, 125, 30, p, IDC_FAV_IMPORT_M3U, font);
                create_control("BUTTON", &t("Export M3U/PLS"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 620, 492, 125, 30, p, IDC_FAV_EXPORT_M3U, font);
            }
            "account" => (acc, shorts) = AccountTab::build(p, font, &settings),
            "lyrics" => {
                create_control("STATIC", &t("Song Title:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 12, 85, 22, p, 0, font);
                lyr_title = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 96, 8, 290, 26, p, IDC_LYR_TITLE, font);
                subclass_enter_action(lyr_title, 2);
                create_control("STATIC", &t("Artist:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 396, 12, 54, 22, p, 0, font);
                lyr_artist = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 454, 8, 374, 26, p, IDC_LYR_ARTIST, font);
                subclass_enter_action(lyr_artist, 2);

                lyr_no_artist = create_control("BUTTON", &t("I don't know artist name"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 42, 225, 24, p, IDC_LYR_NO_ARTIST, font);
                create_control("BUTTON", &t("Search Lyrics"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 244, 39, 136, 28, p, IDC_LYR_SEARCH, font);
                lyr_auto_fetch = create_control("BUTTON", &t("Auto-fetch lyrics on play"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 396, 42, 230, 24, p, IDC_LYR_AUTO_FETCH, font);
                checkbox_set(lyr_auto_fetch, settings.auto_fetch_lyrics);

                lyr_text = create_control(
                    "EDIT",
                    &t("No lyrics loaded. Enter a song title and artist, then select Search Lyrics."),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
                    WINDOW_EX_STYLE(0),
                    8,
                    76,
                    822,
                    406,
                    p,
                    IDC_LYR_TEXT,
                    font,
                );
                subclass_readonly_multiline_edit(lyr_text);
                create_control("BUTTON", &t("Copy Lyrics"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 492, 120, 30, p, IDC_LYR_COPY, font);
                create_control("BUTTON", &t("Save Lyrics"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 136, 492, 120, 30, p, IDC_LYR_SAVE, font);
            }
            "settings" => {
                create_control("STATIC", &t("Settings Categories:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 8, 200, 20, p, 0, font);
                set_sidebar = create_control(
                    "LISTBOX",
                    "",
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
                    WINDOW_EX_STYLE(0),
                    8,
                    32,
                    200,
                    448,
                    p,
                    IDC_SET_SIDEBAR,
                    font,
                );
                subclass_enter_action(set_sidebar, 3);
                for cat in [
                    "General",
                    "Playback",
                    "Audio & DSP",
                    "Accessibility (NVDA)",
                    "Sound Effects",
                    "Features & Tabs",
                    "Downloader & Cookies",
                ] {
                    listbox_add(set_sidebar, &t(cat));
                }
                listbox_set_sel(set_sidebar, 0);
                create_control("BUTTON", &t("Save Settings"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 490, 200, 32, p, IDC_SET_SAVE, font);

                // Page 0: General
                let pg0 = make_sub_panel(p, font, true, 218, 8, 616, 514);
                create_control("STATIC", &t("Language:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 12, 190, 22, pg0, 0, font);
                set_lang = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 206, 8, 230, 140, pg0, IDC_SET_LANG, font);
                for (i, (code, label)) in AVAILABLE_LANGUAGES.iter().enumerate() {
                    combobox_add(set_lang, label);
                    if *code == settings.language {
                        combobox_set_sel(set_lang, i);
                    }
                }

                create_control("STATIC", &t("Theme:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 48, 190, 22, pg0, 0, font);
                set_theme = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 206, 44, 230, 140, pg0, IDC_SET_THEME, font);
                combobox_add(set_theme, &t("Light"));
                combobox_add(set_theme, &t("Dark"));
                combobox_set_sel(set_theme, if settings.theme == THEME_DARK { 1 } else { 0 });

                create_control("STATIC", &t("Default Search Source:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 84, 190, 22, pg0, 0, font);
                set_search_mode = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 206, 80, 230, 140, pg0, IDC_SET_SEARCH_MODE, font);
                combobox_add(set_search_mode, &t("Standard YouTube"));
                combobox_add(set_search_mode, &t("YouTube Music"));
                combobox_set_sel(set_search_mode, if settings.search_mode == "ytmusic" { 1 } else { 0 });

                create_control("STATIC", &t("Comment Fetch Limit:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 120, 190, 22, pg0, 0, font);
                set_comment_limit = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 206, 116, 230, 140, pg0, IDC_SET_COMMENT_LIMIT, font);
                for (i, &lim) in COMMENT_LIMIT_OPTIONS.iter().enumerate() {
                    combobox_add(set_comment_limit, &lim.to_string());
                    if lim == settings.comment_fetch_limit {
                        combobox_set_sel(set_comment_limit, i);
                    }
                }
                if combobox_get_sel(set_comment_limit).is_none() {
                    combobox_set_sel(set_comment_limit, 0);
                }

                set_top = create_control("BUTTON", &t("Keep Tunevia window always on top"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 158, 460, 24, pg0, IDC_SET_TOP, font);
                set_tray = create_control("BUTTON", &t("Minimize to Windows system tray"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 188, 460, 24, pg0, IDC_SET_TRAY, font);
                set_clipboard = create_control("BUTTON", &t("Monitor clipboard for YouTube URLs"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 218, 460, 24, pg0, IDC_SET_CLIPBOARD, font);
                set_auto_updates = create_control("BUTTON", &t("Automatically check for updates on startup"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 248, 460, 24, pg0, IDC_SET_AUTO_UPDATES, font);
                set_search_suggestions = create_control("BUTTON", &t("Enable live search suggestions"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 278, 460, 24, pg0, IDC_SET_SEARCH_SUGGEST, font);
                checkbox_set(set_top, settings.always_on_top);
                checkbox_set(set_tray, settings.minimize_to_tray);
                checkbox_set(set_clipboard, settings.monitor_clipboard_for_urls);
                checkbox_set(set_auto_updates, settings.auto_check_updates);
                checkbox_set(set_search_suggestions, settings.enable_search_suggestions);
                set_pages.push(pg0);
                set_page_first_ctrl.push(set_lang);

                // Page 1: Playback
                let pg1 = make_sub_panel(p, font, false, 218, 8, 616, 514);
                create_control("STATIC", &t("Seek Interval:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 12, 175, 22, pg1, 0, font);
                set_seek_interval = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 190, 8, 230, 220, pg1, IDC_SET_SEEK_INTERVAL, font);
                for (i, (label, secs)) in SEEK_INTERVAL_OPTIONS.iter().enumerate() {
                    combobox_add(set_seek_interval, &t(label));
                    if *secs == settings.seek_interval {
                        combobox_set_sel(set_seek_interval, i);
                    }
                }
                if combobox_get_sel(set_seek_interval).is_none() {
                    combobox_set_sel(set_seek_interval, 2);
                }

                set_volume_lbl = create_control("STATIC", &format!("{} ({}%):", t("Volume"), settings.volume), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 52, 175, 22, pg1, 0, font);
                set_volume = create_control("msctls_trackbar32", &t("Default Volume"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 190, 48, 260, 28, pg1, IDC_SET_VOLUME, font);
                trackbar_setup(set_volume, 0, 100, settings.volume);

                create_control("STATIC", &t("Playback Speed:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 92, 175, 22, pg1, 0, font);
                set_playback_rate = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 190, 88, 140, 180, pg1, IDC_SET_PLAYBACK_RATE, font);
                for (i, (label, val)) in PLAYBACK_RATE_OPTIONS.iter().enumerate() {
                    combobox_add(set_playback_rate, label);
                    if (*val - settings.playback_rate).abs() < 0.05 {
                        combobox_set_sel(set_playback_rate, i);
                    }
                }
                if combobox_get_sel(set_playback_rate).is_none() {
                    combobox_set_sel(set_playback_rate, 2);
                }

                create_control("STATIC", &t("Preferred Audio Language:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 132, 175, 22, pg1, 0, font);
                set_pref_audio_lang = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 190, 128, 230, 220, pg1, IDC_SET_PREF_AUDIO_LANG, font);
                let saved_lang = settings.preferred_audio_language.trim().to_ascii_lowercase();
                for (i, &(code, label)) in PREFERRED_AUDIO_LANG_OPTIONS.iter().enumerate() {
                    combobox_add(set_pref_audio_lang, &t(label));
                    if code == saved_lang {
                        combobox_set_sel(set_pref_audio_lang, i);
                    }
                }
                if combobox_get_sel(set_pref_audio_lang).is_none() {
                    combobox_set_sel(set_pref_audio_lang, 0);
                }

                set_autoplay = create_control("BUTTON", &t("Autoplay next track when current track ends"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 172, 480, 24, pg1, IDC_SET_AUTOPLAY, font);
                set_auto_lyrics = create_control("BUTTON", &t("Automatically fetch lyrics when playing tracks"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 204, 480, 24, pg1, IDC_SET_AUTO_LYRICS, font);
                set_remember_pos = create_control("BUTTON", &t("Remember playback position for tracks"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 236, 480, 24, pg1, IDC_SET_REMEMBER_POS, font);
                set_sponsorblock = create_control("BUTTON", &t("Skip sponsor segments automatically (SponsorBlock)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 268, 480, 24, pg1, IDC_SET_SPONSORBLOCK, font);
                set_high_bitrate = create_control("BUTTON", &t("Prefer high bitrate audio streams"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 300, 480, 24, pg1, IDC_SET_HIGH_BITRATE, font);
                checkbox_set(set_autoplay, settings.autoplay_enabled);
                checkbox_set(set_auto_lyrics, settings.auto_fetch_lyrics);
                checkbox_set(set_remember_pos, settings.remember_playback_position);
                checkbox_set(set_sponsorblock, settings.enable_sponsorblock);
                checkbox_set(set_high_bitrate, settings.prefer_high_bitrate_audio);
                set_pages.push(pg1);
                set_page_first_ctrl.push(set_seek_interval);

                // Page 2: Audio & DSP
                let pg2 = make_sub_panel(p, font, false, 218, 8, 616, 514);
                set_spatial = create_control("BUTTON", &t("Enable 48 kHz Spatial Audio"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 12, 360, 24, pg2, IDC_SET_SPATIAL, font);
                set_eq = create_control("BUTTON", &t("Enable 10-Band Equalizer"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 42, 360, 24, pg2, IDC_SET_EQ, font);
                set_lossless = create_control("BUTTON", &t("Lossless Bit-Perfect Mode (bypass DSP)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 72, 420, 24, pg2, IDC_SET_LOSSLESS, font);
                set_mono = create_control("BUTTON", &t("Mono Audio (sum stereo channels)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 102, 420, 24, pg2, IDC_SET_MONO, font);
                set_normalize = create_control("BUTTON", &t("Loudness Normalization"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 132, 420, 24, pg2, IDC_SET_NORMALIZE, font);
                set_vocal = create_control("BUTTON", &t("Vocal Clarity Mode"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 162, 420, 24, pg2, IDC_SET_VOCAL, font);
                checkbox_set(set_spatial, settings.spatial_audio_enabled);
                checkbox_set(set_eq, settings.equalizer_enabled);
                checkbox_set(set_lossless, settings.lossless_mode);
                checkbox_set(set_mono, settings.mono_audio);
                checkbox_set(set_normalize, settings.audio_normalization);
                checkbox_set(set_vocal, settings.vocal_clarity_enabled);

                set_bass_lbl = create_control("STATIC", &format!("{} ({}%):", t("Bass Boost"), settings.bass_boost), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 202, 165, 22, pg2, 0, font);
                set_bass = create_control("msctls_trackbar32", &t("Bass Boost"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 180, 198, 260, 28, pg2, IDC_SET_BASS, font);
                trackbar_setup(set_bass, 0, 100, settings.bass_boost);

                create_control("BUTTON", &t("Open 10-Band Equalizer..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 244, 210, 30, pg2, IDC_SET_OPEN_EQ, font);
                create_control("BUTTON", &t("Open Spatial Audio & DSP..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 228, 244, 220, 30, pg2, IDC_SET_OPEN_SPATIAL, font);
                set_pages.push(pg2);
                set_page_first_ctrl.push(set_spatial);

                // Page 3: Accessibility (NVDA)
                let pg3 = make_sub_panel(p, font, false, 218, 8, 616, 514);
                create_control("STATIC", &t("NVDA Verbosity Level:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 12, 180, 22, pg3, 0, font);
                set_verbosity = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 196, 8, 200, 140, pg3, IDC_SET_VERBOSITY, font);
                for (i, (key, label)) in [
                    (NVDA_VERBOSITY_OFF, "Off"),
                    (NVDA_VERBOSITY_QUIET, "Quiet"),
                    (NVDA_VERBOSITY_DEFAULT, "Default"),
                    (NVDA_VERBOSITY_VERBOSE, "Verbose"),
                ]
                .iter()
                .enumerate()
                {
                    combobox_add(set_verbosity, &t(label));
                    if *key == settings.nvda_verbosity {
                        combobox_set_sel(set_verbosity, i);
                    }
                }
                set_player_shortcuts = create_control("BUTTON", &t("Enable player keyboard shortcuts"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 52, 420, 24, pg3, IDC_SET_PLAYER_SHORTCUTS, font);
                checkbox_set(set_player_shortcuts, settings.enable_player_shortcuts);
                set_pages.push(pg3);
                set_page_first_ctrl.push(set_verbosity);

                // Page 4: Sound Effects
                let pg4 = make_sub_panel(p, font, false, 218, 8, 616, 514);
                set_sfx = create_control("BUTTON", &t("Enable UI sound effects"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 12, 340, 24, pg4, IDC_SET_SFX, font);
                checkbox_set(set_sfx, settings.sound_effects_enabled);
                set_sfx_vol_lbl = create_control("STATIC", &format!("{} ({}%):", t("Sound Effects Volume"), settings.sound_effects_volume), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 52, 210, 22, pg4, 0, font);
                set_sfx_vol = create_control("msctls_trackbar32", &t("Sound Effects Volume"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 224, 48, 250, 28, pg4, IDC_SET_SFX_VOL, font);
                trackbar_setup(set_sfx_vol, 0, 100, settings.sound_effects_volume);
                create_control("BUTTON", &t("Test Sound Effect"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 94, 170, 30, pg4, IDC_SET_SFX_TEST, font);
                create_control("BUTTON", &t("Per-Event Sound Settings..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 188, 94, 225, 30, pg4, IDC_SET_SFX_EVENTS, font);
                set_pages.push(pg4);
                set_page_first_ctrl.push(set_sfx);

                // Page 5: Features & Tabs
                let pg5 = make_sub_panel(p, font, false, 218, 8, 616, 514);
                let preset_rec = create_control("BUTTON", &t("Recommended"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 6, 125, 26, pg5, IDC_SET_PRESET_REC, font);
                create_control("BUTTON", &t("Music Player"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 139, 6, 115, 26, pg5, IDC_SET_PRESET_MUSIC, font);
                create_control("BUTTON", &t("Music + Discovery"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 260, 6, 145, 26, pg5, IDC_SET_PRESET_DISC, font);
                create_control("BUTTON", &t("Power User"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 411, 6, 105, 26, pg5, IDC_SET_PRESET_POWER, font);
                create_control("BUTTON", &t("Manage Tabs..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 38, 135, 26, pg5, IDC_SET_MANAGE_TABS, font);
                create_control("STATIC", &t("Tab changes apply on restart. Core modules stay enabled."), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 152, 42, 456, 20, pg5, 0, font);
                let mut feat_idx = 0usize;
                for def in features::FEATURE_REGISTRY.iter().filter(|f| !f.is_core) {
                    let col = (feat_idx % 2) as i32;
                    let row = (feat_idx / 2) as i32;
                    let x = 8 + col * 296;
                    let y = 70 + row * 26;
                    let cb = create_control(
                        "BUTTON",
                        &t(def.name),
                        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                        WINDOW_EX_STYLE(0),
                        x,
                        y,
                        288,
                        22,
                        pg5,
                        IDC_SET_FEAT_BASE + feat_idx as isize,
                        font,
                    );
                    checkbox_set(cb, features::is_feature_enabled(&settings, def.id));
                    set_feat_checks.push((def.id, cb));
                    feat_idx += 1;
                }
                set_pages.push(pg5);
                set_page_first_ctrl.push(preset_rec);

                // Page 6: Downloader & Cookies
                let pg6 = make_sub_panel(p, font, false, 218, 8, 616, 514);
                create_control("STATIC", &t("Download Folder:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 12, 160, 22, pg6, 0, font);
                set_dl_dir = create_control("EDIT", &settings.download_dir, WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 8, 36, 470, 26, pg6, IDC_SET_DL_DIR, font);
                create_control("BUTTON", &t("Browse..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 486, 35, 95, 28, pg6, IDC_SET_DL_DIR_BROWSE, font);

                create_control("STATIC", &t("Download Audio Format:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 76, 175, 22, pg6, 0, font);
                set_dl_fmt = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 190, 72, 150, 140, pg6, IDC_SET_DL_FMT, font);
                for (i, f) in ["mp3", "m4a", "opus", "flac", "wav"].iter().enumerate() {
                    combobox_add(set_dl_fmt, f);
                    if *f == settings.download_audio_format {
                        combobox_set_sel(set_dl_fmt, i);
                    }
                }

                let initial_cookies_display = if !settings.cookies_file_path.trim().is_empty() {
                    settings.cookies_file_path.clone()
                } else {
                    settings
                        .effective_cookies_path()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                };
                create_control("STATIC", &t("Cookies File Path (cookies.txt):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 116, 260, 22, pg6, 0, font);
                set_cookies_path = create_control("EDIT", &initial_cookies_display, WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 8, 140, 390, 26, pg6, IDC_SET_COOKIES_PATH, font);
                create_control("BUTTON", &t("Browse..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 406, 139, 85, 28, pg6, IDC_SET_COOKIES_BROWSE, font);
                create_control("BUTTON", &t("Clear"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 498, 139, 83, 28, pg6, IDC_SET_COOKIES_CLEAR, font);

                create_control("BUTTON", &t("Open YouTube Downloader..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 186, 210, 30, pg6, IDC_SET_OPEN_DOWNLOADER, font);
                create_control("BUTTON", &t("Update yt-dlp Component"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 228, 186, 200, 30, pg6, IDC_SET_UPDATE_YTDLP, font);
                set_pages.push(pg6);
                set_page_first_ctrl.push(set_dl_dir);
            }
            "help" => {
                create_control("STATIC", &format!("{} v{}", APP_NAME, APP_VERSION), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 8, 520, 22, p, 0, font);
                create_control("BUTTON", &t("User Guide (Readme)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 36, 155, 30, p, IDC_HELP_README, font);
                create_control("BUTTON", &t("Changelog"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 171, 36, 105, 30, p, IDC_HELP_CHANGELOG, font);
                create_control("BUTTON", &t("Keyboard Shortcuts"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 284, 36, 150, 30, p, IDC_HELP_SHORTCUTS, font);
                create_control("BUTTON", &t("Check for Updates"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 442, 36, 145, 30, p, IDC_HELP_UPDATES, font);
                create_control("BUTTON", &t("About Tunevia"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 595, 36, 125, 30, p, IDC_HELP_ABOUT, font);

                let readme_text = load_localized_doc("readme");
                help_text = create_control(
                    "EDIT",
                    &readme_text.replace("\r\n", "\n").replace('\n', "\r\n"),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
                    WINDOW_EX_STYLE(0),
                    8,
                    74,
                    822,
                    410,
                    p,
                    IDC_HELP_TEXT,
                    font,
                );
                subclass_readonly_multiline_edit(help_text);
                create_control("BUTTON", &t("Copy Guide to Clipboard"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 492, 190, 30, p, IDC_HELP_COPY, font);
            }
            _ => {}
        }
        tab_panels.push(p);
    }

    let dark_bg = unsafe { CreateSolidBrush(COLORREF(0x0024211E)) };
    let light_bg = unsafe { CreateSolidBrush(COLORREF(0x00F5F5F5)) };

    let ui = MainUi {
        hwnd,
        font,
        state,
        tx,
        rx,
        tab_ctrl,
        tab_keys,
        tab_panels,
        status_bar,
        video_hwnd: Cell::new(None),
        is_dark: Cell::new(settings.theme == THEME_DARK),
        player_shortcuts_enabled: Cell::new(settings.enable_player_shortcuts),
        dark_bg,
        light_bg,
        yt_query,
        yt_mode,
        yt_results,
        yt_related,
        yt_status,
        yt_suggest_btn,
        disc_list,
        disc_status,
        discovery_loaded: Cell::new(false),
        radar_list,
        radar_status,
        radar_loaded: Cell::new(false),
        pl_title,
        pl_time,
        pl_seek,
        pl_play_pause,
        pl_favorite,
        pl_autoplay,
        pl_vol,
        pl_rate,
        pl_device,
        pl_audio_track,
        audio_track_choices: RefCell::new(HashMap::new()),
        pl_flags,
        hist_filter,
        hist_list,
        hist_filtered_indices: RefCell::new(Vec::new()),
        fav_pl_combo,
        fav_list,
        acc,
        shorts,
        last_focus: Cell::new(HWND::default()),
        clipboard_prompt_open: Cell::new(false),
        url_refresh_in_flight: Cell::new(false),
        stream_request_id: Cell::new(0),
        url_check_tick: Cell::new(0),
        waiting_for_engine: RefCell::new(None),
        previous_tracks: RefCell::new(settings.play_history.clone()),
        update_last_milestone: Cell::new(0),
        last_window_title: RefCell::new(String::new()),
        lyr_title,
        lyr_artist,
        lyr_no_artist,
        lyr_auto_fetch,
        lyr_text,
        set_sidebar,
        set_pages,
        set_page_first_ctrl,
        set_active_page: Cell::new(0),
        set_lang,
        set_theme,
        set_search_mode,
        set_pref_audio_lang,
        set_comment_limit,
        set_top,
        set_tray,
        set_clipboard,
        set_auto_updates,
        set_search_suggestions,
        set_seek_interval,
        set_volume,
        set_volume_lbl,
        set_playback_rate,
        set_autoplay,
        set_auto_lyrics,
        set_remember_pos,
        set_sponsorblock,
        set_high_bitrate,
        set_spatial,
        set_eq,
        set_lossless,
        set_mono,
        set_normalize,
        set_vocal,
        set_bass,
        set_bass_lbl,
        set_verbosity,
        set_player_shortcuts,
        set_sfx,
        set_sfx_vol,
        set_sfx_vol_lbl,
        set_feat_checks,
        set_dl_dir,
        set_dl_fmt,
        set_cookies_path,
        help_text,
    };

    ui.refresh_history_list();
    ui.refresh_playlist_selector();
    ui.refresh_favorites_list();
    ui.refresh_player_flags();
    ui.refresh_favorite_button();
    ui.refresh_account_controls();
    ui
}

fn load_localized_doc(base: &str) -> String {
    let lang = i18n::current_language();
    let localized = paths::get_resource_path(&format!("docs/{}_{}.txt", base, lang));
    if let Ok(body) = fs::read_to_string(&localized) {
        return body;
    }
    let fallback = paths::get_resource_path(&format!("docs/{}_en.txt", base));
    fs::read_to_string(&fallback).unwrap_or_else(|_| format!("Documentation file docs/{}_en.txt not found.", base))
}

impl MainUi {
    fn set_status(&self, msg: &str) {
        set_text(self.status_bar, msg);
    }

    fn active_tab_key(&self) -> Option<&str> {
        let sel = unsafe { SendMessageW(self.tab_ctrl, TCM_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
        if sel >= 0 {
            self.tab_keys.get(sel as usize).map(|s| s.as_str())
        } else {
            None
        }
    }

    fn handle_player_keydown(&self, vk: usize) -> bool {
        if !self.player_shortcuts_enabled.get() {
            return false;
        }
        match self.active_tab_key() {
            Some("audio_player") => {}
            // The scrolling panel handles its other keys itself.
            Some("account") if unsafe { GetFocus() } == self.shorts.list
                && u8::try_from(vk).is_ok_and(|key| matches!(key, b'T' | b'I' | b'0'..=b'9')) => {}
            _ => return false,
        }
        unsafe {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            if ctrl || alt {
                return false;
            }
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let focused = GetFocus();
            let mut cls_buf = [0u16; 64];
            let cls_len = if !focused.0.is_null() {
                GetClassNameW(focused, &mut cls_buf) as usize
            } else {
                0
            };
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);

            if cls.eq_ignore_ascii_case("Edit") || cls.eq_ignore_ascii_case("ComboLBox") {
                return false;
            }
            if cls.eq_ignore_ascii_case("ComboBox")
                && SendMessageW(focused, CB_GETDROPPEDSTATE, WPARAM(0), LPARAM(0)).0 != 0
            {
                return false;
            }

            if vk == b'T' as usize {
                self.handle_command(CMD_SPEAK_TIME);
                return true;
            }
            if vk == b'I' as usize {
                self.handle_command(CMD_SPEAK_INFO);
                return true;
            }
            if !shift && (b'0' as usize..=b'9' as usize).contains(&vk) {
                let pct = ((vk - b'0' as usize) * 10) as i64;
                let announced = {
                    let st = self.state.lock().unwrap();
                    if let Some(vlc) = &st.vlc {
                        let len = vlc.get_length_ms();
                        if len > 0 {
                            let target = (len * pct) / 100;
                            vlc.set_time_ms(target);
                            Some(format!("{}%, {}", pct, format_time_ms(target)))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some(msg) = announced {
                    nvda::speak(&msg);
                }
                return true;
            }
            if vk == VK_LEFT.0 as usize || vk == VK_RIGHT.0 as usize {
                if focused == self.pl_seek || focused == self.pl_vol || focused == self.tab_ctrl {
                    return false;
                }
                self.handle_command(if vk == VK_LEFT.0 as usize { CMD_REWIND } else { CMD_FFWD });
                return true;
            }
            if vk == VK_UP.0 as usize || vk == VK_DOWN.0 as usize {
                if focused == self.pl_rate || focused == self.pl_device || focused == self.pl_audio_track {
                    return false;
                }
                self.handle_command(if vk == VK_UP.0 as usize { CMD_VOL_UP } else { CMD_VOL_DOWN });
                return true;
            }
            if vk == VK_SPACE.0 as usize {
                if cls.eq_ignore_ascii_case("Button") {
                    return false;
                }
                self.handle_command(CMD_PLAY_PAUSE);
                return true;
            }
        }
        false
    }

    /// Puts the focus back where it was, or on the main control of the open tab.
    fn restore_focus(&self) {
        let usable = |hwnd: HWND| unsafe {
            !hwnd.0.is_null() && IsWindow(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() && IsWindowEnabled(hwnd).as_bool()
        };
        let mut target = self.last_focus.get();
        if !usable(target) {
            target = self.active_tab_key().map(|key| self.primary_control_for_tab(key)).unwrap_or_default();
        }
        if usable(target) {
            unsafe {
                let _ = SetFocus(target);
            }
        }
    }

    fn primary_control_for_tab(&self, key: &str) -> HWND {
        match key {
            "youtube" => self.yt_query,
            "discovery" => self.disc_list,
            "radar" => self.radar_list,
            "audio_player" => self.pl_play_pause,
            "history" => self.hist_list,
            "favorites" => self.fav_list,
            "account" => self.first_account_control(),
            "lyrics" => self.lyr_title,
            "settings" => self.set_sidebar,
            "help" => self.help_text,
            _ => HWND::default(),
        }
    }

    fn switch_tab(&self, idx: usize, move_focus: bool) {
        if idx >= self.tab_panels.len() {
            return;
        }
        unsafe {
            SendMessageW(self.tab_ctrl, TCM_SETCURSEL, WPARAM(idx), LPARAM(0));
            for (i, &panel) in self.tab_panels.iter().enumerate() {
                if i != idx {
                    set_panel_active(panel, false);
                }
            }
            let active = self.tab_panels[idx];
            set_panel_active(active, true);
            let _ = SetWindowPos(active, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(active, None, true);
            let _ = UpdateWindow(active);
            let _ = InvalidateRect(self.tab_ctrl, None, true);
        }
        if let Some(key) = self.tab_keys.get(idx) {
            if key == "history" {
                self.refresh_history_list();
            } else if key == "favorites" {
                self.refresh_playlist_selector();
                self.refresh_favorites_list();
            } else if key == "settings" {
                self.sync_settings_to_ui();
            } else if key == "account" {
                self.open_account_tab();
            } else if key == "discovery" && !self.discovery_loaded.get() {
                self.discovery_loaded.set(true);
                self.load_discovery_combined();
            } else if key == "radar" && !self.radar_loaded.get() {
                let has_history = !self.state.lock().unwrap().settings.play_history.is_empty();
                if has_history {
                    self.radar_loaded.set(true);
                    self.refresh_radar();
                }
            }
            // Focus must not stay on a control of the tab that was just hidden.
            let focus_hidden = unsafe {
                let focused = GetFocus();
                !focused.0.is_null() && IsChild(self.hwnd, focused).as_bool() && !IsWindowVisible(focused).as_bool()
            };
            if move_focus || focus_hidden {
                let target = if !move_focus && key == "youtube" {
                    self.yt_results
                } else {
                    self.primary_control_for_tab(key)
                };
                if !target.0.is_null() {
                    unsafe {
                        let _ = SetFocus(target);
                    }
                }
            }
            let name = t(tab_display_name(key));
            nvda::speak_with(&name, NVDA_VERBOSITY_QUIET, true);
            if let Ok(st) = self.state.lock() {
                sound_fx::play(&st.settings, "tab_navigation");
            }
        }
    }

    /// Opens a tab by name, or explains how to show it.
    fn open_tab(&self, key: &str, hidden_message: &str) {
        match self.tab_keys.iter().position(|k| k == key) {
            Some(idx) => self.switch_tab(idx, true),
            None => nvda::speak(&t(hidden_message)),
        }
    }

    fn switch_settings_page(&self, idx: usize) {
        if idx >= self.set_pages.len() {
            return;
        }
        self.set_active_page.set(idx);
        unsafe {
            for (i, &pg) in self.set_pages.iter().enumerate() {
                if i != idx {
                    set_panel_active(pg, false);
                }
            }
            let active = self.set_pages[idx];
            set_panel_active(active, true);
            let _ = SetWindowPos(active, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(active, None, true);
            let _ = UpdateWindow(active);
        }
        // Retain keyboard focus in set_sidebar so Up/Down arrow navigation never steals focus.
        let cat_names = [
            "General",
            "Playback",
            "Audio & DSP",
            "Accessibility (NVDA)",
            "Sound Effects",
            "Features & Tabs",
            "Downloader & Cookies",
        ];
        if let Some(&name) = cat_names.get(idx) {
            nvda::speak_with(&t(name), NVDA_VERBOSITY_QUIET, true);
        }
        if let Ok(st) = self.state.lock() {
            sound_fx::play(&st.settings, "list_navigate");
        }
    }

    fn focus_active_settings_page(&self) {
        let idx = self.set_active_page.get();
        if let Some(&ctrl) = self.set_page_first_ctrl.get(idx) {
            if !ctrl.0.is_null() {
                unsafe {
                    let _ = SetFocus(ctrl);
                }
            }
        }
    }

    fn sync_settings_to_ui(&self) {
        let s = self.state.lock().unwrap().settings.clone();
        if let Some(i) = AVAILABLE_LANGUAGES.iter().position(|(c, _)| *c == s.language) {
            combobox_set_sel(self.set_lang, i);
        }
        combobox_set_sel(self.set_theme, if s.theme == THEME_DARK { 1 } else { 0 });
        combobox_set_sel(self.set_search_mode, if s.search_mode == "ytmusic" { 1 } else { 0 });
        let saved_lang = s.preferred_audio_language.trim().to_ascii_lowercase();
        let lang_idx = PREFERRED_AUDIO_LANG_OPTIONS
            .iter()
            .position(|(code, _)| *code == saved_lang)
            .unwrap_or(0);
        combobox_set_sel(self.set_pref_audio_lang, lang_idx);
        if let Some(i) = COMMENT_LIMIT_OPTIONS.iter().position(|&v| v == s.comment_fetch_limit) {
            combobox_set_sel(self.set_comment_limit, i);
        }
        checkbox_set(self.set_top, s.always_on_top);
        checkbox_set(self.set_tray, s.minimize_to_tray);
        checkbox_set(self.set_clipboard, s.monitor_clipboard_for_urls);
        checkbox_set(self.set_auto_updates, s.auto_check_updates);
        checkbox_set(self.set_search_suggestions, s.enable_search_suggestions);

        if let Some(i) = SEEK_INTERVAL_OPTIONS.iter().position(|(_, sec)| *sec == s.seek_interval) {
            combobox_set_sel(self.set_seek_interval, i);
        }
        trackbar_set_pos(self.set_volume, s.volume);
        set_text(self.set_volume_lbl, &format!("{} ({}%):", t("Volume"), s.volume));
        if let Some(i) = PLAYBACK_RATE_OPTIONS.iter().position(|(_, r)| (*r - s.playback_rate).abs() < 0.05) {
            combobox_set_sel(self.set_playback_rate, i);
        }
        checkbox_set(self.set_autoplay, s.autoplay_enabled);
        checkbox_set(self.pl_autoplay, s.autoplay_enabled);
        checkbox_set(self.set_auto_lyrics, s.auto_fetch_lyrics);
        checkbox_set(self.lyr_auto_fetch, s.auto_fetch_lyrics);
        checkbox_set(self.set_remember_pos, s.remember_playback_position);
        checkbox_set(self.set_sponsorblock, s.enable_sponsorblock);
        checkbox_set(self.set_high_bitrate, s.prefer_high_bitrate_audio);

        checkbox_set(self.set_spatial, s.spatial_audio_enabled);
        checkbox_set(self.set_eq, s.equalizer_enabled);
        checkbox_set(self.set_lossless, s.lossless_mode);
        checkbox_set(self.set_mono, s.mono_audio);
        checkbox_set(self.set_normalize, s.audio_normalization);
        checkbox_set(self.set_vocal, s.vocal_clarity_enabled);
        trackbar_set_pos(self.set_bass, s.bass_boost);
        set_text(self.set_bass_lbl, &format!("{} ({}%):", t("Bass Boost"), s.bass_boost));

        let verbs = [NVDA_VERBOSITY_OFF, NVDA_VERBOSITY_QUIET, NVDA_VERBOSITY_DEFAULT, NVDA_VERBOSITY_VERBOSE];
        if let Some(i) = verbs.iter().position(|&v| v == s.nvda_verbosity) {
            combobox_set_sel(self.set_verbosity, i);
        }
        checkbox_set(self.set_player_shortcuts, s.enable_player_shortcuts);

        checkbox_set(self.set_sfx, s.sound_effects_enabled);
        trackbar_set_pos(self.set_sfx_vol, s.sound_effects_volume);
        set_text(self.set_sfx_vol_lbl, &format!("{} ({}%):", t("Sound Effects Volume"), s.sound_effects_volume));

        for &(feat_id, cb) in &self.set_feat_checks {
            checkbox_set(cb, features::is_feature_enabled(&s, feat_id));
        }

        set_text(self.set_dl_dir, &s.download_dir);
        let fmts = ["mp3", "m4a", "opus", "flac", "wav"];
        if let Some(i) = fmts.iter().position(|&f| f == s.download_audio_format) {
            combobox_set_sel(self.set_dl_fmt, i);
        }
        let cookies_display = if !s.cookies_file_path.trim().is_empty() {
            s.cookies_file_path.clone()
        } else {
            s.effective_cookies_path()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        set_text(self.set_cookies_path, &cookies_display);
    }

    fn update_window_title(&self) {
        let desired = {
            let st = self.state.lock().unwrap();
            if let Some(track) = &st.current_track {
                let pstate = st
                    .vlc
                    .as_ref()
                    .map(|v| v.state())
                    .unwrap_or(PlayerState::NothingSpecial);
                match pstate {
                    PlayerState::Playing | PlayerState::Buffering | PlayerState::Opening => {
                        format!("{} - [Playing] {}", APP_NAME, track.title)
                    }
                    PlayerState::Paused => {
                        format!("{} - [Paused] {}", APP_NAME, track.title)
                    }
                    _ => format!("{} v{}", APP_NAME, APP_VERSION),
                }
            } else {
                format!("{} v{}", APP_NAME, APP_VERSION)
            }
        };
        let changed = {
            let mut last = self.last_window_title.borrow_mut();
            if *last != desired {
                *last = desired.clone();
                true
            } else {
                false
            }
        };
        if changed {
            set_text(self.hwnd, &desired);
        }
    }

    fn refresh_favorite_button(&self) {
        if self.pl_favorite.0.is_null() {
            return;
        }
        let is_fav = {
            let st = self.state.lock().unwrap();
            st.current_track
                .as_ref()
                .map(|cur| st.settings.favorites.iter().any(|f| f.url == cur.url))
                .unwrap_or(false)
        };
        set_text(
            self.pl_favorite,
            &t(if is_fav { "Favorited" } else { "Favorite" }),
        );
    }

    fn close_video_window(&self, vhwnd: HWND) {
        let was_active = self.video_hwnd.get() == Some(vhwnd);
        if was_active {
            self.video_hwnd.set(None);
        }
        let resume_info = {
            let mut st = self.state.lock().unwrap();
            let pos_ms = st
                .vlc
                .as_ref()
                .map(|v| v.get_time_ms())
                .filter(|&p| p > 0)
                .unwrap_or(st.last_known_pos_ms)
                .max(0);
            if let Some(vlc) = &st.vlc {
                vlc.set_hwnd(std::ptr::null_mut());
            }
            if was_active {
                if let Some(tr) = st.current_track.clone() {
                    st.settings.playback_positions.insert(tr.url.clone(), pos_ms);
                    Some(tr)
                } else {
                    None
                }
            } else {
                None
            }
        };
        unsafe {
            if IsWindow(vhwnd).as_bool() {
                let _ = DestroyWindow(vhwnd);
            }
        }
        if let Some(track) = resume_info {
            let (cookies, prefer_hi, preferred_lang) = {
                let st = self.state.lock().unwrap();
                (
                    st.settings.effective_cookies_path(),
                    st.settings.prefer_high_bitrate_audio,
                    st.settings.preferred_audio_language.clone(),
                )
            };
            let request_id = self.next_stream_request();
            self.url_refresh_in_flight.set(true);
            let tx = self.tx.clone();
            let hwnd_raw = self.hwnd.0 as isize;
            std::thread::spawn(move || {
                match ytdlp::resolve_stream_with_lang(
                    &track.url,
                    cookies.as_deref(),
                    prefer_hi,
                    false,
                    &preferred_lang,
                ) {
                    Ok(resolved) => {
                        Self::post_event_from_bg(
                            hwnd_raw,
                            &tx,
                            UiEvent::StreamResolved {
                                request_id,
                                track,
                                stream_url: resolved.stream_url,
                                video_audio_url: resolved.video_audio_url,
                                chapters: resolved.chapters,
                                audio_tracks: resolved.audio_tracks,
                                active_audio_track_id: resolved.active_audio_track_id,
                                user_agent: resolved.user_agent,
                                video_mode: false,
                            },
                        );
                    }
                    Err(e) => {
                        Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::StreamError { request_id, message: e });
                    }
                }
            });
            self.set_status(&t("Video window closed. Switched back to audio."));
            nvda::speak(&t("Video window closed. Switched back to audio."));
        }
    }

    fn trigger_suggestions_debounce(&self) {
        let enabled = {
            let st = self.state.lock().unwrap();
            st.settings.enable_search_suggestions
                && features::is_feature_enabled(&st.settings, features::FEATURE_SEARCH_SUGGESTIONS)
        };
        if !enabled {
            return;
        }
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_SUGGESTIONS_ID);
            SetTimer(self.hwnd, TIMER_SUGGESTIONS_ID, 300, None);
        }
    }

    fn fetch_suggestions_now(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_SUGGESTIONS_ID);
        }
        let q = get_text(self.yt_query).trim().to_string();
        if q.len() < 2 || is_youtube_url(&q) || q.starts_with('@') {
            self.state.lock().unwrap().search_suggestions.clear();
            if !self.yt_suggest_btn.0.is_null() {
                set_text(self.yt_suggest_btn, &t("Suggestions"));
            }
            return;
        }
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let list = innertube::search_suggestions(&q);
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::SuggestionsDone(list));
        });
    }

    fn open_suggestions_picker(&self) {
        let suggestions = self.state.lock().unwrap().search_suggestions.clone();
        if suggestions.is_empty() {
            let q = get_text(self.yt_query).trim().to_string();
            if q.len() >= 2 && !is_youtube_url(&q) {
                self.fetch_suggestions_now();
                nvda::speak(&t("Fetching search suggestions..."));
            } else {
                nvda::speak(&t("No search suggestions available."));
            }
            return;
        }
        if let Some(sel) = show_list_picker(
            self.hwnd,
            self.font,
            &t("Search Suggestions"),
            &t("Select a suggestion to search:"),
            &suggestions,
        ) {
            if let Some(chosen) = suggestions.get(sel) {
                set_text(self.yt_query, chosen);
                self.start_search(false);
            }
        }
    }

    fn load_discovery_combined(&self) {
        set_text(self.disc_status, &t("Loading Discovery charts and new releases..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let charts = innertube::fetch_top_charts("ZZ");
            let charts_failed = charts.is_err();
            let mut merged = charts.unwrap_or_default();
            let mut seen: HashSet<String> = merged.iter().map(|t| t.url.clone()).collect();
            for item in innertube::fetch_new_releases().unwrap_or_default() {
                if seen.insert(item.url.clone()) {
                    merged.push(item);
                }
            }
            let event = if charts_failed && merged.is_empty() {
                UiEvent::DiscoveryChartsFailed
            } else {
                UiEvent::DiscoveryDone(merged)
            };
            Self::post_event_from_bg(hwnd_raw, &tx, event);
        });
    }

    fn refresh_radar(&self) {
        let (seeds, played_urls, played_ids) = {
            let st = self.state.lock().unwrap();
            let history = &st.settings.play_history;
            let mut played_urls = HashSet::new();
            let mut played_ids = HashSet::new();
            for item in history {
                if !item.url.is_empty() {
                    played_urls.insert(item.url.clone());
                }
                if let Some(vid) = get_youtube_video_id(&item.url) {
                    played_ids.insert(vid);
                }
            }
            let mut seeds: Vec<String> = Vec::new();
            let mut seen_artists: HashSet<String> = HashSet::new();
            for item in history.iter().rev().take(20) {
                if let Some(vid) = get_youtube_video_id(&item.url) {
                    let artist_key = item.uploader.trim().to_ascii_lowercase();
                    if (artist_key.is_empty() || seen_artists.insert(artist_key))
                        && !seeds.contains(&vid)
                    {
                        seeds.push(vid);
                        if seeds.len() >= 4 {
                            break;
                        }
                    }
                }
            }
            if seeds.is_empty() {
                for item in history.iter().rev().take(20) {
                    if let Some(vid) = get_youtube_video_id(&item.url) {
                        if !seeds.contains(&vid) {
                            seeds.push(vid);
                            if seeds.len() >= 4 {
                                break;
                            }
                        }
                    }
                }
            }
            (seeds, played_urls, played_ids)
        };
        if seeds.is_empty() {
            set_text(
                self.radar_status,
                &t("Play at least one YouTube track first to build Radar recommendations."),
            );
            return;
        }
        set_text(self.radar_status, &t("Refreshing Radar recommendations..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let mut merged: Vec<TrackItem> = Vec::new();
            let mut seen_new: HashSet<String> = HashSet::new();
            for vid in seeds {
                if let Ok(items) = innertube::fetch_related(&vid) {
                    for it in items {
                        let it_vid = get_youtube_video_id(&it.url).unwrap_or_default();
                        if played_urls.contains(&it.url)
                            || (!it_vid.is_empty() && played_ids.contains(&it_vid))
                        {
                            continue;
                        }
                        let dedup_key = if !it_vid.is_empty() { it_vid } else { it.url.clone() };
                        if seen_new.insert(dedup_key) {
                            merged.push(it);
                        }
                    }
                }
            }
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::RadarDone(merged));
        });
    }

    fn copy_selected_track_link(&self, src: HWND) -> bool {
        if !self.is_track_listbox(src) {
            return false;
        }
        let Some(idx) = listbox_get_sel(src) else {
            return false;
        };
        let Some(track) = self.resolve_track_for_listbox(src, idx) else {
            return false;
        };
        if copy_text_to_clipboard(&track.url) {
            nvda::speak(&t("Link copied to clipboard"));
            return true;
        }
        false
    }

    fn is_playlist_url(query: &str) -> bool {
        let low = query.trim().to_ascii_lowercase();
        is_youtube_url(query) && (low.contains("/playlist") || low.contains("list="))
    }

    fn is_channel_query(query: &str) -> bool {
        let q = query.trim();
        if q.starts_with('@') && q.len() > 1 && !q.contains(' ') {
            return true;
        }
        if q.starts_with("UC")
            && q.len() == 24
            && q.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return true;
        }
        if is_youtube_url(q) {
            let low = q.to_ascii_lowercase();
            return low.contains("/@")
                || low.contains("/channel/")
                || low.contains("/c/")
                || low.contains("/user/");
        }
        false
    }

    fn load_channel_videos(&self, channel_id: String, continuation: Option<String>, append: bool) {
        if !append {
            let mut st = self.state.lock().unwrap();
            st.channel_active_id = Some(channel_id.clone());
            st.channel_continuation = None;
            st.search_continuation = None;
        }
        set_text(
            self.yt_status,
            &t(if append {
                "Loading more channel videos..."
            } else {
                "Loading channel videos..."
            }),
        );
        self.set_status(&t("Loading channel videos..."));
        nvda::speak(&t("Loading channel videos"));

        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            match innertube::fetch_channel_videos_paged(&channel_id, continuation.as_deref()) {
                Ok((items, next_cont)) => Self::post_event_from_bg(
                    hwnd_raw,
                    &tx,
                    UiEvent::ChannelDone {
                        items,
                        continuation: next_cont,
                        append,
                    },
                ),
                Err(e) => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::SearchError(e)),
            }
        });
    }

    fn post_event_from_bg(hwnd_raw: isize, tx: &mpsc::Sender<UiEvent>, ev: UiEvent) {
        let _ = tx.send(ev);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_EVENT, WPARAM(0), LPARAM(0));
        }
    }

    fn start_search(&self, append: bool) {
        if append {
            let channel_page = {
                let st = self.state.lock().unwrap();
                match (&st.channel_active_id, &st.channel_continuation) {
                    (Some(cid), Some(cont)) => Some((cid.clone(), cont.clone())),
                    _ => None,
                }
            };
            if let Some((cid, cont)) = channel_page {
                self.load_channel_videos(cid, Some(cont), true);
                return;
            }
        }

        let query = get_text(self.yt_query).trim().to_string();
        if query.is_empty() {
            show_error(self.hwnd, &t("Search"), &t("Please enter a search query or YouTube URL."));
            return;
        }

        if !append {
            // 1. Playlist URL detection (list= / /playlist)
            if Self::is_playlist_url(&query) {
                {
                    let mut st = self.state.lock().unwrap();
                    st.channel_active_id = None;
                    st.channel_continuation = None;
                    st.search_continuation = None;
                }
                set_text(self.yt_status, &t("Loading YouTube playlist, please wait..."));
                self.set_status(&t("Loading playlist..."));
                nvda::speak(&t("Loading playlist"));
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || match innertube::fetch_playlist_items(&query) {
                    Ok(items) => Self::post_event_from_bg(
                        hwnd_raw,
                        &tx,
                        UiEvent::SearchDone {
                            items,
                            continuation: None,
                            append: false,
                        },
                    ),
                    Err(err) => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::SearchError(err)),
                });
                return;
            }

            // 2. Channel handle / UC... / channel URL detection
            if Self::is_channel_query(&query) {
                self.load_channel_videos(query, None, false);
                return;
            }

            // 3. Direct single YouTube video URL playback shortcut
            if is_youtube_url(&query) {
                let vid = get_youtube_video_id(&query).unwrap_or_default();
                let track = TrackItem {
                    id: vid,
                    title: query.clone(),
                    uploader: "YouTube".to_string(),
                    url: query,
                    duration: 0,
                    duration_string: String::new(),
                    channel_id: String::new(),
                    channel_url: String::new(),
                    timestamp: String::new(),
                    source: "youtube".to_string(),
                };
                self.play_track(track, false);
                return;
            }
        }

        let mode_idx = unsafe { SendMessageW(self.yt_mode, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
        let use_ytmusic = mode_idx == 1;
        let cont = if append {
            self.state.lock().unwrap().search_continuation.clone()
        } else {
            None
        };
        if append && cont.is_none() {
            nvda::speak(&t("No more results available."));
            return;
        }

        {
            let mut st = self.state.lock().unwrap();
            st.settings.search_mode = if use_ytmusic { "ytmusic".into() } else { "youtube".into() };
            if !append {
                st.channel_active_id = None;
                st.channel_continuation = None;
                st.settings.youtube_search_history.retain(|h| h != &query);
                st.settings.youtube_search_history.push(query.clone());
                if st.settings.youtube_search_history.len() > MAX_YT_SEARCH_HISTORY_ITEMS {
                    let drop_cnt = st.settings.youtube_search_history.len() - MAX_YT_SEARCH_HISTORY_ITEMS;
                    st.settings.youtube_search_history.drain(0..drop_cnt);
                }
                save_settings(&st.settings);
            }
        }

        set_text(self.yt_status, &t("Searching, please wait..."));
        self.set_status(&t("Searching..."));
        nvda::speak(&t("Searching"));

        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = if use_ytmusic && !append {
                innertube::search_ytmusic(&query)
            } else {
                innertube::search_youtube(&query, cont.as_deref())
            };
            match res {
                Ok((items, continuation)) => {
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::SearchDone { items, continuation, append });
                }
                Err(err) => {
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::SearchError(err));
                }
            }
        });
    }

    fn next_stream_request(&self) -> u64 {
        let next = self.stream_request_id.get().wrapping_add(1);
        self.stream_request_id.set(next);
        next
    }

    /// Plays a track the user picked, which also ends Radio mode.
    fn play_track(&self, track: TrackItem, video_mode: bool) {
        self.state.lock().unwrap().radio_mode = false;
        self.play_track_at(track, video_mode || self.video_hwnd.get().is_some(), None);
    }

    fn play_track_at(&self, mut track: TrackItem, video_mode: bool, resume_ms: Option<i64>) {
        track.timestamp = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let video_id = get_youtube_video_id(&track.url);
        let request_id = self.next_stream_request();
        self.url_refresh_in_flight.set(false);
        let (prefer_hi, auto_lyrics, enable_sb, preferred_lang) = {
            let mut st = self.state.lock().unwrap();
            let was_short = st.is_short;
            if let Some(last) = st.current_track.as_ref().filter(|last| !was_short && last.url != track.url) {
                remember_previous_track(&mut self.previous_tracks.borrow_mut(), last);
            }
            st.begin_track(&track, video_mode, resume_ms);
            st.related_loading = video_id.is_some();

            st.settings.play_history.retain(|h| h.url != track.url);
            st.settings.play_history.push(track.clone());
            save_settings(&st.settings);

            (
                st.settings.prefer_high_bitrate_audio,
                st.settings.auto_fetch_lyrics,
                st.settings.enable_sponsorblock,
                st.settings.preferred_audio_language.clone(),
            )
        };

        if !self.pl_play_pause.0.is_null() {
            set_text(self.pl_play_pause, &t("Play / Pause"));
        }
        self.refresh_favorite_button();
        self.refresh_history_list();
        self.refresh_audio_tracks_ui();
        listbox_clear(self.yt_related);
        self.update_window_title();

        // YouTube / online stream resolution in background thread.
        self.set_status(&tf("Loading {}...", &[&track.title]));
        set_text(self.pl_title, &tf("Loading: {}", &[&track.title]));
        nvda::speak(&tf("Loading {}", &[&track.title]));

        self.resolve_track(request_id, track.clone(), video_mode);
        let hwnd_raw = self.hwnd.0 as isize;

        // Parallel fetch: Related videos, SponsorBlock segments, Auto-lyrics.
        if let Some(vid) = video_id {
            let tx_rel = self.tx.clone();
            let vid_rel = vid.clone();
            let related_url = track.url.clone();
            std::thread::spawn(move || {
                let items = innertube::fetch_related(&vid_rel).unwrap_or_default();
                Self::post_event_from_bg(hwnd_raw, &tx_rel, UiEvent::RelatedDone(related_url, items));
            });

            if enable_sb {
                let tx_sb = self.tx.clone();
                let segment_url = track.url.clone();
                std::thread::spawn(move || {
                    let segs = sponsorblock::fetch_segments(&vid);
                    Self::post_event_from_bg(hwnd_raw, &tx_sb, UiEvent::SponsorSegments(segment_url, segs));
                });
            }
        }

        // A pasted link has no title yet. Its lyrics are searched once the title is known.
        if auto_lyrics && has_real_title(&track) {
            self.start_lyrics_search(track.title.clone(), track.uploader.clone());
        }

        // Pure-Rust pre-warming for the next 1 queued item only.
        let next_url: Option<String> = {
            let st = self.state.lock().unwrap();
            st.queue.front().map(|t| t.url.clone())
        };
        if let Some(u) = next_url {
            ytdlp::prebuffer_async_with_lang(u, None, prefer_hi, preferred_lang);
        }
    }

    /// Finds the stream of a track in the background and then starts it.
    fn resolve_track(&self, request_id: u64, track: TrackItem, video_mode: bool) {
        let (cookies, prefer_hi, preferred_lang) = {
            let st = self.state.lock().unwrap();
            (
                st.settings.effective_cookies_path(),
                st.settings.prefer_high_bitrate_audio,
                st.settings.preferred_audio_language.clone(),
            )
        };
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let announce_account =
                || Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::StreamNeedsAccount { request_id });
            match ytdlp::resolve_stream_notify(
                &track.url,
                cookies.as_deref(),
                prefer_hi || video_mode,
                video_mode,
                &preferred_lang,
                announce_account,
            ) {
                Ok(resolved) => {
                    let mut updated = track;
                    if updated.title.starts_with("http") || updated.title.is_empty() {
                        updated.title = resolved.title;
                    }
                    if updated.uploader.is_empty() || updated.uploader == "YouTube" {
                        updated.uploader = resolved.uploader;
                    }
                    if resolved.duration_secs > 0 {
                        updated.duration = resolved.duration_secs;
                    }
                    Self::post_event_from_bg(
                        hwnd_raw,
                        &tx,
                        UiEvent::StreamResolved {
                            request_id,
                            track: updated,
                            stream_url: resolved.stream_url,
                            video_audio_url: resolved.video_audio_url,
                            chapters: resolved.chapters,
                            audio_tracks: resolved.audio_tracks,
                            active_audio_track_id: resolved.active_audio_track_id,
                            user_agent: resolved.user_agent,
                            video_mode,
                        },
                    );
                }
                Err(e) => {
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::StreamError { request_id, message: e });
                }
            }
        });
    }

    fn search_lyrics_from_ui(&self) {
        let title = get_text(self.lyr_title).trim().to_string();
        let no_artist = checkbox_get(self.lyr_no_artist);
        let artist = if no_artist {
            String::new()
        } else {
            get_text(self.lyr_artist).trim().to_string()
        };

        if title.is_empty() {
            show_error(self.hwnd, &t("Lyrics"), &t("Please enter a song title."));
            unsafe {
                let _ = SetFocus(self.lyr_title);
            }
            return;
        }
        if !no_artist && artist.is_empty() {
            show_error(
                self.hwnd,
                &t("Lyrics"),
                &t("Please enter an artist name or check 'I don't know artist name'."),
            );
            unsafe {
                let _ = SetFocus(self.lyr_artist);
            }
            return;
        }

        if no_artist {
            {
                let mut st = self.state.lock().unwrap();
                st.current_lyrics = None;
            }
            set_text(self.lyr_text, &t("Searching matching songs, please wait..."));
            self.set_status(&t("Searching lyrics candidates..."));
            nvda::speak(&t("Searching lyrics..."));
            let tx = self.tx.clone();
            let hwnd_raw = self.hwnd.0 as isize;
            std::thread::spawn(move || {
                let res = lyrics::search_lyrics_candidates(&title);
                Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::LyricsCandidatesDone(res));
            });
        } else {
            self.start_lyrics_search(title, artist);
        }
    }

    fn start_lyrics_search(&self, title: String, artist: String) {
        checkbox_set(self.lyr_no_artist, false);
        if !self.lyr_artist.0.is_null() {
            unsafe {
                let _ = EnableWindow(self.lyr_artist, true);
            }
        }
        set_text(self.lyr_title, &title);
        set_text(self.lyr_artist, &artist);
        set_text(self.lyr_text, &t("Searching lyrics, please wait..."));
        nvda::speak(&t("Searching lyrics..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = lyrics::search_lyrics(&title, &artist);
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::LyricsDone(res));
        });
    }

    fn refresh_audio_tracks_ui(&self) {
        if self.pl_audio_track.0.is_null() {
            return;
        }
        let (labels, active_idx) = {
            let st = self.state.lock().unwrap();
            if st.audio_tracks.is_empty() {
                (vec![t("Default")], 0usize)
            } else {
                let labels: Vec<String> = st.audio_tracks.iter().map(audio_track_label).collect();
                let active = st
                    .audio_tracks
                    .iter()
                    .position(|tr| tr.id == st.active_audio_track_id)
                    .unwrap_or(0);
                (labels, active)
            }
        };
        combobox_clear(self.pl_audio_track);
        for lbl in &labels {
            combobox_add(self.pl_audio_track, lbl);
        }
        combobox_set_sel(self.pl_audio_track, active_idx);
    }

    fn switch_audio_track_by_index(&self, idx: usize) {
        let (track, ua, already_active, video_id) = {
            let st = self.state.lock().unwrap();
            let Some(tr) = st.audio_tracks.get(idx).cloned() else {
                return;
            };
            let same = tr.id == st.active_audio_track_id;
            let video_id = st.current_track.as_ref().and_then(|t| get_youtube_video_id(&t.url));
            (tr, st.current_stream_user_agent.clone(), same, video_id.unwrap_or_default())
        };
        if already_active {
            nvda::speak(&tf("Audio track: {}", &[&audio_track_label(&track)]));
            return;
        }

        let new_url = ytdlp::proxy_audio_track(&track, &ua, &video_id);
        let res = {
            let mut st = self.state.lock().unwrap();
            let pos_ms = st
                .vlc
                .as_ref()
                .map(|v| v.get_time_ms())
                .filter(|&p| p > 0)
                .unwrap_or(st.last_known_pos_ms)
                .max(0);
            let lossless = st.settings.lossless_mode;
            // The Video Player window keeps its picture and only gets another sound.
            let picture = st.current_stream_url.clone().filter(|_| st.current_video_audio_url.is_some());
            let r = match st.vlc.as_mut() {
                Some(vlc) => match &picture {
                    Some(picture) => vlc.load_and_play_at(picture, lossless, true, pos_ms, &ua, Some(&new_url)),
                    None => vlc.load_and_play_at(&new_url, lossless, false, pos_ms, &ua, None),
                },
                None => Err(t("Audio engine is not ready.")),
            };
            if r.is_ok() {
                st.active_audio_track_id = track.id.clone();
                st.last_known_pos_ms = pos_ms;
                st.stream_progress_at = Some(Instant::now());
                if picture.is_some() {
                    st.current_video_audio_url = Some(new_url);
                    st.video_resume_target = (pos_ms > 1500).then_some((pos_ms, None));
                } else {
                    st.current_stream_url = Some(new_url);
                    st.active_stream_raw_url = Some(track.url.clone());
                }
                if let Some(current) = st.current_track.as_ref() {
                    self.audio_track_choices.borrow_mut().insert(current.url.clone(), track.clone());
                }
            }
            r
        };

        match res {
            Ok(()) => {
                combobox_set_sel(self.pl_audio_track, idx);
                let msg = tf("Audio track: {}", &[&audio_track_label(&track)]);
                self.set_status(&msg);
                nvda::speak(&msg);
            }
            Err(e) => {
                self.set_status(&e);
                show_error(self.hwnd, &t("Audio Track"), &e);
            }
        }
    }

    fn play_next_in_queue(&self, auto_ended: bool) {
        if self.state.lock().unwrap().is_short {
            if auto_ended {
                self.on_short_ended();
            } else {
                self.scroll_shorts(true);
            }
            return;
        }
        let next = {
            let mut st = self.state.lock().unwrap();
            if st.radio_mode && st.queue.is_empty() && st.related_loading && auto_ended {
                st.radio_waiting_for_related = true;
                st.is_track_ended = true;
                return;
            }
            if auto_ended && !st.radio_mode && st.settings.repeat_mode == REPEAT_MODE_ONE {
                st.current_track.clone()
            } else if !st.queue.is_empty() {
                let chosen = if st.settings.shuffle_mode {
                    let idx = rand::thread_rng().gen_range(0..st.queue.len());
                    st.queue.remove(idx)
                } else {
                    st.queue.pop_front()
                };
                if st.settings.repeat_mode == REPEAT_MODE_ALL {
                    if let Some(cur) = st.current_track.clone() {
                        st.queue.push_back(cur);
                    }
                }
                chosen
            } else if st.radio_mode && !st.related_videos.is_empty() {
                take_fresh_track(&mut st.related_videos, &self.previous_tracks.borrow())
            } else if st.settings.autoplay_enabled || st.settings.repeat_mode == REPEAT_MODE_ALL {
                let cur_url = st.current_track.as_ref().map(|t| t.url.clone());
                let from_results = if let Some(ref u) = cur_url {
                    st.search_results
                        .iter()
                        .position(|t| &t.url == u)
                        .and_then(|pos| {
                            let len = st.search_results.len();
                            if st.settings.shuffle_mode && len > 1 {
                                let mut idx = rand::thread_rng().gen_range(0..len);
                                if idx == pos {
                                    idx = (pos + 1) % len;
                                }
                                st.search_results.get(idx).cloned()
                            } else if pos + 1 < len {
                                st.search_results.get(pos + 1).cloned()
                            } else if st.settings.repeat_mode == REPEAT_MODE_ALL && len > 0 {
                                st.search_results.first().cloned()
                            } else {
                                None
                            }
                        })
                } else {
                    None
                };
                if from_results.is_some() {
                    from_results
                } else if st.settings.autoplay_enabled && !st.related_videos.is_empty() {
                    take_fresh_track(&mut st.related_videos, &self.previous_tracks.borrow())
                } else if !st.radio_mode && st.settings.repeat_mode == REPEAT_MODE_ALL {
                    st.current_track.clone()
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(track) = next {
            let restart = {
                let st = self.state.lock().unwrap();
                st.radio_mode || (auto_ended && st.current_track.as_ref().is_some_and(|current| current.url == track.url))
            };
            self.play_track_at(track, self.video_hwnd.get().is_some(), restart.then_some(0));
        } else if auto_ended {
            {
                let mut st = self.state.lock().unwrap();
                st.is_track_ended = true;
            }
            if !self.pl_play_pause.0.is_null() {
                set_text(self.pl_play_pause, &t("Replay"));
            }
            self.update_window_title();
            self.set_status(&t("Playback finished. Press Play / Pause to replay."));
            nvda::speak(&t("Playback finished"));
        } else {
            nvda::speak(&t("Queue is empty"));
        }
    }

    fn refresh_history_list(&self) {
        if self.hist_list.0.is_null() {
            return;
        }
        let filter = if !self.hist_filter.0.is_null() {
            get_text(self.hist_filter).trim().to_ascii_lowercase()
        } else {
            String::new()
        };
        let selected = listbox_get_sel(self.hist_list);
        listbox_clear(self.hist_list);
        let mut indices = Vec::new();
        let rows: Vec<String> = {
            let st = self.state.lock().unwrap();
            let mut out = Vec::new();
            for (orig_idx, item) in st.settings.play_history.iter().enumerate().rev() {
                if !filter.is_empty()
                    && !item.title.to_ascii_lowercase().contains(&filter)
                    && !item.uploader.to_ascii_lowercase().contains(&filter)
                {
                    continue;
                }
                indices.push(orig_idx);
                out.push(format!("{} - {} ({})", item.title, item.uploader, item.timestamp));
            }
            out
        };
        *self.hist_filtered_indices.borrow_mut() = indices;
        if rows.is_empty() {
            listbox_add(
                self.hist_list,
                &t(if filter.is_empty() {
                    "No playback history yet."
                } else {
                    "No matching history entries."
                }),
            );
            return;
        }
        for row in &rows {
            listbox_add(self.hist_list, row);
        }
        if let Some(idx) = selected {
            listbox_set_sel(self.hist_list, idx.min(rows.len() - 1));
        }
    }

    /// Fills in what YouTube told about a track that was played from a pasted link.
    fn update_history_entry(&self, track: &TrackItem) {
        let (changed, search_lyrics) = {
            let mut st = self.state.lock().unwrap();
            let auto_lyrics = st.settings.auto_fetch_lyrics;
            let Some(entry) = st.settings.play_history.iter_mut().rev().find(|entry| entry.url == track.url) else {
                return;
            };
            let had_title = has_real_title(entry);
            let changed = entry.title != track.title || entry.uploader != track.uploader || entry.duration != track.duration;
            if changed {
                entry.title = track.title.clone();
                entry.uploader = track.uploader.clone();
                entry.duration = track.duration;
                save_settings_debounced(&st.settings);
            }
            (changed, auto_lyrics && !had_title && has_real_title(track))
        };
        if changed {
            self.refresh_history_list();
        }
        if search_lyrics {
            self.start_lyrics_search(track.title.clone(), track.uploader.clone());
        }
    }

    fn refresh_playlist_selector(&self) {
        if self.fav_pl_combo.0.is_null() {
            return;
        }
        let (names, active_name) = {
            let mut st = self.state.lock().unwrap();
            let names = st.playlists.names();
            if let Some(ref active) = st.active_playlist_name {
                if !names.iter().any(|n| n == active) {
                    st.active_playlist_name = None;
                }
            }
            (names, st.active_playlist_name.clone())
        };
        combobox_clear(self.fav_pl_combo);
        combobox_add(self.fav_pl_combo, &t("Favorites"));
        let mut sel = 0usize;
        for (i, name) in names.iter().enumerate() {
            combobox_add(self.fav_pl_combo, name);
            if active_name.as_deref() == Some(name.as_str()) {
                sel = i + 1;
            }
        }
        combobox_set_sel(self.fav_pl_combo, sel);
    }

    fn refresh_favorites_list(&self) {
        if self.fav_list.0.is_null() {
            return;
        }
        let selected = listbox_get_sel(self.fav_list);
        listbox_clear(self.fav_list);
        let (items, is_playlist) = {
            let st = self.state.lock().unwrap();
            if let Some(ref pl_name) = st.active_playlist_name {
                (st.playlists.tracks(pl_name), true)
            } else {
                (st.settings.favorites.clone(), false)
            }
        };
        if items.is_empty() {
            listbox_add(
                self.fav_list,
                &t(if is_playlist {
                    "This playlist is empty. Right-click any track to add it."
                } else {
                    "No favorites saved yet."
                }),
            );
            return;
        }
        for item in &items {
            listbox_add(self.fav_list, &format!("{} - {}", item.title, item.uploader));
        }
        if let Some(idx) = selected {
            listbox_set_sel(self.fav_list, idx.min(items.len() - 1));
        }
    }

    fn refresh_player_flags(&self) {
        if self.pl_flags.0.is_null() {
            return;
        }
        let st = self.state.lock().unwrap();
        let s = &st.settings;
        let rep = match s.repeat_mode {
            REPEAT_MODE_ONE => t("One"),
            REPEAT_MODE_ALL => t("All"),
            _ => t("Off"),
        };
        let ab = match (st.loop_a_ms, st.loop_b_ms) {
            (Some(a), Some(b)) => format!("A-B {}-{}", format_time_ms(a), format_time_ms(b)),
            (Some(a), None) => format!("A: {}", format_time_ms(a)),
            _ => t("A-B Off"),
        };
        let on_txt = t("On");
        let off_txt = t("Off");
        let spatial_label = if s.spatial_audio_enabled {
            s.spatial_audio_preset.clone()
        } else {
            off_txt.clone()
        };
        let line = tf(
            "Spatial: {} | EQ: {} | Bass: {}% | Vocal: {} | Mono: {} | Lossless: {} | Repeat: {} | Shuffle: {} | {}",
            &[
                &spatial_label,
                if s.equalizer_enabled { &on_txt } else { &off_txt },
                &s.bass_boost,
                if s.vocal_clarity_enabled { &on_txt } else { &off_txt },
                if s.mono_audio { &on_txt } else { &off_txt },
                if s.lossless_mode { &on_txt } else { &off_txt },
                &rep,
                if s.shuffle_mode { &on_txt } else { &off_txt },
                &ab,
            ],
        );
        set_text(self.pl_flags, &line);
    }

    fn process_events(&self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::VlcReady(res) => {
                    match res {
                        Ok(vlc) => {
                            let devices = vlc.list_audio_devices();
                            let selected_idx = {
                                let mut st = self.state.lock().unwrap();
                                st.vlc = Some(vlc);
                                st.audio_devices = devices.clone();
                                st.sync_dsp_from_settings();
                                let saved = st.settings.audio_output_device.clone();
                                if !saved.is_empty() {
                                    if let Some(idx) = devices
                                        .iter()
                                        .position(|d| d.id == saved || d.description == saved)
                                    {
                                        let dev = &devices[idx];
                                        if let Some(v) = &st.vlc {
                                            v.set_audio_device_with_name(&dev.id, &dev.description);
                                        }
                                        idx + 1
                                    } else {
                                        if let Some(v) = &st.vlc {
                                            v.set_audio_device_with_name(&saved, &saved);
                                        }
                                        0
                                    }
                                } else {
                                    0
                                }
                            };
                            if !self.pl_device.0.is_null() {
                                unsafe {
                                    SendMessageW(self.pl_device, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
                                    SendMessageW(self.pl_device, CB_ADDSTRING, WPARAM(0), LPARAM(wide(&t("System Default")).as_ptr() as isize));
                                    for d in &devices {
                                        SendMessageW(self.pl_device, CB_ADDSTRING, WPARAM(0), LPARAM(wide(&d.description).as_ptr() as isize));
                                    }
                                    SendMessageW(self.pl_device, CB_SETCURSEL, WPARAM(selected_idx), LPARAM(0));
                                }
                            }
                            self.set_status(&t("Audio engine ready."));
                        }
                        Err(e) => {
                            self.state.lock().unwrap().vlc_error = Some(e.clone());
                            self.set_status(&tf("Degraded mode: {}", &[&e]));
                        }
                    }
                    if let Some(waiting) = self.waiting_for_engine.take() {
                        let _ = self.tx.send(waiting);
                    }
                }
                UiEvent::AccountSignInStep(code) => self.on_account_sign_in_step(code.as_deref()),
                UiEvent::AccountOpenBrowser(page) => open_url_in_browser(&page),
                UiEvent::AccountSignIn(result) => self.on_account_sign_in(result),
                UiEvent::AccountPage { request_id, append, result } => {
                    self.on_account_page(request_id, append, result);
                }
                UiEvent::AccountActionDone { track, action, result } => {
                    self.on_account_action(track, action, result);
                }
                UiEvent::AccountPlayAll(result) => self.on_account_play_all(result),
                UiEvent::ShortReady { generation, result } => self.on_short_ready(generation, result),
                UiEvent::AccountSaveTargets { track, result } => self.on_account_save_targets(track, result),
                UiEvent::SuggestionsDone(list) => {
                    let count = list.len();
                    self.state.lock().unwrap().search_suggestions = list;
                    if !self.yt_suggest_btn.0.is_null() {
                        if count > 0 {
                            set_text(
                                self.yt_suggest_btn,
                                &format!("{} ({})", t("Suggestions"), count),
                            );
                        } else {
                            set_text(self.yt_suggest_btn, &t("Suggestions"));
                        }
                    }
                }
                UiEvent::ChannelDone { items, continuation, append } => {
                    {
                        let mut st = self.state.lock().unwrap();
                        if !append {
                            st.search_results.clear();
                            listbox_clear(self.yt_results);
                        }
                        for item in &items {
                            listbox_add(
                                self.yt_results,
                                &format!(
                                    "{} - {} [{}]",
                                    item.title,
                                    item.uploader,
                                    if item.duration_string.is_empty() {
                                        format_duration(Some(item.duration))
                                    } else {
                                        item.duration_string.clone()
                                    }
                                ),
                            );
                        }
                        st.search_results.extend(items);
                        st.channel_continuation = continuation;
                    }
                    let count = self.state.lock().unwrap().search_results.len();
                    let msg = if count == 0 {
                        t("No channel videos found.")
                    } else {
                        tf("Loaded {} channel videos.", &[&count])
                    };
                    set_text(self.yt_status, &msg);
                    self.set_status(&msg);
                    nvda::speak(&msg);
                    if count > 0 && !append {
                        listbox_set_sel(self.yt_results, 0);
                        unsafe {
                            let _ = SetFocus(self.yt_results);
                        }
                    }
                }
                UiEvent::SearchDone { items, continuation, append } => {
                    {
                        let mut st = self.state.lock().unwrap();
                        if !append {
                            st.search_results.clear();
                            listbox_clear(self.yt_results);
                        }
                        for item in &items {
                            listbox_add(
                                self.yt_results,
                                &format!(
                                    "{} - {} [{}]",
                                    item.title,
                                    item.uploader,
                                    if item.duration_string.is_empty() {
                                        format_duration(Some(item.duration))
                                    } else {
                                        item.duration_string.clone()
                                    }
                                ),
                            );
                        }
                        st.search_results.extend(items);
                        st.search_continuation = continuation;
                    }
                    let (count, prebuffer_url, prefer_hi, preferred_lang) = {
                        let st = self.state.lock().unwrap();
                        let url = if !append {
                            st.search_results.first().map(|t| t.url.clone())
                        } else {
                            None
                        };
                        (
                            st.search_results.len(),
                            url,
                            st.settings.prefer_high_bitrate_audio,
                            st.settings.preferred_audio_language.clone(),
                        )
                    };
                    if let Some(u) = prebuffer_url {
                        ytdlp::prebuffer_async_with_lang(u, None, prefer_hi, preferred_lang);
                    }
                    let msg = if count == 0 {
                        t("No results found.")
                    } else {
                        tf("Found {} results.", &[&count])
                    };
                    set_text(self.yt_status, &msg);
                    self.set_status(&msg);
                    nvda::speak(&msg);
                    if count > 0 && !append {
                        listbox_set_sel(self.yt_results, 0);
                        unsafe { let _ = SetFocus(self.yt_results); }
                    }
                }
                UiEvent::SearchError(err) => {
                    set_text(self.yt_status, &err);
                    self.set_status(&err);
                    nvda::speak(&err);
                }
                UiEvent::RelatedDone(url, items) => {
                    if self.state.lock().unwrap().current_track.as_ref().is_none_or(|track| track.url != url) {
                        continue;
                    }
                    listbox_clear(self.yt_related);
                    for it in &items {
                        listbox_add(self.yt_related, &format!("{} - {}", it.title, it.uploader));
                    }
                    let advance_radio = {
                        let mut st = self.state.lock().unwrap();
                        st.related_videos = items;
                        st.related_loading = false;
                        std::mem::take(&mut st.radio_waiting_for_related)
                    };
                    if advance_radio {
                        self.play_next_in_queue(true);
                    }
                }
                UiEvent::DiscoveryChartCountries(countries) => {
                    let labels: Vec<_> = countries.iter().map(|(_, label)| label.clone()).collect();
                    if let Some(index) = show_list_picker(
                        self.hwnd,
                        self.font,
                        &t("Top Charts"),
                        &t("Select a country:"),
                        &labels,
                    ) {
                        let country = countries[index].0.clone();
                        set_text(self.disc_status, &t("Loading discovery playlist..."));
                        let tx = self.tx.clone();
                        let hwnd_raw = self.hwnd.0 as isize;
                        std::thread::spawn(move || {
                            let event = match innertube::fetch_top_charts(&country) {
                                Ok(items) => UiEvent::DiscoveryDone(items),
                                Err(_) => UiEvent::DiscoveryChartsFailed,
                            };
                            Self::post_event_from_bg(hwnd_raw, &tx, event);
                        });
                    }
                }
                UiEvent::DiscoveryChartsFailed => {
                    let msg = t("Could not load Top Charts. Try again.");
                    set_text(self.disc_status, &msg);
                    nvda::speak(&msg);
                }
                UiEvent::DiscoveryReleasesFailed => {
                    let msg = t("Could not load New Releases. Try again.");
                    set_text(self.disc_status, &msg);
                    nvda::speak(&msg);
                }
                UiEvent::DiscoveryDone(items) => {
                    listbox_clear(self.disc_list);
                    for it in &items {
                        listbox_add(self.disc_list, &format!("{} - {}", it.title, it.uploader));
                    }
                    let msg = t("Loaded {count} discovery tracks.")
                        .replace("{count}", &items.len().to_string());
                    set_text(self.disc_status, &msg);
                    nvda::speak(&msg);
                    self.state.lock().unwrap().discovery_items = items;
                }
                UiEvent::RadarDone(items) => {
                    listbox_clear(self.radar_list);
                    for it in &items {
                        listbox_add(self.radar_list, &format!("{} - {}", it.title, it.uploader));
                    }
                    let msg = tf("Loaded {} radar recommendations.", &[&items.len()]);
                    set_text(self.radar_status, &msg);
                    nvda::speak(&msg);
                    self.state.lock().unwrap().radar_items = items;
                }
                UiEvent::StreamResolved {
                    request_id,
                    track,
                    stream_url,
                    video_audio_url,
                    chapters,
                    audio_tracks,
                    active_audio_track_id,
                    user_agent,
                    video_mode,
                } => {
                    if request_id != self.stream_request_id.get()
                        || video_mode != self.video_hwnd.get().is_some()
                        || {
                            let st = self.state.lock().unwrap();
                            st.is_track_ended
                                || st.current_track.as_ref().is_none_or(|current| current.url != track.url)
                        }
                    {
                        continue;
                    }
                    let engine_starting = {
                        let st = self.state.lock().unwrap();
                        st.vlc.is_none() && st.vlc_error.is_none()
                    };
                    if engine_starting {
                        // Start it as soon as the engine is ready instead of failing.
                        self.waiting_for_engine.replace(Some(UiEvent::StreamResolved {
                            request_id,
                            track,
                            stream_url,
                            video_audio_url,
                            chapters,
                            audio_tracks,
                            active_audio_track_id,
                            user_agent,
                            video_mode,
                        }));
                        continue;
                    }
                    let is_silent_refresh = self.url_refresh_in_flight.get();
                    if is_silent_refresh {
                        self.url_refresh_in_flight.set(false);
                    }
                    // Shorts and videos can be resolved before the user picks a track or changes the
                    // preferred language, and a renewed stream must not go back to another track.
                    let wanted = {
                        let choices = self.audio_track_choices.borrow();
                        let chosen = choices.get(&track.url).and_then(|choice| find_same_track(&audio_tracks, choice));
                        let language = self.state.lock().unwrap().settings.preferred_audio_language.clone();
                        chosen.or_else(|| ytdlp::select_audio_track(&audio_tracks, &language)).cloned()
                    };
                    let (mut stream_url, mut video_audio_url, mut active_audio_track_id) =
                        (stream_url, video_audio_url, active_audio_track_id);
                    if let Some(wanted) = wanted.filter(|wanted| wanted.id != active_audio_track_id) {
                        let video_id = get_youtube_video_id(&track.url).unwrap_or_default();
                        let url = ytdlp::proxy_audio_track(&wanted, &user_agent, &video_id);
                        if video_mode {
                            video_audio_url = Some(url);
                        } else {
                            stream_url = url;
                        }
                        active_audio_track_id = wanted.id;
                    }
                    let raw_url = audio_tracks
                        .iter()
                        .filter(|_| !video_mode)
                        .find(|tr| tr.id == active_audio_track_id && !tr.url.is_empty())
                        .or_else(|| audio_tracks.iter().filter(|_| !video_mode).find(|tr| !tr.url.is_empty()))
                        .map(|tr| tr.url.clone())
                        .unwrap_or_else(|| stream_url.clone());
                    let source_label = if video_mode {
                        "YouTube Video".to_string()
                    } else if stream_proxy::extract_token_from_proxy_url(&stream_url).is_some() {
                        "YouTube Audio (Proxy)".to_string()
                    } else {
                        "YouTube Audio".to_string()
                    };
                    let res = {
                        let mut st = self.state.lock().unwrap();
                        let hot_swap_pos = if is_silent_refresh {
                            st.streamguard_last_retry
                                .filter(|_| st.streamguard_retries > 0)
                                .map(|(_, pos)| pos)
                                .or_else(|| {
                                    st.vlc.as_ref().map(|v| v.get_time_ms()).filter(|&pos| pos > 0)
                                })
                                .or(Some(st.last_known_pos_ms))
                        } else {
                            None
                        };
                        st.current_track = Some(track.clone());
                        st.current_stream_url = Some(stream_url.clone());
                        st.current_video_audio_url = video_audio_url.clone();
                        st.active_stream_raw_url = Some(raw_url);
                        st.active_stream_source_label = source_label;
                        st.is_track_ended = false;
                        st.chapters = chapters;
                        st.audio_tracks = audio_tracks;
                        st.active_audio_track_id = active_audio_track_id;
                        st.current_stream_user_agent = user_agent.clone();
                        let lossless = st.settings.lossless_mode;
                        let requested_resume = std::mem::take(&mut st.pending_stream_resume_ms);
                        let saved_pos = hot_swap_pos.or_else(|| {
                            if st.settings.remember_playback_position {
                                st.settings.playback_positions.get(&track.url).copied()
                                    .filter(|&pos| !is_finished_position(pos, track.duration))
                            } else {
                                None
                            }
                        });
                        // A live broadcast always continues from now, because older parts disappear.
                        let is_live = track.duration == 0 && stream_url.contains("m3u8");
                        let start_ms = requested_resume
                            .or_else(|| saved_pos.filter(|&pos| pos > 3000 || is_silent_refresh))
                            .filter(|_| !is_live)
                            .unwrap_or(0);
                        st.stream_progress_at = Some(Instant::now());
                        st.last_known_pos_ms = start_ms;
                        if video_mode {
                            st.video_resume_target = (start_ms > 1500).then_some((start_ms, None));
                        }
                        if let Some(vlc) = st.vlc.as_mut() {
                            if video_mode {
                                if let Some(vh) = self.video_hwnd.get() {
                                    vlc.set_hwnd(vh.0);
                                }
                            } else {
                                vlc.set_hwnd(std::ptr::null_mut());
                            }
                            let r = vlc.load_and_play_at(&stream_url, lossless, video_mode, start_ms, &user_agent, video_audio_url.as_deref());
                            if r.is_ok() {
                                st.streamguard_last_retry = Some((Instant::now(), start_ms));
                            }
                            r
                        } else {
                            Err(t("Audio engine is not ready."))
                        }
                    };
                    if !self.pl_play_pause.0.is_null() {
                        set_text(self.pl_play_pause, &t("Play / Pause"));
                    }
                    self.refresh_audio_tracks_ui();
                    self.refresh_favorite_button();
                    match res {
                        Ok(()) => {
                            set_text(self.pl_title, &format!("{} - {}", track.title, track.uploader));
                            self.update_window_title();
                            if is_silent_refresh {
                                self.set_status(&t("Stream refreshed seamlessly."));
                            } else {
                                self.set_status(&tf("Playing: {}", &[&track.title]));
                                // NVDA already reads a Short when the panel scrolls to it.
                                if self.state.lock().unwrap().is_short {
                                    continue;
                                }
                                nvda::speak(&tf("Now playing {}", &[&track.title]));
                                self.update_history_entry(&track);
                                self.sync_watch_history(&track);
                                if let Ok(st) = self.state.lock() {
                                    sound_fx::play(&st.settings, "load_complete");
                                    if st.tray_active {
                                        add_or_update_tray(self.hwnd, &format!("Tunevia - {}", track.title), false);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            self.set_status(&e);
                            if !is_silent_refresh {
                                {
                                    let mut st = self.state.lock().unwrap();
                                    st.stream_progress_at = None;
                                    st.is_track_ended = true;
                                }
                                set_text(self.pl_title, &e);
                                show_error(self.hwnd, &t("Playback Error"), &e);
                            }
                        }
                    }
                }
                UiEvent::StreamNeedsAccount { request_id } => {
                    if request_id == self.stream_request_id.get() {
                        let msg = t("Opening this video with your account. The first time can take a little longer.");
                        self.set_status(&msg);
                        nvda::speak(&msg);
                    }
                }
                UiEvent::StreamError { request_id, message: err } => {
                    if request_id != self.stream_request_id.get() {
                        continue;
                    }
                    let err = t(&err);
                    if self.url_refresh_in_flight.get() {
                        self.url_refresh_in_flight.set(false);
                        self.set_status(&tf("Stream refresh failed: {}", &[&err]));
                    } else {
                        {
                            let mut st = self.state.lock().unwrap();
                            st.stream_progress_at = None;
                            st.is_track_ended = true;
                        }
                        set_text(self.pl_title, &err);
                        self.set_status(&err);
                        nvda::speak(&err);
                        if let Ok(st) = self.state.lock() {
                            sound_fx::play(&st.settings, "error");
                        }
                    }
                }
                UiEvent::SponsorSegments(url, segs) => {
                    let mut st = self.state.lock().unwrap();
                    if st.current_track.as_ref().is_some_and(|track| track.url == url) {
                        st.sponsor_segments = segs;
                    }
                }
                UiEvent::LyricsDone(res) => match res {
                    Ok(lyr) => {
                        let crlf = lyr.lyrics.replace("\r\n", "\n").replace('\n', "\r\n");
                        set_text(self.lyr_text, &crlf);
                        self.state.lock().unwrap().current_lyrics = Some(lyr);
                        self.set_status(&t("Lyrics loaded."));
                        nvda::speak(&t("Lyrics loaded"));
                    }
                    Err(e) => {
                        self.state.lock().unwrap().current_lyrics = None;
                        set_text(self.lyr_text, &e);
                        self.set_status(&e);
                        nvda::speak(&e);
                    }
                },
                UiEvent::LyricsCandidatesDone(res) => match res {
                    Ok(candidates) if !candidates.is_empty() => {
                        let labels: Vec<String> = candidates
                            .iter()
                            .map(|c| format!("{} - {}", c.title, c.artist))
                            .collect();
                        if let Some(sel) = show_list_picker(
                            self.hwnd,
                            self.font,
                            &t("Lyrics Search Results"),
                            &t("Select the matching song:"),
                            &labels,
                        ) {
                            if let Some(chosen) = candidates.into_iter().nth(sel) {
                                checkbox_set(self.lyr_no_artist, false);
                                if !self.lyr_artist.0.is_null() {
                                    unsafe {
                                        let _ = EnableWindow(self.lyr_artist, true);
                                    }
                                }
                                set_text(self.lyr_title, &chosen.title);
                                set_text(self.lyr_artist, &chosen.artist);
                                let crlf = chosen.lyrics.replace("\r\n", "\n").replace('\n', "\r\n");
                                set_text(self.lyr_text, &crlf);
                                self.state.lock().unwrap().current_lyrics = Some(chosen);
                                self.set_status(&t("Lyrics loaded."));
                                nvda::speak(&t("Lyrics loaded"));
                                unsafe {
                                    let _ = SetFocus(self.lyr_text);
                                }
                            }
                        } else {
                            set_text(
                                self.lyr_text,
                                &t("No lyrics loaded. Enter a song title and artist, then select Search Lyrics."),
                            );
                            nvda::speak(&t("Cancelled"));
                        }
                    }
                    Ok(_) => {
                        let msg = t("Song lyrics not found.");
                        set_text(self.lyr_text, &msg);
                        self.set_status(&msg);
                        nvda::speak(&msg);
                    }
                    Err(e) => {
                        set_text(self.lyr_text, &e);
                        self.set_status(&e);
                        nvda::speak(&e);
                    }
                },
                UiEvent::CommentsDone(res) => match res {
                    Ok(items) => {
                        if items.is_empty() {
                            show_info(self.hwnd, &t("Video Comments"), &t("No comments found for this video."));
                        } else {
                            show_comments_dialog(self.hwnd, self.font, &items);
                        }
                    }
                    Err(e) => show_error(self.hwnd, &t("Comments"), &e),
                },
                UiEvent::DownloadProgress { id, status } => {
                    let milestone_msg = {
                        let mut msg = None;
                        if let Ok(mut st) = self.state.lock() {
                            if let Some(task) = st.downloads.iter_mut().find(|d| d.id == id) {
                                task.status = status.clone();
                                task.state = DownloadState::Running;
                                if let Some(m) = extract_download_milestone(&status, task.last_milestone) {
                                    task.last_milestone = m;
                                    msg = Some(tf("Download {}% complete", &[&m]));
                                }
                            }
                        }
                        msg
                    };
                    self.set_status(&status);
                    notify_downloader_dialog();
                    if let Some(m) = milestone_msg {
                        nvda::speak(&m);
                    }
                }
                UiEvent::DownloadFinished { id, ok, message } => {
                    if let Ok(mut st) = self.state.lock() {
                        if let Some(task) = st.downloads.iter_mut().find(|d| d.id == id) {
                            task.status = message.clone();
                            task.state = if ok {
                                DownloadState::Finished
                            } else {
                                DownloadState::Error
                            };
                            if ok {
                                task.last_milestone = 100;
                            }
                        }
                        sound_fx::play(&st.settings, if ok { "download_item_complete" } else { "error" });
                    }
                    self.set_status(&message);
                    notify_downloader_dialog();
                    nvda::speak(&message);
                }
                UiEvent::YtDlpUpdateDone(res) => {
                    notify_downloader_dialog();
                    match res {
                        Ok(msg) => {
                            self.set_status(&msg);
                            nvda::speak(&msg);
                            show_info(self.hwnd, &t("yt-dlp Update"), &msg);
                        }
                        Err(e) => {
                            self.set_status(&e);
                            show_error(self.hwnd, &t("yt-dlp Update Error"), &e);
                        }
                    }
                }
                UiEvent::UpdateChecked { result, silent } => match result.status {
                    UpdateStatus::Available => {
                        nvda::speak(&result.user_message);
                        if show_update_prompt(self.hwnd, self.font, &result.user_message, &result.notes) {
                            if result.download_url.is_empty() || result.asset_name.is_empty() {
                                open_url_in_browser(UPDATE_RELEASES_PAGE_URL);
                            } else {
                                self.update_last_milestone.set(0);
                                self.set_status(&t("Downloading Tunevia update..."));
                                nvda::speak(&t("Downloading update"));
                                let dl_url = result.download_url.clone();
                                let asset = result.asset_name.clone();
                                let sha_url = result.sha256_url.clone();
                                let dest_dir = paths::get_app_data_dir().join("updates");
                                let tx = self.tx.clone();
                                let hwnd_raw = self.hwnd.0 as isize;
                                std::thread::spawn(move || {
                                    let cancel = AtomicBool::new(false);
                                    let tx_prog = tx.clone();
                                    let res = updater::download_and_verify_update(
                                        &dl_url,
                                        &asset,
                                        sha_url.as_deref(),
                                        &dest_dir,
                                        &cancel,
                                        |pct| {
                                            Self::post_event_from_bg(
                                                hwnd_raw,
                                                &tx_prog,
                                                UiEvent::UpdateDownloadProgress(pct),
                                            );
                                        },
                                    );
                                    Self::post_event_from_bg(
                                        hwnd_raw,
                                        &tx,
                                        UiEvent::UpdateDownloadDone(res),
                                    );
                                });
                            }
                        }
                    }
                    UpdateStatus::UpToDate | UpdateStatus::Error if !silent => {
                        nvda::speak(&result.user_message);
                        show_info(self.hwnd, &t("Check for Updates"), &result.user_message);
                    }
                    _ => {}
                },
                UiEvent::UpdateDownloadProgress(pct) => {
                    self.set_status(&tf("Downloading update... {}%", &[&pct]));
                    let last = self.update_last_milestone.get();
                    let mut crossed = None;
                    for m in [25u8, 50, 75, 100] {
                        if pct >= m && m > last {
                            crossed = Some(m);
                        }
                    }
                    if let Some(m) = crossed {
                        self.update_last_milestone.set(m);
                        nvda::speak(&tf("Update download {}% complete", &[&m]));
                    }
                }
                UiEvent::UpdateDownloadDone(res) => match res {
                    Ok(pkg_path) => {
                        nvda::speak(&t("Update downloaded and verified. Launching installer."));
                        self.set_status(&t("Launching update installer..."));
                        let app_dir = paths::exe_dir();
                        match updater::launch_staged_update_installer(&pkg_path, &app_dir) {
                            Ok(()) => unsafe {
                                let _ = DestroyWindow(self.hwnd);
                            },
                            Err(e) => {
                                self.set_status(&e);
                                show_error(self.hwnd, &t("Update Install Error"), &e);
                            }
                        }
                    }
                    Err(e) => {
                        self.set_status(&e);
                        nvda::speak(&e);
                        show_error(self.hwnd, &t("Update Download Error"), &e);
                    }
                },
            }
        }
    }

    fn on_timer_tick(&self) {
        let mut trigger_next = false;
        let mut streamguard_recover = false;
        let mut streamguard_failed = false;
        let mut streamguard_resumed = false;
        let mut proactive_refresh: Option<(TrackItem, Option<PathBuf>, bool, String)> = None;
        let mut speak_msgs: Vec<String> = Vec::new();
        let video_open = self.video_hwnd.get().is_some();

        {
            let mut st = self.state.lock().unwrap();
            let (pos, len, pstate, video_ready) = match &st.vlc {
                Some(vlc) => (vlc.get_time_ms(), vlc.get_length_ms(), vlc.state(),
                    video_open && vlc.video_output_is_ready()),
                None => return,
            };

            if let Some((target, requested)) = st.video_resume_target {
                if video_ready && pstate == PlayerState::Playing {
                    if pos >= target - 1000 && requested.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                        st.video_resume_target = None;
                        st.stream_progress_at = Some(Instant::now());
                    } else if pos < target - 1000 && requested.is_none() {
                        if let Some(vlc) = &st.vlc {
                            if vlc.is_seekable() {
                                vlc.set_time_ms(target);
                                st.video_resume_target = Some((target, Some(Instant::now())));
                            }
                        }
                    }
                }
            }
            if st.stream_progress_at.is_some() && st.current_stream_url.is_some()
                && !self.url_refresh_in_flight.get()
                && (pstate == PlayerState::Paused || ((!video_open || video_ready)
                    && pstate == PlayerState::Playing && st.video_resume_target.is_none()
                    && pos >= 0 && pos != st.last_known_pos_ms))
            {
                st.stream_progress_at = Some(Instant::now());
            }
            let position_available = pos >= 0 && st.current_stream_url.is_some()
                && matches!(pstate, PlayerState::Playing | PlayerState::Paused | PlayerState::Buffering);
            if position_available {
                if st.video_resume_target.is_none() && st.streamguard_last_retry.is_none_or(|(at, resume)| {
                    at.elapsed() >= Duration::from_secs(3) || pos >= resume.saturating_sub(1500)
                }) {
                    st.last_known_pos_ms = pos;
                }
                if pstate == PlayerState::Playing
                    && st.streamguard_last_retry.is_some_and(|(_, resume)| pos >= resume.saturating_add(5000))
                {
                    streamguard_resumed = st.streamguard_retries > 0;
                    st.streamguard_retries = 0;
                    st.streamguard_last_retry = None;
                }
            }
            if position_available && len > 0 {
                st.last_known_len_ms = len;
                let display_pos = st.video_resume_target.map(|(target, _)| target).unwrap_or(pos);
                let pct = ((display_pos as f64 / len as f64) * 1000.0).clamp(0.0, 1000.0) as isize;
                unsafe {
                    SendMessageW(self.pl_seek, TBM_SETPOS, WPARAM(1), LPARAM(pct));
                }
                let is_live = st.is_live();
                let total = if is_live { t("Live") } else { format_time_ms(len) };
                set_text(self.pl_time, &format!("{} / {}", format_time_ms(display_pos), total));

                if st.settings.remember_playback_position && pos > 5000 && !is_live && !st.is_short {
                    if let Some(url) = st.current_track.as_ref().map(|t| t.url.clone()) {
                        st.settings.playback_positions.insert(url, pos);
                    }
                }

                // A-B Segment Loop
                if let (Some(a), Some(b)) = (st.loop_a_ms, st.loop_b_ms) {
                    if pos >= b {
                        if let Some(vlc) = &st.vlc {
                            vlc.set_time_ms(a);
                        }
                    }
                }

                // SponsorBlock auto-skip
                if st.settings.enable_sponsorblock {
                    if let Some((end_ms, cat)) = sponsorblock::active_segment_end(&st.sponsor_segments, pos) {
                        let cat_owned = cat.to_string();
                        if let Some(vlc) = &st.vlc {
                            vlc.set_time_ms(end_ms);
                        }
                        speak_msgs.push(tf("Skipped {} segment", &[&cat_owned]));
                    }
                }
            }

            // Proactive Signed-URL Refresh check every ~10 seconds (20 ticks)
            let url_tick = self.url_check_tick.get().wrapping_add(1);
            self.url_check_tick.set(url_tick);
            if url_tick % 20 == 0
                && pstate == PlayerState::Playing
                && st.stream_progress_at.is_some()
                && !st.is_track_ended
                && !video_open
                && !self.url_refresh_in_flight.get()
                // The local proxy renews its own URLs without interrupting playback.
                && !st.current_stream_url.as_deref().is_some_and(stream_proxy::is_proxy_url_registered)
            {
                if let Some(ref raw_url) = st.active_stream_raw_url {
                    if ytdlp::url_expires_within_secs(raw_url, 600) {
                        if let Some(tr) = st.current_track.clone() {
                            proactive_refresh = Some((
                                tr,
                                st.settings.effective_cookies_path(),
                                st.settings.prefer_high_bitrate_audio,
                                st.settings.preferred_audio_language.clone(),
                            ));
                        }
                    }
                }
            }

            // Sleep timer with smooth 2-minute fade-out
            if let Some(deadline) = st.sleep_deadline {
                let now = Instant::now();
                if now >= deadline {
                    st.sleep_deadline = None;
                    let restore_vol = st.sleep_base_volume;
                    if let Some(vlc) = &st.vlc {
                        vlc.pause();
                        vlc.set_volume(restore_vol);
                    }
                    speak_msgs.push(t("Sleep timer finished. Playback paused."));
                } else {
                    let rem = deadline.duration_since(now).as_secs_f32();
                    if rem <= 120.0 {
                        let scaled = ((rem / 120.0) * st.sleep_base_volume as f32).round() as i32;
                        if let Some(vlc) = &st.vlc {
                            vlc.set_volume(scaled.clamp(0, 100));
                        }
                    }
                }
            }

            // StreamGuard Watchdog + End-of-track handling
            let stream_stalled = has_stream_stalled(pstate, st.stream_progress_at);
            if video_open && (st.current_stream_url.is_none() || self.url_refresh_in_flight.get())
                && st.stream_progress_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(50))
            {
                self.next_stream_request();
                self.url_refresh_in_flight.set(false);
                st.stream_progress_at = None;
                st.is_track_ended = true;
                streamguard_failed = true;
            }
            let unexpected_stop = pstate == PlayerState::Stopped
                && st.stream_progress_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(3));
            if (matches!(pstate, PlayerState::Ended | PlayerState::Error) || unexpected_stop || stream_stalled)
                && !st.is_track_ended && st.current_stream_url.is_some()
                && st.stream_progress_at.is_some()
            {
                let track_duration = st.current_track.as_ref()
                    .map_or(0, |track| track.duration.saturating_mul(1000) as i64);
                let duration = st.last_known_len_ms.max(track_duration);
                let interrupted = pstate != PlayerState::Ended
                    || if st.is_short {
                        shorts_panel::was_cut_off(st.last_known_pos_ms, st.current_track.as_ref())
                    } else {
                        ended_before_track_finished(st.last_known_pos_ms, duration)
                    };
                if interrupted {
                    if st.streamguard_last_retry.is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(3))
                        && !self.url_refresh_in_flight.get()
                    {
                        if st.streamguard_retries < 3 {
                            st.streamguard_retries += 1;
                            st.streamguard_last_retry = Some((Instant::now(), st.last_known_pos_ms));
                            st.stream_progress_at = Some(Instant::now());
                            if video_open {
                                st.video_resume_target = (st.last_known_pos_ms > 1500).then_some((st.last_known_pos_ms, None));
                            }
                            streamguard_recover = true;
                        } else {
                            st.is_track_ended = true;
                            streamguard_failed = true;
                        }
                    }
                } else if st.sleep_end_of_track {
                    st.sleep_end_of_track = false;
                    st.is_track_ended = true;
                    speak_msgs.push(t("Sleep timer stopped playback at end of track."));
                } else {
                    trigger_next = true;
                }
            }
        }

        self.update_window_title();

        for msg in speak_msgs {
            nvda::speak(&msg);
        }

        if let Some((tr, cookies, prefer_hi, preferred_lang)) = proactive_refresh.filter(|_| !streamguard_recover && !streamguard_failed) {
            let request_id = self.stream_request_id.get();
            self.url_refresh_in_flight.set(true);
            ytdlp::invalidate_cached_stream(&tr.url);
            let tx = self.tx.clone();
            let hwnd_raw = self.hwnd.0 as isize;
            std::thread::spawn(move || {
                match ytdlp::resolve_stream_with_lang(
                    &tr.url,
                    cookies.as_deref(),
                    prefer_hi,
                    false,
                    &preferred_lang,
                ) {
                    Ok(resolved) => {
                        Self::post_event_from_bg(
                            hwnd_raw,
                            &tx,
                            UiEvent::StreamResolved {
                                request_id,
                                track: tr,
                                stream_url: resolved.stream_url,
                                video_audio_url: resolved.video_audio_url,
                                chapters: resolved.chapters,
                                audio_tracks: resolved.audio_tracks,
                                active_audio_track_id: resolved.active_audio_track_id,
                                user_agent: resolved.user_agent,
                                video_mode: false,
                            },
                        );
                    }
                    Err(e) => {
                        Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::StreamError { request_id, message: e });
                    }
                }
            });
        }

        if streamguard_resumed {
            self.set_status(&t("Connection restored. Playback resumed."));
        }
        if streamguard_failed {
            let message = t("Playback interrupted. Press Play / Pause to try again.");
            self.set_status(&message);
            nvda::speak(&message);
        } else if streamguard_recover {
            let (url, track, resume_ms, lossless, prefer_hi, cookies, preferred_lang, user_agent, resolve_again, video_audio_url) = {
                let st = self.state.lock().unwrap();
                let resolve_again_on_attempt = if st.current_video_audio_url.is_some() { 2 } else { 1 };
                (
                    st.current_stream_url.clone(),
                    st.current_track.clone(),
                    st.streamguard_last_retry.map(|(_, pos)| pos).unwrap_or(st.last_known_pos_ms),
                    st.settings.lossless_mode,
                    st.settings.prefer_high_bitrate_audio,
                    st.settings.effective_cookies_path(),
                    st.settings.preferred_audio_language.clone(),
                    st.current_stream_user_agent.clone(),
                    st.streamguard_retries == resolve_again_on_attempt
                        || (!video_open && st.streamguard_retries == 3),
                    st.current_video_audio_url.clone(),
                )
            };
            if let Some(u) = url {
                if resolve_again
                    || std::iter::once(u.as_str()).chain(video_audio_url.as_deref()).any(|source| {
                        stream_proxy::extract_token_from_proxy_url(source).is_some()
                            && !stream_proxy::is_proxy_url_registered(source)
                    })
                {
                    if let Some(tr) = track {
                        let request_id = self.stream_request_id.get();
                        self.url_refresh_in_flight.set(true);
                        ytdlp::invalidate_cached_stream(&tr.url);
                        let tx = self.tx.clone();
                        let hwnd_raw = self.hwnd.0 as isize;
                        std::thread::spawn(move || {
                            match ytdlp::resolve_stream_with_lang(
                                &tr.url,
                                cookies.as_deref(),
                                prefer_hi && !video_open,
                                video_open,
                                &preferred_lang,
                            ) {
                                Ok(resolved) => Self::post_event_from_bg(
                                    hwnd_raw,
                                    &tx,
                                    UiEvent::StreamResolved {
                                        request_id,
                                        track: tr,
                                        stream_url: resolved.stream_url,
                                        video_audio_url: resolved.video_audio_url,
                                        chapters: resolved.chapters,
                                        audio_tracks: resolved.audio_tracks,
                                        active_audio_track_id: resolved.active_audio_track_id,
                                        user_agent: resolved.user_agent,
                                        video_mode: video_open,
                                    },
                                ),
                                Err(err) => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::StreamError { request_id, message: err }),
                            }
                        });
                        self.set_status(&t("Connection interrupted. Reconnecting…"));
                    }
                } else {
                    {
                        let mut st = self.state.lock().unwrap();
                        if let Some(vlc) = st.vlc.as_mut() {
                            let _ = vlc.load_and_play_at(&u, lossless, video_open, resume_ms, &user_agent, video_audio_url.as_deref());
                        }
                    }
                    self.set_status(&t("Connection interrupted. Reconnecting…"));
                }
            }
        } else if trigger_next {
            self.play_next_in_queue(true);
        }
    }

    fn on_clipboard_tick(&self) {
        if self.clipboard_prompt_open.get() {
            return;
        }
        let enabled = {
            let st = self.state.lock().unwrap();
            st.settings.monitor_clipboard_for_urls
                && features::is_feature_enabled(&st.settings, features::FEATURE_CLIPBOARD_DETECTION)
        };
        if !enabled {
            return;
        }
        if let Some(txt) = read_clipboard_text() {
            let trimmed = txt.trim().to_string();
            if is_youtube_url(&trimmed) {
                let is_new = {
                    let mut st = self.state.lock().unwrap();
                    if st.last_clipboard_url != trimmed {
                        st.last_clipboard_url = trimmed.clone();
                        true
                    } else {
                        false
                    }
                };
                if is_new {
                    self.clipboard_prompt_open.set(true);
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(self.hwnd);
                    }
                    set_text(self.yt_query, &trimmed);
                    self.set_status(&t("YouTube link detected in clipboard."));
                    nvda::speak(&t("YouTube link detected in clipboard"));
                    let choices = vec![
                        t("Play Now"),
                        t("Add to Downloader"),
                        t("Ignore"),
                    ];
                    let chosen = show_list_picker(
                        self.hwnd,
                        self.font,
                        &t("YouTube URL Detected"),
                        &tf("Choose an action for {}:", &[&trimmed]),
                        &choices,
                    );
                    self.clipboard_prompt_open.set(false);
                    match chosen {
                        Some(0) => {
                            if let Some(yt_idx) = self.tab_keys.iter().position(|k| k == "youtube") {
                                self.switch_tab(yt_idx, false);
                            }
                            self.start_search(false);
                        }
                        Some(1) => {
                            show_downloader_dialog(
                                self.hwnd,
                                self.font,
                                self.state.clone(),
                                self.tx.clone(),
                                Some(&trimmed),
                                None,
                            );
                            self.sync_settings_to_ui();
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn handle_command(&self, cmd: usize) {
        if cmd >= CMD_TAB_BASE && cmd < CMD_TAB_BASE + MAX_TAB_SHORTCUTS {
            self.switch_tab(cmd - CMD_TAB_BASE, true);
            return;
        }

        match cmd {
            CMD_EXIT => unsafe { let _ = DestroyWindow(self.hwnd); },
            CMD_YT_LIKE | CMD_YT_DISLIKE | CMD_YT_WATCH_LATER | CMD_YT_SAVE_TO | CMD_YT_SUBSCRIBE => {
                self.run_account_command(cmd);
            }
            CMD_YT_OPEN => self.open_tab("account", "The My YouTube tab is hidden. You can show it with Manage Tabs in Settings."),
            CMD_SHORTS_OPEN => self.open_shorts_section(),
            CMD_COMMAND_PALETTE => {
                let commands = vec![
                    (CMD_PLAY_PAUSE, t("Playback: Play / Pause (Ctrl+P)")),
                    (CMD_STOP, t("Playback: Stop")),
                    (CMD_OPEN_DOWNLOADER, t("Tools: Open YouTube Downloader (Ctrl+D)")),
                    (CMD_SEARCH_HISTORY, t("Tools: Search History (Ctrl+Shift+H)")),
                    (CMD_CHANGE_AUDIO_TRACK, t("Playback: Change Audio Track (Ctrl+Shift+T)")),
                    (CMD_OPEN_EQ, t("Audio: Open 10-Band Equalizer (Ctrl+E)")),
                    (CMD_TOGGLE_SPATIAL, t("Audio: Toggle Spatial Audio (Ctrl+Shift+S)")),
                    (CMD_OPEN_SPATIAL, t("Audio: Spatial Audio & DSP Settings (Ctrl+Shift+E)")),
                    (CMD_TOGGLE_MONO, t("Audio: Toggle Mono Audio (Ctrl+M)")),
                    (CMD_TOGGLE_LOSSLESS, t("Audio: Toggle Lossless Bit-Perfect Mode (Ctrl+Shift+L)")),
                    (CMD_CYCLE_BASS, t("Audio: Cycle Bass Boost (Ctrl+Shift+B)")),
                    (CMD_TOGGLE_VOCAL, t("Audio: Toggle Vocal Clarity (Ctrl+Shift+V)")),
                    (CMD_TOGGLE_AB_LOOP, t("Playback: Set / Clear A-B Loop (Ctrl+Shift+A)")),
                    (CMD_SLEEP_TIMER, t("Playback: Open Sleep Timer (Ctrl+Shift+Z)")),
                    (CMD_OPEN_QUEUE, t("Playback: Open Up-Next Queue (Ctrl+Shift+Q)")),
                    (CMD_OPEN_CHAPTERS, t("Playback: Open Chapters List (Ctrl+H)")),
                    (CMD_ADD_BOOKMARK, t("Playback: Add Bookmark (Ctrl+B)")),
                    (CMD_OPEN_BOOKMARKS, t("Playback: Open Bookmarks List")),
                    (CMD_VIDEO_WINDOW, t("Playback: Open Video Player Window")),
                    (CMD_YT_OPEN, t("YouTube: Open My YouTube")),
                    (CMD_SHORTS_OPEN, t("YouTube: Open Shorts (Ctrl+J)")),
                    (CMD_YT_LIKE, t("YouTube: Like Current Video (Ctrl+L)")),
                    (CMD_YT_DISLIKE, t("YouTube: Dislike Current Video")),
                    (CMD_YT_WATCH_LATER, t("YouTube: Save Current Video to Watch Later (Ctrl+Shift+W)")),
                    (CMD_YT_SAVE_TO, t("YouTube: Save Current Video to YouTube Playlist")),
                    (CMD_YT_SUBSCRIBE, t("YouTube: Subscribe to Current Channel")),
                    (CMD_CHECK_UPDATES, t("Help: Check for Updates")),
                    (CMD_UPDATE_YTDLP, t("Tools: Update yt-dlp Component")),
                ];
                if let Some(chosen) = show_command_palette(self.hwnd, self.font, commands) {
                    self.handle_command(chosen);
                }
            }
            CMD_OPEN_DOWNLOADER => {
                let initial = self
                    .state
                    .lock()
                    .unwrap()
                    .current_track
                    .as_ref()
                    .map(|t| t.url.clone());
                show_downloader_dialog(
                    self.hwnd,
                    self.font,
                    self.state.clone(),
                    self.tx.clone(),
                    initial.as_deref(),
                    None,
                );
                self.sync_settings_to_ui();
            }
            CMD_PLAY_PAUSE => {
                let video_mode = self.video_hwnd.get().is_some();
                let replay_track = {
                    let mut st = self.state.lock().unwrap();
                    if st.is_track_ended {
                        st.is_track_ended = false;
                        let resume = if st.streamguard_retries >= 3
                            || (video_mode && (st.video_resume_target.is_some() || st.pending_stream_resume_ms.is_some()))
                        {
                            st.last_known_pos_ms
                        } else {
                            0
                        };
                        st.current_track.clone().map(|track| (track, resume))
                    } else {
                        None
                    }
                };
                if let Some((track, resume)) = replay_track {
                    if !self.pl_play_pause.0.is_null() {
                        set_text(self.pl_play_pause, &t("Play / Pause"));
                    }
                    self.play_track_at(track, video_mode, Some(resume));
                    return;
                }
                let msg = {
                    let mut st = self.state.lock().unwrap();
                    if let Some(vlc) = &st.vlc {
                        if vlc.is_playing() {
                            vlc.pause();
                            Some(t("Paused"))
                        } else {
                            vlc.play();
                            st.stream_progress_at = Some(Instant::now());
                            Some(t("Playing"))
                        }
                    } else {
                        None
                    }
                };
                self.update_window_title();
                if let Some(m) = msg {
                    nvda::speak(&m);
                }
            }
            CMD_STOP => {
                self.next_stream_request();
                let stopped = {
                    let mut st = self.state.lock().unwrap();
                    let was_refreshing = self.url_refresh_in_flight.replace(false);
                    st.is_track_ended = st.current_track.is_some()
                        && (was_refreshing || st.current_stream_url.is_none());
                    st.stream_progress_at = None;
                    st.video_resume_target = None;
                    st.radio_waiting_for_related = false;
                    if let Some(vlc) = &st.vlc {
                        vlc.stop();
                        true
                    } else {
                        false
                    }
                };
                if !self.pl_play_pause.0.is_null() {
                    set_text(self.pl_play_pause, &t("Play / Pause"));
                }
                self.update_window_title();
                if stopped {
                    nvda::speak(&t("Stopped"));
                }
            }
            CMD_REWIND => {
                let pos = {
                    let st = self.state.lock().unwrap();
                    let step = (st.settings.seek_interval as i64) * 1000;
                    st.vlc.as_ref().map(|vlc| {
                        let next = (vlc.get_time_ms() - step).max(0);
                        vlc.set_time_ms(next);
                        next
                    })
                };
                if let Some(next) = pos {
                    nvda::speak_with(&format_time_ms(next), NVDA_VERBOSITY_VERBOSE, true);
                }
            }
            CMD_FFWD => {
                let pos = {
                    let st = self.state.lock().unwrap();
                    let step = (st.settings.seek_interval as i64) * 1000;
                    st.vlc.as_ref().map(|vlc| {
                        let len = vlc.get_length_ms();
                        let next = (vlc.get_time_ms() + step).min(if len > 0 { len } else { i64::MAX });
                        vlc.set_time_ms(next);
                        next
                    })
                };
                if let Some(next) = pos {
                    nvda::speak_with(&format_time_ms(next), NVDA_VERBOSITY_VERBOSE, true);
                }
            }
            CMD_VOL_UP => {
                let v = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.volume = (st.settings.volume + VOLUME_ADJUST_STEP_PERCENT).clamp(0, 100);
                    let v = st.settings.volume;
                    st.sync_dsp_from_settings();
                    save_settings_debounced(&st.settings);
                    v
                };
                unsafe { SendMessageW(self.pl_vol, TBM_SETPOS, WPARAM(1), LPARAM(v as isize)); }
                trackbar_set_pos(self.set_volume, v);
                set_text(self.set_volume_lbl, &format!("{} ({}%):", t("Volume"), v));
                nvda::speak(&tf("Volume {}%", &[&v]));
            }
            CMD_VOL_DOWN => {
                let v = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.volume = (st.settings.volume - VOLUME_ADJUST_STEP_PERCENT).clamp(0, 100);
                    let v = st.settings.volume;
                    st.sync_dsp_from_settings();
                    save_settings_debounced(&st.settings);
                    v
                };
                unsafe { SendMessageW(self.pl_vol, TBM_SETPOS, WPARAM(1), LPARAM(v as isize)); }
                trackbar_set_pos(self.set_volume, v);
                set_text(self.set_volume_lbl, &format!("{} ({}%):", t("Volume"), v));
                nvda::speak(&tf("Volume {}%", &[&v]));
            }
            CMD_NEXT_TRACK => self.play_next_in_queue(false),
            CMD_PREV_TRACK if self.state.lock().unwrap().is_short => self.scroll_shorts(false),
            CMD_PREV_TRACK => {
                let current_url = {
                    let st = self.state.lock().unwrap();
                    st.current_track.as_ref().map(|track| track.url.clone())
                };
                let prev = pop_previous_track(&mut self.previous_tracks.borrow_mut(), current_url.as_deref());
                if let Some(track) = prev {
                    let remaining = self.previous_tracks.borrow().len();
                    self.play_track_at(track, self.video_hwnd.get().is_some(), None);
                    // Going back must not make the track we just left the previous one.
                    self.previous_tracks.borrow_mut().truncate(remaining);
                } else {
                    nvda::speak(&t("No previous track"));
                }
            }
            CMD_TOGGLE_REPEAT => {
                let label = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.repeat_mode = (st.settings.repeat_mode + 1) % 3;
                    save_settings(&st.settings);
                    match st.settings.repeat_mode {
                        REPEAT_MODE_ONE => "Repeat One",
                        REPEAT_MODE_ALL => "Repeat All",
                        _ => "Repeat Off",
                    }
                };
                self.refresh_player_flags();
                nvda::speak(&t(label));
            }
            CMD_TOGGLE_SHUFFLE => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.shuffle_mode = !st.settings.shuffle_mode;
                    save_settings(&st.settings);
                    st.settings.shuffle_mode
                };
                self.refresh_player_flags();
                nvda::speak(&t(if on { "Shuffle On" } else { "Shuffle Off" }));
            }
            CMD_TOGGLE_MONO => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.mono_audio = !st.settings.mono_audio;
                    st.sync_dsp_from_settings();
                    save_settings_debounced(&st.settings);
                    st.settings.mono_audio
                };
                checkbox_set(self.set_mono, on);
                self.refresh_player_flags();
                nvda::speak(&t(if on { "Mono Audio On" } else { "Mono Audio Off" }));
            }
            CMD_TOGGLE_SPATIAL => {
                let (on, preset, lossless) = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.spatial_audio_enabled = !st.settings.spatial_audio_enabled;
                    st.sync_dsp_from_settings();
                    save_settings_debounced(&st.settings);
                    (
                        st.settings.spatial_audio_enabled,
                        st.settings.spatial_audio_preset.clone(),
                        st.settings.lossless_mode,
                    )
                };
                checkbox_set(self.set_spatial, on);
                self.refresh_player_flags();
                let status = if on {
                    if lossless {
                        tf("Spatial: {} (disable Lossless mode to hear DSP)", &[&preset])
                    } else {
                        tf("Spatial: {}", &[&preset])
                    }
                } else {
                    t("Spatial: Off")
                };
                self.set_status(&status);
                nvda::speak(&status);
            }
            CMD_OPEN_SPATIAL => {
                show_spatial_dialog(self.hwnd, self.font, self.state.clone());
                self.refresh_player_flags();
                self.sync_settings_to_ui();
                let status = {
                    let st = self.state.lock().unwrap();
                    if st.settings.spatial_audio_enabled {
                        tf("Spatial: {}", &[&st.settings.spatial_audio_preset])
                    } else {
                        t("Spatial: Off")
                    }
                };
                self.set_status(&status);
            }
            CMD_OPEN_EQ => {
                show_equalizer_dialog(self.hwnd, self.font, self.state.clone());
                self.refresh_player_flags();
                self.sync_settings_to_ui();
            }
            CMD_TOGGLE_LOSSLESS => {
                let target = !self.state.lock().unwrap().settings.lossless_mode;
                self.apply_lossless_mode(target);
            }
            CMD_CYCLE_BASS => {
                let val = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.bass_boost = match st.settings.bass_boost {
                        0 => 25,
                        1..=35 => 50,
                        36..=75 => 100,
                        _ => 0,
                    };
                    st.sync_dsp_from_settings();
                    save_settings_debounced(&st.settings);
                    st.settings.bass_boost
                };
                self.refresh_player_flags();
                trackbar_set_pos(self.set_bass, val);
                set_text(self.set_bass_lbl, &format!("{} ({}%):", t("Bass Boost"), val));
                nvda::speak(&tf("Bass Boost {}%", &[&val]));
            }
            CMD_TOGGLE_VOCAL => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.vocal_clarity_enabled = !st.settings.vocal_clarity_enabled;
                    st.sync_dsp_from_settings();
                    save_settings_debounced(&st.settings);
                    st.settings.vocal_clarity_enabled
                };
                checkbox_set(self.set_vocal, on);
                self.refresh_player_flags();
                nvda::speak(&t(if on { "Vocal Clarity On" } else { "Vocal Clarity Off" }));
            }
            CMD_TOGGLE_AB_LOOP => {
                let msg = {
                    let mut st = self.state.lock().unwrap();
                    let pos = st.vlc.as_ref().map(|v| v.get_time_ms()).unwrap_or(0);
                    match (st.loop_a_ms, st.loop_b_ms) {
                        (None, _) => {
                            st.loop_a_ms = Some(pos);
                            tf("Loop point A set at {}", &[&format_time_ms(pos)])
                        }
                        (Some(a), None) if pos > a => {
                            st.loop_b_ms = Some(pos);
                            tf("A-B loop active from {} to {}", &[&format_time_ms(a), &format_time_ms(pos)])
                        }
                        _ => {
                            st.loop_a_ms = None;
                            st.loop_b_ms = None;
                            t("A-B loop cleared")
                        }
                    }
                };
                self.refresh_player_flags();
                nvda::speak(&msg);
            }
            CMD_SLEEP_TIMER => {
                let opts = vec![
                    t("Off"),
                    t("15 minutes"),
                    t("30 minutes"),
                    t("45 minutes"),
                    t("60 minutes"),
                    t("End of current track"),
                ];
                if let Some(sel) = show_list_picker(self.hwnd, self.font, &t("Sleep Timer"), &t("Choose when to pause playback:"), &opts) {
                    {
                        let mut st = self.state.lock().unwrap();
                        st.sleep_base_volume = st.settings.volume;
                        st.sleep_end_of_track = false;
                        st.sleep_deadline = match sel {
                            1 => Some(Instant::now() + Duration::from_secs(15 * 60)),
                            2 => Some(Instant::now() + Duration::from_secs(30 * 60)),
                            3 => Some(Instant::now() + Duration::from_secs(45 * 60)),
                            4 => Some(Instant::now() + Duration::from_secs(60 * 60)),
                            5 => {
                                st.sleep_end_of_track = true;
                                None
                            }
                            _ => None,
                        };
                        // Undo a fade-out that was already running for the previous timer.
                        if let Some(vlc) = &st.vlc {
                            vlc.set_volume(st.settings.volume);
                        }
                    }
                    nvda::speak(&format!("{}: {}", t("Sleep Timer"), opts[sel]));
                }
            }
            CMD_OPEN_QUEUE => {
                if let Some(track) = show_queue_manager_dialog(self.hwnd, self.font, self.state.clone()) {
                    self.play_track_at(track, self.video_hwnd.get().is_some(), None);
                }
            }
            CMD_ADD_BOOKMARK => {
                let (url, pos) = {
                    let st = self.state.lock().unwrap();
                    let url = st.current_track.as_ref().map(|t| t.url.clone());
                    let pos = st.vlc.as_ref().map(|v| v.get_time_ms()).unwrap_or(0);
                    (url, pos)
                };
                let Some(url) = url else {
                    nvda::speak(&t("No track currently playing"));
                    return;
                };
                let default_note = tf("Bookmark at {}", &[&format_time_ms(pos)]);
                if let Some(desc) = show_input_dialog(self.hwnd, self.font, &t("Add Bookmark"), &t("Bookmark description:"), &default_note) {
                    let added = {
                        let mut st = self.state.lock().unwrap();
                        let entry = st.settings.playback_bookmarks.entry(url).or_default();
                        if entry.len() < MAX_BOOKMARKS_PER_VIDEO {
                            entry.push(BookmarkItem { time: pos, desc });
                            save_settings(&st.settings);
                            sound_fx::play(&st.settings, "bookmark_added");
                            true
                        } else {
                            false
                        }
                    };
                    if added {
                        nvda::speak(&t("Bookmark added"));
                    }
                }
            }
            CMD_OPEN_BOOKMARKS => {
                let (url, pos) = {
                    let st = self.state.lock().unwrap();
                    let url = st.current_track.as_ref().map(|t| t.url.clone());
                    let pos = st.vlc.as_ref().map(|v| v.get_time_ms()).unwrap_or(0);
                    (url, pos)
                };
                let Some(url) = url else {
                    nvda::speak(&t("No track currently playing"));
                    return;
                };
                if let Some(ms) = show_bookmarks_manager_dialog(
                    self.hwnd,
                    self.font,
                    self.state.clone(),
                    &url,
                    pos,
                ) {
                    if let Some(vlc) = &self.state.lock().unwrap().vlc {
                        vlc.set_time_ms(ms);
                    }
                    nvda::speak(&tf("Jumped to {}", &[&format_time_ms(ms)]));
                }
            }
            CMD_OPEN_CHAPTERS => {
                let chs = self.state.lock().unwrap().chapters.clone();
                if chs.is_empty() {
                    show_info(self.hwnd, &t("Chapters"), &t("This track has no chapter markers."));
                    return;
                }
                let labels: Vec<String> = chs.iter().map(|c| format!("{} - {}", format_time_ms(c.start_ms), c.title)).collect();
                if let Some(sel) = show_list_picker(self.hwnd, self.font, &t("Chapters"), &t("Select a chapter:"), &labels) {
                    if let Some(ch) = chs.get(sel) {
                        if let Some(vlc) = &self.state.lock().unwrap().vlc {
                            vlc.set_time_ms(ch.start_ms);
                        }
                        nvda::speak(&tf("Chapter: {}", &[&ch.title]));
                    }
                }
            }
            CMD_NEXT_CHAPTER | CMD_PREV_CHAPTER => {
                let msg = {
                    let st = self.state.lock().unwrap();
                    if st.chapters.is_empty() {
                        Some(t("No chapters available"))
                    } else {
                        let pos = st.vlc.as_ref().map(|v| v.get_time_ms()).unwrap_or(0);
                        let target = if cmd == CMD_NEXT_CHAPTER {
                            st.chapters.iter().find(|c| c.start_ms > pos + 1000)
                        } else {
                            st.chapters.iter().rev().find(|c| c.start_ms < pos - 2000)
                        };
                        if let Some(ch) = target {
                            if let Some(vlc) = &st.vlc {
                                vlc.set_time_ms(ch.start_ms);
                            }
                            Some(tf("Chapter: {}", &[&ch.title]))
                        } else {
                            None
                        }
                    }
                };
                if let Some(m) = msg {
                    nvda::speak(&m);
                }
            }
            CMD_SPEAK_TIME => {
                let msg = {
                    let st = self.state.lock().unwrap();
                    st.vlc.as_ref().map(|vlc| {
                        let position = format_time_ms(vlc.get_time_ms());
                        if st.is_live() {
                            format!("{}, {}", position, t("Live"))
                        } else {
                            tf("{} of {}", &[&position, &format_time_ms(vlc.get_length_ms())])
                        }
                    })
                };
                if let Some(m) = msg {
                    nvda::speak(&m);
                }
            }
            CMD_SPEAK_INFO => {
                let msg = {
                    let st = self.state.lock().unwrap();
                    if let Some(track) = &st.current_track {
                        let s = &st.settings;
                        let (pos_ms, len_ms, pstate) = st
                            .vlc
                            .as_ref()
                            .map(|v| (v.get_time_ms(), v.get_length_ms(), v.state()))
                            .unwrap_or((st.last_known_pos_ms, st.last_known_len_ms, PlayerState::NothingSpecial));
                        let state_word = match pstate {
                            PlayerState::Playing => t("Playing"),
                            PlayerState::Paused => t("Paused"),
                            PlayerState::Buffering | PlayerState::Opening => t("Buffering"),
                            PlayerState::Ended => t("Ended"),
                            PlayerState::Stopped => t("Stopped"),
                            _ => t("Idle"),
                        };
                        let time_info = if len_ms > 0 && pos_ms >= 0 && !st.is_live() {
                            let pct = ((pos_ms as f64 / len_ms as f64) * 100.0).clamp(0.0, 100.0).round() as i32;
                            let rem = (len_ms - pos_ms).max(0);
                            tf("{} of {} ({}%, {} remaining)", &[&format_time_ms(pos_ms), &format_time_ms(len_ms), &pct, &format_time_ms(rem)])
                        } else if pos_ms >= 0 {
                            format_time_ms(pos_ms)
                        } else {
                            t("Time unavailable")
                        };
                        let mut active = Vec::new();
                        if s.spatial_audio_enabled {
                            active.push(format!("Spatial ({})", s.spatial_audio_preset));
                        }
                        if s.equalizer_enabled {
                            active.push(format!("EQ ({})", s.equalizer_preset_name));
                        }
                        if s.bass_boost > 0 {
                            active.push(format!("Bass {}%", s.bass_boost));
                        }
                        if s.vocal_clarity_enabled {
                            active.push(t("Vocal Clarity"));
                        }
                        if s.audio_normalization {
                            active.push(t("Normalization"));
                        }
                        if s.mono_audio {
                            active.push("Mono".to_string());
                        }
                        if s.lossless_mode {
                            active.push("Lossless".to_string());
                        }
                        let dsp_summary = if active.is_empty() {
                            t("DSP Off")
                        } else {
                            tf("Active: {}", &[&active.join(", ")])
                        };
                        let source = if !st.active_stream_source_label.is_empty() {
                            st.active_stream_source_label.clone()
                        } else {
                            "YouTube".to_string()
                        };
                        let track_lang = st
                            .audio_tracks
                            .iter()
                            .find(|tr| tr.id == st.active_audio_track_id)
                            .map(|tr| tf(", Track: {}", &[&audio_track_label(tr)]))
                            .unwrap_or_default();
                        let sleep_part = if let Some(deadline) = st.sleep_deadline {
                            let rem_secs = deadline.saturating_duration_since(Instant::now()).as_secs();
                            tf(". Sleep timer: {} remaining", &[&format_duration(Some(rem_secs))])
                        } else if st.sleep_end_of_track {
                            t(". Sleep timer: End of track")
                        } else {
                            String::new()
                        };
                        tf("{}: {} by {}. {}. Speed {}x, Volume {}%. {}. Source: {}{}{}", &[&state_word, &track.title, &track.uploader, &time_info, &format!("{:.2}", s.playback_rate), &s.volume, &dsp_summary, &source, &track_lang, &sleep_part])
                    } else {
                        t("Nothing playing")
                    }
                };
                nvda::speak(&msg);
            }
            CMD_VIDEO_WINDOW => {
                if let Some(existing) = self.video_hwnd.get() {
                    if unsafe { IsWindow(existing).as_bool() } {
                        unsafe {
                            let _ = ShowWindow(existing, SW_RESTORE);
                            let _ = SetForegroundWindow(existing);
                        }
                        return;
                    } else {
                        self.video_hwnd.set(None);
                    }
                }
                let track = self.state.lock().unwrap().current_track.clone();
                let Some(track) = track else {
                    show_info(self.hwnd, &t("Video Player"), &t("Play a YouTube track first."));
                    return;
                };
                let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
                let cls = wide(VIDEO_WINDOW_CLASS);
                let ttl = wide(&format!("Tunevia Video - {}", track.title));
                let vhwnd = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        PCWSTR(cls.as_ptr()),
                        PCWSTR(ttl.as_ptr()),
                        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                        160,
                        120,
                        854,
                        480,
                        self.hwnd,
                        None,
                        hinst,
                        None,
                    )
                    .ok()
                };
                if let Some(vh) = vhwnd {
                    let resume = {
                        let st = self.state.lock().unwrap();
                        st.vlc.as_ref().map(|vlc| vlc.get_time_ms()).filter(|&pos| pos > 0)
                            .unwrap_or(st.last_known_pos_ms)
                    };
                    self.video_hwnd.set(Some(vh));
                    self.play_track_at(track, true, Some(resume));
                }
            }
            CMD_CHECK_UPDATES => {
                self.set_status(&t("Checking for updates..."));
                nvda::speak(&t("Checking for updates"));
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let result = updater::check_for_update();
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::UpdateChecked { result, silent: false });
                });
            }
            CMD_UPDATE_YTDLP => {
                self.set_status(&t("Updating yt-dlp component..."));
                nvda::speak(&t("Updating yt-dlp"));
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let res = ytdlp::ensure_or_update_yt_dlp(true)
                        .map(|p| tf("yt-dlp updated at {}", &[&p.display()]));
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::YtDlpUpdateDone(res));
                });
            }
            CMD_SHOW_README => {
                let body = load_localized_doc("readme");
                show_text_viewer(self.hwnd, self.font, &t("Tunevia User Guide"), &body);
            }
            CMD_SHOW_CHANGELOG => {
                let body = load_localized_doc("changelog");
                show_text_viewer(self.hwnd, self.font, &t("What's New / Changelog"), &body);
            }
            CMD_CHANGE_AUDIO_TRACK => {
                let tracks = self.state.lock().unwrap().audio_tracks.clone();
                if tracks.len() <= 1 {
                    let msg = t("No other audio tracks available for this video.");
                    nvda::speak(&msg);
                    show_info(self.hwnd, &t("Audio Track"), &msg);
                    return;
                }
                let labels: Vec<String> = tracks.iter().map(audio_track_label).collect();
                if let Some(sel) = show_list_picker(
                    self.hwnd,
                    self.font,
                    &t("Select Audio Track"),
                    &t("Choose an audio track language:"),
                    &labels,
                ) {
                    self.switch_audio_track_by_index(sel);
                }
            }
            CMD_SEARCH_HISTORY => {
                let newest_first: Vec<String> = {
                    let st = self.state.lock().unwrap();
                    st.settings.youtube_search_history.iter().rev().cloned().collect()
                };
                match show_search_history_dialog(self.hwnd, self.font, &newest_first) {
                    SearchHistoryAction::Run(query) => {
                        if let Some(yt_idx) = self.tab_keys.iter().position(|k| k == "youtube") {
                            if self.active_tab_key() != Some("youtube") {
                                self.switch_tab(yt_idx, false);
                            }
                        }
                        set_text(self.yt_query, &query);
                        self.start_search(false);
                    }
                    SearchHistoryAction::Clear => {
                        {
                            let mut st = self.state.lock().unwrap();
                            st.settings.youtube_search_history.clear();
                            save_settings(&st.settings);
                        }
                        self.set_status(&t("Search history cleared."));
                        nvda::speak(&t("Search history cleared"));
                    }
                    SearchHistoryAction::Cancel => {}
                }
            }
            CMD_SHOW_SHORTCUTS => {
                let shortcuts = [
                    t("Global Hotkeys (from anywhere):"),
                    t("Alt+Shift+P: Play / Pause"),
                    t("Alt+Shift+Left / Right: Rewind / Fast Forward"),
                    t("Alt+Shift+Up / Down: Volume Up / Down"),
                    t("Alt+Shift+N / B: Next / Previous Track"),
                    t("Alt+Shift+W: Show / Hide Tunevia"),
                    String::new(),
                    t("Local Shortcuts:"),
                    t("Ctrl+K: Command Palette"),
                    t("Ctrl+D: YouTube Downloader"),
                    t("Ctrl+Shift+H: Search History"),
                    t("Ctrl+Shift+T: Change Audio Track"),
                    t("Ctrl+P: Play / Pause"),
                    t("Ctrl+E: 10-Band Equalizer"),
                    t("Ctrl+Shift+S / Ctrl+Shift+E: Toggle / Open Spatial Audio Settings"),
                    t("Ctrl+M: Toggle Mono Audio"),
                    t("Ctrl+Shift+L: Toggle Lossless Bit-Perfect Mode"),
                    t("Ctrl+Shift+B: Cycle Bass Boost"),
                    t("Ctrl+Shift+V: Toggle Vocal Clarity"),
                    t("Ctrl+Shift+A: Set / Clear A-B Loop"),
                    t("Ctrl+Shift+Z: Sleep Timer"),
                    t("Ctrl+Shift+Q: Up-Next Queue"),
                    t("Ctrl+B: Add Bookmark"),
                    t("Ctrl+H / Ctrl+[ / Ctrl+]: Chapters"),
                    t("Ctrl+L: Like Current Video on YouTube"),
                    t("Ctrl+Shift+W: Save Current Video to Watch Later"),
                    t("Ctrl+1 .. Ctrl+9, Ctrl+0: Switch Tabs"),
                    t("Ctrl+J: Shorts"),
                    String::new(),
                    t("Scrolling Panel for Shorts:"),
                    t("Up / Down: Previous / Next Short"),
                    t("Space: Play / Pause"),
                    t("Left / Right: Rewind / Fast Forward"),
                    t("T / I / 0 to 9: Time, Track Information, Jump to a Position"),
                ]
                .join("\n");
                show_text_viewer(self.hwnd, self.font, &t("Keyboard Shortcuts"), &shortcuts);
            }
            CMD_SHOW_ABOUT => {
                show_info(
                    self.hwnd,
                    &t("About Tunevia"),
                    &format!(
                        "{} v{}\n\n{}\n\n{}\n\n{}",
                        APP_NAME,
                        APP_VERSION,
                        t("Accessible YouTube audio player built for keyboard-first navigation and NVDA screen reader users."),
                        t("Tunevia is free and open source under the GNU General Public License, version 3 or later. It comes without any warranty. The license and credits are in the folder where Tunevia is installed."),
                        t("Tunevia is an independent project. It isn't made, sponsored, or endorsed by YouTube or Google.")
                    ),
                );
            }
            _ => {}
        }
    }

    fn handle_control_click(&self, id: isize, code: u32) {
        match id {
            IDC_ACC_SECTION..=IDC_ACC_SYNC => self.handle_account_control(id, code),
            IDC_SH_LIST..=IDC_SH_REFRESH => self.handle_shorts_control(id, code),
            IDC_YT_QUERY if code == EN_CHANGE_CODE => self.trigger_suggestions_debounce(),
            IDC_YT_SEARCH_BTN => self.start_search(false),
            IDC_YT_MORE_BTN => self.start_search(true),
            IDC_YT_RESULTS if code == 2 => self.play_selected_yt(), // LBN_DBLCLK
            IDC_YT_RELATED if code == 2 => {
                if let Some(idx) = listbox_get_sel(self.yt_related) {
                    let item = self.state.lock().unwrap().related_videos.get(idx).cloned();
                    if let Some(track) = item {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_YT_DOWNLOADER_BTN => self.handle_command(CMD_OPEN_DOWNLOADER),
            IDC_YT_EXIT_BTN => self.handle_command(CMD_EXIT),
            IDC_YT_HISTORY_BTN => self.handle_command(CMD_SEARCH_HISTORY),
            IDC_YT_SUGGEST_BTN => self.open_suggestions_picker(),
            IDC_DISC_CHARTS_BTN => {
                let language = i18n::current_language();
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let event = match innertube::fetch_chart_countries(&language) {
                        Ok(countries) => UiEvent::DiscoveryChartCountries(countries),
                        Err(_) => UiEvent::DiscoveryChartsFailed,
                    };
                    Self::post_event_from_bg(hwnd_raw, &tx, event);
                });
            }
            IDC_DISC_NEW_BTN => {
                self.discovery_loaded.set(true);
                set_text(self.disc_status, &t("Loading discovery playlist..."));
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let event = match innertube::fetch_new_releases() {
                        Ok(items) => UiEvent::DiscoveryDone(items),
                        Err(_) => UiEvent::DiscoveryReleasesFailed,
                    };
                    Self::post_event_from_bg(hwnd_raw, &tx, event);
                });
            }
            IDC_DISC_PLAY_BTN | IDC_DISC_LIST if id == IDC_DISC_PLAY_BTN || code == 2 => {
                if let Some(idx) = listbox_get_sel(self.disc_list) {
                    let item = self.state.lock().unwrap().discovery_items.get(idx).cloned();
                    if let Some(track) = item {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_DISC_QUEUE_BTN => {
                if let Some(idx) = listbox_get_sel(self.disc_list) {
                    let queued_title = {
                        let mut st = self.state.lock().unwrap();
                        st.discovery_items.get(idx).cloned().map(|item| {
                            let title = item.title.clone();
                            st.queue.push_back(item);
                            title
                        })
                    };
                    if let Some(title) = queued_title {
                        nvda::speak(&tf("Queued {}", &[&title]));
                    }
                }
            }
            IDC_RADAR_REFRESH_BTN => {
                self.radar_loaded.set(true);
                self.refresh_radar();
            }
            IDC_RADAR_PLAY_BTN | IDC_RADAR_LIST if id == IDC_RADAR_PLAY_BTN || code == 2 => {
                if let Some(idx) = listbox_get_sel(self.radar_list) {
                    let item = self.state.lock().unwrap().radar_items.get(idx).cloned();
                    if let Some(track) = item {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_RADAR_QUEUE_BTN => {
                if let Some(idx) = listbox_get_sel(self.radar_list) {
                    let queued_title = {
                        let mut st = self.state.lock().unwrap();
                        st.radar_items.get(idx).cloned().map(|item| {
                            let title = item.title.clone();
                            st.queue.push_back(item);
                            title
                        })
                    };
                    if let Some(title) = queued_title {
                        nvda::speak(&tf("Queued {}", &[&title]));
                    }
                }
            }
            IDC_PL_PLAY_PAUSE => self.handle_command(CMD_PLAY_PAUSE),
            IDC_PL_STOP => self.handle_command(CMD_STOP),
            IDC_PL_REWIND => self.handle_command(CMD_REWIND),
            IDC_PL_FFWD => self.handle_command(CMD_FFWD),
            IDC_PL_PREV => self.handle_command(CMD_PREV_TRACK),
            IDC_PL_NEXT => self.handle_command(CMD_NEXT_TRACK),
            IDC_PL_EQ => self.handle_command(CMD_OPEN_EQ),
            IDC_PL_SPATIAL => self.handle_command(CMD_OPEN_SPATIAL),
            IDC_PL_QUEUE => self.handle_command(CMD_OPEN_QUEUE),
            IDC_PL_BOOKMARKS => self.handle_command(CMD_OPEN_BOOKMARKS),
            IDC_PL_CHAPTERS => self.handle_command(CMD_OPEN_CHAPTERS),
            IDC_PL_VIDEO => self.handle_command(CMD_VIDEO_WINDOW),
            IDC_PL_CHANGE_TRACK => self.handle_command(CMD_CHANGE_AUDIO_TRACK),
            IDC_PL_FAVORITE => {
                let msg = {
                    let mut st = self.state.lock().unwrap();
                    if let Some(cur) = st.current_track.clone() {
                        if let Some(pos) = st.settings.favorites.iter().position(|f| f.url == cur.url) {
                            st.settings.favorites.remove(pos);
                            save_settings(&st.settings);
                            Some(tf("Removed {} from favorites", &[&cur.title]))
                        } else {
                            st.settings.favorites.push(cur.clone());
                            save_settings(&st.settings);
                            Some(tf("Added {} to favorites", &[&cur.title]))
                        }
                    } else {
                        None
                    }
                };
                if let Some(m) = msg {
                    self.refresh_favorite_button();
                    self.refresh_favorites_list();
                    nvda::speak(&m);
                } else {
                    nvda::speak(&t("No track currently playing"));
                }
            }
            IDC_PL_SHARE => {
                let share = {
                    let st = self.state.lock().unwrap();
                    st.current_track.as_ref().map(|tr| {
                        format!(
                            "Listening to: {} - {} via Tunevia {}",
                            tr.title, tr.uploader, tr.url
                        )
                    })
                };
                if let Some(text) = share {
                    if copy_text_to_clipboard(&text) {
                        nvda::speak(&t("Share text copied to clipboard"));
                    }
                } else {
                    nvda::speak(&t("No track currently playing"));
                }
            }
            IDC_PL_AUTOPLAY => {
                let checked = checkbox_get(self.pl_autoplay);
                {
                    let mut st = self.state.lock().unwrap();
                    st.settings.autoplay_enabled = checked;
                    save_settings(&st.settings);
                }
                checkbox_set(self.set_autoplay, checked);
                nvda::speak(&t(if checked {
                    "Autoplay Next Track On"
                } else {
                    "Autoplay Next Track Off"
                }));
            }
            IDC_PL_AUDIO_TRACK if code == 1 => {
                if let Some(sel) = combobox_get_sel(self.pl_audio_track) {
                    self.switch_audio_track_by_index(sel);
                }
            }
            IDC_PL_RATE if code == 1 => {
                let sel = unsafe { SendMessageW(self.pl_rate, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
                let rates = [0.5f32, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
                if let Some(&r) = rates.get(sel as usize) {
                    {
                        let mut st = self.state.lock().unwrap();
                        st.settings.playback_rate = r;
                        st.sync_dsp_from_settings();
                        save_settings(&st.settings);
                    }
                    nvda::speak(&tf("Playback speed {}x", &[&format!("{:.2}", r)]));
                }
            }
            IDC_PL_DEVICE if code == 1 => {
                let sel = unsafe { SendMessageW(self.pl_device, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
                let chosen_desc = if sel == 0 {
                    let mut st = self.state.lock().unwrap();
                    st.settings.audio_output_device.clear();
                    if let Some(vlc) = &st.vlc {
                        vlc.set_audio_device_with_name("", "");
                    }
                    save_settings(&st.settings);
                    Some(t("System Default"))
                } else if sel > 0 {
                    let mut st = self.state.lock().unwrap();
                    if let Some(dev) = st.audio_devices.get((sel - 1) as usize).cloned() {
                        st.settings.audio_output_device = dev.id.clone();
                        if let Some(vlc) = &st.vlc {
                            vlc.set_audio_device_with_name(&dev.id, &dev.description);
                        }
                        save_settings(&st.settings);
                        Some(dev.description)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(desc) = chosen_desc {
                    nvda::speak(&tf("Audio output: {}", &[&desc]));
                }
            }
            IDC_HIST_FILTER if code == EN_CHANGE_CODE => {
                self.refresh_history_list();
            }
            IDC_HIST_PLAY | IDC_HIST_LIST if id == IDC_HIST_PLAY || code == 2 => {
                if let Some(idx) = listbox_get_sel(self.hist_list) {
                    if let Some(track) = self.resolve_track_for_listbox(self.hist_list, idx) {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_HIST_REMOVE => {
                if let Some(idx) = listbox_get_sel(self.hist_list) {
                    let orig_idx = self.hist_filtered_indices.borrow().get(idx).copied();
                    if let Some(orig) = orig_idx {
                        {
                            let mut st = self.state.lock().unwrap();
                            if orig < st.settings.play_history.len() {
                                let removed = st.settings.play_history.remove(orig);
                                self.previous_tracks.borrow_mut().retain(|track| track.url != removed.url);
                                save_settings(&st.settings);
                            }
                        }
                        self.refresh_history_list();
                        nvda::speak(&t("Removed from history"));
                    }
                }
            }
            IDC_HIST_COPY => {
                if let Some(idx) = listbox_get_sel(self.hist_list) {
                    if let Some(track) = self.resolve_track_for_listbox(self.hist_list, idx) {
                        if copy_text_to_clipboard(&track.url) {
                            nvda::speak(&t("Link copied to clipboard"));
                        }
                    }
                }
            }
            IDC_HIST_EXPORT => {
                let filter = "M3U8 Playlist (*.m3u8)\0*.m3u8\0PLS Playlist (*.pls)\0*.pls\0";
                if let Some(path) = save_file_dialog(self.hwnd, &t("Export History"), "tunevia_history.m3u8", filter) {
                    let entries: Vec<ParsedPlaylistEntry> = self
                        .state
                        .lock()
                        .unwrap()
                        .settings
                        .play_history
                        .iter()
                        .rev()
                        .map(|h| ParsedPlaylistEntry {
                            title: h.title.clone(),
                            url: h.url.clone(),
                        })
                        .collect();
                    if save_playlist_file(&path, &entries).is_ok() {
                        nvda::speak(&t("History exported"));
                    }
                }
            }
            IDC_HIST_CLEAR => {
                if !ask_yes_no(
                    self.hwnd,
                    &t("Clear History"),
                    &t("Are you sure you want to clear all playback history?"),
                ) {
                    return;
                }
                {
                    let mut st = self.state.lock().unwrap();
                    st.settings.play_history.clear();
                    save_settings(&st.settings);
                }
                self.previous_tracks.borrow_mut().clear();
                self.refresh_history_list();
                nvda::speak(&t("Playback history cleared"));
            }
            IDC_FAV_PL_COMBO if code == 1 => {
                if let Some(sel) = combobox_get_sel(self.fav_pl_combo) {
                    let label = {
                        let mut st = self.state.lock().unwrap();
                        if sel == 0 {
                            st.active_playlist_name = None;
                            t("Favorites")
                        } else {
                            let names = st.playlists.names();
                            if let Some(name) = names.get(sel - 1).cloned() {
                                st.active_playlist_name = Some(name.clone());
                                name
                            } else {
                                st.active_playlist_name = None;
                                t("Favorites")
                            }
                        }
                    };
                    self.refresh_favorites_list();
                    nvda::speak(&tf("Viewing {}", &[&label]));
                }
            }
            IDC_FAV_PLAY | IDC_FAV_LIST if id == IDC_FAV_PLAY || code == 2 => {
                if let Some(idx) = listbox_get_sel(self.fav_list) {
                    if let Some(track) = self.resolve_track_for_listbox(self.fav_list, idx) {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_FAV_PLAY_ALL => {
                let items: Vec<TrackItem> = {
                    let st = self.state.lock().unwrap();
                    if let Some(ref pl_name) = st.active_playlist_name {
                        st.playlists.tracks(pl_name)
                    } else {
                        st.settings.favorites.clone()
                    }
                };
                if items.is_empty() {
                    nvda::speak(&t("No tracks to play"));
                    return;
                }
                let first = items[0].clone();
                if items.len() > 1 {
                    let mut st = self.state.lock().unwrap();
                    for tr in items.iter().skip(1) {
                        st.queue.push_back(tr.clone());
                    }
                }
                self.play_track(first, false);
                if items.len() > 1 {
                    nvda::speak(&tf("Queued {} tracks", &[&(items.len() - 1)]));
                }
            }
            IDC_FAV_MOVE_UP | IDC_FAV_MOVE_DOWN => {
                let Some(idx) = listbox_get_sel(self.fav_list) else {
                    return;
                };
                let moved_to = {
                    let mut st = self.state.lock().unwrap();
                    if let Some(pl_name) = st.active_playlist_name.clone() {
                        let len = st.playlists.tracks(&pl_name).len();
                        let target = if id == IDC_FAV_MOVE_UP {
                            idx.checked_sub(1)
                        } else if idx + 1 < len {
                            Some(idx + 1)
                        } else {
                            None
                        };
                        if let Some(to) = target {
                            if st.playlists.move_track(&pl_name, idx, to) {
                                Some(to)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        let len = st.settings.favorites.len();
                        let target = if id == IDC_FAV_MOVE_UP {
                            idx.checked_sub(1)
                        } else if idx + 1 < len {
                            Some(idx + 1)
                        } else {
                            None
                        };
                        if let Some(to) = target {
                            if idx < len && to < len {
                                let item = st.settings.favorites.remove(idx);
                                st.settings.favorites.insert(to, item);
                                save_settings(&st.settings);
                                Some(to)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                };
                if let Some(new_idx) = moved_to {
                    self.refresh_favorites_list();
                    listbox_set_sel(self.fav_list, new_idx);
                    nvda::speak(&t(if id == IDC_FAV_MOVE_UP {
                        "Moved up"
                    } else {
                        "Moved down"
                    }));
                }
            }
            IDC_FAV_REMOVE => {
                if let Some(idx) = listbox_get_sel(self.fav_list) {
                    let removed_msg = {
                        let mut st = self.state.lock().unwrap();
                        if let Some(pl_name) = st.active_playlist_name.clone() {
                            if st.playlists.remove_track(&pl_name, idx) {
                                Some(t("Removed from playlist"))
                            } else {
                                None
                            }
                        } else if idx < st.settings.favorites.len() {
                            st.settings.favorites.remove(idx);
                            save_settings(&st.settings);
                            Some(t("Removed from favorites"))
                        } else {
                            None
                        }
                    };
                    if let Some(msg) = removed_msg {
                        self.refresh_favorites_list();
                        self.refresh_favorite_button();
                        nvda::speak(&msg);
                    }
                }
            }
            IDC_FAV_NEW_PL => {
                if let Some(name) = show_input_dialog(self.hwnd, self.font, &t("New Playlist"), &t("Enter playlist name:"), "") {
                    let clean = name.trim().to_string();
                    let ok = {
                        let mut st = self.state.lock().unwrap();
                        if st.playlists.create(&clean) {
                            st.active_playlist_name = Some(clean.clone());
                            true
                        } else {
                            false
                        }
                    };
                    if ok {
                        self.refresh_playlist_selector();
                        self.refresh_favorites_list();
                        nvda::speak(&tf("Playlist {} created", &[&clean]));
                    } else {
                        nvda::speak(&t("Playlist already exists or name is empty"));
                    }
                }
            }
            IDC_FAV_RENAME_PL => {
                let current = self.state.lock().unwrap().active_playlist_name.clone();
                let Some(old_name) = current else {
                    nvda::speak(&t("Select a custom playlist to rename."));
                    return;
                };
                if let Some(new_name) = show_input_dialog(
                    self.hwnd,
                    self.font,
                    &t("Rename Playlist"),
                    &t("Enter new playlist name:"),
                    &old_name,
                ) {
                    let clean = new_name.trim().to_string();
                    let ok = {
                        let mut st = self.state.lock().unwrap();
                        if st.playlists.rename(&old_name, &clean) {
                            st.active_playlist_name = Some(clean.clone());
                            true
                        } else {
                            false
                        }
                    };
                    if ok {
                        self.refresh_playlist_selector();
                        self.refresh_favorites_list();
                        nvda::speak(&tf("Renamed playlist to {}", &[&clean]));
                    } else {
                        nvda::speak(&t("Could not rename playlist"));
                    }
                }
            }
            IDC_FAV_DELETE_PL => {
                let current = self.state.lock().unwrap().active_playlist_name.clone();
                let Some(pl_name) = current else {
                    nvda::speak(&t("Select a custom playlist to delete."));
                    return;
                };
                if !ask_yes_no(
                    self.hwnd,
                    &t("Delete Playlist"),
                    &tf("Are you sure you want to delete playlist '{}'?", &[&pl_name]),
                ) {
                    return;
                }
                {
                    let mut st = self.state.lock().unwrap();
                    st.playlists.delete(&pl_name);
                    st.active_playlist_name = None;
                }
                self.refresh_playlist_selector();
                self.refresh_favorites_list();
                nvda::speak(&tf("Deleted playlist {}", &[&pl_name]));
            }
            IDC_FAV_IMPORT_M3U => {
                let filter = "Playlist Files (*.m3u;*.m3u8;*.pls)\0*.m3u;*.m3u8;*.pls\0All Files (*.*)\0*.*\0";
                if let Some(path) = open_file_dialog(self.hwnd, &t("Import Playlist"), filter) {
                    let entries = parse_playlist_file(&path);
                    let mut st = self.state.lock().unwrap();
                    let active_pl = st.active_playlist_name.clone();
                    for e in &entries {
                        let tr = TrackItem {
                            id: get_youtube_video_id(&e.url).unwrap_or_default(),
                            title: e.title.clone(),
                            uploader: "Imported".to_string(),
                            url: e.url.clone(),
                            duration: 0,
                            duration_string: String::new(),
                            channel_id: String::new(),
                            channel_url: String::new(),
                            timestamp: String::new(),
                            source: "playlist".to_string(),
                        };
                        if let Some(ref pl_name) = active_pl {
                            st.playlists.add_track(pl_name, tr);
                        } else if !st.settings.favorites.iter().any(|f| f.url == e.url) {
                            st.settings.favorites.push(tr);
                        }
                    }
                    if active_pl.is_none() {
                        save_settings(&st.settings);
                    }
                    drop(st);
                    self.refresh_favorites_list();
                    nvda::speak(&tf("Imported {} tracks", &[&entries.len()]));
                }
            }
            IDC_FAV_EXPORT_M3U => {
                let (default_name, entries): (String, Vec<ParsedPlaylistEntry>) = {
                    let st = self.state.lock().unwrap();
                    if let Some(ref pl_name) = st.active_playlist_name {
                        let rows = st
                            .playlists
                            .tracks(pl_name)
                            .into_iter()
                            .map(|f| ParsedPlaylistEntry {
                                title: f.title,
                                url: f.url,
                            })
                            .collect();
                        (format!("{}.m3u8", sanitize_filename(pl_name)), rows)
                    } else {
                        let rows = st
                            .settings
                            .favorites
                            .iter()
                            .map(|f| ParsedPlaylistEntry {
                                title: f.title.clone(),
                                url: f.url.clone(),
                            })
                            .collect();
                        ("tunevia_favorites.m3u8".to_string(), rows)
                    }
                };
                let filter = "M3U8 Playlist (*.m3u8)\0*.m3u8\0PLS Playlist (*.pls)\0*.pls\0";
                if let Some(path) = save_file_dialog(self.hwnd, &t("Export Playlist"), &default_name, filter) {
                    if save_playlist_file(&path, &entries).is_ok() {
                        nvda::speak(&t("Playlist exported"));
                    }
                }
            }
            IDC_LYR_NO_ARTIST => {
                let checked = checkbox_get(self.lyr_no_artist);
                if !self.lyr_artist.0.is_null() {
                    unsafe {
                        let _ = EnableWindow(self.lyr_artist, !checked);
                    }
                    if checked {
                        set_text(self.lyr_artist, "");
                    }
                }
                nvda::speak(&t(if checked {
                    "Artist field disabled. Searching by song title only."
                } else {
                    "Artist field enabled."
                }));
            }
            IDC_LYR_AUTO_FETCH => {
                let checked = checkbox_get(self.lyr_auto_fetch);
                {
                    let mut st = self.state.lock().unwrap();
                    st.settings.auto_fetch_lyrics = checked;
                    save_settings(&st.settings);
                }
                checkbox_set(self.set_auto_lyrics, checked);
                nvda::speak(&t(if checked {
                    "Auto-fetch lyrics enabled"
                } else {
                    "Auto-fetch lyrics disabled"
                }));
            }
            IDC_LYR_SEARCH => {
                self.search_lyrics_from_ui();
            }
            IDC_LYR_COPY => {
                let maybe_lyrics = self
                    .state
                    .lock()
                    .unwrap()
                    .current_lyrics
                    .as_ref()
                    .map(|l| l.lyrics.clone());
                if let Some(txt) = maybe_lyrics {
                    if copy_text_to_clipboard(&txt) {
                        nvda::speak(&t("Lyrics copied to clipboard"));
                    }
                } else {
                    nvda::speak(&t("No lyrics to copy."));
                }
            }
            IDC_LYR_SAVE => {
                let maybe_lyrics = self.state.lock().unwrap().current_lyrics.clone();
                let Some(lyr) = maybe_lyrics else {
                    nvda::speak(&t("No lyrics to save."));
                    return;
                };
                let def_base = if !lyr.artist.is_empty() && !lyr.title.is_empty() {
                    format!("{} - {}", lyr.artist, lyr.title)
                } else {
                    get_text(self.lyr_title)
                };
                let def = format!("{}.txt", sanitize_filename(&def_base));
                let filter = "Text Files (*.txt)\0*.txt\0All Files (*.*)\0*.*\0";
                if let Some(path) = save_file_dialog(self.hwnd, &t("Save Lyrics"), &def, filter) {
                    if fs::write(&path, &lyr.lyrics).is_ok() {
                        nvda::speak(&t("Lyrics saved"));
                    }
                }
            }
            IDC_SET_SIDEBAR if code == LBN_SELCHANGE => {
                if let Some(sel) = listbox_get_sel(self.set_sidebar) {
                    self.switch_settings_page(sel);
                }
            }
            IDC_SET_SAVE => self.save_settings_from_ui(true),
            IDC_SET_LANG
            | IDC_SET_THEME
            | IDC_SET_SEARCH_MODE
            | IDC_SET_PREF_AUDIO_LANG
            | IDC_SET_COMMENT_LIMIT
            | IDC_SET_SEEK_INTERVAL
            | IDC_SET_PLAYBACK_RATE
            | IDC_SET_VERBOSITY
            | IDC_SET_DL_FMT
                if code == 1 =>
            {
                self.save_settings_from_ui(false);
            }
            IDC_SET_TOP
            | IDC_SET_TRAY
            | IDC_SET_CLIPBOARD
            | IDC_SET_AUTO_UPDATES
            | IDC_SET_SEARCH_SUGGEST
            | IDC_SET_AUTOPLAY
            | IDC_SET_AUTO_LYRICS
            | IDC_SET_REMEMBER_POS
            | IDC_SET_SPONSORBLOCK
            | IDC_SET_HIGH_BITRATE
            | IDC_SET_SPATIAL
            | IDC_SET_EQ
            | IDC_SET_MONO
            | IDC_SET_NORMALIZE
            | IDC_SET_VOCAL
            | IDC_SET_PLAYER_SHORTCUTS
            | IDC_SET_SFX => {
                self.save_settings_from_ui(false);
            }
            IDC_SET_LOSSLESS => {
                let on = checkbox_get(self.set_lossless);
                self.apply_lossless_mode(on);
            }
            id if (IDC_SET_FEAT_BASE..IDC_SET_FEAT_BASE + self.set_feat_checks.len() as isize).contains(&id) => {
                let idx = (id - IDC_SET_FEAT_BASE) as usize;
                if let Some(&(feat_id, cb)) = self.set_feat_checks.get(idx) {
                    let enabled = checkbox_get(cb);
                    let global_hk_enabled = {
                        let mut st = self.state.lock().unwrap();
                        features::set_feature_enabled(&mut st.settings, feat_id, enabled);
                        let hk = features::is_feature_enabled(&st.settings, features::FEATURE_GLOBAL_HOTKEYS);
                        let tray = st.settings.minimize_to_tray
                            && features::is_feature_enabled(&st.settings, features::FEATURE_SYSTEM_TRAY);
                        if tray && !st.tray_active {
                            add_or_update_tray(self.hwnd, "Tunevia", true);
                            st.tray_active = true;
                        } else if !tray && st.tray_active {
                            remove_tray(self.hwnd);
                            st.tray_active = false;
                        }
                        save_settings(&st.settings);
                        hk
                    };
                    if global_hk_enabled {
                        register_global_hotkeys(self.hwnd);
                    } else {
                        unregister_global_hotkeys(self.hwnd);
                    }
                    self.sync_settings_to_ui();
                    nvda::speak(&t("Feature updated. Restart Tunevia to apply tab changes."));
                }
            }
            IDC_SET_PRESET_REC
            | IDC_SET_PRESET_MUSIC
            | IDC_SET_PRESET_DISC
            | IDC_SET_PRESET_POWER => {
                let (preset_id, label) = match id {
                    IDC_SET_PRESET_MUSIC => (features::PRESET_MUSIC_PLAYER, "Music Player"),
                    IDC_SET_PRESET_DISC => (features::PRESET_MUSIC_DISCOVERY, "Music + Discovery"),
                    IDC_SET_PRESET_POWER => (features::PRESET_POWER_USER, "Power User"),
                    _ => (features::PRESET_RECOMMENDED, "Recommended"),
                };
                let global_hk_enabled = {
                    let mut st = self.state.lock().unwrap();
                    features::apply_preset(&mut st.settings, preset_id);
                    save_settings(&st.settings);
                    features::is_feature_enabled(&st.settings, features::FEATURE_GLOBAL_HOTKEYS)
                };
                if global_hk_enabled {
                    register_global_hotkeys(self.hwnd);
                } else {
                    unregister_global_hotkeys(self.hwnd);
                }
                self.sync_settings_to_ui();
                let msg = t("Applied preset: {preset}. Restart Tunevia to apply tab changes.")
                    .replace("{preset}", &t(label));
                self.set_status(&msg);
                nvda::speak(&msg);
            }
            IDC_SET_MANAGE_TABS => {
                if show_tab_management_dialog(self.hwnd, self.font, self.state.clone()) {
                    let msg = t("Tab order and visibility saved. Restart Tunevia to apply changes.");
                    self.set_status(&msg);
                    nvda::speak(&msg);
                }
            }
            IDC_SET_OPEN_EQ => {
                self.handle_command(CMD_OPEN_EQ);
                self.sync_settings_to_ui();
            }
            IDC_SET_OPEN_SPATIAL => {
                self.handle_command(CMD_OPEN_SPATIAL);
                self.sync_settings_to_ui();
            }
            IDC_SET_SFX_TEST => {
                let st = self.state.lock().unwrap();
                sound_fx::play(&st.settings, "load_complete");
            }
            IDC_SET_SFX_EVENTS => {
                show_sound_settings_dialog(self.hwnd, self.font, self.state.clone());
                self.sync_settings_to_ui();
            }
            IDC_SET_DL_DIR_BROWSE => {
                if let Some(dir) = browse_folder_dialog(self.hwnd, &t("Select Download Folder")) {
                    set_text(self.set_dl_dir, &dir.to_string_lossy());
                    self.save_settings_from_ui(true);
                }
            }
            IDC_SET_COOKIES_BROWSE => {
                let filter = "Cookies Files (*.txt)\0*.txt\0All Files (*.*)\0*.*\0";
                if let Some(path) = open_file_dialog(self.hwnd, &t("Select cookies.txt File"), filter) {
                    set_text(self.set_cookies_path, &path.to_string_lossy());
                    {
                        let mut st = self.state.lock().unwrap();
                        st.settings.cookies_disabled = false;
                    }
                    self.save_settings_from_ui(true);
                }
            }
            IDC_SET_COOKIES_CLEAR => {
                set_text(self.set_cookies_path, "");
                {
                    let mut st = self.state.lock().unwrap();
                    st.settings.cookies_file_path.clear();
                    st.settings.cookies_disabled = true;
                    save_settings(&st.settings);
                }
                nvda::speak(&t("Cookies file path cleared"));
            }
            IDC_SET_OPEN_DOWNLOADER => self.handle_command(CMD_OPEN_DOWNLOADER),
            IDC_SET_UPDATE_YTDLP => self.handle_command(CMD_UPDATE_YTDLP),
            IDC_HELP_SHORTCUTS => self.handle_command(CMD_SHOW_SHORTCUTS),
            IDC_HELP_README => {
                let body = load_localized_doc("readme");
                set_text(self.help_text, &body.replace("\r\n", "\n").replace('\n', "\r\n"));
                unsafe {
                    let _ = SetFocus(self.help_text);
                }
                nvda::speak(&t("User Guide loaded"));
            }
            IDC_HELP_CHANGELOG => self.handle_command(CMD_SHOW_CHANGELOG),
            IDC_HELP_UPDATES => self.handle_command(CMD_CHECK_UPDATES),
            IDC_HELP_ABOUT => self.handle_command(CMD_SHOW_ABOUT),
            IDC_HELP_COPY => {
                let txt = get_text(self.help_text);
                if !txt.trim().is_empty() && copy_text_to_clipboard(&txt) {
                    nvda::speak(&t("User guide copied to clipboard"));
                }
            }
            _ => {}
        }
    }

    fn resolve_track_for_listbox(&self, src: HWND, idx: usize) -> Option<TrackItem> {
        let hist_orig = if src == self.hist_list {
            self.hist_filtered_indices.borrow().get(idx).copied()
        } else {
            None
        };
        let st = self.state.lock().unwrap();
        if src == self.yt_results {
            st.search_results.get(idx).cloned()
        } else if src == self.yt_related {
            st.related_videos.get(idx).cloned()
        } else if src == self.disc_list {
            st.discovery_items.get(idx).cloned()
        } else if src == self.radar_list {
            st.radar_items.get(idx).cloned()
        } else if src == self.hist_list {
            hist_orig.and_then(|orig| st.settings.play_history.get(orig).cloned())
        } else if src == self.acc.list {
            self.account_track(idx)
        } else if src == self.shorts.list {
            self.short_track(idx)
        } else if src == self.fav_list {
            if let Some(ref pl_name) = st.active_playlist_name {
                st.playlists.tracks(pl_name).into_iter().nth(idx)
            } else {
                st.settings.favorites.get(idx).cloned()
            }
        } else {
            None
        }
    }

    fn is_track_listbox(&self, hwnd: HWND) -> bool {
        !hwnd.0.is_null()
            && (hwnd == self.yt_results
                || hwnd == self.yt_related
                || hwnd == self.disc_list
                || hwnd == self.radar_list
                || hwnd == self.hist_list
                || hwnd == self.fav_list
                || hwnd == self.acc.list
                || hwnd == self.shorts.list)
    }

    fn handle_context_menu(&self, src: HWND, x: i32, y: i32) -> bool {
        if !self.is_track_listbox(src) {
            return false;
        }
        unsafe {
            let is_keyboard = x == -1 && y == -1;
            if !is_keyboard {
                let mut pt = POINT { x, y };
                if ScreenToClient(src, &mut pt).as_bool() {
                    let hit = SendMessageW(
                        src,
                        LB_ITEMFROMPOINT,
                        WPARAM(0),
                        LPARAM((((pt.y & 0xFFFF) << 16) | (pt.x & 0xFFFF)) as isize),
                    )
                    .0 as u32;
                    if (hit >> 16) == 0 {
                        listbox_set_sel(src, (hit & 0xFFFF) as usize);
                    }
                }
            }
            let Some(idx) = listbox_get_sel(src) else {
                return true;
            };
            let (mx, my) = if is_keyboard {
                let mut item_rc = RECT::default();
                let res = SendMessageW(
                    src,
                    LB_GETITEMRECT,
                    WPARAM(idx),
                    LPARAM(&mut item_rc as *mut _ as isize),
                )
                .0;
                let mut pt = if res >= 0 {
                    POINT { x: item_rc.left + 20, y: item_rc.bottom }
                } else {
                    POINT { x: 20, y: 20 }
                };
                let _ = ClientToScreen(src, &mut pt);
                (pt.x, pt.y)
            } else {
                (x, y)
            };

            let track = self.resolve_track_for_listbox(src, idx);
            if track.is_none() && src != self.acc.list {
                return true;
            }
            if let Ok(st) = self.state.lock() {
                sound_fx::play(&st.settings, "popup_open");
            }
            let Some(track) = track else {
                self.show_account_entry_menu(idx, mx, my);
                return true;
            };

            let Ok(menu) = CreatePopupMenu() else {
                return true;
            };
            let is_fav_list = src == self.fav_list;
            let is_hist_list = src == self.hist_list;
            let in_custom_playlist = is_fav_list && self.state.lock().unwrap().active_playlist_name.is_some();
            let fav_label = if in_custom_playlist {
                t("Remove from Playlist")
            } else if is_fav_list {
                t("Remove from Favorites")
            } else {
                t("Add to Favorites")
            };
            let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(wide(&t("Play")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(wide(&t("Play Next")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(wide(&t("Add to Queue")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 4, PCWSTR(wide(&fav_label).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 5, PCWSTR(wide(&t("Add to Playlist...")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 6, PCWSTR(wide(&t("Download")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 7, PCWSTR(wide(&t("View Channel Videos")).as_ptr()));
            let radio_on = self.state.lock().unwrap().radio_mode;
            let radio_label = t(if radio_on { "Stop Radio" } else { "Start Radio" });
            let _ = AppendMenuW(menu, MF_STRING, 8, PCWSTR(wide(&radio_label).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 9, PCWSTR(wide(&t("Video Comments")).as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 10, PCWSTR(wide(&t("Open Video in Browser")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 11, PCWSTR(wide(&t("Open Channel in Browser")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 12, PCWSTR(wide(&t("Copy Link")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 13, PCWSTR(wide(&t("Copy Title")).as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 14, PCWSTR(wide(&t("Copy Share Text")).as_ptr()));
            if is_hist_list {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(menu, MF_STRING, 15, PCWSTR(wide(&t("Remove from History")).as_ptr()));
            }

            self.append_account_menu(menu, src);

            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN,
                mx,
                my,
                0,
                self.hwnd,
                None,
            )
            .0 as usize;
            let _ = DestroyMenu(menu);

            match chosen {
                1 => self.play_track(track, false),
                2 => {
                    let title = track.title.clone();
                    {
                        let mut st = self.state.lock().unwrap();
                        st.queue.push_front(track);
                    }
                    nvda::speak(&tf("Playing {} next", &[&title]));
                }
                3 => {
                    let title = track.title.clone();
                    {
                        let mut st = self.state.lock().unwrap();
                        st.queue.push_back(track);
                    }
                    nvda::speak(&tf("Added {} to queue", &[&title]));
                }
                4 => {
                    if is_fav_list {
                        let msg = {
                            let mut st = self.state.lock().unwrap();
                            if let Some(pl_name) = st.active_playlist_name.clone() {
                                st.playlists.remove_track(&pl_name, idx);
                                t("Removed from playlist")
                            } else {
                                if idx < st.settings.favorites.len() {
                                    st.settings.favorites.remove(idx);
                                    save_settings(&st.settings);
                                }
                                t("Removed from favorites")
                            }
                        };
                        self.refresh_favorites_list();
                        self.refresh_favorite_button();
                        nvda::speak(&msg);
                    } else {
                        let added = {
                            let mut st = self.state.lock().unwrap();
                            if !st.settings.favorites.iter().any(|f| f.url == track.url) {
                                st.settings.favorites.push(track.clone());
                                save_settings(&st.settings);
                                true
                            } else {
                                false
                            }
                        };
                        if added {
                            self.refresh_favorites_list();
                            self.refresh_favorite_button();
                            nvda::speak(&tf("Added {} to favorites", &[&track.title]));
                        } else {
                            nvda::speak(&t("Already in favorites"));
                        }
                    }
                }
                5 => {
                    let mut names = self.state.lock().unwrap().playlists.names();
                    let target_pl = if names.is_empty() {
                        show_input_dialog(
                            self.hwnd,
                            self.font,
                            &t("New Playlist"),
                            &t("No playlists yet. Enter a name for a new playlist:"),
                            "",
                        )
                        .and_then(|n| {
                            let clean = n.trim().to_string();
                            if clean.is_empty() {
                                None
                            } else {
                                self.state.lock().unwrap().playlists.create(&clean);
                                self.refresh_playlist_selector();
                                Some(clean)
                            }
                        })
                    } else {
                        names.push(t("+ Create New Playlist..."));
                        show_list_picker(
                            self.hwnd,
                            self.font,
                            &t("Add to Playlist"),
                            &t("Select a playlist:"),
                            &names,
                        )
                        .and_then(|sel| {
                            if sel + 1 == names.len() {
                                show_input_dialog(
                                    self.hwnd,
                                    self.font,
                                    &t("New Playlist"),
                                    &t("Enter playlist name:"),
                                    "",
                                )
                                .and_then(|n| {
                                    let clean = n.trim().to_string();
                                    if clean.is_empty() {
                                        None
                                    } else {
                                        self.state.lock().unwrap().playlists.create(&clean);
                                        self.refresh_playlist_selector();
                                        Some(clean)
                                    }
                                })
                            } else {
                                names.get(sel).cloned()
                            }
                        })
                    };
                    if let Some(pl_name) = target_pl {
                        let added = self.state.lock().unwrap().playlists.add_track(&pl_name, track.clone());
                        self.refresh_favorites_list();
                        if added {
                            nvda::speak(&tf("Added {} to {}", &[&track.title, &pl_name]));
                        } else {
                            nvda::speak(&tf("Already in {}", &[&pl_name]));
                        }
                    }
                }
                6 => {
                    show_downloader_dialog(
                        self.hwnd,
                        self.font,
                        self.state.clone(),
                        self.tx.clone(),
                        None,
                        Some((track.url, track.title)),
                    );
                    self.sync_settings_to_ui();
                }
                7 => {
                    let cid = if !track.channel_id.is_empty() {
                        track.channel_id.clone()
                    } else {
                        track.channel_url.clone()
                    };
                    if !cid.is_empty() {
                        if let Some(yt_idx) = self.tab_keys.iter().position(|k| k == "youtube") {
                            self.switch_tab(yt_idx, false);
                        }
                        self.load_channel_videos(cid, None, false);
                    } else {
                        nvda::speak(&t("No channel ID available for this item"));
                    }
                }
                MENU_YT_LIKE..=MENU_YT_REMOVE => self.run_account_menu_item(chosen, track),
                8 if radio_on => {
                    self.state.lock().unwrap().radio_mode = false;
                    nvda::speak(&t("Radio mode stopped"));
                }
                8 => {
                    let (same_track, ended) = {
                        let mut st = self.state.lock().unwrap();
                        st.radio_mode = true;
                        sound_fx::play(&st.settings, "radio_start");
                        // A Short repeats itself, so radio mode has to open it like any other video.
                        let same_track = !st.is_short && st.current_track.as_ref().is_some_and(|current| {
                            current.url == track.url || get_youtube_video_id(&track.url)
                                .is_some_and(|id| get_youtube_video_id(&current.url).as_ref() == Some(&id))
                        });
                        let playback_ended = st.is_track_ended || (st.current_stream_url.is_some()
                            && st.vlc.as_ref().is_some_and(|vlc| {
                                let state = vlc.state();
                                matches!(state, PlayerState::Ended | PlayerState::Error)
                                    || (state == PlayerState::Stopped && st.stream_progress_at.is_none())
                                    || has_stream_stalled(state, st.stream_progress_at)
                                    || (self.url_refresh_in_flight.get() && st.streamguard_retries > 0)
                            }));
                        (same_track, playback_ended)
                    };
                    nvda::speak(&t("Radio mode started"));
                    if !same_track {
                        self.play_track_at(track, self.video_hwnd.get().is_some(), Some(0));
                    } else if ended {
                        if self.url_refresh_in_flight.replace(false) {
                            self.next_stream_request();
                        }
                        self.play_next_in_queue(true);
                    }
                }
                9 => self.load_comments(track.url),
                10 => {
                    if !track.url.is_empty() {
                        open_url_in_browser(&track.url);
                        nvda::speak(&t("Opened video in browser"));
                    }
                }
                11 => {
                    let ch_url = if !track.channel_url.is_empty() {
                        track.channel_url.clone()
                    } else if !track.channel_id.is_empty() {
                        format!("https://www.youtube.com/channel/{}", track.channel_id)
                    } else {
                        String::new()
                    };
                    if !ch_url.is_empty() {
                        open_url_in_browser(&ch_url);
                        nvda::speak(&t("Opened channel in browser"));
                    } else {
                        nvda::speak(&t("No channel URL available for this item"));
                    }
                }
                12 => {
                    if copy_text_to_clipboard(&track.url) {
                        nvda::speak(&t("Link copied to clipboard"));
                    }
                }
                13 => {
                    if copy_text_to_clipboard(&track.title) {
                        nvda::speak(&t("Title copied to clipboard"));
                    }
                }
                14 => {
                    let share = format!(
                        "Listening to: {} - {} via Tunevia {}",
                        track.title, track.uploader, track.url
                    );
                    if copy_text_to_clipboard(&share) {
                        nvda::speak(&t("Share text copied to clipboard"));
                    }
                }
                15 if is_hist_list => {
                    self.handle_control_click(IDC_HIST_REMOVE, 0);
                }
                _ => {}
            }
            true
        }
    }

    fn load_comments(&self, url: String) {
        let (limit, cookies) = {
            let st = self.state.lock().unwrap();
            (st.settings.comment_fetch_limit, st.settings.effective_cookies_path())
        };
        self.set_status(&t("Loading video comments..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = ytdlp::fetch_comments(&url, limit, cookies.as_deref());
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::CommentsDone(res));
        });
    }

    fn play_selected_yt(&self) {
        if let Some(idx) = listbox_get_sel(self.yt_results) {
            let item = self.state.lock().unwrap().search_results.get(idx).cloned();
            if let Some(track) = item {
                self.play_track(track, false);
            }
        }
    }

    fn apply_lossless_mode(&self, lossless: bool) {
        let video_mode = self.video_hwnd.get().is_some();
        {
            let mut st = self.state.lock().unwrap();
            st.settings.lossless_mode = lossless;
            save_settings(&st.settings);
            if let Some(stream_url) = st.current_stream_url.clone() {
                let pos_ms = st
                    .vlc
                    .as_ref()
                    .map(|v| v.get_time_ms())
                    .filter(|&p| p > 0)
                    .unwrap_or(st.last_known_pos_ms)
                    .max(0);
                let agent = st.current_stream_user_agent.clone();
                let video_audio = st.current_video_audio_url.clone();
                if let Some(vlc) = st.vlc.as_mut() {
                    if video_mode {
                        if let Some(vh) = self.video_hwnd.get() {
                            vlc.set_hwnd(vh.0);
                        }
                    }
                    let _ = vlc.load_and_play_at(&stream_url, lossless, video_mode, pos_ms, &agent, video_audio.as_deref());
                }
            }
            st.sync_dsp_from_settings();
        }
        checkbox_set(self.set_lossless, lossless);
        self.refresh_player_flags();
        nvda::speak(&t(if lossless {
            "Lossless Bit-Perfect Mode On"
        } else {
            "Lossless Mode Off"
        }));
    }

    fn save_settings_from_ui(&self, announce: bool) {
        let verbs = [NVDA_VERBOSITY_OFF, NVDA_VERBOSITY_QUIET, NVDA_VERBOSITY_DEFAULT, NVDA_VERBOSITY_VERBOSE];
        let fmts = ["mp3", "m4a", "opus", "flac", "wav"];

        let lang_idx = combobox_get_sel(self.set_lang).unwrap_or(0);
        let theme_idx = combobox_get_sel(self.set_theme).unwrap_or(0);
        let search_mode_idx = combobox_get_sel(self.set_search_mode).unwrap_or(0);
        let pref_audio_lang_idx = combobox_get_sel(self.set_pref_audio_lang).unwrap_or(0);
        let comment_idx = combobox_get_sel(self.set_comment_limit).unwrap_or(0);
        let seek_idx = combobox_get_sel(self.set_seek_interval).unwrap_or(2);
        let rate_idx = combobox_get_sel(self.set_playback_rate).unwrap_or(2);
        let verb_idx = combobox_get_sel(self.set_verbosity).unwrap_or(2);
        let fmt_idx = combobox_get_sel(self.set_dl_fmt).unwrap_or(0);

        let vol = trackbar_get_pos(self.set_volume).clamp(0, 100);
        let bass = trackbar_get_pos(self.set_bass).clamp(0, 100);
        let sfx_vol = trackbar_get_pos(self.set_sfx_vol).clamp(0, 100);

        let top;
        let global_hk_enabled;
        let mut language_changed = false;
        {
            let mut st = self.state.lock().unwrap();
            if let Some((code, _)) = AVAILABLE_LANGUAGES.get(lang_idx) {
                if st.settings.language != *code {
                    language_changed = true;
                    st.settings.language = (*code).to_string();
                    i18n::set_language(code);
                }
            }
            st.settings.theme = if theme_idx == 1 { THEME_DARK.into() } else { THEME_LIGHT.into() };
            self.is_dark.set(theme_idx == 1);
            st.settings.search_mode = if search_mode_idx == 1 { "ytmusic".into() } else { "youtube".into() };
            st.settings.preferred_audio_language = PREFERRED_AUDIO_LANG_OPTIONS
                .get(pref_audio_lang_idx)
                .map(|(code, _)| (*code).to_string())
                .unwrap_or_default();
            if let Some(&lim) = COMMENT_LIMIT_OPTIONS.get(comment_idx) {
                st.settings.comment_fetch_limit = lim;
            }
            st.settings.always_on_top = checkbox_get(self.set_top);
            st.settings.minimize_to_tray = checkbox_get(self.set_tray);
            st.settings.monitor_clipboard_for_urls = checkbox_get(self.set_clipboard);
            st.settings.auto_check_updates = checkbox_get(self.set_auto_updates);
            st.settings.enable_search_suggestions = checkbox_get(self.set_search_suggestions);

            if let Some(&(_, secs)) = SEEK_INTERVAL_OPTIONS.get(seek_idx) {
                st.settings.seek_interval = secs;
            }
            st.settings.volume = vol;
            if let Some(&(_, rate)) = PLAYBACK_RATE_OPTIONS.get(rate_idx) {
                st.settings.playback_rate = rate;
            }
            st.settings.autoplay_enabled = checkbox_get(self.set_autoplay);
            st.settings.auto_fetch_lyrics = checkbox_get(self.set_auto_lyrics);
            st.settings.remember_playback_position = checkbox_get(self.set_remember_pos);
            st.settings.enable_sponsorblock = checkbox_get(self.set_sponsorblock);
            st.settings.prefer_high_bitrate_audio = checkbox_get(self.set_high_bitrate);

            st.settings.spatial_audio_enabled = checkbox_get(self.set_spatial);
            st.settings.equalizer_enabled = checkbox_get(self.set_eq);
            st.settings.lossless_mode = checkbox_get(self.set_lossless);
            st.settings.mono_audio = checkbox_get(self.set_mono);
            st.settings.audio_normalization = checkbox_get(self.set_normalize);
            st.settings.vocal_clarity_enabled = checkbox_get(self.set_vocal);
            st.settings.bass_boost = bass;

            if let Some(&v) = verbs.get(verb_idx) {
                st.settings.nvda_verbosity = v.to_string();
                nvda::set_verbosity(v);
            }
            let shortcuts_on = checkbox_get(self.set_player_shortcuts);
            st.settings.enable_player_shortcuts = shortcuts_on;
            self.player_shortcuts_enabled.set(shortcuts_on);

            st.settings.sound_effects_enabled = checkbox_get(self.set_sfx);
            st.settings.sound_effects_volume = sfx_vol;

            let dl_dir = get_text(self.set_dl_dir).trim().to_string();
            if !dl_dir.is_empty() {
                st.settings.download_dir = dl_dir;
            }
            if let Some(&f) = fmts.get(fmt_idx) {
                st.settings.download_audio_format = f.to_string();
            }
            let cookies_str = get_text(self.set_cookies_path).trim().to_string();
            st.settings.cookies_file_path = cookies_str.clone();
            if !cookies_str.is_empty() {
                st.settings.cookies_disabled = false;
            }

            st.sync_dsp_from_settings();

            top = st.settings.always_on_top;
            global_hk_enabled = features::is_feature_enabled(&st.settings, features::FEATURE_GLOBAL_HOTKEYS);
            let tray = st.settings.minimize_to_tray && features::is_feature_enabled(&st.settings, features::FEATURE_SYSTEM_TRAY);
            if tray && !st.tray_active {
                add_or_update_tray(self.hwnd, "Tunevia", true);
                st.tray_active = true;
            } else if !tray && st.tray_active {
                remove_tray(self.hwnd);
                st.tray_active = false;
            }
            if announce || language_changed {
                save_settings(&st.settings);
            } else {
                save_settings_debounced(&st.settings);
            }
        }

        trackbar_set_pos(self.pl_vol, vol);
        combobox_set_sel(self.pl_rate, rate_idx);
        combobox_set_sel(self.yt_mode, search_mode_idx);
        checkbox_set(self.lyr_auto_fetch, checkbox_get(self.set_auto_lyrics));
        checkbox_set(self.pl_autoplay, checkbox_get(self.set_autoplay));

        if global_hk_enabled {
            register_global_hotkeys(self.hwnd);
        } else {
            unregister_global_hotkeys(self.hwnd);
        }

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                if top { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
            let _ = InvalidateRect(self.hwnd, None, true);
            for &p in &self.tab_panels {
                let _ = InvalidateRect(p, None, true);
            }
            for &pg in &self.set_pages {
                let _ = InvalidateRect(pg, None, true);
            }
        }
        self.refresh_player_flags();
        if language_changed {
            build_menus(self.hwnd);
            let msg = t("Language updated. Menu bar refreshed; please restart Tunevia to apply the new language to all tabs and controls.");
            self.set_status(&msg);
            nvda::speak(&msg);
            show_info(self.hwnd, &t("Language Changed"), &msg);
        } else if announce {
            self.set_status(&t("Settings saved."));
            nvda::speak(&t("Settings saved"));
        }
    }

    fn on_resize(&self) {
        let mut rc = RECT::default();
        unsafe {
            if GetClientRect(self.hwnd, &mut rc).is_err() {
                return;
            }
            let w = (rc.right - rc.left).max(400);
            let h = (rc.bottom - rc.top).max(300);
            let _ = MoveWindow(self.tab_ctrl, 8, 8, w - 16, h - 42, true);
            let _ = MoveWindow(self.status_bar, 8, h - 30, w - 16, 24, true);
            let pw = (w - 28).max(360);
            let ph = (h - 78).max(240);
            for &p in &self.tab_panels {
                let _ = MoveWindow(p, 14, 40, pw, ph, true);
            }
            if !self.set_pages.is_empty() {
                let page_w = (pw - 226).max(260);
                let page_h = (ph - 16).max(220);
                for &pg in &self.set_pages {
                    let _ = MoveWindow(pg, 218, 8, page_w, page_h, true);
                }
            }
        }
    }
}

unsafe extern "system" fn main_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP_EVENT => {
            if let Some(ui) = current_ui() {
                ui.process_events();
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if let Some(ui) = current_ui() {
                if wparam.0 == TIMER_TICK_ID {
                    ui.on_timer_tick();
                } else if wparam.0 == TIMER_CLIPBOARD_ID {
                    ui.on_clipboard_tick();
                } else if wparam.0 == TIMER_SUGGESTIONS_ID {
                    ui.fetch_suggestions_now();
                } else if wparam.0 == TIMER_ACCOUNT_ID {
                    ui.apply_account_section();
                } else if wparam.0 == TIMER_ACCOUNT_PRELOAD_ID {
                    ui.preload_account_selection();
                } else if wparam.0 == TIMER_SHORTS_ID {
                    ui.on_shorts_tick();
                } else if wparam.0 == TIMER_SHORTS_START_ID {
                    ui.start_selected_short();
                }
            }
            return LRESULT(0);
        }
        // Windows gives the focus to the main window itself after Alt+Tab, where the keyboard does nothing.
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 {
                let focused = GetFocus();
                if let Some(ui) = current_ui() {
                    if IsChild(hwnd, focused).as_bool() {
                        ui.last_focus.set(focused);
                    }
                }
            }
        }
        WM_SETFOCUS => {
            if let Some(ui) = current_ui() {
                ui.restore_focus();
                return LRESULT(0);
            }
        }
        WM_SYSCOMMAND => {
            if (wparam.0 & 0xFFF0) == SC_MINIMIZE_CMD {
                let hide_to_tray = current_ui()
                    .map(|ui| {
                        let st = ui.state.lock().unwrap();
                        st.settings.minimize_to_tray && st.tray_active
                    })
                    .unwrap_or(false);
                if hide_to_tray {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    nvda::speak(&t("Minimized to system tray"));
                    return LRESULT(0);
                }
            }
        }
        WM_SIZE => {
            if let Some(ui) = current_ui() {
                ui.on_resize();
            }
            return LRESULT(0);
        }
        WM_NOTIFY => {
            let hdr = &*(lparam.0 as *const NMHDR);
            if hdr.idFrom as isize == IDC_TAB && hdr.code == TCN_SELCHANGE {
                if let Some(ui) = current_ui() {
                    let sel = SendMessageW(ui.tab_ctrl, TCM_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    if sel >= 0 {
                        ui.switch_tab(sel as usize, false);
                    }
                }
                return LRESULT(0);
            }
        }
        WM_CONTEXTMENU => {
            if let Some(ui) = current_ui() {
                let src = HWND(wparam.0 as *mut _);
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if ui.handle_context_menu(src, x, y) {
                    return LRESULT(0);
                }
            }
        }
        WM_HSCROLL => {
            let src = HWND(lparam.0 as *mut _);
            if let Some(ui) = current_ui() {
                if src == ui.pl_vol {
                    let vol = SendMessageW(ui.pl_vol, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
                    let clamped = vol.clamp(0, 100);
                    let mut st = ui.state.lock().unwrap();
                    st.settings.volume = clamped;
                    st.sync_dsp_from_settings();
                    save_settings_debounced(&st.settings);
                    drop(st);
                    trackbar_set_pos(ui.set_volume, clamped);
                    set_text(ui.set_volume_lbl, &format!("{} ({}%):", t("Volume"), clamped));
                } else if src == ui.pl_seek {
                    let pos_scaled = SendMessageW(ui.pl_seek, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as f64;
                    let st = ui.state.lock().unwrap();
                    if let Some(vlc) = &st.vlc {
                        let len = vlc.get_length_ms();
                        if len > 0 {
                            vlc.set_time_ms(((pos_scaled / 1000.0) * len as f64) as i64);
                        }
                    }
                } else if src == ui.set_volume {
                    let vol = trackbar_get_pos(ui.set_volume).clamp(0, 100);
                    set_text(ui.set_volume_lbl, &format!("{} ({}%):", t("Volume"), vol));
                    ui.save_settings_from_ui(false);
                } else if src == ui.set_bass {
                    let bass = trackbar_get_pos(ui.set_bass).clamp(0, 100);
                    set_text(ui.set_bass_lbl, &format!("{} ({}%):", t("Bass Boost"), bass));
                    ui.save_settings_from_ui(false);
                } else if src == ui.set_sfx_vol {
                    let sv = trackbar_get_pos(ui.set_sfx_vol).clamp(0, 100);
                    set_text(ui.set_sfx_vol_lbl, &format!("{} ({}%):", t("Sound Effects Volume"), sv));
                    ui.save_settings_from_ui(false);
                }
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if let Some(ui) = current_ui() {
                if (1000..2000).contains(&id) {
                    ui.handle_command(id);
                } else {
                    ui.handle_control_click(id as isize, code);
                }
            }
            return LRESULT(0);
        }
        WM_HOTKEY => {
            let hk = wparam.0 as i32;
            if let Some(ui) = current_ui() {
                match hk {
                    HK_GLOBAL_PLAY_PAUSE => ui.handle_command(CMD_PLAY_PAUSE),
                    HK_GLOBAL_REWIND => ui.handle_command(CMD_REWIND),
                    HK_GLOBAL_FFWD => ui.handle_command(CMD_FFWD),
                    HK_GLOBAL_VOL_UP => ui.handle_command(CMD_VOL_UP),
                    HK_GLOBAL_VOL_DOWN => ui.handle_command(CMD_VOL_DOWN),
                    HK_GLOBAL_PLAY_NEXT => ui.handle_command(CMD_NEXT_TRACK),
                    HK_GLOBAL_PLAY_PREV => ui.handle_command(CMD_PREV_TRACK),
                    HK_GLOBAL_SHOW_WINDOW => {
                        if IsWindowVisible(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        } else {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        }
                    }
                    _ => {}
                }
            }
            return LRESULT(0);
        }
        WM_TRAY_ICON => {
            let ev = lparam.0 as u32;
            if ev == WM_LBUTTONDBLCLK {
                if IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            } else if ev == WM_RBUTTONUP {
                let _ = SetForegroundWindow(hwnd);
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                if let Ok(menu) = CreatePopupMenu() {
                    let is_vis = IsWindowVisible(hwnd).as_bool();
                    let is_playing = current_ui()
                        .map(|ui| {
                            ui.state
                                .lock()
                                .unwrap()
                                .vlc
                                .as_ref()
                                .map(|v| v.is_playing())
                                .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    let show_lbl = if is_vis {
                        t("Hide Tunevia")
                    } else {
                        t("Show Tunevia")
                    };
                    let play_lbl = if is_playing { t("Pause") } else { t("Play") };
                    let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(wide(&show_lbl).as_ptr()));
                    let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(wide(&play_lbl).as_ptr()));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(wide(&t("Exit Tunevia")).as_ptr()));
                    let chosen = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN,
                        pt.x,
                        pt.y,
                        0,
                        hwnd,
                        None,
                    )
                    .0 as usize;
                    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                    let _ = DestroyMenu(menu);
                    match chosen {
                        1 => {
                            if is_vis {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                            } else {
                                let _ = ShowWindow(hwnd, SW_RESTORE);
                                let _ = SetForegroundWindow(hwnd);
                            }
                        }
                        2 => {
                            if let Some(ui) = current_ui() {
                                ui.handle_command(CMD_PLAY_PAUSE);
                            }
                        }
                        3 => {
                            let _ = DestroyWindow(hwnd);
                        }
                        _ => {}
                    }
                }
            }
            return LRESULT(0);
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let hdc = HDC(wparam.0 as *mut _);
            if let Some(ui) = current_ui() {
                if ui.is_dark.get() {
                    SetTextColor(hdc, COLORREF(0x00F2F2F2));
                    SetBkColor(hdc, COLORREF(0x0024211E));
                    return LRESULT(ui.dark_bg.0 as isize);
                } else {
                    SetTextColor(hdc, COLORREF(0x001A1A1A));
                    SetBkColor(hdc, COLORREF(0x00F5F5F5));
                    return LRESULT(ui.light_bg.0 as isize);
                }
            }
        }
        WM_CLOSE => {
            let hide_to_tray = current_ui()
                .map(|ui| {
                    let st = ui.state.lock().unwrap();
                    st.settings.minimize_to_tray && st.tray_active
                })
                .unwrap_or(false);
            if hide_to_tray {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return LRESULT(0);
            }
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_TICK_ID);
            let _ = KillTimer(hwnd, TIMER_CLIPBOARD_ID);
            let _ = KillTimer(hwnd, TIMER_SUGGESTIONS_ID);
            let _ = KillTimer(hwnd, TIMER_ACCOUNT_ID);
            let _ = KillTimer(hwnd, TIMER_ACCOUNT_PRELOAD_ID);
            let _ = KillTimer(hwnd, TIMER_SHORTS_ID);
            let _ = KillTimer(hwnd, TIMER_SHORTS_START_ID);
            unregister_global_hotkeys(hwnd);
            remove_tray(hwnd);
            let taken = APP.with(|c| c.borrow_mut().take());
            if let Some(ui) = taken {
                if let Some(vh) = ui.video_hwnd.get() {
                    if IsWindow(vh).as_bool() {
                        let _ = DestroyWindow(vh);
                    }
                }
                let mut rc = RECT::default();
                if !IsIconic(hwnd).as_bool() && GetWindowRect(hwnd, &mut rc).is_ok() {
                    let w = rc.right - rc.left;
                    let h = rc.bottom - rc.top;
                    if w >= 400 && h >= 300 {
                        let mut st = ui.state.lock().unwrap();
                        st.settings.window_size = [w, h];
                        st.settings.window_position = [rc.left, rc.top];
                        save_settings(&st.settings);
                    }
                } else {
                    let st = ui.state.lock().unwrap();
                    save_settings(&st.settings);
                }
                let _ = DeleteObject(ui.dark_bg);
                let _ = DeleteObject(ui.light_bg);
                let _ = DeleteObject(ui.font);
            }
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn has_stream_stalled(state: PlayerState, last_progress: Option<Instant>) -> bool {
    state != PlayerState::Paused
        && last_progress.is_some_and(|at| {
            at.elapsed() >= stream_proxy::UPSTREAM_RETRY_BUDGET + Duration::from_secs(5)
        })
}

/// A track that was played to its last seconds starts over instead of ending right away.
fn is_finished_position(position_ms: i64, duration_secs: u64) -> bool {
    duration_secs > 0 && position_ms >= (duration_secs as i64).saturating_mul(1000) - 5_000
}

/// A track from a pasted link only has its address as title until YouTube answers.
fn has_real_title(track: &TrackItem) -> bool {
    !track.title.is_empty() && !track.title.starts_with("http")
}

/// Takes the first related video that was not played recently. YouTube often suggests the previous
/// video first, so taking just any would switch between the same two forever.
fn take_fresh_track(related: &mut Vec<TrackItem>, played: &[TrackItem]) -> Option<TrackItem> {
    let played_ids: HashSet<String> = played.iter().filter_map(|track| get_youtube_video_id(&track.url)).collect();
    let fresh = related
        .iter()
        .position(|track| get_youtube_video_id(&track.url).is_none_or(|id| !played_ids.contains(&id)));
    (!related.is_empty()).then(|| related.remove(fresh.unwrap_or(0)))
}

fn remember_previous_track(previous: &mut Vec<TrackItem>, track: &TrackItem) {
    const MAX_PREVIOUS_TRACKS: usize = 100;
    previous.push(track.clone());
    let excess = previous.len().saturating_sub(MAX_PREVIOUS_TRACKS);
    previous.drain(..excess);
}

fn pop_previous_track(previous: &mut Vec<TrackItem>, current_url: Option<&str>) -> Option<TrackItem> {
    while let Some(track) = previous.pop() {
        if Some(track.url.as_str()) != current_url {
            return Some(track);
        }
    }
    None
}

fn ended_before_track_finished(position_ms: i64, duration_ms: i64) -> bool {
    duration_ms > 0
        && duration_ms.saturating_sub(position_ms) > (duration_ms / 10).clamp(250, 1_500)
}

#[cfg(test)]
mod playback_tests {
    use super::*;

    #[test]
    fn detects_a_stalled_audio_clock_without_restarting_paused_or_stopped_playback() {
        let overdue = Instant::now() - stream_proxy::UPSTREAM_RETRY_BUDGET - Duration::from_secs(6);
        assert!(has_stream_stalled(PlayerState::Playing, Some(overdue)));
        assert!(has_stream_stalled(PlayerState::Buffering, Some(overdue)));
        assert!(!has_stream_stalled(PlayerState::Paused, Some(overdue)));
        assert!(!has_stream_stalled(PlayerState::Stopped, None));
    }

    #[test]
    fn detects_early_eof_without_reconnecting_at_the_natural_end() {
        assert!(ended_before_track_finished(300_000, 420_000));
        assert!(!ended_before_track_finished(419_000, 420_000));
        assert!(!ended_before_track_finished(0, 0));
    }

    #[test]
    fn previous_track_keeps_going_back_instead_of_bouncing_between_two() {
        let track = |url: &str| -> TrackItem {
            serde_json::from_value(serde_json::json!({ "url": url })).unwrap()
        };
        let mut previous = vec![track("a"), track("b"), track("c")];
        assert_eq!(pop_previous_track(&mut previous, Some("c")).unwrap().url, "b");
        assert_eq!(pop_previous_track(&mut previous, Some("b")).unwrap().url, "a");
        assert!(pop_previous_track(&mut previous, Some("a")).is_none());

        for n in 0..150 {
            remember_previous_track(&mut previous, &track(&n.to_string()));
        }
        assert_eq!(previous.len(), 100);
        assert_eq!(pop_previous_track(&mut previous, None).unwrap().url, "149");
    }

    #[test]
    fn a_finished_track_starts_over_instead_of_resuming_at_its_end() {
        assert!(is_finished_position(299_000, 300));
        assert!(!is_finished_position(200_000, 300));
        assert!(!is_finished_position(200_000, 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, name: &str, language: &str, kind: AudioKind) -> AudioTrackOption {
        AudioTrackOption {
            id: id.into(),
            display_name: name.into(),
            lang_code: language.into(),
            kind,
            is_default: kind == AudioKind::Original,
            url: String::new(),
            content_length: None,
            mime_type: String::new(),
        }
    }

    #[test]
    fn labels_say_which_audio_is_the_original() {
        let label = |name: &str, kind| audio_track_label(&track("x", name, "", kind));
        assert_eq!(label("Indonesian original", AudioKind::Original), "Indonesian (original)");
        assert_eq!(label("Indonesia - original", AudioKind::Original), "Indonesia (original)");
        assert_eq!(label("English (US)", AudioKind::AutoDubbed), "English (US) (automatic dub)");
        assert_eq!(label("American English - dubbed-auto", AudioKind::AutoDubbed), "American English (automatic dub)");
        assert_eq!(label("Original", AudioKind::Unknown), "Original");
    }

    #[test]
    fn finds_the_chosen_track_in_a_new_list() {
        let chosen = track("en-US.10", "English (US)", "en-us", AudioKind::AutoDubbed);
        let renewed = [
            track("id.hls", "Indonesia - original", "id", AudioKind::Original),
            track("en-us.hls", "American English - dubbed-auto", "en-us", AudioKind::AutoDubbed),
        ];
        assert_eq!(find_same_track(&renewed, &chosen).map(|t| t.id.as_str()), Some("en-us.hls"));
        assert!(find_same_track(&renewed[..1], &chosen).is_none());
    }
}
