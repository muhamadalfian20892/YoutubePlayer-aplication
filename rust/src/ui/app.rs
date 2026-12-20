use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use rand::Rng;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, HBRUSH, HDC, HFONT, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_STANDARD_CLASSES, ICC_TAB_CLASSES, TBM_GETPOS, TBM_SETPOS,
    TBM_SETRANGEMAX, TBM_SETRANGEMIN, TCIF_TEXT, TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW,
    TCM_SETCURSEL, TCN_SELCHANGE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SetFocus, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_NOREPEAT,
    MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateAcceleratorTableW, CreateMenu, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyAcceleratorTable, DestroyWindow, DispatchMessageW, GetClientRect,
    GetMessageW, GetWindowRect, IsDialogMessageW, IsWindowVisible, KillTimer, LoadCursorW,
    LoadIconW, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetMenu, SetTimer, SetWindowPos, ShowWindow, TranslateAcceleratorW, TranslateMessage,
    ACCEL, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON,
    CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL, CBS_DROPDOWNLIST, CS_HREDRAW,
    CS_VREDRAW, ES_AUTOHSCROLL, ES_MULTILINE, ES_READONLY, FCONTROL, FSHIFT, FVIRTKEY, HACCEL,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION, LBS_NOTIFY, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MSG, NMHDR, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_RESTORE, SW_SHOW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC,
    WM_DESTROY, WM_HOTKEY, WM_HSCROLL, WM_LBUTTONDBLCLK, WM_NOTIFY, WM_SIZE, WM_TIMER, WNDCLASSW,
    WS_BORDER, WS_CHILD, WS_EX_CONTROLPARENT, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use super::dialogs::{
    format_bookmark_row, show_command_palette, show_equalizer_dialog, show_input_dialog,
    show_list_picker, show_spatial_dialog, show_text_viewer,
};
use super::state::{AppState, DownloadTask, SharedState, UiEvent};
use super::win32_helpers::{
    add_or_update_tray, create_control, create_ui_font, get_text, listbox_add, listbox_clear,
    listbox_get_sel, listbox_set_sel, open_file_dialog, remove_tray, save_file_dialog, set_text,
    show_error, show_info, wide, WM_APP_EVENT, WM_TRAY_ICON,
};
use crate::audio::sound_fx;
use crate::audio::vlc::{PlayerState, VlcEngine};
use crate::core::constants::*;
use crate::core::features;
use crate::core::i18n::{self, t};
use crate::core::nvda;
use crate::core::paths;
use crate::core::playlists::top_played_from_history;
use crate::core::settings::{
    load_settings, save_settings, BookmarkItem, TrackItem,
};
use crate::core::updater::{self, UpdateStatus};
use crate::core::utils::{
    copy_text_to_clipboard, format_duration, format_time_ms, get_youtube_video_id, is_youtube_url,
    parse_playlist_file, read_clipboard_text, sanitize_filename, save_playlist_file,
    ParsedPlaylistEntry,
};
use crate::network::{innertube, lyrics, sponsorblock, ytdlp};

const TIMER_TICK_ID: usize = 1;
const TIMER_CLIPBOARD_ID: usize = 2;

// Menu & Accelerator Command IDs
const CMD_OPEN_LOCAL: usize = 1001;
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
const CMD_TOGGLE_NIGHT: usize = 1027;
const CMD_TOGGLE_AB_LOOP: usize = 1028;
const CMD_SLEEP_TIMER: usize = 1029;
const CMD_OPEN_QUEUE: usize = 1030;
const CMD_TOGGLE_DUCKING: usize = 1031;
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
const CMD_TAB_BASE: usize = 1100; // 1100..1109 for Ctrl+1..Ctrl+0

// Control IDs
const IDC_TAB: isize = 2000;
const IDC_YT_QUERY: isize = 2010;
const IDC_YT_MODE: isize = 2011;
const IDC_YT_SEARCH_BTN: isize = 2012;
const IDC_YT_RESULTS: isize = 2013;
const IDC_YT_PLAY_BTN: isize = 2014;
const IDC_YT_QUEUE_BTN: isize = 2015;
const IDC_YT_FAV_BTN: isize = 2016;
const IDC_YT_DL_BTN: isize = 2017;
const IDC_YT_CHANNEL_BTN: isize = 2018;
const IDC_YT_RADIO_BTN: isize = 2019;
const IDC_YT_COMMENTS_BTN: isize = 2020;
const IDC_YT_MORE_BTN: isize = 2021;
const IDC_YT_RELATED: isize = 2022;
const IDC_YT_PLAY_REL_BTN: isize = 2023;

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
const IDC_PL_LOCAL: isize = 2065;
const IDC_PL_VIDEO: isize = 2066;

const IDC_HIST_LIST: isize = 2070;
const IDC_HIST_PLAY: isize = 2071;
const IDC_HIST_COPY: isize = 2072;
const IDC_HIST_CLEAR: isize = 2073;

const IDC_FAV_LIST: isize = 2080;
const IDC_FAV_PLAY: isize = 2081;
const IDC_FAV_REMOVE: isize = 2082;
const IDC_FAV_NEW_PL: isize = 2083;
const IDC_FAV_IMPORT_M3U: isize = 2084;
const IDC_FAV_EXPORT_M3U: isize = 2085;

const IDC_LYR_TITLE: isize = 2090;
const IDC_LYR_ARTIST: isize = 2091;
const IDC_LYR_SEARCH: isize = 2092;
const IDC_LYR_TEXT: isize = 2093;
const IDC_LYR_COPY: isize = 2094;
const IDC_LYR_SAVE: isize = 2095;

const IDC_STATS_REFRESH: isize = 2100;
const IDC_STATS_TEXT: isize = 2101;

const IDC_SET_LANG: isize = 2110;
const IDC_SET_THEME: isize = 2111;
const IDC_SET_VERBOSITY: isize = 2112;
const IDC_SET_DL_FMT: isize = 2113;
const IDC_SET_DUCKING: isize = 2114;
const IDC_SET_SPONSORBLOCK: isize = 2115;
const IDC_SET_SFX: isize = 2116;
const IDC_SET_AUTO_LYRICS: isize = 2117;
const IDC_SET_REMEMBER_POS: isize = 2118;
const IDC_SET_TRAY: isize = 2119;
const IDC_SET_TOP: isize = 2120;
const IDC_SET_CLIPBOARD: isize = 2121;
const IDC_SET_SAVE: isize = 2122;

const IDC_HELP_SHORTCUTS: isize = 2130;
const IDC_HELP_README: isize = 2131;
const IDC_HELP_UPDATES: isize = 2132;
const IDC_HELP_YTDLP: isize = 2133;
const IDC_HELP_ABOUT: isize = 2134;
const IDC_HELP_DOWNLOADER: isize = 2135;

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
    video_hwnd: Option<HWND>,
    dark_bg: HBRUSH,
    light_bg: HBRUSH,

    // YouTube tab
    yt_query: HWND,
    yt_mode: HWND,
    yt_results: HWND,
    yt_related: HWND,
    yt_status: HWND,

    // Discovery tab
    disc_list: HWND,
    disc_status: HWND,

    // Radar tab
    radar_list: HWND,
    radar_status: HWND,

    // Audio Player tab
    pl_title: HWND,
    pl_time: HWND,
    pl_seek: HWND,
    pl_vol: HWND,
    pl_rate: HWND,
    pl_device: HWND,
    pl_flags: HWND,

    // History tab
    hist_list: HWND,

    // Favorites tab
    fav_list: HWND,

    // Lyrics tab
    lyr_title: HWND,
    lyr_artist: HWND,
    lyr_text: HWND,

    // Stats tab
    stats_text: HWND,

    // Settings tab
    set_lang: HWND,
    set_theme: HWND,
    set_verbosity: HWND,
    set_dl_fmt: HWND,
    set_ducking: HWND,
    set_sponsorblock: HWND,
    set_sfx: HWND,
    set_auto_lyrics: HWND,
    set_remember_pos: HWND,
    set_tray: HWND,
    set_top: HWND,
    set_clipboard: HWND,
}

thread_local! {
    static APP: RefCell<Option<MainUi>> = const { RefCell::new(None) };
}

pub fn run_app() -> Result<(), String> {
    let settings = load_settings();
    i18n::set_language(&settings.language);
    nvda::init(&settings.nvda_verbosity);
    sound_fx::init_async();

    let state = Arc::new(Mutex::new(AppState::new(settings.clone())));

    // Wire NVDA Smart Audio Ducking speech hook.
    let duck_state = state.clone();
    nvda::set_speech_hook(move |_| {
        if let Ok(st) = duck_state.lock() {
            if st.settings.nvda_ducking_enabled {
                st.dsp.trigger_duck(1.6, 0.30);
            }
        }
    });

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

    let title = format!("{} v{} - {}", APP_NAME, APP_VERSION, APP_AUTHOR);
    let title_w = wide(&title);
    let (w, h) = (settings.window_size[0].max(780), settings.window_size[1].max(560));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_CONTROLPARENT,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            80,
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
        *cell.borrow_mut() = Some(ui);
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

    let accel = create_accelerators();
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !accel.0.is_null() && TranslateAcceleratorW(hwnd, accel, &msg) != 0 {
                continue;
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
        ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'O' as u16, cmd: CMD_OPEN_LOCAL as u16 },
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
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'N' as u16, cmd: CMD_TOGGLE_NIGHT as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'A' as u16, cmd: CMD_TOGGLE_AB_LOOP as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'Z' as u16, cmd: CMD_SLEEP_TIMER as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'Q' as u16, cmd: CMD_OPEN_QUEUE as u16 },
        ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'D' as u16, cmd: CMD_TOGGLE_DUCKING as u16 },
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
        let bar = CreateMenu().unwrap();

        let m_file = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_file, MF_STRING, CMD_OPEN_LOCAL, PCWSTR(wide(&t("Open Local / Lossless Audio...\tCtrl+O")).as_ptr()));
        let _ = AppendMenuW(m_file, MF_STRING, CMD_COMMAND_PALETTE, PCWSTR(wide(&t("Command Palette...\tCtrl+K")).as_ptr()));
        let _ = AppendMenuW(m_file, MF_STRING, CMD_OPEN_DOWNLOADER, PCWSTR(wide(&t("Downloader...\tCtrl+D")).as_ptr()));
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
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_TOGGLE_NIGHT, PCWSTR(wide(&t("Toggle Night Listening\tCtrl+Shift+N")).as_ptr()));
        let _ = AppendMenuW(m_audio, MF_STRING, CMD_TOGGLE_DUCKING, PCWSTR(wide(&t("Toggle NVDA Audio Ducking\tCtrl+Shift+D")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_audio.0 as usize, PCWSTR(wide(&t("&Audio")).as_ptr()));

        let m_help = CreatePopupMenu().unwrap();
        let _ = AppendMenuW(m_help, MF_STRING, CMD_SHOW_SHORTCUTS, PCWSTR(wide(&t("Keyboard Shortcuts")).as_ptr()));
        let _ = AppendMenuW(m_help, MF_STRING, CMD_CHECK_UPDATES, PCWSTR(wide(&t("Check for Updates")).as_ptr()));
        let _ = AppendMenuW(m_help, MF_STRING, CMD_UPDATE_YTDLP, PCWSTR(wide(&t("Update yt-dlp Component")).as_ptr()));
        let _ = AppendMenuW(m_help, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m_help, MF_STRING, CMD_SHOW_ABOUT, PCWSTR(wide(&t("About Tunevia")).as_ptr()));
        let _ = AppendMenuW(bar, MF_POPUP, m_help.0 as usize, PCWSTR(wide(&t("&Help")).as_ptr()));

        let _ = SetMenu(hwnd, bar);
    }
}

