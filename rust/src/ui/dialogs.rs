use std::cell::RefCell;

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

use super::state::SharedState;
use super::win32_helpers::{
    create_control, get_text, listbox_add, listbox_clear, listbox_get_sel, listbox_set_sel,
    set_text, subclass_readonly_multiline_edit, wide, TBM_GETPOS,
};
use crate::core::constants::{
    EQUALIZER_BANDS, EQUALIZER_FREQUENCIES, EQUALIZER_PRESETS, SPATIAL_AUDIO_PRESETS,
};
use crate::core::i18n::t;
use crate::core::nvda;
use crate::core::settings::save_settings;
use crate::core::utils::format_time_ms;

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
}

thread_local! {
    static SPATIAL_CTX: RefCell<Option<SpatialCtx>> = const { RefCell::new(None) };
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
        if let Ok(mut st) = ctx.state.lock() {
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
        }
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
                            SendMessageW(ctx.sld_width, TBM_SETPOS, WPARAM(1), LPARAM(w as isize));
                            SendMessageW(ctx.sld_room, TBM_SETPOS, WPARAM(1), LPARAM(r as isize));
                            SendMessageW(ctx.sld_depth, TBM_SETPOS, WPARAM(1), LPARAM(d as isize));
                            if let Ok(mut st) = ctx.state.lock() {
                                st.settings.spatial_audio_preset = name.to_string();
                            }
                            apply_spatial_from_ui(ctx);
                            nvda::speak(&format!("Spatial preset {}", name));
                        }
                    }
                });
                return LRESULT(0);
            }
            if matches!(id, 301 | 307 | 308 | 309) {
                SPATIAL_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_spatial_from_ui(ctx);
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
    let dlg = create_modal_window(parent, "TuneviaSpatialDlg", &t("Spatial Audio and DSP Settings"), 480, 390);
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

    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 350, 310, 100, 30, dlg, ID_OK, font);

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
