use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{HBRUSH, HFONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{TBM_SETPOS, TBM_SETRANGEMAX, TBM_SETRANGEMIN};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    IsDialogMessageW, PostMessageW, RegisterClassW, SendMessageW, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL,
    ES_MULTILINE, ES_READONLY, LBS_NOTIFY, MSG, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_HSCROLL, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_EX_DLGMODALFRAME, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use super::state::{DownloadState, DownloadTask, SharedState, UiEvent};
use super::win32_helpers::{
    browse_folder_dialog, combobox_add, combobox_get_sel, combobox_set_sel, create_control,
    get_text, listbox_add, listbox_clear, listbox_get_sel, listbox_set_sel, open_file_dialog,
    set_text, show_error, subclass_readonly_multiline_edit, wide, TBM_GETPOS, WM_APP_EVENT,
    WM_DL_REFRESH,
};
use crate::core::constants::{
    EQUALIZER_BANDS, EQUALIZER_FREQUENCIES, EQUALIZER_PRESETS, SPATIAL_AUDIO_PRESETS,
};
use crate::core::i18n::t;
use crate::core::nvda;
use crate::core::settings::save_settings;
use crate::core::utils::{format_time_ms, read_clipboard_text};
use crate::network::ytdlp;

const BST_CHECKED: usize = 1;
const ID_OK: isize = 1;
const ID_CANCEL: isize = 2;

fn ensure_dialog_class(class_name: &str, wndproc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) {
    let cls = wide(class_name);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hbrBackground: HBRUSH(6 as *mut _), // COLOR_BTNFACE + 1
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    }
}