fn make_panel(parent: HWND, font: HFONT, visible: bool) -> HWND {
    let style = if visible {
        WS_CHILD | WS_VISIBLE
    } else {
        WS_CHILD
    };
    create_control("STATIC", "", style, WS_EX_CONTROLPARENT, 12, 42, 860, 560, parent, 0, font)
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
        let mut label = wide(&t(tab_display_name(key)));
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

    let mut disc_list = HWND::default();
    let mut disc_status = HWND::default();

    let mut radar_list = HWND::default();
    let mut radar_status = HWND::default();

    let mut pl_title = HWND::default();
    let mut pl_time = HWND::default();
    let mut pl_seek = HWND::default();
    let mut pl_vol = HWND::default();
    let mut pl_rate = HWND::default();
    let mut pl_device = HWND::default();
    let mut pl_flags = HWND::default();

    let mut hist_list = HWND::default();
    let mut fav_list = HWND::default();
    let mut lyr_title = HWND::default();
    let mut lyr_artist = HWND::default();
    let mut lyr_text = HWND::default();
    let mut stats_text = HWND::default();

    let mut set_lang = HWND::default();
    let mut set_theme = HWND::default();
    let mut set_verbosity = HWND::default();
    let mut set_dl_fmt = HWND::default();
    let mut set_ducking = HWND::default();
    let mut set_sponsorblock = HWND::default();
    let mut set_sfx = HWND::default();
    let mut set_auto_lyrics = HWND::default();
    let mut set_remember_pos = HWND::default();
    let mut set_tray = HWND::default();
    let mut set_top = HWND::default();
    let mut set_clipboard = HWND::default();

    for (idx, key) in tab_keys.iter().enumerate() {
        let p = make_panel(hwnd, font, idx == 0);
        match key.as_str() {
            "youtube" => {
                create_control("STATIC", &t("Search YouTube or paste a URL:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 8, 220, 22, p, 0, font);
                yt_query = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 8, 32, 470, 26, p, IDC_YT_QUERY, font);
                yt_mode = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 488, 32, 130, 120, p, IDC_YT_MODE, font);
                unsafe {
                    SendMessageW(yt_mode, CB_ADDSTRING, WPARAM(0), LPARAM(wide("YouTube").as_ptr() as isize));
                    SendMessageW(yt_mode, CB_ADDSTRING, WPARAM(0), LPARAM(wide("YT Music").as_ptr() as isize));
                    SendMessageW(yt_mode, CB_SETCURSEL, WPARAM(if settings.search_mode == "ytmusic" { 1 } else { 0 }), LPARAM(0));
                }
                create_control("BUTTON", &t("Search"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 628, 31, 95, 28, p, IDC_YT_SEARCH_BTN, font);
                create_control("BUTTON", &t("Load More"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 730, 31, 100, 28, p, IDC_YT_MORE_BTN, font);

                yt_status = create_control("STATIC", &t("Enter a search query and press Enter."), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 66, 820, 22, p, 0, font);
                yt_results = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 92, 822, 210, p, IDC_YT_RESULTS, font);

                create_control("BUTTON", &t("Play"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 310, 80, 28, p, IDC_YT_PLAY_BTN, font);
                create_control("BUTTON", &t("Add to Queue"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 96, 310, 110, 28, p, IDC_YT_QUEUE_BTN, font);
                create_control("BUTTON", &t("Favorite"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 214, 310, 90, 28, p, IDC_YT_FAV_BTN, font);
                create_control("BUTTON", &t("Download"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 312, 310, 95, 28, p, IDC_YT_DL_BTN, font);
                create_control("BUTTON", &t("Channel Videos"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 415, 310, 120, 28, p, IDC_YT_CHANNEL_BTN, font);
                create_control("BUTTON", &t("Start Radio"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 543, 310, 100, 28, p, IDC_YT_RADIO_BTN, font);
                create_control("BUTTON", &t("Comments"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 651, 310, 100, 28, p, IDC_YT_COMMENTS_BTN, font);

                create_control("STATIC", &t("Related Videos:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 348, 200, 22, p, 0, font);
                yt_related = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 372, 822, 130, p, IDC_YT_RELATED, font);
                create_control("BUTTON", &t("Play Related"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 510, 120, 28, p, IDC_YT_PLAY_REL_BTN, font);
            }
            "discovery" => {
                create_control("BUTTON", &t("Load Top Charts"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 10, 150, 30, p, IDC_DISC_CHARTS_BTN, font);
                create_control("BUTTON", &t("Load New Releases"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 168, 10, 160, 30, p, IDC_DISC_NEW_BTN, font);
                disc_status = create_control("STATIC", &t("Choose Charts or New Releases to browse trending music."), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 48, 820, 22, p, 0, font);
                disc_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 76, 822, 410, p, IDC_DISC_LIST, font);
                create_control("BUTTON", &t("Play Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 496, 120, 30, p, IDC_DISC_PLAY_BTN, font);
                create_control("BUTTON", &t("Add to Queue"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 138, 496, 120, 30, p, IDC_DISC_QUEUE_BTN, font);
            }
            "radar" => {
                create_control("BUTTON", &t("Refresh Radar Recommendations"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 10, 240, 30, p, IDC_RADAR_REFRESH_BTN, font);
                radar_status = create_control("STATIC", &t("Radar suggests tracks based on your recent listening history."), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 48, 820, 22, p, 0, font);
                radar_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 76, 822, 410, p, IDC_RADAR_LIST, font);
                create_control("BUTTON", &t("Play Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 496, 120, 30, p, IDC_RADAR_PLAY_BTN, font);
                create_control("BUTTON", &t("Add to Queue"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 138, 496, 120, 30, p, IDC_RADAR_QUEUE_BTN, font);
            }
            "audio_player" => {
                pl_title = create_control("STATIC", &t("Nothing playing"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 14, 810, 28, p, 0, font);
                pl_time = create_control("STATIC", "00:00 / 00:00", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 48, 810, 24, p, 0, font);
                pl_seek = create_control("msctls_trackbar32", "Playback Position", WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 12, 78, 810, 32, p, IDC_PL_SEEK, font);
                unsafe {
                    SendMessageW(pl_seek, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
                    SendMessageW(pl_seek, TBM_SETRANGEMAX, WPARAM(0), LPARAM(1000));
                }

                create_control("BUTTON", &t("Play / Pause"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 122, 110, 32, p, IDC_PL_PLAY_PAUSE, font);
                create_control("BUTTON", &t("Stop"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 130, 122, 80, 32, p, IDC_PL_STOP, font);
                create_control("BUTTON", &t("Rewind"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 218, 122, 85, 32, p, IDC_PL_REWIND, font);
                create_control("BUTTON", &t("Forward"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 311, 122, 85, 32, p, IDC_PL_FFWD, font);
                create_control("BUTTON", &t("Previous"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 404, 122, 85, 32, p, IDC_PL_PREV, font);
                create_control("BUTTON", &t("Next"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 497, 122, 85, 32, p, IDC_PL_NEXT, font);

                create_control("STATIC", &t("Volume (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 172, 130, 22, p, 0, font);
                pl_vol = create_control("msctls_trackbar32", "Volume", WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 148, 168, 280, 28, p, IDC_PL_VOL, font);
                unsafe {
                    SendMessageW(pl_vol, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
                    SendMessageW(pl_vol, TBM_SETRANGEMAX, WPARAM(0), LPARAM(100));
                    SendMessageW(pl_vol, TBM_SETPOS, WPARAM(1), LPARAM(settings.volume as isize));
                }

                create_control("STATIC", &t("Speed:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 450, 172, 60, 22, p, 0, font);
                pl_rate = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 515, 168, 100, 180, p, IDC_PL_RATE, font);
                for (i, label) in ["0.5x", "0.75x", "1.0x", "1.25x", "1.5x", "1.75x", "2.0x"].iter().enumerate() {
                    unsafe {
                        SendMessageW(pl_rate, CB_ADDSTRING, WPARAM(0), LPARAM(wide(label).as_ptr() as isize));
                        if *label == "1.0x" {
                            SendMessageW(pl_rate, CB_SETCURSEL, WPARAM(i), LPARAM(0));
                        }
                    }
                }

                create_control("STATIC", &t("Audio Output Device:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 214, 150, 22, p, 0, font);
                pl_device = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 168, 210, 447, 180, p, IDC_PL_DEVICE, font);
                unsafe {
                    SendMessageW(pl_device, CB_ADDSTRING, WPARAM(0), LPARAM(wide("System Default").as_ptr() as isize));
                    SendMessageW(pl_device, CB_SETCURSEL, WPARAM(0), LPARAM(0));
                }

                create_control("BUTTON", &t("Equalizer (Ctrl+E)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 256, 150, 30, p, IDC_PL_EQ, font);
                create_control("BUTTON", &t("Spatial & DSP (Ctrl+Shift+E)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 170, 256, 200, 30, p, IDC_PL_SPATIAL, font);
                create_control("BUTTON", &t("Queue (Ctrl+Shift+Q)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 378, 256, 160, 30, p, IDC_PL_QUEUE, font);
                create_control("BUTTON", &t("Bookmarks"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 546, 256, 110, 30, p, IDC_PL_BOOKMARKS, font);

                create_control("BUTTON", &t("Chapters (Ctrl+H)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 296, 150, 30, p, IDC_PL_CHAPTERS, font);
                create_control("BUTTON", &t("Open Local Audio (Ctrl+O)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 170, 296, 200, 30, p, IDC_PL_LOCAL, font);
                create_control("BUTTON", &t("Video Window"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 378, 296, 140, 30, p, IDC_PL_VIDEO, font);

                pl_flags = create_control("STATIC", "", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 344, 810, 60, p, 0, font);
            }
            "history" => {
                create_control("STATIC", &t("Playback History:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 8, 220, 22, p, 0, font);
                hist_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 36, 822, 445, p, IDC_HIST_LIST, font);
                create_control("BUTTON", &t("Replay Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 492, 130, 30, p, IDC_HIST_PLAY, font);
                create_control("BUTTON", &t("Copy Link"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 148, 492, 110, 30, p, IDC_HIST_COPY, font);
                create_control("BUTTON", &t("Clear History"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 268, 492, 120, 30, p, IDC_HIST_CLEAR, font);
            }
            "favorites" => {
                create_control("STATIC", &t("Favorites & Playlists:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 8, 260, 22, p, 0, font);
                fav_list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 36, 822, 445, p, IDC_FAV_LIST, font);
                create_control("BUTTON", &t("Play Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 492, 120, 30, p, IDC_FAV_PLAY, font);
                create_control("BUTTON", &t("Remove"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 136, 492, 95, 30, p, IDC_FAV_REMOVE, font);
                create_control("BUTTON", &t("New Playlist"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 239, 492, 120, 30, p, IDC_FAV_NEW_PL, font);
                create_control("BUTTON", &t("Import M3U/PLS"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 367, 492, 130, 30, p, IDC_FAV_IMPORT_M3U, font);
                create_control("BUTTON", &t("Export M3U/PLS"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 505, 492, 130, 30, p, IDC_FAV_EXPORT_M3U, font);
            }
            "lyrics" => {
                create_control("STATIC", &t("Song Title:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 12, 85, 22, p, 0, font);
                lyr_title = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 96, 8, 260, 26, p, IDC_LYR_TITLE, font);
                create_control("STATIC", &t("Artist:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 368, 12, 60, 22, p, 0, font);
                lyr_artist = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 432, 8, 250, 26, p, IDC_LYR_ARTIST, font);
                create_control("BUTTON", &t("Search Lyrics"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 692, 7, 136, 28, p, IDC_LYR_SEARCH, font);

                lyr_text = create_control(
                    "EDIT",
                    &t("No lyrics loaded. Enter a song title and artist, then select Search Lyrics."),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
                    WINDOW_EX_STYLE(0),
                    8,
                    46,
                    822,
                    435,
                    p,
                    IDC_LYR_TEXT,
                    font,
                );
                create_control("BUTTON", &t("Copy Lyrics"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 492, 120, 30, p, IDC_LYR_COPY, font);
                create_control("BUTTON", &t("Save Lyrics"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 136, 492, 120, 30, p, IDC_LYR_SAVE, font);
            }
            "stats" => {
                create_control("BUTTON", &t("Refresh Listening Stats"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 8, 10, 200, 30, p, IDC_STATS_REFRESH, font);
                stats_text = create_control(
                    "EDIT",
                    "",
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
                    WINDOW_EX_STYLE(0),
                    8,
                    48,
                    822,
                    470,
                    p,
                    IDC_STATS_TEXT,
                    font,
                );
            }
            "settings" => {
                create_control("STATIC", &t("Language:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 16, 150, 22, p, 0, font);
                set_lang = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 170, 12, 200, 120, p, IDC_SET_LANG, font);
                for (i, (code, label)) in AVAILABLE_LANGUAGES.iter().enumerate() {
                    unsafe {
                        SendMessageW(set_lang, CB_ADDSTRING, WPARAM(0), LPARAM(wide(label).as_ptr() as isize));
                        if *code == settings.language {
                            SendMessageW(set_lang, CB_SETCURSEL, WPARAM(i), LPARAM(0));
                        }
                    }
                }

                create_control("STATIC", &t("Theme:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 52, 150, 22, p, 0, font);
                set_theme = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 170, 48, 200, 120, p, IDC_SET_THEME, font);
                unsafe {
                    SendMessageW(set_theme, CB_ADDSTRING, WPARAM(0), LPARAM(wide("Light").as_ptr() as isize));
                    SendMessageW(set_theme, CB_ADDSTRING, WPARAM(0), LPARAM(wide("Dark").as_ptr() as isize));
                    SendMessageW(set_theme, CB_SETCURSEL, WPARAM(if settings.theme == THEME_DARK { 1 } else { 0 }), LPARAM(0));
                }

                create_control("STATIC", &t("NVDA Verbosity:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 88, 150, 22, p, 0, font);
                set_verbosity = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 170, 84, 200, 140, p, IDC_SET_VERBOSITY, font);
                for (i, v) in [NVDA_VERBOSITY_OFF, NVDA_VERBOSITY_QUIET, NVDA_VERBOSITY_DEFAULT, NVDA_VERBOSITY_VERBOSE].iter().enumerate() {
                    unsafe {
                        SendMessageW(set_verbosity, CB_ADDSTRING, WPARAM(0), LPARAM(wide(v).as_ptr() as isize));
                        if *v == settings.nvda_verbosity {
                            SendMessageW(set_verbosity, CB_SETCURSEL, WPARAM(i), LPARAM(0));
                        }
                    }
                }

                create_control("STATIC", &t("Download Audio Format:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 124, 150, 22, p, 0, font);
                set_dl_fmt = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 170, 120, 200, 140, p, IDC_SET_DL_FMT, font);
                for (i, f) in ["mp3", "m4a", "opus", "flac", "wav"].iter().enumerate() {
                    unsafe {
                        SendMessageW(set_dl_fmt, CB_ADDSTRING, WPARAM(0), LPARAM(wide(f).as_ptr() as isize));
                        if *f == settings.download_audio_format {
                            SendMessageW(set_dl_fmt, CB_SETCURSEL, WPARAM(i), LPARAM(0));
                        }
                    }
                }

                set_ducking = create_control("BUTTON", &t("Smart NVDA Audio Ducking (lower music while screen reader speaks)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 162, 520, 24, p, IDC_SET_DUCKING, font);
                set_sponsorblock = create_control("BUTTON", &t("SponsorBlock automatic segment skipping"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 192, 420, 24, p, IDC_SET_SPONSORBLOCK, font);
                set_sfx = create_control("BUTTON", &t("Enable UI sound effects"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 222, 320, 24, p, IDC_SET_SFX, font);
                set_auto_lyrics = create_control("BUTTON", &t("Automatically fetch lyrics when playing tracks"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 252, 420, 24, p, IDC_SET_AUTO_LYRICS, font);
                set_remember_pos = create_control("BUTTON", &t("Remember playback position for tracks"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 282, 420, 24, p, IDC_SET_REMEMBER_POS, font);
                set_tray = create_control("BUTTON", &t("Minimize to Windows system tray"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 312, 420, 24, p, IDC_SET_TRAY, font);
                set_top = create_control("BUTTON", &t("Keep Tunevia window always on top"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 342, 420, 24, p, IDC_SET_TOP, font);
                set_clipboard = create_control("BUTTON", &t("Monitor clipboard for YouTube URLs"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 12, 372, 420, 24, p, IDC_SET_CLIPBOARD, font);

                unsafe {
                    SendMessageW(set_ducking, BM_SETCHECK, WPARAM(settings.nvda_ducking_enabled as usize), LPARAM(0));
                    SendMessageW(set_sponsorblock, BM_SETCHECK, WPARAM(settings.enable_sponsorblock as usize), LPARAM(0));
                    SendMessageW(set_sfx, BM_SETCHECK, WPARAM(settings.sound_effects_enabled as usize), LPARAM(0));
                    SendMessageW(set_auto_lyrics, BM_SETCHECK, WPARAM(settings.auto_fetch_lyrics as usize), LPARAM(0));
                    SendMessageW(set_remember_pos, BM_SETCHECK, WPARAM(settings.remember_playback_position as usize), LPARAM(0));
                    SendMessageW(set_tray, BM_SETCHECK, WPARAM(settings.minimize_to_tray as usize), LPARAM(0));
                    SendMessageW(set_top, BM_SETCHECK, WPARAM(settings.always_on_top as usize), LPARAM(0));
                    SendMessageW(set_clipboard, BM_SETCHECK, WPARAM(settings.monitor_clipboard_for_urls as usize), LPARAM(0));
                }

                create_control("BUTTON", &t("Save Settings"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 416, 150, 32, p, IDC_SET_SAVE, font);
            }
            "help" => {
                create_control("STATIC", &format!("{} v{} ({})", APP_NAME, APP_VERSION, APP_AUTHOR), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 12, 14, 520, 24, p, 0, font);
                create_control("BUTTON", &t("Keyboard Shortcuts"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 52, 220, 32, p, IDC_HELP_SHORTCUTS, font);
                create_control("BUTTON", &t("View User Guide (Readme)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 94, 220, 32, p, IDC_HELP_README, font);
                create_control("BUTTON", &t("Check for Updates"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 136, 220, 32, p, IDC_HELP_UPDATES, font);
                create_control("BUTTON", &t("Update yt-dlp Component"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 178, 220, 32, p, IDC_HELP_YTDLP, font);
                create_control("BUTTON", &t("Open Downloader (Ctrl+D)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 220, 220, 32, p, IDC_HELP_DOWNLOADER, font);
                create_control("BUTTON", &t("About Tunevia"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 12, 262, 220, 32, p, IDC_HELP_ABOUT, font);
            }
            _ => {}
        }
        tab_panels.push(p);
    }

    let dark_bg = unsafe { CreateSolidBrush(COLORREF(0x0024211E)) };
    let light_bg = unsafe { CreateSolidBrush(COLORREF(0x00F5F5F5)) };

    let mut ui = MainUi {
        hwnd,
        font,
        state,
        tx,
        rx,
        tab_ctrl,
        tab_keys,
        tab_panels,
        status_bar,
        video_hwnd: None,
        dark_bg,
        light_bg,
        yt_query,
        yt_mode,
        yt_results,
        yt_related,
        yt_status,
        disc_list,
        disc_status,
        radar_list,
        radar_status,
        pl_title,
        pl_time,
        pl_seek,
        pl_vol,
        pl_rate,
        pl_device,
        pl_flags,
        hist_list,
        fav_list,
        lyr_title,
        lyr_artist,
        lyr_text,
        stats_text,
        set_lang,
        set_theme,
        set_verbosity,
        set_dl_fmt,
        set_ducking,
        set_sponsorblock,
        set_sfx,
        set_auto_lyrics,
        set_remember_pos,
        set_tray,
        set_top,
        set_clipboard,
    };

    ui.refresh_history_list();
    ui.refresh_favorites_list();
    ui.refresh_stats_text();
    ui.refresh_player_flags();
    ui
}

impl MainUi {
    fn set_status(&self, msg: &str) {
        set_text(self.status_bar, msg);
    }

    fn switch_tab(&self, idx: usize) {
        if idx >= self.tab_panels.len() {
            return;
        }
        unsafe {
            SendMessageW(self.tab_ctrl, TCM_SETCURSEL, WPARAM(idx), LPARAM(0));
            for (i, &panel) in self.tab_panels.iter().enumerate() {
                let _ = ShowWindow(panel, if i == idx { SW_SHOW } else { SW_HIDE });
            }
        }
        if let Some(key) = self.tab_keys.get(idx) {
            let name = t(tab_display_name(key));
            nvda::speak_with(&name, NVDA_VERBOSITY_QUIET, true);
            if let Ok(st) = self.state.lock() {
                sound_fx::play(&st.settings, "tab_navigation");
            }
            if key == "stats" {
                self.refresh_stats_text();
            } else if key == "history" {
                self.refresh_history_list();
            } else if key == "favorites" {
                self.refresh_favorites_list();
            }
        }
    }

    fn post_event_from_bg(hwnd_raw: isize, tx: &mpsc::Sender<UiEvent>, ev: UiEvent) {
        let _ = tx.send(ev);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_EVENT, WPARAM(0), LPARAM(0));
        }
    }

    fn start_search(&self, append: bool) {
        let query = get_text(self.yt_query).trim().to_string();
        if query.is_empty() {
            show_error(self.hwnd, &t("Search"), &t("Please enter a search query or YouTube URL."));
            return;
        }

        // Direct YouTube URL playback shortcut!
        if !append && is_youtube_url(&query) {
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
            if !append && !st.settings.youtube_search_history.contains(&query) {
                st.settings.youtube_search_history.push(query.clone());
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

    fn play_track(&self, mut track: TrackItem, video_mode: bool) {
        if track.timestamp.is_empty() {
            track.timestamp = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        }
        let (cookies, prefer_hi, auto_lyrics, enable_sb) = {
            let mut st = self.state.lock().unwrap();
            st.current_track = Some(track.clone());
            st.chapters.clear();
            st.sponsor_segments.clear();
            st.loop_a_ms = None;
            st.loop_b_ms = None;
            st.streamguard_retries = 0;

            st.settings.play_history.retain(|h| h.url != track.url);
            st.settings.play_history.push(track.clone());
            save_settings(&st.settings);

            (
                st.settings.effective_cookies_path(),
                st.settings.prefer_high_bitrate_audio,
                st.settings.auto_fetch_lyrics,
                st.settings.enable_sponsorblock,
            )
        };

        self.refresh_history_list();

        // Local file path playback
        if PathBuf::from(&track.url).is_file() {
            let res = {
                let mut st = self.state.lock().unwrap();
                st.is_local_track = true;
                st.current_stream_url = Some(track.url.clone());
                let use_dsp = st.dsp_params().any_dsp_active() || st.settings.nvda_ducking_enabled;
                let lossless = st.settings.lossless_mode;
                if let Some(vlc) = st.vlc.as_mut() {
                    vlc.load_and_play(&track.url, true, use_dsp, lossless)
                } else {
                    Err("Audio engine is still initializing or libvlc.dll is missing.".to_string())
                }
            };
            match res {
                Ok(()) => {
                    set_text(self.pl_title, &format!("{} - {}", track.title, track.uploader));
                    self.set_status(&format!("Playing local file: {}", track.title));
                    nvda::speak(&format!("Playing {}", track.title));
                    if let Ok(st) = self.state.lock() {
                        sound_fx::play(&st.settings, "load_complete");
                    }
                    if let Some(idx) = self.tab_keys.iter().position(|k| k == "audio_player") {
                        self.switch_tab(idx);
                    }
                }
                Err(e) => {
                    show_error(self.hwnd, &t("Playback Error"), &e);
                }
            }
            return;
        }

        // YouTube / online stream resolution in background thread.
        self.set_status(&format!("Loading {}...", track.title));
        set_text(self.pl_title, &format!("Loading: {}", track.title));
        nvda::speak(&format!("Loading {}", track.title));

        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        let track_clone = track.clone();
        std::thread::spawn(move || {
            match ytdlp::resolve_stream(&track_clone.url, cookies.as_deref(), prefer_hi, video_mode) {
                Ok(resolved) => {
                    let mut updated = track_clone;
                    if updated.title.starts_with("http") || updated.title.is_empty() {
                        updated.title = resolved.title;
                    }
                    if updated.uploader.is_empty() || updated.uploader == "YouTube" {
                        updated.uploader = resolved.uploader;
                    }
                    if updated.duration == 0 {
                        updated.duration = resolved.duration_secs;
                    }
                    Self::post_event_from_bg(
                        hwnd_raw,
                        &tx,
                        UiEvent::StreamResolved {
                            track: updated,
                            stream_url: resolved.stream_url,
                            chapters: resolved.chapters,
                            video_mode,
                        },
                    );
                }
                Err(e) => {
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::StreamError(e));
                }
            }
        });

        // Parallel fetch: Related videos, SponsorBlock segments, Auto-lyrics.
        if let Some(vid) = get_youtube_video_id(&track.url) {
            let tx_rel = self.tx.clone();
            let vid_rel = vid.clone();
            std::thread::spawn(move || {
                if let Ok(items) = innertube::fetch_related(&vid_rel) {
                    Self::post_event_from_bg(hwnd_raw, &tx_rel, UiEvent::RelatedDone(items));
                }
            });

            if enable_sb {
                let tx_sb = self.tx.clone();
                std::thread::spawn(move || {
                    let segs = sponsorblock::fetch_segments(&vid);
                    Self::post_event_from_bg(hwnd_raw, &tx_sb, UiEvent::SponsorSegments(segs));
                });
            }
        }

        if auto_lyrics && !track.title.is_empty() {
            self.start_lyrics_search(track.title.clone(), track.uploader.clone());
        }

        // TurboStream pre-buffering for next 2 queued items.
        let next_urls: Vec<String> = {
            let st = self.state.lock().unwrap();
            st.queue.iter().take(2).map(|t| t.url.clone()).collect()
        };
        let cookies2 = self.state.lock().unwrap().settings.effective_cookies_path();
        for u in next_urls {
            ytdlp::prebuffer_async(u, cookies2.clone(), prefer_hi);
        }
    }

    fn start_lyrics_search(&self, title: String, artist: String) {
        set_text(self.lyr_title, &title);
        set_text(self.lyr_artist, &artist);
        set_text(self.lyr_text, &t("Searching lyrics, please wait..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = lyrics::search_lyrics(&title, &artist);
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::LyricsDone(res));
        });
    }

    fn start_download(&self, url: String) {
        let (id, dir, fmt, cookies) = {
            let mut st = self.state.lock().unwrap();
            let id = st.next_download_id;
            st.next_download_id += 1;
            let fmt = st.settings.download_audio_format.clone();
            let dir = PathBuf::from(&st.settings.download_dir);
            let cookies = st.settings.effective_cookies_path();
            st.downloads.push(DownloadTask {
                id,
                url: url.clone(),
                format: fmt.clone(),
                status: "Starting download...".to_string(),
            });
            (id, dir, fmt, cookies)
        };

        self.set_status(&format!("Downloading ({})...", fmt));
        nvda::speak(&t("Download started"));

        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = ytdlp::download_audio(&url, &dir, &fmt, cookies.as_deref(), |status| {
                Self::post_event_from_bg(
                    hwnd_raw,
                    &tx,
                    UiEvent::DownloadProgress {
                        id,
                        status: status.to_string(),
                    },
                );
            });
            match res {
                Ok(msg) => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::DownloadFinished { id, ok: true, message: msg }),
                Err(msg) => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::DownloadFinished { id, ok: false, message: msg }),
            }
        });
    }

    fn play_next_in_queue(&self) {
        let next = {
            let mut st = self.state.lock().unwrap();
            if st.settings.repeat_mode == REPEAT_MODE_ONE {
                st.current_track.clone()
            } else if !st.queue.is_empty() {
                if st.settings.shuffle_mode {
                    let idx = rand::thread_rng().gen_range(0..st.queue.len());
                    st.queue.remove(idx)
                } else {
                    st.queue.pop_front()
                }
            } else if st.radio_mode && !st.related_videos.is_empty() {
                Some(st.related_videos.remove(0))
            } else {
                None
            }
        };
        if let Some(track) = next {
            self.play_track(track, false);
        } else {
            nvda::speak(&t("Queue is empty"));
        }
    }

    fn refresh_history_list(&self) {
        if self.hist_list.0.is_null() {
            return;
        }
        listbox_clear(self.hist_list);
        let st = self.state.lock().unwrap();
        if st.settings.play_history.is_empty() {
            listbox_add(self.hist_list, &t("No playback history yet."));
            return;
        }
        for item in st.settings.play_history.iter().rev() {
            listbox_add(self.hist_list, &format!("{} - {} ({})", item.title, item.uploader, item.timestamp));
        }
    }

    fn refresh_favorites_list(&self) {
        if self.fav_list.0.is_null() {
            return;
        }
        listbox_clear(self.fav_list);
        let st = self.state.lock().unwrap();
        if st.settings.favorites.is_empty() {
            listbox_add(self.fav_list, &t("No favorites saved yet."));
            return;
        }
        for item in &st.settings.favorites {
            listbox_add(self.fav_list, &format!("{} - {}", item.title, item.uploader));
        }
    }

    fn refresh_stats_text(&self) {
        if self.stats_text.0.is_null() {
            return;
        }
        let st = self.state.lock().unwrap();
        let total = st.settings.play_history.len();
        let favs = st.settings.favorites.len();
        let pls = st.playlists.names().len();
        let top = top_played_from_history(&st.settings.play_history, 10);

        let mut out = format!(
            "Total tracks in history: {}\r\nSaved favorites: {}\r\nLocal playlists: {}\r\n\r\nTop Played Tracks:\r\n",
            total, favs, pls
        );
        if top.is_empty() {
            out.push_str("No listening data yet.\r\n");
        } else {
            for (i, (track, count)) in top.iter().enumerate() {
                out.push_str(&format!("{}. {} - {} ({} plays)\r\n", i + 1, track.title, track.uploader, count));
            }
        }
        set_text(self.stats_text, &out);
    }

    fn refresh_player_flags(&self) {
        if self.pl_flags.0.is_null() {
            return;
        }
        let st = self.state.lock().unwrap();
        let s = &st.settings;
        let rep = match s.repeat_mode {
            REPEAT_MODE_ONE => "One",
            REPEAT_MODE_ALL => "All",
            _ => "Off",
        };
        let ab = match (st.loop_a_ms, st.loop_b_ms) {
            (Some(a), Some(b)) => format!("A-B {}-{}", format_time_ms(a), format_time_ms(b)),
            (Some(a), None) => format!("A set at {}", format_time_ms(a)),
            _ => "A-B Off".to_string(),
        };
        let line = format!(
            "Spatial: {} | EQ: {} | Bass: {}% | Vocal: {} | Night: {} | Mono: {} | Lossless: {} | Ducking: {} | Repeat: {} | Shuffle: {} | {}",
            if s.spatial_audio_enabled { "On" } else { "Off" },
            if s.equalizer_enabled { "On" } else { "Off" },
            s.bass_boost,
            if s.vocal_clarity_enabled { "On" } else { "Off" },
            if s.night_mode_enabled { "On" } else { "Off" },
            if s.mono_audio { "On" } else { "Off" },
            if s.lossless_mode { "On" } else { "Off" },
            if s.nvda_ducking_enabled { "On" } else { "Off" },
            rep,
            if s.shuffle_mode { "On" } else { "Off" },
            ab
        );
        set_text(self.pl_flags, &line);
    }

    fn process_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::VlcReady(res) => match res {
                    Ok(vlc) => {
                        let devices = vlc.list_audio_devices();
                        {
                            let mut st = self.state.lock().unwrap();
                            st.vlc = Some(vlc);
                            st.audio_devices = devices.clone();
                            st.sync_dsp_from_settings();
                            if !st.settings.audio_output_device.is_empty() {
                                let dev = st.settings.audio_output_device.clone();
                                if let Some(v) = &st.vlc {
                                    v.set_audio_device(&dev);
                                }
                            }
                        }
                        if !self.pl_device.0.is_null() {
                            unsafe {
                                SendMessageW(self.pl_device, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
                                SendMessageW(self.pl_device, CB_ADDSTRING, WPARAM(0), LPARAM(wide("System Default").as_ptr() as isize));
                                for d in &devices {
                                    SendMessageW(self.pl_device, CB_ADDSTRING, WPARAM(0), LPARAM(wide(&d.description).as_ptr() as isize));
                                }
                                SendMessageW(self.pl_device, CB_SETCURSEL, WPARAM(0), LPARAM(0));
                            }
                        }
                        self.set_status(&t("Audio engine ready."));
                    }
                    Err(e) => {
                        self.state.lock().unwrap().vlc_error = Some(e.clone());
                        self.set_status(&format!("Degraded mode: {}", e));
                    }
                },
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
                    let count = self.state.lock().unwrap().search_results.len();
                    let msg = if count == 0 {
                        t("No results found.")
                    } else {
                        format!("Found {} results.", count)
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
                UiEvent::RelatedDone(items) => {
                    listbox_clear(self.yt_related);
                    for it in &items {
                        listbox_add(self.yt_related, &format!("{} - {}", it.title, it.uploader));
                    }
                    self.state.lock().unwrap().related_videos = items;
                }
                UiEvent::DiscoveryDone(items) => {
                    listbox_clear(self.disc_list);
                    for it in &items {
                        listbox_add(self.disc_list, &format!("{} - {}", it.title, it.uploader));
                    }
                    let msg = format!("Loaded {} discovery tracks.", items.len());
                    set_text(self.disc_status, &msg);
                    nvda::speak(&msg);
                    self.state.lock().unwrap().discovery_items = items;
                }
                UiEvent::RadarDone(items) => {
                    listbox_clear(self.radar_list);
                    for it in &items {
                        listbox_add(self.radar_list, &format!("{} - {}", it.title, it.uploader));
                    }
                    let msg = format!("Loaded {} radar recommendations.", items.len());
                    set_text(self.radar_status, &msg);
                    nvda::speak(&msg);
                    self.state.lock().unwrap().radar_items = items;
                }
                UiEvent::StreamResolved { track, stream_url, chapters, video_mode } => {
                    let res = {
                        let mut st = self.state.lock().unwrap();
                        st.current_track = Some(track.clone());
                        st.current_stream_url = Some(stream_url.clone());
                        st.is_local_track = false;
                        st.chapters = chapters;
                        let use_dsp = !video_mode && (st.dsp_params().any_dsp_active() || st.settings.nvda_ducking_enabled);
                        let lossless = st.settings.lossless_mode;
                        let saved_pos = if st.settings.remember_playback_position {
                            st.settings.playback_positions.get(&track.url).copied()
                        } else {
                            None
                        };
                        if let Some(vlc) = st.vlc.as_mut() {
                            if video_mode {
                                if let Some(vh) = self.video_hwnd {
                                    vlc.set_hwnd(vh.0);
                                }
                            }
                            let r = vlc.load_and_play(&stream_url, false, use_dsp, lossless);
                            if r.is_ok() {
                                if let Some(pos) = saved_pos {
                                    if pos > 3000 {
                                        vlc.set_time_ms(pos);
                                    }
                                }
                            }
                            r
                        } else {
                            Err("Audio engine is not ready.".to_string())
                        }
                    };
                    match res {
                        Ok(()) => {
                            set_text(self.pl_title, &format!("{} - {}", track.title, track.uploader));
                            self.set_status(&format!("Playing: {}", track.title));
                            nvda::speak(&format!("Now playing {}", track.title));
                            if let Ok(st) = self.state.lock() {
                                sound_fx::play(&st.settings, "load_complete");
                                if st.tray_active {
                                    add_or_update_tray(self.hwnd, &format!("Tunevia - {}", track.title), false);
                                }
                            }
                        }
                        Err(e) => {
                            self.set_status(&e);
                            show_error(self.hwnd, &t("Playback Error"), &e);
                        }
                    }
                }
                UiEvent::StreamError(err) => {
                    set_text(self.pl_title, &err);
                    self.set_status(&err);
                    nvda::speak(&err);
                    if let Ok(st) = self.state.lock() {
                        sound_fx::play(&st.settings, "error");
                    }
                }
                UiEvent::SponsorSegments(segs) => {
                    self.state.lock().unwrap().sponsor_segments = segs;
                }
                UiEvent::LyricsDone(res) => match res {
                    Ok(lyr) => {
                        let crlf = lyr.lyrics.replace("\r\n", "\n").replace('\n', "\r\n");
                        set_text(self.lyr_text, &crlf);
                        self.state.lock().unwrap().current_lyrics = Some(lyr);
                        nvda::speak(&t("Lyrics loaded"));
                    }
                    Err(e) => {
                        set_text(self.lyr_text, &e);
                        nvda::speak(&e);
                    }
                },
                UiEvent::CommentsDone(res) => match res {
                    Ok(items) => {
                        let body = if items.is_empty() {
                            t("No comments found for this video.")
                        } else {
                            items
                                .iter()
                                .map(|c| format!("{} ({} likes):\n{}\n", c.author, c.likes, c.text))
                                .collect::<Vec<_>>()
                                .join("\n---\n")
                        };
                        show_text_viewer(self.hwnd, self.font, &t("Video Comments"), &body);
                    }
                    Err(e) => show_error(self.hwnd, &t("Comments"), &e),
                },
                UiEvent::DownloadProgress { id, status } => {
                    if let Ok(mut st) = self.state.lock() {
                        if let Some(task) = st.downloads.iter_mut().find(|d| d.id == id) {
                            task.status = status.clone();
                        }
                    }
                    self.set_status(&status);
                }
                UiEvent::DownloadFinished { id, ok, message } => {
                    if let Ok(mut st) = self.state.lock() {
                        if let Some(task) = st.downloads.iter_mut().find(|d| d.id == id) {
                            task.status = message.clone();
                        }
                        sound_fx::play(&st.settings, if ok { "download_item_complete" } else { "error" });
                    }
                    self.set_status(&message);
                    nvda::speak(&message);
                }
                UiEvent::YtDlpUpdateDone(res) => match res {
                    Ok(msg) => {
                        self.set_status(&msg);
                        nvda::speak(&msg);
                        show_info(self.hwnd, &t("yt-dlp Update"), &msg);
                    }
                    Err(e) => {
                        self.set_status(&e);
                        show_error(self.hwnd, &t("yt-dlp Update Error"), &e);
                    }
                },
                UiEvent::UpdateChecked { result, silent } => match result.status {
                    UpdateStatus::Available => {
                        let body = format!(
                            "{}\n\nRelease notes:\n{}\n\nDownload URL: {}",
                            result.user_message, result.notes, result.download_url
                        );
                        nvda::speak(&result.user_message);
                        show_info(self.hwnd, &t("Tunevia Update Available"), &body);
                    }
                    UpdateStatus::UpToDate | UpdateStatus::Error if !silent => {
                        nvda::speak(&result.user_message);
                        show_info(self.hwnd, &t("Check for Updates"), &result.user_message);
                    }
                    _ => {}
                },
            }
        }
    }

    fn on_timer_tick(&mut self) {
        let mut trigger_next = false;
        let mut streamguard_recover = false;

        {
            let mut st = self.state.lock().unwrap();
            let (pos, len, pstate) = match &st.vlc {
                Some(vlc) => (vlc.get_time_ms(), vlc.get_length_ms(), vlc.state()),
                None => return,
            };

            if pos >= 0 && len > 0 {
                st.last_known_pos_ms = pos;
                st.last_known_len_ms = len;
                let pct = ((pos as f64 / len as f64) * 1000.0).clamp(0.0, 1000.0) as isize;
                unsafe {
                    SendMessageW(self.pl_seek, TBM_SETPOS, WPARAM(1), LPARAM(pct));
                }
                set_text(self.pl_time, &format!("{} / {}", format_time_ms(pos), format_time_ms(len)));

                if st.settings.remember_playback_position && pos > 5000 {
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
                        nvda::speak(&format!("Skipped {} segment", cat_owned));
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
                    nvda::speak(&t("Sleep timer finished. Playback paused."));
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
            if pstate == PlayerState::Ended {
                let is_premature = !st.is_local_track
                    && st.last_known_len_ms > 30_000
                    && (st.last_known_pos_ms as f64 / st.last_known_len_ms as f64) < 0.98
                    && st.streamguard_retries < 2;

                if is_premature {
                    st.streamguard_retries += 1;
                    streamguard_recover = true;
                } else if st.sleep_end_of_track {
                    st.sleep_end_of_track = false;
                    nvda::speak(&t("Sleep timer stopped playback at end of track."));
                } else {
                    trigger_next = true;
                }
            }
        }

        if streamguard_recover {
            let (url, resume_ms, use_dsp, lossless) = {
                let st = self.state.lock().unwrap();
                (
                    st.current_stream_url.clone(),
                    st.last_known_pos_ms,
                    st.dsp_params().any_dsp_active() || st.settings.nvda_ducking_enabled,
                    st.settings.lossless_mode,
                )
            };
            if let Some(u) = url {
                let mut st = self.state.lock().unwrap();
                if let Some(vlc) = st.vlc.as_mut() {
                    if vlc.load_and_play(&u, false, use_dsp, lossless).is_ok() {
                        vlc.set_time_ms(resume_ms);
                        self.set_status("StreamGuard recovered playback.");
                    }
                }
            }
        } else if trigger_next {
            self.play_next_in_queue();
        }
    }

    fn on_clipboard_tick(&mut self) {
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
                let mut st = self.state.lock().unwrap();
                if st.last_clipboard_url != trimmed {
                    st.last_clipboard_url = trimmed.clone();
                    drop(st);
                    set_text(self.yt_query, &trimmed);
                    self.set_status("Detected YouTube URL in clipboard. Press Enter in Search to play.");
                    nvda::speak("YouTube link detected in clipboard");
                }
            }
        }
    }

    fn handle_command(&mut self, cmd: usize) {
        if cmd >= CMD_TAB_BASE && cmd < CMD_TAB_BASE + 10 {
            self.switch_tab(cmd - CMD_TAB_BASE);
            return;
        }

        match cmd {
            CMD_EXIT => unsafe { let _ = DestroyWindow(self.hwnd); },
            CMD_OPEN_LOCAL => {
                let filter = "Audio Files (*.flac;*.wav;*.mp3;*.m4a;*.opus;*.ogg;*.aiff;*.wv;*.ape)\0*.flac;*.wav;*.mp3;*.m4a;*.opus;*.ogg;*.aiff;*.wv;*.ape\0All Files (*.*)\0*.*\0";
                if let Some(path) = open_file_dialog(self.hwnd, &t("Open Local Audio File"), filter) {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Local Audio").to_string();
                    let track = TrackItem {
                        id: String::new(),
                        title: name,
                        uploader: "Local Audio".to_string(),
                        url: path.to_string_lossy().into_owned(),
                        duration: 0,
                        duration_string: String::new(),
                        channel_id: String::new(),
                        channel_url: String::new(),
                        timestamp: String::new(),
                        source: "local".to_string(),
                    };
                    self.play_track(track, false);
                }
            }
            CMD_COMMAND_PALETTE => {
                let commands = vec![
                    (CMD_PLAY_PAUSE, "Playback: Play / Pause (Ctrl+P)".into()),
                    (CMD_STOP, "Playback: Stop".into()),
                    (CMD_OPEN_LOCAL, "File: Open Local / Lossless Audio (Ctrl+O)".into()),
                    (CMD_OPEN_DOWNLOADER, "Tools: Open Downloader (Ctrl+D)".into()),
                    (CMD_OPEN_EQ, "Audio: Open 10-Band Equalizer (Ctrl+E)".into()),
                    (CMD_TOGGLE_SPATIAL, "Audio: Toggle Spatial Audio (Ctrl+Shift+S)".into()),
                    (CMD_OPEN_SPATIAL, "Audio: Spatial Audio & DSP Settings (Ctrl+Shift+E)".into()),
                    (CMD_TOGGLE_MONO, "Audio: Toggle Mono Audio (Ctrl+M)".into()),
                    (CMD_TOGGLE_LOSSLESS, "Audio: Toggle Lossless Bit-Perfect Mode (Ctrl+Shift+L)".into()),
                    (CMD_CYCLE_BASS, "Audio: Cycle Bass Boost (Ctrl+Shift+B)".into()),
                    (CMD_TOGGLE_VOCAL, "Audio: Toggle Vocal Clarity (Ctrl+Shift+V)".into()),
                    (CMD_TOGGLE_NIGHT, "Audio: Toggle Night Listening Mode (Ctrl+Shift+N)".into()),
                    (CMD_TOGGLE_DUCKING, "Audio: Toggle NVDA Audio Ducking (Ctrl+Shift+D)".into()),
                    (CMD_TOGGLE_AB_LOOP, "Playback: Set / Clear A-B Loop (Ctrl+Shift+A)".into()),
                    (CMD_SLEEP_TIMER, "Playback: Open Sleep Timer (Ctrl+Shift+Z)".into()),
                    (CMD_OPEN_QUEUE, "Playback: Open Up-Next Queue (Ctrl+Shift+Q)".into()),
                    (CMD_OPEN_CHAPTERS, "Playback: Open Chapters List (Ctrl+H)".into()),
                    (CMD_ADD_BOOKMARK, "Playback: Add Bookmark (Ctrl+B)".into()),
                    (CMD_OPEN_BOOKMARKS, "Playback: Open Bookmarks List".into()),
                    (CMD_VIDEO_WINDOW, "Playback: Open Video Player Window".into()),
                    (CMD_CHECK_UPDATES, "Help: Check for Updates".into()),
                    (CMD_UPDATE_YTDLP, "Tools: Update yt-dlp Component".into()),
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
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                if let Some(url) = show_input_dialog(
                    self.hwnd,
                    self.font,
                    &t("YouTube Downloader"),
                    &t("Enter YouTube video or playlist URL to download:"),
                    &initial,
                ) {
                    self.start_download(url);
                }
            }
            CMD_PLAY_PAUSE => {
                let st = self.state.lock().unwrap();
                if let Some(vlc) = &st.vlc {
                    if vlc.is_playing() {
                        vlc.pause();
                        nvda::speak(&t("Paused"));
                    } else {
                        vlc.play();
                        nvda::speak(&t("Playing"));
                    }
                }
            }
            CMD_STOP => {
                let st = self.state.lock().unwrap();
                if let Some(vlc) = &st.vlc {
                    vlc.stop();
                    nvda::speak(&t("Stopped"));
                }
            }
            CMD_REWIND => {
                let st = self.state.lock().unwrap();
                let step = (st.settings.seek_interval as i64) * 1000;
                if let Some(vlc) = &st.vlc {
                    let next = (vlc.get_time_ms() - step).max(0);
                    vlc.set_time_ms(next);
                    nvda::speak_with(&format_time_ms(next), NVDA_VERBOSITY_VERBOSE, true);
                }
            }
            CMD_FFWD => {
                let st = self.state.lock().unwrap();
                let step = (st.settings.seek_interval as i64) * 1000;
                if let Some(vlc) = &st.vlc {
                    let len = vlc.get_length_ms();
                    let next = (vlc.get_time_ms() + step).min(if len > 0 { len } else { i64::MAX });
                    vlc.set_time_ms(next);
                    nvda::speak_with(&format_time_ms(next), NVDA_VERBOSITY_VERBOSE, true);
                }
            }
            CMD_VOL_UP => {
                let mut st = self.state.lock().unwrap();
                st.settings.volume = (st.settings.volume + VOLUME_ADJUST_STEP_PERCENT).clamp(0, 100);
                let v = st.settings.volume;
                st.sync_dsp_from_settings();
                save_settings(&st.settings);
                unsafe { SendMessageW(self.pl_vol, TBM_SETPOS, WPARAM(1), LPARAM(v as isize)); }
                nvda::speak(&format!("Volume {}%", v));
            }
            CMD_VOL_DOWN => {
                let mut st = self.state.lock().unwrap();
                st.settings.volume = (st.settings.volume - VOLUME_ADJUST_STEP_PERCENT).clamp(0, 100);
                let v = st.settings.volume;
                st.sync_dsp_from_settings();
                save_settings(&st.settings);
                unsafe { SendMessageW(self.pl_vol, TBM_SETPOS, WPARAM(1), LPARAM(v as isize)); }
                nvda::speak(&format!("Volume {}%", v));
            }
            CMD_NEXT_TRACK => self.play_next_in_queue(),
            CMD_PREV_TRACK => {
                let prev = {
                    let st = self.state.lock().unwrap();
                    if st.settings.play_history.len() >= 2 {
                        Some(st.settings.play_history[st.settings.play_history.len() - 2].clone())
                    } else {
                        None
                    }
                };
                if let Some(track) = prev {
                    self.play_track(track, false);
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
                nvda::speak(label);
            }
            CMD_TOGGLE_SHUFFLE => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.shuffle_mode = !st.settings.shuffle_mode;
                    save_settings(&st.settings);
                    st.settings.shuffle_mode
                };
                self.refresh_player_flags();
                nvda::speak(if on { "Shuffle On" } else { "Shuffle Off" });
            }
            CMD_TOGGLE_MONO => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.mono_audio = !st.settings.mono_audio;
                    st.sync_dsp_from_settings();
                    save_settings(&st.settings);
                    st.settings.mono_audio
                };
                self.refresh_player_flags();
                nvda::speak(if on { "Mono Audio On" } else { "Mono Audio Off" });
            }
            CMD_TOGGLE_SPATIAL => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.spatial_audio_enabled = !st.settings.spatial_audio_enabled;
                    st.sync_dsp_from_settings();
                    save_settings(&st.settings);
                    st.settings.spatial_audio_enabled
                };
                self.refresh_player_flags();
                nvda::speak(if on { "Spatial Audio On" } else { "Spatial Audio Off" });
            }
            CMD_OPEN_SPATIAL => {
                show_spatial_dialog(self.hwnd, self.font, self.state.clone());
                self.refresh_player_flags();
            }
            CMD_OPEN_EQ => {
                show_equalizer_dialog(self.hwnd, self.font, self.state.clone());
                self.refresh_player_flags();
            }
            CMD_TOGGLE_LOSSLESS => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.lossless_mode = !st.settings.lossless_mode;
                    save_settings(&st.settings);
                    st.settings.lossless_mode
                };
                self.refresh_player_flags();
                nvda::speak(if on { "Lossless Bit-Perfect Mode On" } else { "Lossless Mode Off" });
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
                    save_settings(&st.settings);
                    st.settings.bass_boost
                };
                self.refresh_player_flags();
                nvda::speak(&format!("Bass Boost {}%", val));
            }
            CMD_TOGGLE_VOCAL => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.vocal_clarity_enabled = !st.settings.vocal_clarity_enabled;
                    st.sync_dsp_from_settings();
                    save_settings(&st.settings);
                    st.settings.vocal_clarity_enabled
                };
                self.refresh_player_flags();
                nvda::speak(if on { "Vocal Clarity On" } else { "Vocal Clarity Off" });
            }
            CMD_TOGGLE_NIGHT => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.night_mode_enabled = !st.settings.night_mode_enabled;
                    st.sync_dsp_from_settings();
                    save_settings(&st.settings);
                    st.settings.night_mode_enabled
                };
                self.refresh_player_flags();
                nvda::speak(if on { "Night Listening Mode On" } else { "Night Listening Mode Off" });
            }
            CMD_TOGGLE_DUCKING => {
                let on = {
                    let mut st = self.state.lock().unwrap();
                    st.settings.nvda_ducking_enabled = !st.settings.nvda_ducking_enabled;
                    save_settings(&st.settings);
                    st.settings.nvda_ducking_enabled
                };
                self.refresh_player_flags();
                nvda::speak(if on { "NVDA Audio Ducking On" } else { "NVDA Audio Ducking Off" });
            }
            CMD_TOGGLE_AB_LOOP => {
                let msg = {
                    let mut st = self.state.lock().unwrap();
                    let pos = st.vlc.as_ref().map(|v| v.get_time_ms()).unwrap_or(0);
                    match (st.loop_a_ms, st.loop_b_ms) {
                        (None, _) => {
                            st.loop_a_ms = Some(pos);
                            format!("Loop point A set at {}", format_time_ms(pos))
                        }
                        (Some(a), None) if pos > a => {
                            st.loop_b_ms = Some(pos);
                            format!("A-B loop active from {} to {}", format_time_ms(a), format_time_ms(pos))
                        }
                        _ => {
                            st.loop_a_ms = None;
                            st.loop_b_ms = None;
                            "A-B loop cleared".to_string()
                        }
                    }
                };
                self.refresh_player_flags();
                nvda::speak(&msg);
            }
            CMD_SLEEP_TIMER => {
                let opts = vec![
                    "Off".to_string(),
                    "15 minutes".to_string(),
                    "30 minutes".to_string(),
                    "45 minutes".to_string(),
                    "60 minutes".to_string(),
                    "End of current track".to_string(),
                ];
                if let Some(sel) = show_list_picker(self.hwnd, self.font, &t("Sleep Timer"), &t("Choose when to pause playback:"), &opts) {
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
                    nvda::speak(&format!("Sleep timer: {}", opts[sel]));
                }
            }
            CMD_OPEN_QUEUE => {
                let items: Vec<String> = {
                    let st = self.state.lock().unwrap();
                    st.queue.iter().map(|t| format!("{} - {}", t.title, t.uploader)).collect()
                };
                if items.is_empty() {
                    show_info(self.hwnd, &t("Up-Next Queue"), &t("The queue is currently empty."));
                    return;
                }
                if let Some(sel) = show_list_picker(self.hwnd, self.font, &t("Up-Next Queue"), &t("Select a track to play now:"), &items) {
                    let chosen = self.state.lock().unwrap().queue.remove(sel);
                    if let Some(track) = chosen {
                        self.play_track(track, false);
                    }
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
                let default_note = format!("Bookmark at {}", format_time_ms(pos));
                if let Some(desc) = show_input_dialog(self.hwnd, self.font, &t("Add Bookmark"), &t("Bookmark description:"), &default_note) {
                    let mut st = self.state.lock().unwrap();
                    let entry = st.settings.playback_bookmarks.entry(url).or_default();
                    if entry.len() < MAX_BOOKMARKS_PER_VIDEO {
                        entry.push(BookmarkItem { time: pos, desc });
                        save_settings(&st.settings);
                        sound_fx::play(&st.settings, "bookmark_added");
                        nvda::speak(&t("Bookmark added"));
                    }
                }
            }
            CMD_OPEN_BOOKMARKS => {
                let (rows, times): (Vec<String>, Vec<i64>) = {
                    let st = self.state.lock().unwrap();
                    let Some(url) = st.current_track.as_ref().map(|t| t.url.as_str()) else {
                        nvda::speak(&t("No track currently playing"));
                        return;
                    };
                    let list = st.settings.playback_bookmarks.get(url).cloned().unwrap_or_default();
                    (
                        list.iter().map(|b| format_bookmark_row(b.time, &b.desc)).collect(),
                        list.iter().map(|b| b.time).collect(),
                    )
                };
                if rows.is_empty() {
                    show_info(self.hwnd, &t("Bookmarks"), &t("No bookmarks saved for this track."));
                    return;
                }
                if let Some(sel) = show_list_picker(self.hwnd, self.font, &t("Bookmarks"), &t("Select a bookmark to jump to:"), &rows) {
                    if let Some(&ms) = times.get(sel) {
                        if let Some(vlc) = &self.state.lock().unwrap().vlc {
                            vlc.set_time_ms(ms);
                        }
                        nvda::speak(&format!("Jumped to {}", format_time_ms(ms)));
                    }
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
                        nvda::speak(&format!("Chapter: {}", ch.title));
                    }
                }
            }
            CMD_NEXT_CHAPTER | CMD_PREV_CHAPTER => {
                let st = self.state.lock().unwrap();
                if st.chapters.is_empty() {
                    nvda::speak(&t("No chapters available"));
                    return;
                }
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
                    nvda::speak(&format!("Chapter: {}", ch.title));
                }
            }
            CMD_SPEAK_TIME => {
                let st = self.state.lock().unwrap();
                if let Some(vlc) = &st.vlc {
                    nvda::speak(&format!("{} of {}", format_time_ms(vlc.get_time_ms()), format_time_ms(vlc.get_length_ms())));
                }
            }
            CMD_SPEAK_INFO => {
                let st = self.state.lock().unwrap();
                if let Some(track) = &st.current_track {
                    nvda::speak(&format!("{} by {}", track.title, track.uploader));
                } else {
                    nvda::speak(&t("Nothing playing"));
                }
            }
            CMD_VIDEO_WINDOW => {
                let track = self.state.lock().unwrap().current_track.clone();
                let Some(track) = track else {
                    show_info(self.hwnd, &t("Video Player"), &t("Play a YouTube track first."));
                    return;
                };
                let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
                let cls = wide("STATIC");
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
                    self.video_hwnd = Some(vh);
                    self.play_track(track, true);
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
                        .map(|p| format!("yt-dlp updated at {}", p.display()));
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::YtDlpUpdateDone(res));
                });
            }
            CMD_SHOW_SHORTCUTS => {
                let shortcuts = "\
Global Hotkeys (from anywhere):\n\
Alt+Shift+P: Play / Pause\n\
Alt+Shift+Left / Right: Rewind / Fast Forward\n\
Alt+Shift+Up / Down: Volume Up / Down\n\
Alt+Shift+N / B: Next / Previous Track\n\
Alt+Shift+W: Show / Hide Tunevia\n\n\
Local Shortcuts:\n\
Ctrl+K: Command Palette\n\
Ctrl+O: Open Local / Lossless Audio\n\
Ctrl+D: YouTube Downloader\n\
Ctrl+P: Play / Pause\n\
Ctrl+E: 10-Band Equalizer\n\
Ctrl+Shift+S / Ctrl+Shift+E: Toggle / Open Spatial Audio Settings\n\
Ctrl+M: Toggle Mono Audio\n\
Ctrl+Shift+L: Toggle Lossless Bit-Perfect Mode\n\
Ctrl+Shift+B: Cycle Bass Boost\n\
Ctrl+Shift+V: Toggle Vocal Clarity\n\
Ctrl+Shift+N: Toggle Night Listening Mode\n\
Ctrl+Shift+D: Toggle NVDA Audio Ducking\n\
Ctrl+Shift+A: Set / Clear A-B Loop\n\
Ctrl+Shift+Z: Sleep Timer\n\
Ctrl+Shift+Q: Up-Next Queue\n\
Ctrl+B: Add Bookmark\n\
Ctrl+H / Ctrl+[ / Ctrl+]: Chapters\n\
Ctrl+1 .. Ctrl+0: Switch Tabs";
                show_text_viewer(self.hwnd, self.font, &t("Keyboard Shortcuts"), shortcuts);
            }
            CMD_SHOW_ABOUT => {
                show_info(
                    self.hwnd,
                    &t("About Tunevia"),
                    &format!(
                        "{} v{} (Rust Native Win32 Edition)\nBy {}\n\nAccessible YouTube and local audio player built for keyboard-first navigation and NVDA screen reader users.",
                        APP_NAME, APP_VERSION, APP_AUTHOR
                    ),
                );
            }
            _ => {}
        }
    }

    fn handle_control_click(&mut self, id: isize, code: u32) {
        match id {
            IDC_YT_SEARCH_BTN => self.start_search(false),
            IDC_YT_MORE_BTN => self.start_search(true),
            IDC_YT_PLAY_BTN => self.play_selected_yt(),
            IDC_YT_RESULTS if code == 2 => self.play_selected_yt(), // LBN_DBLCLK
            IDC_YT_QUEUE_BTN => {
                if let Some(idx) = listbox_get_sel(self.yt_results) {
                    let mut st = self.state.lock().unwrap();
                    if let Some(item) = st.search_results.get(idx).cloned() {
                        st.queue.push_back(item.clone());
                        nvda::speak(&format!("Added {} to queue", item.title));
                    }
                }
            }
            IDC_YT_FAV_BTN => {
                if let Some(idx) = listbox_get_sel(self.yt_results) {
                    let added = {
                        let mut st = self.state.lock().unwrap();
                        if let Some(item) = st.search_results.get(idx).cloned() {
                            if !st.settings.favorites.iter().any(|f| f.url == item.url) {
                                st.settings.favorites.push(item.clone());
                                save_settings(&st.settings);
                                Some(item.title)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    if let Some(title) = added {
                        self.refresh_favorites_list();
                        nvda::speak(&format!("Added {} to favorites", title));
                    }
                }
            }
            IDC_YT_DL_BTN => {
                if let Some(idx) = listbox_get_sel(self.yt_results) {
                    let url = self.state.lock().unwrap().search_results.get(idx).map(|t| t.url.clone());
                    if let Some(u) = url {
                        self.start_download(u);
                    }
                }
            }
            IDC_YT_CHANNEL_BTN => {
                if let Some(idx) = listbox_get_sel(self.yt_results) {
                    let ch = self.state.lock().unwrap().search_results.get(idx).map(|t| {
                        if !t.channel_id.is_empty() { t.channel_id.clone() } else { t.channel_url.clone() }
                    });
                    if let Some(cid) = ch.filter(|s| !s.is_empty()) {
                        set_text(self.yt_status, &t("Loading channel videos..."));
                        let tx = self.tx.clone();
                        let hwnd_raw = self.hwnd.0 as isize;
                        std::thread::spawn(move || {
                            match innertube::fetch_channel_videos(&cid) {
                                Ok(items) => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::SearchDone { items, continuation: None, append: false }),
                                Err(e) => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::SearchError(e)),
                            }
                        });
                    } else {
                        nvda::speak(&t("No channel ID available for this item"));
                    }
                }
            }
            IDC_YT_RADIO_BTN => {
                if let Some(idx) = listbox_get_sel(self.yt_results) {
                    let item = self.state.lock().unwrap().search_results.get(idx).cloned();
                    if let Some(track) = item {
                        {
                            let mut st = self.state.lock().unwrap();
                            st.radio_mode = true;
                            sound_fx::play(&st.settings, "radio_start");
                        }
                        nvda::speak(&t("Radio mode started"));
                        self.play_track(track, false);
                    }
                }
            }
            IDC_YT_COMMENTS_BTN => {
                if let Some(idx) = listbox_get_sel(self.yt_results) {
                    let (url, limit, cookies) = {
                        let st = self.state.lock().unwrap();
                        (
                            st.search_results.get(idx).map(|t| t.url.clone()),
                            st.settings.comment_fetch_limit,
                            st.settings.effective_cookies_path(),
                        )
                    };
                    if let Some(u) = url {
                        self.set_status(&t("Loading video comments..."));
                        let tx = self.tx.clone();
                        let hwnd_raw = self.hwnd.0 as isize;
                        std::thread::spawn(move || {
                            let res = ytdlp::fetch_comments(&u, limit, cookies.as_deref());
                            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::CommentsDone(res));
                        });
                    }
                }
            }
            IDC_YT_PLAY_REL_BTN | IDC_YT_RELATED if id == IDC_YT_PLAY_REL_BTN || code == 2 => {
                if let Some(idx) = listbox_get_sel(self.yt_related) {
                    let item = self.state.lock().unwrap().related_videos.get(idx).cloned();
                    if let Some(track) = item {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_DISC_CHARTS_BTN | IDC_DISC_NEW_BTN => {
                let url = if id == IDC_DISC_CHARTS_BTN {
                    DISCOVERY_CHARTS_URL
                } else {
                    DISCOVERY_NEW_RELEASES_URL
                };
                set_text(self.disc_status, &t("Loading discovery playlist..."));
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let items = innertube::fetch_playlist_items(url).unwrap_or_default();
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::DiscoveryDone(items));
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
                    let mut st = self.state.lock().unwrap();
                    if let Some(item) = st.discovery_items.get(idx).cloned() {
                        st.queue.push_back(item.clone());
                        nvda::speak(&format!("Queued {}", item.title));
                    }
                }
            }
            IDC_RADAR_REFRESH_BTN => {
                let seed = self
                    .state
                    .lock()
                    .unwrap()
                    .settings
                    .play_history
                    .last()
                    .and_then(|t| get_youtube_video_id(&t.url));
                let Some(vid) = seed else {
                    set_text(self.radar_status, &t("Play at least one YouTube track first to build Radar recommendations."));
                    return;
                };
                set_text(self.radar_status, &t("Refreshing Radar recommendations..."));
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let items = innertube::fetch_related(&vid).unwrap_or_default();
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::RadarDone(items));
                });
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
                    let mut st = self.state.lock().unwrap();
                    if let Some(item) = st.radar_items.get(idx).cloned() {
                        st.queue.push_back(item.clone());
                        nvda::speak(&format!("Queued {}", item.title));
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
            IDC_PL_LOCAL => self.handle_command(CMD_OPEN_LOCAL),
            IDC_PL_VIDEO => self.handle_command(CMD_VIDEO_WINDOW),
            IDC_PL_RATE if code == 1 => {
                let sel = unsafe { SendMessageW(self.pl_rate, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
                let rates = [0.5f32, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
                if let Some(&r) = rates.get(sel as usize) {
                    let mut st = self.state.lock().unwrap();
                    st.settings.playback_rate = r;
                    st.sync_dsp_from_settings();
                    save_settings(&st.settings);
                    nvda::speak(&format!("Playback speed {:.2}x", r));
                }
            }
            IDC_PL_DEVICE if code == 1 => {
                let sel = unsafe { SendMessageW(self.pl_device, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
                let mut st = self.state.lock().unwrap();
                if sel > 0 {
                    if let Some(dev) = st.audio_devices.get((sel - 1) as usize).cloned() {
                        st.settings.audio_output_device = dev.id.clone();
                        if let Some(vlc) = &st.vlc {
                            vlc.set_audio_device(&dev.id);
                        }
                        save_settings(&st.settings);
                        nvda::speak(&format!("Audio output: {}", dev.description));
                    }
                }
            }
            IDC_HIST_PLAY | IDC_HIST_LIST if id == IDC_HIST_PLAY || code == 2 => {
                if let Some(idx) = listbox_get_sel(self.hist_list) {
                    let item = {
                        let st = self.state.lock().unwrap();
                        let len = st.settings.play_history.len();
                        if idx < len {
                            Some(st.settings.play_history[len - 1 - idx].clone())
                        } else {
                            None
                        }
                    };
                    if let Some(track) = item {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_HIST_COPY => {
                if let Some(idx) = listbox_get_sel(self.hist_list) {
                    let url = {
                        let st = self.state.lock().unwrap();
                        let len = st.settings.play_history.len();
                        if idx < len {
                            Some(st.settings.play_history[len - 1 - idx].url.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(u) = url {
                        if copy_text_to_clipboard(&u) {
                            nvda::speak(&t("Link copied to clipboard"));
                        }
                    }
                }
            }
            IDC_HIST_CLEAR => {
                {
                    let mut st = self.state.lock().unwrap();
                    st.settings.play_history.clear();
                    save_settings(&st.settings);
                }
                self.refresh_history_list();
                nvda::speak(&t("Playback history cleared"));
            }
            IDC_FAV_PLAY | IDC_FAV_LIST if id == IDC_FAV_PLAY || code == 2 => {
                if let Some(idx) = listbox_get_sel(self.fav_list) {
                    let item = self.state.lock().unwrap().settings.favorites.get(idx).cloned();
                    if let Some(track) = item {
                        self.play_track(track, false);
                    }
                }
            }
            IDC_FAV_REMOVE => {
                if let Some(idx) = listbox_get_sel(self.fav_list) {
                    {
                        let mut st = self.state.lock().unwrap();
                        if idx < st.settings.favorites.len() {
                            st.settings.favorites.remove(idx);
                            save_settings(&st.settings);
                        }
                    }
                    self.refresh_favorites_list();
                    nvda::speak(&t("Removed from favorites"));
                }
            }
            IDC_FAV_NEW_PL => {
                if let Some(name) = show_input_dialog(self.hwnd, self.font, &t("New Playlist"), &t("Enter playlist name:"), "") {
                    let ok = self.state.lock().unwrap().playlists.create(&name);
                    nvda::speak(if ok { "Playlist created" } else { "Playlist already exists" });
                }
            }
            IDC_FAV_IMPORT_M3U => {
                let filter = "Playlist Files (*.m3u;*.m3u8;*.pls)\0*.m3u;*.m3u8;*.pls\0All Files (*.*)\0*.*\0";
                if let Some(path) = open_file_dialog(self.hwnd, &t("Import Playlist"), filter) {
                    let entries = parse_playlist_file(&path);
                    let mut st = self.state.lock().unwrap();
                    for e in &entries {
                        if !st.settings.favorites.iter().any(|f| f.url == e.url) {
                            st.settings.favorites.push(TrackItem {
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
                            });
                        }
                    }
                    save_settings(&st.settings);
                    drop(st);
                    self.refresh_favorites_list();
                    nvda::speak(&format!("Imported {} tracks", entries.len()));
                }
            }
            IDC_FAV_EXPORT_M3U => {
                let filter = "M3U8 Playlist (*.m3u8)\0*.m3u8\0PLS Playlist (*.pls)\0*.pls\0";
                if let Some(path) = save_file_dialog(self.hwnd, &t("Export Favorites"), "tunevia_favorites.m3u8", filter) {
                    let entries: Vec<ParsedPlaylistEntry> = self
                        .state
                        .lock()
                        .unwrap()
                        .settings
                        .favorites
                        .iter()
                        .map(|f| ParsedPlaylistEntry {
                            title: f.title.clone(),
                            url: f.url.clone(),
                        })
                        .collect();
                    if save_playlist_file(&path, &entries).is_ok() {
                        nvda::speak(&t("Playlist exported"));
                    }
                }
            }
            IDC_LYR_SEARCH => {
                let title = get_text(self.lyr_title);
                let artist = get_text(self.lyr_artist);
                self.start_lyrics_search(title, artist);
            }
            IDC_LYR_COPY => {
                let txt = get_text(self.lyr_text);
                if !txt.trim().is_empty() && copy_text_to_clipboard(&txt) {
                    nvda::speak(&t("Lyrics copied to clipboard"));
                }
            }
            IDC_LYR_SAVE => {
                let txt = get_text(self.lyr_text);
                if txt.trim().is_empty() {
                    return;
                }
                let def = format!("{}.txt", sanitize_filename(&get_text(self.lyr_title)));
                let filter = "Text Files (*.txt)\0*.txt\0All Files (*.*)\0*.*\0";
                if let Some(path) = save_file_dialog(self.hwnd, &t("Save Lyrics"), &def, filter) {
                    if fs::write(&path, txt).is_ok() {
                        nvda::speak(&t("Lyrics saved"));
                    }
                }
            }
            IDC_STATS_REFRESH => self.refresh_stats_text(),
            IDC_SET_SAVE => self.save_settings_from_ui(),
            IDC_HELP_SHORTCUTS => self.handle_command(CMD_SHOW_SHORTCUTS),
            IDC_HELP_README => {
                let lang = i18n::current_language();
                let doc = if lang == "id" { "docs/readme_id.txt" } else { "docs/readme_en.txt" };
                let path = paths::get_resource_path(doc);
                let body = fs::read_to_string(&path).unwrap_or_else(|_| "Readme file not found.".to_string());
                show_text_viewer(self.hwnd, self.font, &t("Tunevia User Guide"), &body);
            }
            IDC_HELP_UPDATES => self.handle_command(CMD_CHECK_UPDATES),
            IDC_HELP_YTDLP => self.handle_command(CMD_UPDATE_YTDLP),
            IDC_HELP_DOWNLOADER => self.handle_command(CMD_OPEN_DOWNLOADER),
            IDC_HELP_ABOUT => self.handle_command(CMD_SHOW_ABOUT),
            _ => {}
        }
    }

    fn play_selected_yt(&self) {
        if let Some(idx) = listbox_get_sel(self.yt_results) {
            let item = self.state.lock().unwrap().search_results.get(idx).cloned();
            if let Some(track) = item {
                self.play_track(track, false);
            }
        }
    }

    fn save_settings_from_ui(&self) {
        unsafe {
            let lang_idx = SendMessageW(self.set_lang, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 as usize;
            let theme_idx = SendMessageW(self.set_theme, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
            let verb_idx = SendMessageW(self.set_verbosity, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 as usize;
            let fmt_idx = SendMessageW(self.set_dl_fmt, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 as usize;

            let is_checked = |h: HWND| SendMessageW(h, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1;

            let verbs = [NVDA_VERBOSITY_OFF, NVDA_VERBOSITY_QUIET, NVDA_VERBOSITY_DEFAULT, NVDA_VERBOSITY_VERBOSE];
            let fmts = ["mp3", "m4a", "opus", "flac", "wav"];

            let mut st = self.state.lock().unwrap();
            if let Some((code, _)) = AVAILABLE_LANGUAGES.get(lang_idx) {
                st.settings.language = (*code).to_string();
                i18n::set_language(code);
            }
            st.settings.theme = if theme_idx == 1 { THEME_DARK.into() } else { THEME_LIGHT.into() };
            if let Some(&v) = verbs.get(verb_idx) {
                st.settings.nvda_verbosity = v.to_string();
                nvda::set_verbosity(v);
            }
            if let Some(&f) = fmts.get(fmt_idx) {
                st.settings.download_audio_format = f.to_string();
            }
            st.settings.nvda_ducking_enabled = is_checked(self.set_ducking);
            st.settings.enable_sponsorblock = is_checked(self.set_sponsorblock);
            st.settings.sound_effects_enabled = is_checked(self.set_sfx);
            st.settings.auto_fetch_lyrics = is_checked(self.set_auto_lyrics);
            st.settings.remember_playback_position = is_checked(self.set_remember_pos);
            st.settings.minimize_to_tray = is_checked(self.set_tray);
            st.settings.always_on_top = is_checked(self.set_top);
            st.settings.monitor_clipboard_for_urls = is_checked(self.set_clipboard);

            let top = st.settings.always_on_top;
            let tray = st.settings.minimize_to_tray;
            if tray && !st.tray_active {
                add_or_update_tray(self.hwnd, "Tunevia", true);
                st.tray_active = true;
            } else if !tray && st.tray_active {
                remove_tray(self.hwnd);
                st.tray_active = false;
            }
            save_settings(&st.settings);
            drop(st);

            let _ = SetWindowPos(
                self.hwnd,
                if top { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(self.hwnd, None, true);
            self.refresh_player_flags();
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
            for &p in &self.tab_panels {
                let _ = MoveWindow(p, 14, 40, w - 28, h - 78, true);
            }
        }
    }
}

unsafe extern "system" fn main_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP_EVENT => {
            APP.with(|c| {
                if let Some(ui) = c.borrow_mut().as_mut() {
                    ui.process_events();
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            APP.with(|c| {
                if let Some(ui) = c.borrow_mut().as_mut() {
                    if wparam.0 == TIMER_TICK_ID {
                        ui.on_timer_tick();
                    } else if wparam.0 == TIMER_CLIPBOARD_ID {
                        ui.on_clipboard_tick();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SIZE => {
            APP.with(|c| {
                if let Some(ui) = c.borrow().as_ref() {
                    ui.on_resize();
                }
            });
            return LRESULT(0);
        }
        WM_NOTIFY => {
            let hdr = &*(lparam.0 as *const NMHDR);
            if hdr.idFrom as isize == IDC_TAB && hdr.code == TCN_SELCHANGE {
                APP.with(|c| {
                    if let Some(ui) = c.borrow().as_ref() {
                        let sel = SendMessageW(ui.tab_ctrl, TCM_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                        if sel >= 0 {
                            ui.switch_tab(sel as usize);
                        }
                    }
                });
                return LRESULT(0);
            }
        }
        WM_HSCROLL => {
            let src = HWND(lparam.0 as *mut _);
            APP.with(|c| {
                if let Some(ui) = c.borrow().as_ref() {
                    if src == ui.pl_vol {
                        let vol = SendMessageW(ui.pl_vol, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
                        let mut st = ui.state.lock().unwrap();
                        st.settings.volume = vol.clamp(0, 100);
                        st.sync_dsp_from_settings();
                        save_settings(&st.settings);
                    } else if src == ui.pl_seek {
                        let pos_scaled = SendMessageW(ui.pl_seek, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as f64;
                        let st = ui.state.lock().unwrap();
                        if let Some(vlc) = &st.vlc {
                            let len = vlc.get_length_ms();
                            if len > 0 {
                                vlc.set_time_ms(((pos_scaled / 1000.0) * len as f64) as i64);
                            }
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            APP.with(|c| {
                if let Some(ui) = c.borrow_mut().as_mut() {
                    if (1000..2000).contains(&id) {
                        ui.handle_command(id);
                    } else {
                        ui.handle_control_click(id as isize, code);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_HOTKEY => {
            let hk = wparam.0 as i32;
            APP.with(|c| {
                if let Some(ui) = c.borrow_mut().as_mut() {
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
            });
            return LRESULT(0);
        }
        WM_TRAY_ICON => {
            if lparam.0 as u32 == WM_LBUTTONDBLCLK {
                if IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
            }
            return LRESULT(0);
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = HDC(wparam.0 as *mut _);
            let mut brush = None;
            APP.with(|c| {
                if let Some(ui) = c.borrow().as_ref() {
                    if ui.state.lock().unwrap().settings.theme == THEME_DARK {
                        SetTextColor(hdc, COLORREF(0x00F2F2F2));
                        SetBkColor(hdc, COLORREF(0x0024211E));
                        brush = Some(ui.dark_bg);
                    } else {
                        SetTextColor(hdc, COLORREF(0x001A1A1A));
                        SetBkColor(hdc, COLORREF(0x00F5F5F5));
                        brush = Some(ui.light_bg);
                    }
                }
            });
            if let Some(b) = brush {
                return LRESULT(b.0 as isize);
            }
        }
        WM_CLOSE => {
            let hide_to_tray = APP.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|ui| {
                        let st = ui.state.lock().unwrap();
                        st.settings.minimize_to_tray && st.tray_active
                    })
                    .unwrap_or(false)
            });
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
            unregister_global_hotkeys(hwnd);
            remove_tray(hwnd);
            APP.with(|c| {
                if let Some(ui) = c.borrow_mut().take() {
                    let mut rc = RECT::default();
                    if GetWindowRect(hwnd, &mut rc).is_ok() {
                        let mut st = ui.state.lock().unwrap();
                        st.settings.window_size = [rc.right - rc.left, rc.bottom - rc.top];
                        save_settings(&st.settings);
                    }
                    let _ = DeleteObject(ui.dark_bg);
                    let _ = DeleteObject(ui.light_bg);
                    let _ = DeleteObject(ui.font);
                }
            });
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