fn run_modal_loop(parent: HWND, dlg: HWND) {
    unsafe {
        let _ = EnableWindow(parent, false);
        let _ = ShowWindow(dlg, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(dlg, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !windows::Win32::UI::WindowsAndMessaging::IsWindow(dlg).as_bool() {
                break;
            }
        }
        let _ = EnableWindow(parent, true);
        let _ = SetFocus(parent);
    }
}

fn create_modal_window(parent: HWND, class_name: &str, title: &str, w: i32, h: i32) -> HWND {
    let cls = wide(class_name);
    let ttl = wide(title);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            PCWSTR(cls.as_ptr()),
            PCWSTR(ttl.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            180,
            140,
            w,
            h,
            parent,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    }
}

// --- Command Palette (Ctrl+K) ---

struct PaletteCtx {
    items: Vec<(usize, String)>,
    filtered: Vec<(usize, String)>,
    selected_cmd: Option<usize>,
    edit: HWND,
    list: HWND,
}

thread_local! {
    static PALETTE_CTX: RefCell<Option<PaletteCtx>> = const { RefCell::new(None) };
}

unsafe extern "system" fn palette_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == 100 && code == 0x0300 {
                // EN_CHANGE
                PALETTE_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        let q = get_text(ctx.edit).to_ascii_lowercase();
                        ctx.filtered = ctx
                            .items
                            .iter()
                            .filter(|(_, label)| label.to_ascii_lowercase().contains(&q))
                            .cloned()
                            .collect();
                        listbox_clear(ctx.list);
                        for (_, label) in &ctx.filtered {
                            listbox_add(ctx.list, label);
                        }
                        if !ctx.filtered.is_empty() {
                            listbox_set_sel(ctx.list, 0);
                        }
                    }
                });
                return LRESULT(0);
            }
            if id == ID_OK || (id == 101 && code == 2) {
                PALETTE_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        if let Some(sel) = listbox_get_sel(ctx.list) {
                            if let Some((cmd_id, _)) = ctx.filtered.get(sel) {
                                ctx.selected_cmd = Some(*cmd_id);
                            }
                        }
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_command_palette(parent: HWND, font: HFONT, commands: Vec<(usize, String)>) -> Option<usize> {
    ensure_dialog_class("TuneviaPaletteDlg", palette_proc);
    let dlg = create_modal_window(parent, "TuneviaPaletteDlg", &t("Command Palette"), 480, 420);
    if dlg.0.is_null() {
        return None;
    }

    create_control("STATIC", &t("Type to filter commands, press Enter to run:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 12, 440, 22, dlg, 0, font);
    let edit = create_control("EDIT", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 14, 38, 436, 26, dlg, 100, font);
    let list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 14, 72, 436, 260, dlg, 101, font);
    create_control("BUTTON", &t("Run"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 270, 342, 85, 30, dlg, ID_OK, font);
    create_control("BUTTON", &t("Cancel"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 365, 342, 85, 30, dlg, ID_CANCEL, font);

    for (_, label) in &commands {
        listbox_add(list, label);
    }
    if !commands.is_empty() {
        listbox_set_sel(list, 0);
    }

    PALETTE_CTX.with(|c| {
        *c.borrow_mut() = Some(PaletteCtx {
            filtered: commands.clone(),
            items: commands,
            selected_cmd: None,
            edit,
            list,
        });
    });

    nvda::speak(&t("Command Palette opened"));
    unsafe { let _ = SetFocus(edit); }
    run_modal_loop(parent, dlg);

    PALETTE_CTX.with(|c| c.borrow_mut().take().and_then(|ctx| ctx.selected_cmd))
}

// --- 10-Band Equalizer Dialog (Ctrl+E) ---

struct EqCtx {
    state: SharedState,
    chk_enable: HWND,
    cmb_preset: HWND,
    sld_preamp: HWND,
    sliders: Vec<HWND>,
    lbl_status: HWND,
}

thread_local! {
    static EQ_CTX: RefCell<Option<EqCtx>> = const { RefCell::new(None) };
}

fn apply_eq_from_ui(ctx: &EqCtx) {
    unsafe {
        let enabled = SendMessageW(ctx.chk_enable, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let preamp = SendMessageW(ctx.sld_preamp, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let mut bands = Vec::with_capacity(EQUALIZER_BANDS);
        for &s in &ctx.sliders {
            let v = SendMessageW(s, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
            bands.push(v as f32);
        }
        if let Ok(mut st) = ctx.state.lock() {
            st.settings.equalizer_enabled = enabled;
            st.settings.equalizer_preamp = preamp;
            st.settings.equalizer_bands = bands;
            st.sync_dsp_from_settings();
            save_settings(&st.settings);
        }
        set_text(
            ctx.lbl_status,
            &format!("Equalizer: {} | Preamp: {}%", if enabled { "On" } else { "Off" }, preamp),
        );
    }
}

unsafe extern "system" fn eq_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HSCROLL => {
            EQ_CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    apply_eq_from_ui(ctx);
                }
            });
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == 201 {
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_eq_from_ui(ctx);
                    }
                });
                return LRESULT(0);
            }
            if id == 202 && code == 1 {
                // CBN_SELCHANGE
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        let sel = SendMessageW(ctx.cmb_preset, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                        if sel >= 0 && (sel as usize) < EQUALIZER_PRESETS.len() {
                            let (name, gains) = EQUALIZER_PRESETS[sel as usize];
                            for (i, &g) in gains.iter().enumerate() {
                                SendMessageW(ctx.sliders[i], TBM_SETPOS, WPARAM(1), LPARAM(g as isize));
                            }
                            if let Ok(mut st) = ctx.state.lock() {
                                st.settings.equalizer_preset_name = name.to_string();
                            }
                            apply_eq_from_ui(ctx);
                            nvda::speak(&format!("Preset {}", name));
                        }
                    }
                });
                return LRESULT(0);
            }
            if id == 203 {
                // Reset Flat
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        SendMessageW(ctx.sld_preamp, TBM_SETPOS, WPARAM(1), LPARAM(100));
                        for &s in &ctx.sliders {
                            SendMessageW(s, TBM_SETPOS, WPARAM(1), LPARAM(0));
                        }
                        apply_eq_from_ui(ctx);
                        nvda::speak(&t("Equalizer reset to Flat"));
                    }
                });
                return LRESULT(0);
            }
            if id == ID_OK || id == ID_CANCEL {
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_eq_from_ui(ctx);
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_equalizer_dialog(parent: HWND, font: HFONT, state: SharedState) {
    ensure_dialog_class("TuneviaEqDlg", eq_proc);
    let dlg = create_modal_window(parent, "TuneviaEqDlg", &t("10-Band Equalizer"), 520, 520);
    if dlg.0.is_null() {
        return;
    }

    let (enabled, preamp, bands, preset_name) = {
        let st = state.lock().unwrap();
        (
            st.settings.equalizer_enabled,
            st.settings.equalizer_preamp,
            st.settings.equalizer_bands.clone(),
            st.settings.equalizer_preset_name.clone(),
        )
    };

    let chk_enable = create_control("BUTTON", &t("Enable Equalizer"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 16, 12, 180, 24, dlg, 201, font);
    unsafe {
        SendMessageW(chk_enable, BM_SETCHECK, WPARAM(if enabled { 1 } else { 0 }), LPARAM(0));
    }

    create_control("STATIC", &t("Preset:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 210, 15, 60, 20, dlg, 0, font);
    let cmb_preset = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 275, 12, 210, 180, dlg, 202, font);
    for (idx, (name, _)) in EQUALIZER_PRESETS.iter().enumerate() {
        let w = wide(name);
        unsafe {
            SendMessageW(cmb_preset, CB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
            if *name == preset_name {
                SendMessageW(cmb_preset, CB_SETCURSEL, WPARAM(idx), LPARAM(0));
            }
        }
    }

    create_control("STATIC", &t("Preamp (0-200%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 48, 130, 22, dlg, 0, font);
    let sld_preamp = create_control("msctls_trackbar32", "Preamp", WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 150, 44, 335, 28, dlg, 205, font);
    unsafe {
        SendMessageW(sld_preamp, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
        SendMessageW(sld_preamp, TBM_SETRANGEMAX, WPARAM(0), LPARAM(200));
        SendMessageW(sld_preamp, TBM_SETPOS, WPARAM(1), LPARAM(preamp as isize));
    }

    let mut sliders = Vec::with_capacity(EQUALIZER_BANDS);
    for (i, &freq) in EQUALIZER_FREQUENCIES.iter().enumerate() {
        let y = 84 + (i as i32) * 32;
        let label = if freq >= 1000 {
            format!("{} kHz:", freq / 1000)
        } else {
            format!("{} Hz:", freq)
        };
        create_control("STATIC", &label, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, y + 4, 80, 22, dlg, 0, font);
        let sld = create_control("msctls_trackbar32", &label, WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 100, y, 385, 28, dlg, 210 + i as isize, font);
        let g = bands.get(i).copied().unwrap_or(0.0) as isize;
        unsafe {
            SendMessageW(sld, TBM_SETRANGEMIN, WPARAM(0), LPARAM(-20));
            SendMessageW(sld, TBM_SETRANGEMAX, WPARAM(0), LPARAM(20));
            SendMessageW(sld, TBM_SETPOS, WPARAM(1), LPARAM(g));
        }
        sliders.push(sld);
    }

    let lbl_status = create_control("STATIC", "", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 412, 470, 22, dlg, 0, font);
    create_control("BUTTON", &t("Reset Flat"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 16, 444, 110, 30, dlg, 203, font);
    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 385, 444, 100, 30, dlg, ID_OK, font);

    EQ_CTX.with(|c| {
        *c.borrow_mut() = Some(EqCtx {
            state,
            chk_enable,
            cmb_preset,
            sld_preamp,
            sliders,
            lbl_status,
        });
    });

    nvda::speak(&t("Equalizer dialog opened"));
    unsafe { let _ = SetFocus(chk_enable); }
    run_modal_loop(parent, dlg);
    EQ_CTX.with(|c| { *c.borrow_mut() = None; });
}

// --- Spatial Audio & DSP Settings Dialog (Ctrl+Shift+E) ---

struct SpatialCtx {
    state: SharedState,
    chk_spatial: HWND,
    cmb_preset: HWND,
    sld_width: HWND,
    sld_room: HWND,
    sld_depth: HWND,
    sld_bass: HWND,
    chk_vocal: HWND,
    chk_night: HWND,
    chk_norm: HWND,
    lbl_status: HWND,
}

thread_local! {
    static SPATIAL_CTX: RefCell<Option<SpatialCtx>> = const { RefCell::new(None) };
}

fn format_spatial_status(enabled: bool, preset: &str, width: i32, room: i32, depth: i32, lossless: bool) -> String {
    if !enabled {
        return "Spatial: Off".to_string();
    }
    let suffix = if lossless { " (Lossless bypass active)" } else { "" };
    format!(
        "Spatial: {} | Width {}% | Room {}% | Depth {}%{}",
        preset, width, room, depth, suffix
    )
}

fn apply_spatial_from_ui(ctx: &SpatialCtx) {
    unsafe {
        let sp = SendMessageW(ctx.chk_spatial, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let width = SendMessageW(ctx.sld_width, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let room = SendMessageW(ctx.sld_room, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let depth = SendMessageW(ctx.sld_depth, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let bass = SendMessageW(ctx.sld_bass, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let vocal = SendMessageW(ctx.chk_vocal, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let night = SendMessageW(ctx.chk_night, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let norm = SendMessageW(ctx.chk_norm, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let (preset, lossless) = if let Ok(mut st) = ctx.state.lock() {
            st.settings.spatial_audio_enabled = sp;
            st.settings.spatial_audio_width = width;
            st.settings.spatial_audio_room_size = room;
            st.settings.spatial_audio_depth = depth;
            st.settings.bass_boost = bass;
            st.settings.vocal_clarity_enabled = vocal;
            st.settings.night_mode_enabled = night;
            st.settings.audio_normalization = norm;
            st.sync_dsp_from_settings();
            save_settings(&st.settings);
            (st.settings.spatial_audio_preset.clone(), st.settings.lossless_mode)
        } else {
            (String::from("Concert Hall"), false)
        };
        set_text(
            ctx.lbl_status,
            &format_spatial_status(sp, &preset, width, room, depth, lossless),
        );
    }
}

unsafe extern "system" fn spatial_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HSCROLL => {
            SPATIAL_CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    apply_spatial_from_ui(ctx);
                }
            });
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == 302 && code == 1 {
                SPATIAL_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        let sel = SendMessageW(ctx.cmb_preset, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                        if sel >= 0 && (sel as usize) < SPATIAL_AUDIO_PRESETS.len() {
                            let (name, w, r, d) = SPATIAL_AUDIO_PRESETS[sel as usize];
                            SendMessageW(ctx.chk_spatial, BM_SETCHECK, WPARAM(1), LPARAM(0));
                            SendMessageW(ctx.sld_width, TBM_SETPOS, WPARAM(1), LPARAM(w as isize));
                            SendMessageW(ctx.sld_room, TBM_SETPOS, WPARAM(1), LPARAM(r as isize));
                            SendMessageW(ctx.sld_depth, TBM_SETPOS, WPARAM(1), LPARAM(d as isize));
                            if let Ok(mut st) = ctx.state.lock() {
                                st.settings.spatial_audio_preset = name.to_string();
                            }
                            apply_spatial_from_ui(ctx);
                            nvda::speak(&format!("Spatial: {}", name));
                        }
                    }
                });
                return LRESULT(0);
            }
            if matches!(id, 301 | 307 | 308 | 309) {
                SPATIAL_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_spatial_from_ui(ctx);
                        if id == 301 {
                            let on = SendMessageW(ctx.chk_spatial, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
                            let preset = ctx
                                .state
                                .lock()
                                .map(|st| st.settings.spatial_audio_preset.clone())
                                .unwrap_or_else(|_| "Concert Hall".to_string());
                            if on {
                                nvda::speak(&format!("Spatial: {}", preset));
                            } else {
                                nvda::speak("Spatial: Off");
                            }
                        }
                    }
                });
                return LRESULT(0);
            }
            if id == ID_OK || id == ID_CANCEL {
                SPATIAL_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_spatial_from_ui(ctx);
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_spatial_dialog(parent: HWND, font: HFONT, state: SharedState) {
    ensure_dialog_class("TuneviaSpatialDlg", spatial_proc);
    let dlg = create_modal_window(parent, "TuneviaSpatialDlg", &t("Spatial Audio and DSP Settings"), 480, 420);
    if dlg.0.is_null() {
        return;
    }

    let s = state.lock().unwrap().settings.clone();

    let chk_spatial = create_control("BUTTON", &t("Enable 48 kHz Spatial Audio"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 16, 14, 240, 24, dlg, 301, font);
    let cmb_preset = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 265, 14, 185, 160, dlg, 302, font);
    for (i, (name, _, _, _)) in SPATIAL_AUDIO_PRESETS.iter().enumerate() {
        let w = wide(name);
        unsafe {
            SendMessageW(cmb_preset, CB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
            if *name == s.spatial_audio_preset {
                SendMessageW(cmb_preset, CB_SETCURSEL, WPARAM(i), LPARAM(0));
            }
        }
    }

    create_control("STATIC", &t("Stereo Width (100-250%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 54, 165, 22, dlg, 0, font);
    let sld_width = create_control("msctls_trackbar32", "Width", WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 50, 265, 28, dlg, 303, font);

    create_control("STATIC", &t("Room Size (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 92, 165, 22, dlg, 0, font);
    let sld_room = create_control("msctls_trackbar32", "Room Size", WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 88, 265, 28, dlg, 304, font);

    create_control("STATIC", &t("Depth (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 130, 165, 22, dlg, 0, font);
    let sld_depth = create_control("msctls_trackbar32", "Depth", WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 126, 265, 28, dlg, 305, font);

    create_control("STATIC", &t("Bass Boost (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 168, 165, 22, dlg, 0, font);
    let sld_bass = create_control("msctls_trackbar32", "Bass Boost", WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 164, 265, 28, dlg, 306, font);

    let chk_vocal = create_control("BUTTON", &t("Vocal Clarity Mode"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 16, 208, 200, 24, dlg, 307, font);
    let chk_night = create_control("BUTTON", &t("Night Listening Mode"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 16, 238, 200, 24, dlg, 308, font);
    let chk_norm = create_control("BUTTON", &t("Loudness Normalization"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 16, 268, 220, 24, dlg, 309, font);

    let init_status = format_spatial_status(
        s.spatial_audio_enabled,
        &s.spatial_audio_preset,
        s.spatial_audio_width,
        s.spatial_audio_room_size,
        s.spatial_audio_depth,
        s.lossless_mode,
    );
    let lbl_status = create_control("STATIC", &init_status, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 302, 434, 22, dlg, 0, font);
    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 350, 336, 100, 30, dlg, ID_OK, font);

    unsafe {
        SendMessageW(chk_spatial, BM_SETCHECK, WPARAM(s.spatial_audio_enabled as usize), LPARAM(0));
        SendMessageW(chk_vocal, BM_SETCHECK, WPARAM(s.vocal_clarity_enabled as usize), LPARAM(0));
        SendMessageW(chk_night, BM_SETCHECK, WPARAM(s.night_mode_enabled as usize), LPARAM(0));
        SendMessageW(chk_norm, BM_SETCHECK, WPARAM(s.audio_normalization as usize), LPARAM(0));

        SendMessageW(sld_width, TBM_SETRANGEMIN, WPARAM(0), LPARAM(100));
        SendMessageW(sld_width, TBM_SETRANGEMAX, WPARAM(0), LPARAM(250));
        SendMessageW(sld_width, TBM_SETPOS, WPARAM(1), LPARAM(s.spatial_audio_width as isize));

        SendMessageW(sld_room, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
        SendMessageW(sld_room, TBM_SETRANGEMAX, WPARAM(0), LPARAM(100));
        SendMessageW(sld_room, TBM_SETPOS, WPARAM(1), LPARAM(s.spatial_audio_room_size as isize));

        SendMessageW(sld_depth, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
        SendMessageW(sld_depth, TBM_SETRANGEMAX, WPARAM(0), LPARAM(100));
        SendMessageW(sld_depth, TBM_SETPOS, WPARAM(1), LPARAM(s.spatial_audio_depth as isize));

        SendMessageW(sld_bass, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
        SendMessageW(sld_bass, TBM_SETRANGEMAX, WPARAM(0), LPARAM(100));
        SendMessageW(sld_bass, TBM_SETPOS, WPARAM(1), LPARAM(s.bass_boost as isize));
    }

    SPATIAL_CTX.with(|c| {
        *c.borrow_mut() = Some(SpatialCtx {
            state,
            chk_spatial,
            cmb_preset,
            sld_width,
            sld_room,
            sld_depth,
            sld_bass,
            chk_vocal,
            chk_night,
            chk_norm,
            lbl_status,
        });
    });

    nvda::speak(&t("Spatial audio settings opened"));
    unsafe { let _ = SetFocus(chk_spatial); }
    run_modal_loop(parent, dlg);
    SPATIAL_CTX.with(|c| { *c.borrow_mut() = None; });
}

// --- Simple Choice Picker (Sleep Timer, Chapters, Bookmarks, Queue) ---

struct ListPickerCtx {
    selected: Option<usize>,
    list: HWND,
}

thread_local! {
    static PICKER_CTX: RefCell<Option<ListPickerCtx>> = const { RefCell::new(None) };
}

unsafe extern "system" fn picker_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == ID_OK || (id == 401 && code == 2) {
                PICKER_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        ctx.selected = listbox_get_sel(ctx.list);
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_list_picker(parent: HWND, font: HFONT, title: &str, prompt: &str, items: &[String]) -> Option<usize> {
    ensure_dialog_class("TuneviaPickerDlg", picker_proc);
    let dlg = create_modal_window(parent, "TuneviaPickerDlg", title, 460, 380);
    if dlg.0.is_null() {
        return None;
    }

    create_control("STATIC", prompt, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 12, 420, 22, dlg, 0, font);
    let list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 14, 40, 418, 250, dlg, 401, font);
    create_control("BUTTON", &t("Select"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 252, 300, 85, 30, dlg, ID_OK, font);
    create_control("BUTTON", &t("Cancel"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 347, 300, 85, 30, dlg, ID_CANCEL, font);

    for item in items {
        listbox_add(list, item);
    }
    if !items.is_empty() {
        listbox_set_sel(list, 0);
    }

    PICKER_CTX.with(|c| {
        *c.borrow_mut() = Some(ListPickerCtx { selected: None, list });
    });

    nvda::speak(title);
    unsafe { let _ = SetFocus(list); }
    run_modal_loop(parent, dlg);

    PICKER_CTX.with(|c| c.borrow_mut().take().and_then(|ctx| ctx.selected))
}

// --- Read-Only Accessible Text Viewer (Comments, Readme, Shortcuts) ---

unsafe extern "system" fn viewer_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            if id == ID_OK || id == ID_CANCEL {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_text_viewer(parent: HWND, font: HFONT, title: &str, body: &str) {
    ensure_dialog_class("TuneviaViewerDlg", viewer_proc);
    let dlg = create_modal_window(parent, "TuneviaViewerDlg", title, 600, 480);
    if dlg.0.is_null() {
        return;
    }
    let crlf = body.replace("\r\n", "\n").replace('\n', "\r\n");
    let edit = create_control(
        "EDIT",
        &crlf,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
        WINDOW_EX_STYLE(0),
        14,
        14,
        556,
        375,
        dlg,
        501,
        font,
    );
    subclass_readonly_multiline_edit(edit);
    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 470, 398, 100, 30, dlg, ID_OK, font);
    nvda::speak(title);
    unsafe { let _ = SetFocus(edit); }
    run_modal_loop(parent, dlg);
}

// --- Simple Text Input Prompt (Bookmark note, New Playlist name, Download URL) ---

struct InputCtx {
    result: Option<String>,
    edit: HWND,
}

thread_local! {
    static INPUT_CTX: RefCell<Option<InputCtx>> = const { RefCell::new(None) };
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            if id == ID_OK {
                INPUT_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        let txt = get_text(ctx.edit).trim().to_string();
                        if !txt.is_empty() {
                            ctx.result = Some(txt);
                        }
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_input_dialog(parent: HWND, font: HFONT, title: &str, prompt: &str, initial: &str) -> Option<String> {
    ensure_dialog_class("TuneviaInputDlg", input_proc);
    let dlg = create_modal_window(parent, "TuneviaInputDlg", title, 460, 175);
    if dlg.0.is_null() {
        return None;
    }

    create_control("STATIC", prompt, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 14, 420, 22, dlg, 0, font);
    let edit = create_control("EDIT", initial, WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 14, 42, 418, 28, dlg, 601, font);
    create_control("BUTTON", &t("OK"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 252, 86, 85, 30, dlg, ID_OK, font);
    create_control("BUTTON", &t("Cancel"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 347, 86, 85, 30, dlg, ID_CANCEL, font);

    INPUT_CTX.with(|c| {
        *c.borrow_mut() = Some(InputCtx { result: None, edit });
    });

    nvda::speak(prompt);
    unsafe { let _ = SetFocus(edit); }
    run_modal_loop(parent, dlg);

    INPUT_CTX.with(|c| c.borrow_mut().take().and_then(|ctx| ctx.result))
}

#[allow(dead_code)]
pub fn format_bookmark_row(time_ms: i64, desc: &str) -> String {
    format!("{} - {}", format_time_ms(time_ms), desc)
}

// --- Search History Dialog (YouTube Tab & Tools Menu) ---

pub enum SearchHistoryAction {
    Run(String),
    Clear,
    Cancel,
}

struct SearchHistoryCtx {
    items: Vec<String>,
    list: HWND,
    action: SearchHistoryAction,
}

thread_local! {
    static SEARCH_HIST_CTX: RefCell<Option<SearchHistoryCtx>> = const { RefCell::new(None) };
}

const ID_SH_LIST: isize = 451;
const ID_SH_CLEAR: isize = 452;

unsafe extern "system" fn search_history_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == ID_OK || (id == ID_SH_LIST && code == 2) {
                let mut should_close = false;
                SEARCH_HIST_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        if let Some(sel) = listbox_get_sel(ctx.list) {
                            if let Some(q) = ctx.items.get(sel).cloned() {
                                ctx.action = SearchHistoryAction::Run(q);
                                should_close = true;
                            }
                        }
                    }
                });
                if should_close {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            if id == ID_SH_CLEAR {
                SEARCH_HIST_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        if !ctx.items.is_empty() {
                            ctx.action = SearchHistoryAction::Clear;
                        }
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_search_history_dialog(
    parent: HWND,
    font: HFONT,
    history_newest_first: &[String],
) -> SearchHistoryAction {
    ensure_dialog_class("TuneviaSearchHistDlg", search_history_proc);
    let dlg = create_modal_window(parent, "TuneviaSearchHistDlg", &t("Search History"), 500, 395);
    if dlg.0.is_null() {
        return SearchHistoryAction::Cancel;
    }

    create_control(
        "STATIC",
        &t("Select a previous search query and press Enter to search:"),
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        12,
        456,
        22,
        dlg,
        0,
        font,
    );
    let list = create_control(
        "LISTBOX",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
        WINDOW_EX_STYLE(0),
        14,
        40,
        456,
        248,
        dlg,
        ID_SH_LIST,
        font,
    );
    let btn_search = create_control(
        "BUTTON",
        &t("Search"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        14,
        302,
        100,
        30,
        dlg,
        ID_OK,
        font,
    );
    let btn_clear = create_control(
        "BUTTON",
        &t("Clear History"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        124,
        302,
        130,
        30,
        dlg,
        ID_SH_CLEAR,
        font,
    );
    create_control(
        "BUTTON",
        &t("Close"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        380,
        302,
        90,
        30,
        dlg,
        ID_CANCEL,
        font,
    );

    if history_newest_first.is_empty() {
        listbox_add(list, &t("No search history yet."));
        unsafe {
            let _ = EnableWindow(btn_search, false);
            let _ = EnableWindow(btn_clear, false);
        }
    } else {
        for q in history_newest_first {
            listbox_add(list, q);
        }
        listbox_set_sel(list, 0);
    }

    SEARCH_HIST_CTX.with(|c| {
        *c.borrow_mut() = Some(SearchHistoryCtx {
            items: history_newest_first.to_vec(),
            list,
            action: SearchHistoryAction::Cancel,
        });
    });

    if history_newest_first.is_empty() {
        nvda::speak(&t("Search History opened. No search history yet."));
    } else {
        nvda::speak(&format!("Search History, {} items", history_newest_first.len()));
    }
    unsafe {
        let _ = SetFocus(list);
    }
    run_modal_loop(parent, dlg);

    SEARCH_HIST_CTX.with(|c| {
        c.borrow_mut()
            .take()
            .map(|ctx| ctx.action)
            .unwrap_or(SearchHistoryAction::Cancel)
    })
}

// --- Full YouTube Downloader Dialog (downloader_panel.py parity) ---

const DL_AUDIO_FORMATS: &[&str] = &["mp3", "m4a", "opus", "flac", "wav"];

const ID_DL_URL: isize = 701;
const ID_DL_ADD: isize = 702;
const ID_DL_PASTE: isize = 703;
const ID_DL_IMPORT: isize = 704;
const ID_DL_TYPE: isize = 705;
const ID_DL_FMT: isize = 706;
const ID_DL_DIR: isize = 707;
const ID_DL_BROWSE: isize = 708;
const ID_DL_QUEUE: isize = 709;
const ID_DL_START: isize = 710;
const ID_DL_REMOVE: isize = 711;
const ID_DL_CLEAR_DONE: isize = 712;
const ID_DL_UPDATE: isize = 713;

static DOWNLOADER_HWND: AtomicIsize = AtomicIsize::new(0);
static DOWNLOAD_WORKER_RUNNING: AtomicBool = AtomicBool::new(false);
static YTDLP_UPDATING: AtomicBool = AtomicBool::new(false);

pub fn notify_downloader_dialog() {
    let raw = DOWNLOADER_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_DL_REFRESH, WPARAM(0), LPARAM(0));
        }
    }
}

struct DownloaderCtx {
    parent: HWND,
    state: SharedState,
    tx: mpsc::Sender<UiEvent>,
    url_edit: HWND,
    cmb_type: HWND,
    cmb_fmt: HWND,
    dir_edit: HWND,
    queue_list: HWND,
    lbl_status: HWND,
    btn_start: HWND,
    btn_remove: HWND,
    btn_clear_done: HWND,
    btn_update: HWND,
}

thread_local! {
    static DL_CTX: RefCell<Option<DownloaderCtx>> = const { RefCell::new(None) };
}

fn post_ui_event(parent_raw: isize, tx: &mpsc::Sender<UiEvent>, ev: UiEvent) {
    let _ = tx.send(ev);
    unsafe {
        let _ = PostMessageW(HWND(parent_raw as *mut _), WM_APP_EVENT, WPARAM(0), LPARAM(0));
    }
}

fn enqueue_download_urls(ctx: &DownloaderCtx, entries: Vec<(String, String)>) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let video_mode = combobox_get_sel(ctx.cmb_type).unwrap_or(0) == 1;
    let fmt_idx = combobox_get_sel(ctx.cmb_fmt).unwrap_or(0);
    let fmt = if video_mode {
        "mp4".to_string()
    } else {
        DL_AUDIO_FORMATS.get(fmt_idx).copied().unwrap_or("mp3").to_string()
    };
    let mut added = 0usize;
    if let Ok(mut st) = ctx.state.lock() {
        for (url, title) in entries {
            let trimmed = url.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            let id = st.next_download_id;
            st.next_download_id += 1;
            st.downloads.push(DownloadTask {
                id,
                url: trimmed,
                title,
                video_mode,
                format: fmt.clone(),
                status: "Queued".to_string(),
                state: DownloadState::Queued,
                last_milestone: 0,
            });
            added += 1;
        }
    }
    added
}

fn refresh_downloader_ui(ctx: &DownloaderCtx) {
    let prev_sel = listbox_get_sel(ctx.queue_list);
    let (rows, queued_cnt, running_cnt, done_cnt, last_status) = {
        let st = ctx.state.lock().unwrap();
        let rows: Vec<String> = st.downloads.iter().map(|d| d.display_row()).collect();
        let queued = st.downloads.iter().filter(|d| d.state == DownloadState::Queued).count();
        let running = st.downloads.iter().filter(|d| d.state == DownloadState::Running).count();
        let done = st
            .downloads
            .iter()
            .filter(|d| matches!(d.state, DownloadState::Finished | DownloadState::Error))
            .count();
        let active_msg = st
            .downloads
            .iter()
            .find(|d| d.state == DownloadState::Running)
            .map(|d| d.status.clone())
            .or_else(|| st.downloads.last().map(|d| d.status.clone()));
        (rows, queued, running, done, active_msg)
    };

    listbox_clear(ctx.queue_list);
    if rows.is_empty() {
        listbox_add(
            ctx.queue_list,
            &t("Download queue is empty. Enter a URL above and select Add URL."),
        );
    } else {
        for row in &rows {
            listbox_add(ctx.queue_list, row);
        }
        let sel = prev_sel.map(|i| i.min(rows.len() - 1)).unwrap_or(0);
        listbox_set_sel(ctx.queue_list, sel);
    }

    let updating = YTDLP_UPDATING.load(Ordering::Relaxed);
    let worker_busy = DOWNLOAD_WORKER_RUNNING.load(Ordering::Relaxed) || running_cnt > 0;
    let status_text = if updating {
        t("Updating yt-dlp component...")
    } else if let Some(msg) = last_status {
        format!("Queue: {} queued, {} active, {} done | {}", queued_cnt, running_cnt, done_cnt, msg)
    } else {
        t("Ready. Add one or more YouTube URLs to begin.")
    };
    set_text(ctx.lbl_status, &status_text);

    unsafe {
        let _ = EnableWindow(ctx.btn_start, !worker_busy && !updating);
        let _ = EnableWindow(ctx.btn_remove, !rows.is_empty());
        let _ = EnableWindow(ctx.btn_clear_done, done_cnt > 0);
        let _ = EnableWindow(ctx.btn_update, !worker_busy && !updating);
    }
}

fn spawn_download_worker(parent_raw: isize, state: SharedState, tx: mpsc::Sender<UiEvent>) {
    if DOWNLOAD_WORKER_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    notify_downloader_dialog();
    std::thread::spawn(move || {
        struct RunningReset;
        impl Drop for RunningReset {
            fn drop(&mut self) {
                DOWNLOAD_WORKER_RUNNING.store(false, Ordering::SeqCst);
                notify_downloader_dialog();
            }
        }
        let _reset = RunningReset;
        let mut processed_count = 0usize;

        loop {
            let next_job = {
                let mut st = state.lock().unwrap();
                let dir = PathBuf::from(&st.settings.download_dir);
                let cookies = st.settings.effective_cookies_path();
                if let Some(task) = st.downloads.iter_mut().find(|d| d.state == DownloadState::Queued) {
                    task.state = DownloadState::Running;
                    task.status = "Starting download...".to_string();
                    task.last_milestone = 0;
                    Some((
                        task.id,
                        task.url.clone(),
                        task.video_mode,
                        task.format.clone(),
                        dir,
                        cookies,
                    ))
                } else {
                    None
                }
            };

            let Some((id, url, video_mode, format, dir, cookies)) = next_job else {
                break;
            };
            processed_count += 1;
            post_ui_event(
                parent_raw,
                &tx,
                UiEvent::DownloadProgress {
                    id,
                    status: "Starting download...".to_string(),
                },
            );

            let mut last_post = Instant::now() - Duration::from_secs(1);
            let res = ytdlp::download_media(&url, &dir, video_mode, &format, cookies.as_deref(), |status| {
                let is_important = status.starts_with("Converting") || status.contains("100%");
                if is_important || last_post.elapsed() >= Duration::from_millis(200) {
                    last_post = Instant::now();
                    post_ui_event(
                        parent_raw,
                        &tx,
                        UiEvent::DownloadProgress {
                            id,
                            status: status.to_string(),
                        },
                    );
                }
            });

            match res {
                Ok(msg) => post_ui_event(
                    parent_raw,
                    &tx,
                    UiEvent::DownloadFinished {
                        id,
                        ok: true,
                        message: msg,
                    },
                ),
                Err(msg) => post_ui_event(
                    parent_raw,
                    &tx,
                    UiEvent::DownloadFinished {
                        id,
                        ok: false,
                        message: msg,
                    },
                ),
            }
        }

        if processed_count > 1 {
            nvda::speak(&t("All downloads complete."));
        }
    });
}

unsafe extern "system" fn downloader_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_DL_REFRESH => {
            DL_CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    refresh_downloader_ui(ctx);
                }
            });
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_OK | ID_DL_ADD => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let raw = get_text(ctx.url_edit);
                            let entries: Vec<(String, String)> = raw
                                .lines()
                                .map(|l| l.trim())
                                .filter(|l| !l.is_empty())
                                .map(|l| (l.to_string(), String::new()))
                                .collect();
                            if entries.is_empty() {
                                nvda::speak(&t("Please enter a YouTube URL first."));
                                let _ = SetFocus(ctx.url_edit);
                                return;
                            }
                            let added = enqueue_download_urls(ctx, entries);
                            set_text(ctx.url_edit, "");
                            refresh_downloader_ui(ctx);
                            nvda::speak(&format!("Added {} URL to download queue", added));
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_PASTE => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let Some(clip) = read_clipboard_text() else {
                                nvda::speak(&t("Clipboard is empty."));
                                return;
                            };
                            let entries: Vec<(String, String)> = clip
                                .lines()
                                .map(|l| l.trim())
                                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                                .map(|l| (l.to_string(), String::new()))
                                .collect();
                            if entries.is_empty() {
                                nvda::speak(&t("Clipboard is empty."));
                                return;
                            }
                            let added = enqueue_download_urls(ctx, entries);
                            refresh_downloader_ui(ctx);
                            nvda::speak(&format!("Pasted {} URL(s) to download queue", added));
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_IMPORT => {
                    let filter = "Text Files (*.txt)\0*.txt\0All Files (*.*)\0*.*\0";
                    if let Some(path) = open_file_dialog(hwnd, &t("Import URLs from Text File"), filter) {
                        match fs::read_to_string(&path) {
                            Ok(body) => {
                                let entries: Vec<(String, String)> = body
                                    .lines()
                                    .map(|l| l.trim())
                                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                                    .map(|l| (l.to_string(), String::new()))
                                    .collect();
                                DL_CTX.with(|c| {
                                    if let Some(ctx) = c.borrow().as_ref() {
                                        let added = enqueue_download_urls(ctx, entries);
                                        refresh_downloader_ui(ctx);
                                        nvda::speak(&format!("Imported {} URL(s) to download queue", added));
                                    }
                                });
                            }
                            Err(e) => {
                                show_error(hwnd, &t("Import Error"), &format!("Could not read file: {}", e));
                            }
                        }
                    }
                    return LRESULT(0);
                }
                ID_DL_TYPE if code == 1 => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let video_mode = combobox_get_sel(ctx.cmb_type).unwrap_or(0) == 1;
                            let _ = EnableWindow(ctx.cmb_fmt, !video_mode);
                            nvda::speak(if video_mode {
                                "Download type: Video and Audio"
                            } else {
                                "Download type: Audio Only"
                            });
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_FMT if code == 1 => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let idx = combobox_get_sel(ctx.cmb_fmt).unwrap_or(0);
                            if let Some(&fmt) = DL_AUDIO_FORMATS.get(idx) {
                                if let Ok(mut st) = ctx.state.lock() {
                                    st.settings.download_audio_format = fmt.to_string();
                                    save_settings(&st.settings);
                                }
                                nvda::speak(&format!("Audio format: {}", fmt));
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_BROWSE => {
                    if let Some(dir) = browse_folder_dialog(hwnd, &t("Select Download Folder")) {
                        let dir_str = dir.to_string_lossy().into_owned();
                        DL_CTX.with(|c| {
                            if let Some(ctx) = c.borrow().as_ref() {
                                set_text(ctx.dir_edit, &dir_str);
                                if let Ok(mut st) = ctx.state.lock() {
                                    st.settings.download_dir = dir_str;
                                    save_settings(&st.settings);
                                }
                                nvda::speak(&t("Download folder updated"));
                            }
                        });
                    }
                    return LRESULT(0);
                }
                ID_DL_START => {
                    let mut missing_dir = false;
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let dir_text = get_text(ctx.dir_edit).trim().to_string();
                            if dir_text.is_empty() {
                                missing_dir = true;
                                return;
                            }
                            if let Ok(mut st) = ctx.state.lock() {
                                st.settings.download_dir = dir_text;
                                let fmt_idx = combobox_get_sel(ctx.cmb_fmt).unwrap_or(0);
                                if let Some(&fmt) = DL_AUDIO_FORMATS.get(fmt_idx) {
                                    st.settings.download_audio_format = fmt.to_string();
                                }
                                save_settings(&st.settings);
                            }

                            // If user typed a URL directly and clicked Start Download, enqueue it automatically.
                            let pending_url = get_text(ctx.url_edit).trim().to_string();
                            if !pending_url.is_empty() {
                                enqueue_download_urls(ctx, vec![(pending_url, String::new())]);
                                set_text(ctx.url_edit, "");
                            }

                            let has_queued = ctx
                                .state
                                .lock()
                                .map(|st| st.downloads.iter().any(|d| d.state == DownloadState::Queued))
                                .unwrap_or(false);
                            if !has_queued {
                                refresh_downloader_ui(ctx);
                                nvda::speak(&t("No queued items to download."));
                                return;
                            }

                            refresh_downloader_ui(ctx);
                            nvda::speak(&t("Starting downloads"));
                            spawn_download_worker(ctx.parent.0 as isize, ctx.state.clone(), ctx.tx.clone());
                        }
                    });
                    if missing_dir {
                        show_error(hwnd, &t("YouTube Downloader"), &t("Please select a download folder."));
                    }
                    return LRESULT(0);
                }
                ID_DL_REMOVE => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if let Some(sel) = listbox_get_sel(ctx.queue_list) {
                                let removed = {
                                    let mut st = ctx.state.lock().unwrap();
                                    if sel < st.downloads.len() {
                                        if st.downloads[sel].state == DownloadState::Running {
                                            Err("Cannot remove an active download.")
                                        } else {
                                            st.downloads.remove(sel);
                                            Ok(())
                                        }
                                    } else {
                                        Err("No item selected.")
                                    }
                                };
                                refresh_downloader_ui(ctx);
                                match removed {
                                    Ok(()) => nvda::speak(&t("Removed selected download item.")),
                                    Err(msg) => nvda::speak(msg),
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_CLEAR_DONE => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            {
                                let mut st = ctx.state.lock().unwrap();
                                st.downloads
                                    .retain(|d| !matches!(d.state, DownloadState::Finished | DownloadState::Error));
                            }
                            refresh_downloader_ui(ctx);
                            nvda::speak(&t("Cleared completed downloads."));
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_UPDATE => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if YTDLP_UPDATING.swap(true, Ordering::SeqCst) {
                                return;
                            }
                            refresh_downloader_ui(ctx);
                            nvda::speak(&t("Updating yt-dlp"));
                            let parent_raw = ctx.parent.0 as isize;
                            let tx = ctx.tx.clone();
                            std::thread::spawn(move || {
                                let res = ytdlp::ensure_or_update_yt_dlp(true)
                                    .map(|p| format!("yt-dlp updated at {}", p.display()));
                                YTDLP_UPDATING.store(false, Ordering::SeqCst);
                                post_ui_event(parent_raw, &tx, UiEvent::YtDlpUpdateDone(res));
                                notify_downloader_dialog();
                            });
                        }
                    });
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            DOWNLOADER_HWND.store(0, Ordering::Relaxed);
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_downloader_dialog(
    parent: HWND,
    font: HFONT,
    state: SharedState,
    tx: mpsc::Sender<UiEvent>,
    initial_url: Option<&str>,
    enqueue_item: Option<(String, String)>,
) {
    ensure_dialog_class("TuneviaDownloaderDlg", downloader_proc);
    let dlg = create_modal_window(parent, "TuneviaDownloaderDlg", &t("YouTube Downloader"), 700, 515);
    if dlg.0.is_null() {
        return;
    }

    let (dl_dir, dl_fmt) = {
        let mut st = state.lock().unwrap();
        let dir = st.settings.download_dir.clone();
        let fmt = st.settings.download_audio_format.clone();
        if let Some((url, title)) = enqueue_item {
            let trimmed = url.trim().to_string();
            if !trimmed.is_empty() {
                let id = st.next_download_id;
                st.next_download_id += 1;
                st.downloads.push(DownloadTask {
                    id,
                    url: trimmed,
                    title,
                    video_mode: false,
                    format: fmt.clone(),
                    status: "Queued".to_string(),
                    state: DownloadState::Queued,
                    last_milestone: 0,
                });
            }
        }
        (dir, fmt)
    };

    create_control("STATIC", &t("YouTube URL:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 14, 92, 22, dlg, 0, font);
    let url_edit = create_control(
        "EDIT",
        initial_url.unwrap_or(""),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        WINDOW_EX_STYLE(0),
        108,
        10,
        310,
        26,
        dlg,
        ID_DL_URL,
        font,
    );
    create_control("BUTTON", &t("Add URL"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 424, 9, 76, 28, dlg, ID_DL_ADD, font);
    create_control("BUTTON", &t("Paste"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 506, 9, 64, 28, dlg, ID_DL_PASTE, font);
    create_control("BUTTON", &t("Import (.txt)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 576, 9, 96, 28, dlg, ID_DL_IMPORT, font);

    create_control("STATIC", &t("Download Type:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 52, 104, 22, dlg, 0, font);
    let cmb_type = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 122, 48, 155, 120, dlg, ID_DL_TYPE, font);
    combobox_add(cmb_type, &t("Audio Only"));
    combobox_add(cmb_type, &t("Video + Audio"));
    combobox_set_sel(cmb_type, 0);

    create_control("STATIC", &t("Audio Format:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 295, 52, 92, 22, dlg, 0, font);
    let cmb_fmt = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 392, 48, 120, 160, dlg, ID_DL_FMT, font);
    for (i, &f) in DL_AUDIO_FORMATS.iter().enumerate() {
        combobox_add(cmb_fmt, f);
        if f == dl_fmt {
            combobox_set_sel(cmb_fmt, i);
        }
    }
    if combobox_get_sel(cmb_fmt).is_none() {
        combobox_set_sel(cmb_fmt, 0);
    }

    create_control("STATIC", &t("Download Folder:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 88, 112, 22, dlg, 0, font);
    let dir_edit = create_control("EDIT", &dl_dir, WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 130, 84, 424, 26, dlg, ID_DL_DIR, font);
    create_control("BUTTON", &t("Browse Folder..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 562, 83, 110, 28, dlg, ID_DL_BROWSE, font);

    create_control("STATIC", &t("Download Queue:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 120, 160, 22, dlg, 0, font);
    let queue_list = create_control(
        "LISTBOX",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
        WINDOW_EX_STYLE(0),
        14,
        144,
        658,
        250,
        dlg,
        ID_DL_QUEUE,
        font,
    );

    let lbl_status = create_control("STATIC", "", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 402, 658, 22, dlg, 0, font);

    let btn_start = create_control("BUTTON", &t("Start Download"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 14, 434, 122, 32, dlg, ID_DL_START, font);
    let btn_remove = create_control("BUTTON", &t("Remove Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 144, 434, 125, 32, dlg, ID_DL_REMOVE, font);
    let btn_clear_done = create_control("BUTTON", &t("Clear Completed"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 277, 434, 125, 32, dlg, ID_DL_CLEAR_DONE, font);
    let btn_update = create_control("BUTTON", &t("Update yt-dlp"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 410, 434, 115, 32, dlg, ID_DL_UPDATE, font);
    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 582, 434, 90, 32, dlg, ID_CANCEL, font);

    DOWNLOADER_HWND.store(dlg.0 as isize, Ordering::Relaxed);
    DL_CTX.with(|c| {
        let ctx = DownloaderCtx {
            parent,
            state,
            tx,
            url_edit,
            cmb_type,
            cmb_fmt,
            dir_edit,
            queue_list,
            lbl_status,
            btn_start,
            btn_remove,
            btn_clear_done,
            btn_update,
        };
        refresh_downloader_ui(&ctx);
        *c.borrow_mut() = Some(ctx);
    });

    nvda::speak(&t("YouTube Downloader opened"));
    unsafe {
        let _ = SetFocus(url_edit);
    }
    run_modal_loop(parent, dlg);
    DOWNLOADER_HWND.store(0, Ordering::Relaxed);
    DL_CTX.with(|c| {
        *c.borrow_mut() = None;
    });
}
