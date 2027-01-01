use std::cell::{Cell, RefCell};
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
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, IsWindowEnabled, SetFocus, VK_DELETE,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetDlgItem, GetMessageW,
    GetWindowLongPtrW, IsChild, IsDialogMessageW, IsWindow, IsWindowVisible, PostMessageW, RegisterClassW, SendMessageW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL,
    ES_MULTILINE, ES_READONLY, GWLP_USERDATA, LBS_NOTIFY, LBS_WANTKEYBOARDINPUT, MSG, SW_HIDE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_HSCROLL, WM_SETFOCUS, WM_VKEYTOITEM, WNDCLASSW,
    WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};

use super::state::{DownloadState, DownloadTask, SharedState, UiEvent};
use super::win32_helpers::{
    ask_yes_no, browse_folder_dialog, checkbox_get, checkbox_set, combobox_add, combobox_clear,
    combobox_get_sel, combobox_set_sel, create_control, get_text, listbox_add, listbox_clear,
    listbox_get_sel, listbox_set_sel, open_file_dialog, open_folder_in_explorer, set_text,
    show_error, subclass_readonly_multiline_edit, trackbar_get_pos, trackbar_set_pos,
    trackbar_setup, wide, TBM_GETPOS, WM_APP_EVENT, WM_DL_REFRESH,
};
use crate::audio::sound_fx;
use crate::core::constants::{
    tab_display_name, DEFAULT_TAB_ORDER, EQUALIZER_BANDS, EQUALIZER_FREQUENCIES, EQUALIZER_PRESETS,
    MAX_BOOKMARKS_PER_VIDEO, SOUND_EVENTS, SPATIAL_AUDIO_PRESETS,
};
use crate::core::features;
use crate::core::i18n::{t, tf};
use crate::core::nvda;
use crate::core::settings::{
    save_settings, save_settings_debounced, BookmarkItem, SoundEventSetting, TrackItem,
};
use crate::core::utils::{copy_text_to_clipboard, format_time_ms, read_clipboard_text};
use crate::network::ytdlp::{self, CommentItem};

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

/// An open dialog, and where the keyboard focus has to return to.
#[derive(Clone, Copy)]
struct ModalEntry {
    dlg: HWND,
    owner: HWND,
    owner_was_disabled: bool,
    /// Control that had the focus before the dialog opened.
    opener_focus: HWND,
    /// Control inside the dialog that had the focus when another window was activated.
    last_focus: HWND,
}

thread_local! {
    static MODALS: RefCell<Vec<ModalEntry>> = const { RefCell::new(Vec::new()) };
}

// MODALS is never borrowed across a Win32 call: focus and activation changes re-enter window procedures.
fn modal_entry(dlg: HWND) -> Option<ModalEntry> {
    MODALS.with(|m| m.borrow().iter().rev().find(|e| e.dlg == dlg).copied())
}

fn update_modal_entry(dlg: HWND, change: impl FnOnce(&mut ModalEntry)) {
    MODALS.with(|m| {
        if let Some(entry) = m.borrow_mut().iter_mut().rev().find(|e| e.dlg == dlg) {
            change(entry);
        }
    });
}

fn can_take_focus(ctrl: HWND) -> bool {
    unsafe {
        !ctrl.0.is_null()
            && IsWindow(ctrl).as_bool()
            && IsWindowVisible(ctrl).as_bool()
            && IsWindowEnabled(ctrl).as_bool()
    }
}

/// Brings the focus back to the same control when the user returns to a dialog with Alt+Tab.
unsafe extern "system" fn modal_focus_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    _ref_data: usize,
) -> LRESULT {
    match msg {
        WM_ACTIVATE if (wparam.0 & 0xFFFF) == 0 => {
            let focused = GetFocus();
            if IsChild(hwnd, focused).as_bool() {
                update_modal_entry(hwnd, |entry| entry.last_focus = focused);
            }
        }
        WM_SETFOCUS => {
            if let Some(entry) = modal_entry(hwnd) {
                if can_take_focus(entry.last_focus) {
                    let _ = SetFocus(entry.last_focus);
                    return LRESULT(0);
                }
            }
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// Closes a dialog. The owner is enabled first, otherwise Windows activates another application.
fn close_dialog(dlg: HWND) {
    unsafe {
        if let Some(entry) = modal_entry(dlg).filter(|e| !e.owner_was_disabled) {
            let _ = EnableWindow(entry.owner, true);
        }
        let _ = DestroyWindow(dlg);
    }
}

/// Enables or disables a control. A disabled control that keeps the focus makes the keyboard stop
/// working, so the focus moves to `fallback` first.
fn set_enabled(ctrl: HWND, enabled: bool, fallback: HWND) {
    unsafe {
        if !enabled && !ctrl.0.is_null() && GetFocus() == ctrl {
            let _ = SetFocus(fallback);
        }
        let _ = EnableWindow(ctrl, enabled);
    }
}

fn run_modal_loop(parent: HWND, dlg: HWND) {
    unsafe {
        let owner_was_disabled = EnableWindow(parent, false).as_bool();
        update_modal_entry(dlg, |entry| entry.owner_was_disabled = owner_was_disabled);
        let _ = ShowWindow(dlg, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(dlg, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !IsWindow(dlg).as_bool() {
                break;
            }
        }
        if !owner_was_disabled {
            let _ = EnableWindow(parent, true);
        }
        let opener_focus = modal_entry(dlg).map(|e| e.opener_focus).unwrap_or_default();
        MODALS.with(|m| m.borrow_mut().retain(|e| e.dlg != dlg));
        let _ = SetFocus(if can_take_focus(opener_focus) { opener_focus } else { parent });
    }
}

fn create_modal_window(parent: HWND, class_name: &str, title: &str, w: i32, h: i32) -> HWND {
    let cls = wide(class_name);
    let ttl = wide(title);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let opener_focus = GetFocus();
        let dlg = CreateWindowExW(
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
        .unwrap_or_default();
        if !dlg.0.is_null() {
            MODALS.with(|m| {
                m.borrow_mut().push(ModalEntry {
                    dlg,
                    owner: parent,
                    owner_was_disabled: false,
                    opener_focus,
                    last_focus: HWND::default(),
                })
            });
            let _ = SetWindowSubclass(dlg, Some(modal_focus_proc), 1, 0);
        }
        dlg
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
                close_dialog(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                close_dialog(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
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

const EQ_CUSTOM_LABEL: &str = "<Custom>";
const ID_EQ_ENABLE: isize = 201;
const ID_EQ_PRESET: isize = 202;
const ID_EQ_RESET: isize = 203;
const ID_EQ_SAVE: isize = 204;
const ID_EQ_PREAMP: isize = 205;
const ID_EQ_DELETE: isize = 206;

struct EqCtx {
    font: HFONT,
    state: SharedState,
    chk_enable: HWND,
    cmb_preset: HWND,
    btn_delete: HWND,
    sld_preamp: HWND,
    sliders: Vec<HWND>,
    lbl_status: HWND,
    preset_names: Vec<String>,
}

thread_local! {
    static EQ_CTX: RefCell<Option<EqCtx>> = const { RefCell::new(None) };
}

fn is_builtin_eq_preset(name: &str) -> bool {
    EQUALIZER_PRESETS
        .iter()
        .any(|(builtin, _)| builtin.eq_ignore_ascii_case(name))
}

fn read_eq_slider_bands(sliders: &[HWND]) -> Vec<f32> {
    let mut bands = Vec::with_capacity(EQUALIZER_BANDS);
    for &s in sliders {
        bands.push(trackbar_get_pos(s) as f32);
    }
    bands
}

fn rebuild_eq_presets(ctx: &mut EqCtx, active_name: &str) {
    let mut names: Vec<String> = EQUALIZER_PRESETS
        .iter()
        .map(|(n, _)| (*n).to_string())
        .collect();
    if let Ok(st) = ctx.state.lock() {
        let mut custom: Vec<String> = st
            .settings
            .equalizer_presets
            .keys()
            .filter(|k| !is_builtin_eq_preset(k) && k.as_str() != EQ_CUSTOM_LABEL)
            .cloned()
            .collect();
        custom.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
        names.extend(custom);
    }
    let found_idx = names.iter().position(|n| n == active_name);
    let sel_idx = if let Some(idx) = found_idx {
        idx
    } else {
        names.push(EQ_CUSTOM_LABEL.to_string());
        names.len() - 1
    };

    combobox_clear(ctx.cmb_preset);
    for name in &names {
        combobox_add(ctx.cmb_preset, name);
    }
    combobox_set_sel(ctx.cmb_preset, sel_idx);
    ctx.preset_names = names;

    let can_delete = !is_builtin_eq_preset(active_name) && active_name != EQ_CUSTOM_LABEL;
    set_enabled(ctx.btn_delete, can_delete, ctx.cmb_preset);
}

fn update_eq_status_label(ctx: &EqCtx, enabled: bool, preset_name: &str, preamp: i32) {
    set_text(
        ctx.lbl_status,
        &format!(
            "{}: {} | {}: {} | {}: {}%",
            t("Equalizer"),
            if enabled { t("On") } else { t("Off") },
            t("Preset"),
            preset_name,
            t("Preamp"),
            preamp
        ),
    );
}

fn apply_eq_from_ui(ctx: &EqCtx, persist_now: bool) {
    let enabled = checkbox_get(ctx.chk_enable);
    let preamp = trackbar_get_pos(ctx.sld_preamp);
    let bands = read_eq_slider_bands(&ctx.sliders);
    let preset_name = if let Ok(mut st) = ctx.state.lock() {
        st.settings.equalizer_enabled = enabled;
        st.settings.equalizer_preamp = preamp;
        st.settings.equalizer_bands = bands;
        st.sync_dsp_from_settings();
        if persist_now {
            save_settings(&st.settings);
        } else {
            save_settings_debounced(&st.settings);
        }
        st.settings.equalizer_preset_name.clone()
    } else {
        EQ_CUSTOM_LABEL.to_string()
    };
    update_eq_status_label(ctx, enabled, &preset_name, preamp);
}

unsafe extern "system" fn eq_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HSCROLL => {
            let src = HWND(lparam.0 as *mut _);
            EQ_CTX.with(|c| {
                if let Some(ctx) = c.borrow_mut().as_mut() {
                    if ctx.sliders.contains(&src) {
                        if let Ok(mut st) = ctx.state.lock() {
                            st.settings.equalizer_preset_name = EQ_CUSTOM_LABEL.to_string();
                        }
                        if let Some(idx) = ctx.preset_names.iter().position(|n| n == EQ_CUSTOM_LABEL) {
                            combobox_set_sel(ctx.cmb_preset, idx);
                        } else {
                            ctx.preset_names.push(EQ_CUSTOM_LABEL.to_string());
                            combobox_add(ctx.cmb_preset, EQ_CUSTOM_LABEL);
                            combobox_set_sel(ctx.cmb_preset, ctx.preset_names.len() - 1);
                        }
                        let _ = EnableWindow(ctx.btn_delete, false);
                    }
                    apply_eq_from_ui(ctx, false);
                }
            });
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == ID_EQ_ENABLE {
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_eq_from_ui(ctx, false);
                    }
                });
                return LRESULT(0);
            }
            if id == ID_EQ_PRESET && code == 1 {
                // CBN_SELCHANGE
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        let Some(sel) = combobox_get_sel(ctx.cmb_preset) else {
                            return;
                        };
                        let Some(name) = ctx.preset_names.get(sel).cloned() else {
                            return;
                        };
                        if name == EQ_CUSTOM_LABEL {
                            let _ = EnableWindow(ctx.btn_delete, false);
                            return;
                        }
                        let gains: Option<Vec<f32>> = EQUALIZER_PRESETS
                            .iter()
                            .find(|(n, _)| *n == name.as_str())
                            .map(|(_, g)| g.to_vec())
                            .or_else(|| {
                                ctx.state
                                    .lock()
                                    .ok()
                                    .and_then(|st| st.settings.equalizer_presets.get(&name).cloned())
                            });
                        if let Some(gains) = gains {
                            for (i, &g) in gains.iter().take(ctx.sliders.len()).enumerate() {
                                trackbar_set_pos(ctx.sliders[i], g.round() as i32);
                            }
                            if let Ok(mut st) = ctx.state.lock() {
                                st.settings.equalizer_preset_name = name.clone();
                            }
                            rebuild_eq_presets(ctx, &name);
                            apply_eq_from_ui(ctx, false);
                            nvda::speak(&format!("Preset {}", name));
                        }
                    }
                });
                return LRESULT(0);
            }
            if id == ID_EQ_RESET {
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        trackbar_set_pos(ctx.sld_preamp, 100);
                        for &s in &ctx.sliders {
                            trackbar_set_pos(s, 0);
                        }
                        if let Ok(mut st) = ctx.state.lock() {
                            st.settings.equalizer_preset_name = "Flat".to_string();
                        }
                        rebuild_eq_presets(ctx, "Flat");
                        apply_eq_from_ui(ctx, false);
                        nvda::speak(&t("Equalizer reset to Flat"));
                    }
                });
                return LRESULT(0);
            }
            if id == ID_EQ_SAVE {
                let info = EQ_CTX.with(|c| {
                    c.borrow().as_ref().map(|ctx| {
                        let suggested = combobox_get_sel(ctx.cmb_preset)
                            .and_then(|i| ctx.preset_names.get(i))
                            .filter(|n| !is_builtin_eq_preset(n) && n.as_str() != EQ_CUSTOM_LABEL)
                            .cloned()
                            .unwrap_or_default();
                        (ctx.font, suggested, read_eq_slider_bands(&ctx.sliders))
                    })
                });
                if let Some((font, suggested, bands)) = info {
                    if let Some(name) = show_input_dialog(
                        hwnd,
                        font,
                        &t("Save Equalizer Preset"),
                        &t("Enter a name for this custom equalizer preset:"),
                        &suggested,
                    ) {
                        let trimmed = name.trim().to_string();
                        if trimmed.is_empty()
                            || trimmed == EQ_CUSTOM_LABEL
                            || is_builtin_eq_preset(&trimmed)
                        {
                            show_error(
                                hwnd,
                                &t("Save Equalizer Preset"),
                                &t("Please choose a unique preset name that is not a built-in preset."),
                            );
                        } else {
                            EQ_CTX.with(|c| {
                                if let Some(ctx) = c.borrow_mut().as_mut() {
                                    if let Ok(mut st) = ctx.state.lock() {
                                        st.settings.equalizer_presets.insert(trimmed.clone(), bands);
                                        st.settings.equalizer_preset_name = trimmed.clone();
                                    }
                                    rebuild_eq_presets(ctx, &trimmed);
                                    apply_eq_from_ui(ctx, true);
                                    nvda::speak(&tf("Saved preset {}", &[&trimmed]));
                                }
                            });
                        }
                    }
                }
                return LRESULT(0);
            }
            if id == ID_EQ_DELETE {
                let target_name = EQ_CTX.with(|c| {
                    c.borrow().as_ref().and_then(|ctx| {
                        let sel = combobox_get_sel(ctx.cmb_preset)?;
                        let name = ctx.preset_names.get(sel)?.clone();
                        if is_builtin_eq_preset(&name) || name == EQ_CUSTOM_LABEL {
                            None
                        } else {
                            Some(name)
                        }
                    })
                });
                if let Some(name) = target_name {
                    if ask_yes_no(
                        hwnd,
                        &t("Delete Preset"),
                        &tf("Delete custom equalizer preset '{}'?", &[&name]),
                    ) {
                        EQ_CTX.with(|c| {
                            if let Some(ctx) = c.borrow_mut().as_mut() {
                                if let Ok(mut st) = ctx.state.lock() {
                                    st.settings.equalizer_presets.remove(&name);
                                    st.settings.equalizer_preset_name = EQ_CUSTOM_LABEL.to_string();
                                }
                                rebuild_eq_presets(ctx, EQ_CUSTOM_LABEL);
                                apply_eq_from_ui(ctx, true);
                                nvda::speak(&tf("Deleted preset {}", &[&name]));
                            }
                        });
                    }
                } else {
                    nvda::speak(&t("Built-in presets cannot be deleted."));
                }
                return LRESULT(0);
            }
            if id == ID_OK || id == ID_CANCEL {
                EQ_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_eq_from_ui(ctx, true);
                    }
                });
                close_dialog(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            EQ_CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    apply_eq_from_ui(ctx, true);
                }
            });
            close_dialog(hwnd);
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
    let dlg = create_modal_window(parent, "TuneviaEqDlg", &t("10-Band Equalizer"), 560, 525);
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

    let chk_enable = create_control(
        "BUTTON",
        &t("Enable Equalizer"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
        WINDOW_EX_STYLE(0),
        16,
        12,
        180,
        24,
        dlg,
        ID_EQ_ENABLE,
        font,
    );
    checkbox_set(chk_enable, enabled);

    create_control("STATIC", &t("Preset:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 210, 15, 60, 20, dlg, 0, font);
    let cmb_preset = create_control(
        "COMBOBOX",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
        WINDOW_EX_STYLE(0),
        275,
        12,
        250,
        200,
        dlg,
        ID_EQ_PRESET,
        font,
    );

    create_control("STATIC", &t("Preamp (0-200%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 48, 130, 22, dlg, 0, font);
    let sld_preamp = create_control("msctls_trackbar32", &t("Preamp"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 150, 44, 375, 28, dlg, ID_EQ_PREAMP, font);
    trackbar_setup(sld_preamp, 0, 200, preamp);

    let mut sliders = Vec::with_capacity(EQUALIZER_BANDS);
    for (i, &freq) in EQUALIZER_FREQUENCIES.iter().enumerate() {
        let y = 84 + (i as i32) * 32;
        let label = if freq >= 1000 {
            format!("{} kHz:", freq / 1000)
        } else {
            format!("{} Hz:", freq)
        };
        create_control("STATIC", &label, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, y + 4, 80, 22, dlg, 0, font);
        let sld = create_control("msctls_trackbar32", &label, WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 100, y, 425, 28, dlg, 210 + i as isize, font);
        let g = bands.get(i).copied().unwrap_or(0.0).round() as i32;
        trackbar_setup(sld, -20, 20, g);
        sliders.push(sld);
    }

    let lbl_status = create_control("STATIC", "", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 412, 510, 22, dlg, 0, font);
    create_control("BUTTON", &t("Reset Flat"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 16, 444, 102, 30, dlg, ID_EQ_RESET, font);
    create_control("BUTTON", &t("Save Preset..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 126, 444, 118, 30, dlg, ID_EQ_SAVE, font);
    let btn_delete = create_control("BUTTON", &t("Delete Preset"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 252, 444, 118, 30, dlg, ID_EQ_DELETE, font);
    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 425, 444, 100, 30, dlg, ID_OK, font);

    EQ_CTX.with(|c| {
        let mut ctx = EqCtx {
            font,
            state,
            chk_enable,
            cmb_preset,
            btn_delete,
            sld_preamp,
            sliders,
            lbl_status,
            preset_names: Vec::new(),
        };
        rebuild_eq_presets(&mut ctx, &preset_name);
        update_eq_status_label(&ctx, enabled, &preset_name, preamp);
        *c.borrow_mut() = Some(ctx);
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
    chk_norm: HWND,
    lbl_status: HWND,
}

thread_local! {
    static SPATIAL_CTX: RefCell<Option<SpatialCtx>> = const { RefCell::new(None) };
}

fn format_spatial_status(enabled: bool, preset: &str, width: i32, room: i32, depth: i32, lossless: bool) -> String {
    if !enabled {
        return t("Spatial: Off");
    }
    let suffix = if lossless {
        format!(" ({})", t("Lossless bypass active"))
    } else {
        String::new()
    };
    format!(
        "Spatial: {} | {} {}% | {} {}% | {} {}%{}",
        preset,
        t("Width"),
        width,
        t("Room"),
        room,
        t("Depth"),
        depth,
        suffix
    )
}

fn apply_spatial_from_ui(ctx: &SpatialCtx, persist_now: bool) {
    unsafe {
        let sp = SendMessageW(ctx.chk_spatial, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let width = SendMessageW(ctx.sld_width, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let room = SendMessageW(ctx.sld_room, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let depth = SendMessageW(ctx.sld_depth, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let bass = SendMessageW(ctx.sld_bass, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
        let vocal = SendMessageW(ctx.chk_vocal, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let norm = SendMessageW(ctx.chk_norm, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED;
        let (preset, lossless) = if let Ok(mut st) = ctx.state.lock() {
            st.settings.spatial_audio_enabled = sp;
            st.settings.spatial_audio_width = width;
            st.settings.spatial_audio_room_size = room;
            st.settings.spatial_audio_depth = depth;
            st.settings.bass_boost = bass;
            st.settings.vocal_clarity_enabled = vocal;
            st.settings.audio_normalization = norm;
            st.sync_dsp_from_settings();
            if persist_now {
                save_settings(&st.settings);
            } else {
                save_settings_debounced(&st.settings);
            }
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
                    apply_spatial_from_ui(ctx, false);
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
                            apply_spatial_from_ui(ctx, false);
                            nvda::speak(&format!("Spatial: {}", name));
                        }
                    }
                });
                return LRESULT(0);
            }
            if matches!(id, 301 | 307 | 309) {
                SPATIAL_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_spatial_from_ui(ctx, false);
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
                                nvda::speak(&t("Spatial: Off"));
                            }
                        }
                    }
                });
                return LRESULT(0);
            }
            if id == ID_OK || id == ID_CANCEL {
                SPATIAL_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        apply_spatial_from_ui(ctx, true);
                    }
                });
                close_dialog(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            SPATIAL_CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    apply_spatial_from_ui(ctx, true);
                }
            });
            close_dialog(hwnd);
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
    let sld_width = create_control("msctls_trackbar32", &t("Width"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 50, 265, 28, dlg, 303, font);

    create_control("STATIC", &t("Room Size (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 92, 165, 22, dlg, 0, font);
    let sld_room = create_control("msctls_trackbar32", &t("Room Size"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 88, 265, 28, dlg, 304, font);

    create_control("STATIC", &t("Depth (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 130, 165, 22, dlg, 0, font);
    let sld_depth = create_control("msctls_trackbar32", &t("Depth"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 126, 265, 28, dlg, 305, font);

    create_control("STATIC", &t("Bass Boost (0-100%):"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 168, 165, 22, dlg, 0, font);
    let sld_bass = create_control("msctls_trackbar32", &t("Bass Boost"), WS_CHILD | WS_VISIBLE | WS_TABSTOP, WINDOW_EX_STYLE(0), 185, 164, 265, 28, dlg, 306, font);

    let chk_vocal = create_control("BUTTON", &t("Vocal Clarity Mode"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 16, 208, 200, 24, dlg, 307, font);
    let chk_norm = create_control("BUTTON", &t("Loudness Normalization"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 16, 238, 220, 24, dlg, 309, font);

    let init_status = format_spatial_status(
        s.spatial_audio_enabled,
        &s.spatial_audio_preset,
        s.spatial_audio_width,
        s.spatial_audio_room_size,
        s.spatial_audio_depth,
        s.lossless_mode,
    );
    let lbl_status = create_control("STATIC", &init_status, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 16, 272, 434, 22, dlg, 0, font);
    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 350, 306, 100, 30, dlg, ID_OK, font);

    unsafe {
        SendMessageW(chk_spatial, BM_SETCHECK, WPARAM(s.spatial_audio_enabled as usize), LPARAM(0));
        SendMessageW(chk_vocal, BM_SETCHECK, WPARAM(s.vocal_clarity_enabled as usize), LPARAM(0));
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
                close_dialog(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                close_dialog(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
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

// --- Update available ---

const ID_UPDATE_NOTES_TOGGLE: isize = 410;
const ID_UPDATE_NOTES_LABEL: isize = 411;
const ID_UPDATE_NOTES: isize = 412;
const UPDATE_PROMPT_WIDTH: i32 = 332;
const UPDATE_PROMPT_HEIGHT: i32 = 182;

unsafe extern "system" fn update_prompt_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => match (wparam.0 & 0xFFFF) as isize {
            ID_OK => {
                let accepted = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Cell<bool>;
                if let Some(accepted) = accepted.as_ref() {
                    accepted.set(true);
                }
                close_dialog(hwnd);
                return LRESULT(0);
            }
            ID_CANCEL => {
                close_dialog(hwnd);
                return LRESULT(0);
            }
            ID_UPDATE_NOTES_TOGGLE => {
                if let (Ok(toggle), Ok(label), Ok(notes)) = (
                    GetDlgItem(hwnd, ID_UPDATE_NOTES_TOGGLE as i32),
                    GetDlgItem(hwnd, ID_UPDATE_NOTES_LABEL as i32),
                    GetDlgItem(hwnd, ID_UPDATE_NOTES as i32),
                ) {
                    let expand = !IsWindowVisible(notes).as_bool();
                    let (width, height, visibility, caption) = if expand {
                        (620, 300, SW_SHOW, t("Hide What's New"))
                    } else {
                        (UPDATE_PROMPT_WIDTH, UPDATE_PROMPT_HEIGHT, SW_HIDE, t("Show What's New in This Update"))
                    };
                    if !expand {
                        let _ = SetFocus(toggle);
                    }
                    let _ = ShowWindow(label, visibility);
                    let _ = ShowWindow(notes, visibility);
                    let _ = SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                    set_text(toggle, &caption);
                }
                return LRESULT(0);
            }
            _ => {}
        },
        WM_CLOSE => {
            close_dialog(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(None, windows::Win32::UI::WindowsAndMessaging::WM_NULL, WPARAM(0), LPARAM(0));
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_update_prompt(parent: HWND, font: HFONT, message: &str, notes: &str) -> bool {
    let class = "TuneviaUpdatePromptDlg";
    ensure_dialog_class(class, update_prompt_proc);
    let dlg = create_modal_window(
        parent, class, &t("Tunevia Update Available"), UPDATE_PROMPT_WIDTH, UPDATE_PROMPT_HEIGHT,
    );
    if dlg.0.is_null() {
        return false;
    }

    let accepted = Cell::new(false);
    // The modal loop returns after the dialog is destroyed, so this cell outlives its window procedure.
    unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, &accepted as *const Cell<bool> as isize); }
    create_control("STATIC", message, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 14, 290, 42, dlg, 0, font);
    create_control("BUTTON", &t("&Update Now"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 14, 62, 140, 30, dlg, ID_OK, font);
    create_control("BUTTON", &t("Update &Later"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 164, 62, 140, 30, dlg, ID_CANCEL, font);
    create_control("BUTTON", &t("Show What's New in This Update"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 14, 102, 290, 30, dlg, ID_UPDATE_NOTES_TOGGLE, font);
    create_control("STATIC", &t("What's New"), WS_CHILD, WINDOW_EX_STYLE(0), 318, 14, 272, 20, dlg, ID_UPDATE_NOTES_LABEL, font);
    let notes = if notes.trim().is_empty() {
        t("No release notes available.")
    } else {
        notes.replace("\r\n", "\n").replace('\n', "\r\n")
    };
    let edit = create_control(
        "EDIT", &notes, WS_CHILD | WS_TABSTOP | WS_BORDER | WS_VSCROLL
            | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
        WINDOW_EX_STYLE(0), 318, 36, 272, 205, dlg, ID_UPDATE_NOTES, font,
    );
    subclass_readonly_multiline_edit(edit);
    run_modal_loop(parent, dlg);
    accepted.get()
}

// --- Read-Only Accessible Text Viewer (Comments, Readme, Shortcuts) ---

unsafe extern "system" fn viewer_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            if id == ID_OK || id == ID_CANCEL {
                close_dialog(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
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
                close_dialog(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                close_dialog(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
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
                    close_dialog(hwnd);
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
                close_dialog(hwnd);
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                close_dialog(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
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
        nvda::speak(&tf("Search History, {} items", &[&history_newest_first.len()]));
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
const ID_DL_CANCEL: isize = 714;
const ID_DL_OPEN_FOLDER: isize = 715;
const ID_DL_CLEAR_ALL: isize = 716;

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
    btn_cancel: HWND,
    btn_remove: HWND,
    btn_clear_done: HWND,
    btn_clear_all: HWND,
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
    let cancel_requested = ctx
        .state
        .lock()
        .map(|st| st.download_cancel.load(Ordering::Relaxed))
        .unwrap_or(false);
    let status_text = if updating {
        t("Updating yt-dlp component...")
    } else if worker_busy && cancel_requested {
        t("Cancelling download...")
    } else if let Some(msg) = last_status {
        tf("Queue: {} queued, {} active, {} done | {}", &[&queued_cnt, &running_cnt, &done_cnt, &msg])
    } else {
        t("Ready. Add one or more YouTube URLs to begin.")
    };
    set_text(ctx.lbl_status, &status_text);

    let can_start = !worker_busy && !updating;
    let can_cancel = worker_busy && !cancel_requested;
    // Start and Cancel hand the focus to each other, so the one that gets enabled goes first. The
    // queue list is only the second choice there, because it is rebuilt on every progress update.
    if can_start {
        set_enabled(ctx.btn_start, true, ctx.queue_list);
        set_enabled(ctx.btn_cancel, can_cancel, ctx.btn_start);
    } else {
        set_enabled(ctx.btn_cancel, can_cancel, ctx.queue_list);
        set_enabled(ctx.btn_start, false, if can_cancel { ctx.btn_cancel } else { ctx.queue_list });
    }
    set_enabled(ctx.btn_remove, !rows.is_empty(), ctx.queue_list);
    set_enabled(ctx.btn_clear_done, done_cnt > 0, ctx.queue_list);
    set_enabled(ctx.btn_clear_all, !rows.is_empty(), ctx.queue_list);
    set_enabled(ctx.btn_update, can_start, ctx.queue_list);
}

fn spawn_download_worker(parent_raw: isize, state: SharedState, tx: mpsc::Sender<UiEvent>) {
    if DOWNLOAD_WORKER_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let cancel = {
        let st = state.lock().unwrap();
        st.download_cancel.store(false, Ordering::SeqCst);
        st.download_cancel.clone()
    };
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
            if cancel.load(Ordering::Relaxed) {
                break;
            }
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
            let res = ytdlp::download_media_cancellable(
                &url,
                &dir,
                video_mode,
                &format,
                cookies.as_deref(),
                &cancel,
                |status| {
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
                },
            );

            if cancel.load(Ordering::Relaxed) {
                post_ui_event(
                    parent_raw,
                    &tx,
                    UiEvent::DownloadFinished {
                        id,
                        ok: false,
                        message: "Cancelled".to_string(),
                    },
                );
                nvda::speak(&t("Download cancelled."));
                break;
            }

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

        if processed_count > 1 && !cancel.load(Ordering::Relaxed) {
            nvda::speak(&t("All downloads complete."));
        }
    });
}

fn is_download_active() -> bool {
    if DOWNLOAD_WORKER_RUNNING.load(Ordering::Relaxed) {
        return true;
    }
    DL_CTX.with(|c| {
        c.borrow()
            .as_ref()
            .and_then(|ctx| ctx.state.lock().ok())
            .map(|st| st.downloads.iter().any(|d| d.state == DownloadState::Running))
            .unwrap_or(false)
    })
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
                            nvda::speak(&tf("Added {} URL to download queue", &[&added]));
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
                            nvda::speak(&tf("Pasted {} URL(s) to download queue", &[&added]));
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
                                        nvda::speak(&tf("Imported {} URL(s) to download queue", &[&added]));
                                    }
                                });
                            }
                            Err(e) => {
                                show_error(hwnd, &t("Import Error"), &tf("Could not read file: {}", &[&e]));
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
                            nvda::speak(&t(if video_mode {
                                "Download type: Video and Audio"
                            } else {
                                "Download type: Audio Only"
                            }));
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
                                nvda::speak(&tf("Audio format: {}", &[&fmt]));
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
                                            Err(t("Cannot remove an active download."))
                                        } else {
                                            st.downloads.remove(sel);
                                            Ok(())
                                        }
                                    } else {
                                        Err(t("No item selected."))
                                    }
                                };
                                refresh_downloader_ui(ctx);
                                match removed {
                                    Ok(()) => nvda::speak(&t("Removed selected download item.")),
                                    Err(msg) => nvda::speak(&msg),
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
                ID_DL_CLEAR_ALL => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let had_running = {
                                let mut st = ctx.state.lock().unwrap();
                                let running = st.downloads.iter().any(|d| d.state == DownloadState::Running);
                                st.downloads.retain(|d| d.state == DownloadState::Running);
                                running
                            };
                            refresh_downloader_ui(ctx);
                            if had_running {
                                nvda::speak(&t("Cleared non-active downloads."));
                            } else {
                                nvda::speak(&t("Download list cleared."));
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_CANCEL => {
                    DL_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if let Ok(st) = ctx.state.lock() {
                                st.download_cancel.store(true, Ordering::SeqCst);
                            }
                            refresh_downloader_ui(ctx);
                            nvda::speak(&t("Download cancelled."));
                        }
                    });
                    return LRESULT(0);
                }
                ID_DL_OPEN_FOLDER => {
                    let dir_path = DL_CTX.with(|c| {
                        c.borrow().as_ref().map(|ctx| {
                            let txt = get_text(ctx.dir_edit).trim().to_string();
                            if !txt.is_empty() {
                                PathBuf::from(txt)
                            } else {
                                ctx.state
                                    .lock()
                                    .map(|st| PathBuf::from(&st.settings.download_dir))
                                    .unwrap_or_default()
                            }
                        })
                    });
                    if let Some(dir) = dir_path {
                        open_folder_in_explorer(&dir);
                        nvda::speak(&t("Opened download folder."));
                    }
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
                                    .map(|p| tf("yt-dlp updated at {}", &[&p.display()]));
                                YTDLP_UPDATING.store(false, Ordering::SeqCst);
                                post_ui_event(parent_raw, &tx, UiEvent::YtDlpUpdateDone(res));
                                notify_downloader_dialog();
                            });
                        }
                    });
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    let active = is_download_active();
                    if !active
                        || ask_yes_no(
                            hwnd,
                            &t("Download in Progress"),
                            &t("A download is currently running. Close this window? Active downloads will continue in the background."),
                        )
                    {
                        close_dialog(hwnd);
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            let active = is_download_active();
            if !active
                || ask_yes_no(
                    hwnd,
                    &t("Download in Progress"),
                    &t("A download is currently running. Close this window? Active downloads will continue in the background."),
                )
            {
                close_dialog(hwnd);
            }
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
    let dlg = create_modal_window(parent, "TuneviaDownloaderDlg", &t("YouTube Downloader"), 720, 545);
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
        330,
        26,
        dlg,
        ID_DL_URL,
        font,
    );
    create_control("BUTTON", &t("Add URL"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), 444, 9, 76, 28, dlg, ID_DL_ADD, font);
    create_control("BUTTON", &t("Paste"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 526, 9, 64, 28, dlg, ID_DL_PASTE, font);
    create_control("BUTTON", &t("Import (.txt)"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 596, 9, 96, 28, dlg, ID_DL_IMPORT, font);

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
    let dir_edit = create_control("EDIT", &dl_dir, WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), 130, 84, 344, 26, dlg, ID_DL_DIR, font);
    create_control("BUTTON", &t("Browse..."), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 480, 83, 96, 28, dlg, ID_DL_BROWSE, font);
    create_control("BUTTON", &t("Open Folder"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 582, 83, 110, 28, dlg, ID_DL_OPEN_FOLDER, font);

    create_control("STATIC", &t("Download Queue:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 120, 160, 22, dlg, 0, font);
    let queue_list = create_control(
        "LISTBOX",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
        WINDOW_EX_STYLE(0),
        14,
        144,
        678,
        242,
        dlg,
        ID_DL_QUEUE,
        font,
    );

    let lbl_status = create_control("STATIC", "", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 14, 394, 678, 22, dlg, 0, font);

    let btn_start = create_control("BUTTON", &t("Start Download"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 14, 424, 124, 30, dlg, ID_DL_START, font);
    let btn_cancel = create_control("BUTTON", &t("Cancel Download"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 144, 424, 130, 30, dlg, ID_DL_CANCEL, font);
    let btn_remove = create_control("BUTTON", &t("Remove Selected"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 280, 424, 130, 30, dlg, ID_DL_REMOVE, font);
    let btn_clear_done = create_control("BUTTON", &t("Clear Completed"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 416, 424, 130, 30, dlg, ID_DL_CLEAR_DONE, font);
    let btn_clear_all = create_control("BUTTON", &t("Clear List"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 552, 424, 140, 30, dlg, ID_DL_CLEAR_ALL, font);

    let btn_update = create_control("BUTTON", &t("Update yt-dlp"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 14, 464, 124, 30, dlg, ID_DL_UPDATE, font);
    create_control("BUTTON", &t("Close"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), 592, 464, 100, 30, dlg, ID_CANCEL, font);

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
            btn_cancel,
            btn_remove,
            btn_clear_done,
            btn_clear_all,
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

// --- Up-Next Queue Manager Dialog (Ctrl+Shift+Q) ---

const ID_QM_LIST: isize = 801;
const ID_QM_UP: isize = 802;
const ID_QM_DOWN: isize = 803;
const ID_QM_REMOVE: isize = 804;
const ID_QM_CLEAR: isize = 805;

struct QueueManagerCtx {
    state: SharedState,
    lbl_count: HWND,
    list: HWND,
    btn_play: HWND,
    btn_up: HWND,
    btn_down: HWND,
    btn_remove: HWND,
    btn_clear: HWND,
    selected_track: Option<TrackItem>,
}

thread_local! {
    static QM_CTX: RefCell<Option<QueueManagerCtx>> = const { RefCell::new(None) };
}

fn format_queue_row(index: usize, track: &TrackItem) -> String {
    let title = if track.title.trim().is_empty() {
        track.url.as_str()
    } else {
        track.title.as_str()
    };
    let mut row = format!("{}. {}", index + 1, title);
    if !track.uploader.trim().is_empty() {
        row.push_str(" - ");
        row.push_str(track.uploader.trim());
    }
    if !track.duration_string.trim().is_empty() {
        row.push_str(" (");
        row.push_str(track.duration_string.trim());
        row.push(')');
    }
    row
}

fn update_queue_manager_buttons(ctx: &QueueManagerCtx, len: usize) {
    let sel = listbox_get_sel(ctx.list);
    let has_sel = len > 0 && sel.map(|i| i < len).unwrap_or(false);
    let can_up = has_sel && sel.unwrap_or(0) > 0;
    let can_down = has_sel && sel.map(|i| i + 1 < len).unwrap_or(false);
    set_enabled(ctx.btn_play, has_sel, ctx.list);
    set_enabled(ctx.btn_up, can_up, ctx.list);
    set_enabled(ctx.btn_down, can_down, ctx.list);
    set_enabled(ctx.btn_remove, has_sel, ctx.list);
    set_enabled(ctx.btn_clear, len > 0, ctx.list);
}

fn refresh_queue_manager_ui(ctx: &QueueManagerCtx, target_sel: Option<usize>) {
    let rows: Vec<String> = {
        let st = ctx.state.lock().unwrap();
        st.queue
            .iter()
            .enumerate()
            .map(|(i, tr)| format_queue_row(i, tr))
            .collect()
    };
    set_text(
        ctx.lbl_count,
        &tf("Up Next Queue: {} track(s)", &[&rows.len()]),
    );
    listbox_clear(ctx.list);
    if rows.is_empty() {
        listbox_add(ctx.list, &t("Queue is empty."));
    } else {
        for r in &rows {
            listbox_add(ctx.list, r);
        }
        let sel = target_sel.unwrap_or(0).min(rows.len() - 1);
        listbox_set_sel(ctx.list, sel);
    }
    update_queue_manager_buttons(ctx, rows.len());
}

fn queue_remove_selected(ctx: &QueueManagerCtx) {
    let Some(sel) = listbox_get_sel(ctx.list) else {
        return;
    };
    let removed_title = {
        let mut st = ctx.state.lock().unwrap();
        if sel < st.queue.len() {
            st.queue.remove(sel).map(|t| t.title)
        } else {
            None
        }
    };
    if let Some(title) = removed_title {
        refresh_queue_manager_ui(ctx, Some(sel));
        nvda::speak(&tf("Removed {} from queue", &[&title]));
    }
}

unsafe extern "system" fn queue_manager_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_VKEYTOITEM => {
            let vkey = (wparam.0 & 0xFFFF) as u16;
            if vkey == VK_DELETE.0 {
                QM_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        queue_remove_selected(ctx);
                    }
                });
                return LRESULT(-2);
            }
            return LRESULT(-1);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_QM_LIST if code == 1 => {
                    QM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let len = ctx.state.lock().map(|st| st.queue.len()).unwrap_or(0);
                            update_queue_manager_buttons(ctx, len);
                        }
                    });
                    return LRESULT(0);
                }
                ID_OK | ID_QM_LIST if id == ID_OK || code == 2 => {
                    let mut should_close = false;
                    QM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                let track = {
                                    let mut st = ctx.state.lock().unwrap();
                                    if sel < st.queue.len() {
                                        st.queue.remove(sel)
                                    } else {
                                        None
                                    }
                                };
                                if let Some(tr) = track {
                                    ctx.selected_track = Some(tr);
                                    should_close = true;
                                }
                            }
                        }
                    });
                    if should_close {
                        close_dialog(hwnd);
                    }
                    return LRESULT(0);
                }
                ID_QM_UP => {
                    QM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                let moved = {
                                    let mut st = ctx.state.lock().unwrap();
                                    if sel > 0 && sel < st.queue.len() {
                                        st.queue.swap(sel, sel - 1);
                                        true
                                    } else {
                                        false
                                    }
                                };
                                if moved {
                                    refresh_queue_manager_ui(ctx, Some(sel - 1));
                                    nvda::speak(&tf("Moved up to position {}", &[&sel]));
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_QM_DOWN => {
                    QM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                let moved = {
                                    let mut st = ctx.state.lock().unwrap();
                                    if sel + 1 < st.queue.len() {
                                        st.queue.swap(sel, sel + 1);
                                        true
                                    } else {
                                        false
                                    }
                                };
                                if moved {
                                    refresh_queue_manager_ui(ctx, Some(sel + 1));
                                    nvda::speak(&tf("Moved down to position {}", &[&(sel + 2)]));
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_QM_REMOVE => {
                    QM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            queue_remove_selected(ctx);
                        }
                    });
                    return LRESULT(0);
                }
                ID_QM_CLEAR => {
                    QM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if let Ok(mut st) = ctx.state.lock() {
                                st.queue.clear();
                            }
                            refresh_queue_manager_ui(ctx, None);
                            nvda::speak(&t("Queue cleared."));
                        }
                    });
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(
                None,
                windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_queue_manager_dialog(
    parent: HWND,
    font: HFONT,
    state: SharedState,
) -> Option<TrackItem> {
    ensure_dialog_class("TuneviaQueueMgrDlg", queue_manager_proc);
    let dlg = create_modal_window(parent, "TuneviaQueueMgrDlg", &t("Up-Next Queue"), 600, 440);
    if dlg.0.is_null() {
        return None;
    }

    let lbl_count = create_control(
        "STATIC",
        "",
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        12,
        556,
        22,
        dlg,
        0,
        font,
    );
    let list = create_control(
        "LISTBOX",
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WS_BORDER
            | WS_VSCROLL
            | WINDOW_STYLE((LBS_NOTIFY | LBS_WANTKEYBOARDINPUT) as u32),
        WINDOW_EX_STYLE(0),
        14,
        40,
        556,
        285,
        dlg,
        ID_QM_LIST,
        font,
    );

    let btn_play = create_control(
        "BUTTON",
        &t("Play Now"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        14,
        338,
        92,
        30,
        dlg,
        ID_OK,
        font,
    );
    let btn_up = create_control(
        "BUTTON",
        &t("Move Up"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        112,
        338,
        84,
        30,
        dlg,
        ID_QM_UP,
        font,
    );
    let btn_down = create_control(
        "BUTTON",
        &t("Move Down"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        202,
        338,
        94,
        30,
        dlg,
        ID_QM_DOWN,
        font,
    );
    let btn_remove = create_control(
        "BUTTON",
        &t("Remove"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        302,
        338,
        80,
        30,
        dlg,
        ID_QM_REMOVE,
        font,
    );
    let btn_clear = create_control(
        "BUTTON",
        &t("Clear Queue"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        388,
        338,
        96,
        30,
        dlg,
        ID_QM_CLEAR,
        font,
    );
    create_control(
        "BUTTON",
        &t("Close"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        490,
        338,
        80,
        30,
        dlg,
        ID_CANCEL,
        font,
    );

    let initial_len = state.lock().map(|st| st.queue.len()).unwrap_or(0);
    QM_CTX.with(|c| {
        let ctx = QueueManagerCtx {
            state,
            lbl_count,
            list,
            btn_play,
            btn_up,
            btn_down,
            btn_remove,
            btn_clear,
            selected_track: None,
        };
        refresh_queue_manager_ui(&ctx, Some(0));
        *c.borrow_mut() = Some(ctx);
    });

    nvda::speak(&tf("Up-Next Queue opened, {} track(s)", &[&initial_len]));
    unsafe {
        let _ = SetFocus(list);
    }
    run_modal_loop(parent, dlg);
    QM_CTX.with(|c| c.borrow_mut().take().and_then(|ctx| ctx.selected_track))
}

// --- Playback Bookmarks Manager Dialog ---

const ID_BM_LIST: isize = 821;
const ID_BM_ADD: isize = 822;
const ID_BM_RENAME: isize = 823;
const ID_BM_DELETE: isize = 824;

struct BookmarksCtx {
    font: HFONT,
    state: SharedState,
    url: String,
    current_pos_ms: i64,
    lbl_info: HWND,
    list: HWND,
    btn_jump: HWND,
    btn_add: HWND,
    btn_rename: HWND,
    btn_delete: HWND,
    items: Vec<BookmarkItem>,
    selected_ms: Option<i64>,
}

thread_local! {
    static BM_CTX: RefCell<Option<BookmarksCtx>> = const { RefCell::new(None) };
}

fn refresh_bookmarks_ui(ctx: &mut BookmarksCtx, target_sel: Option<usize>) {
    let mut items = ctx
        .state
        .lock()
        .ok()
        .and_then(|st| st.settings.playback_bookmarks.get(&ctx.url).cloned())
        .unwrap_or_default();
    items.sort_by_key(|b| b.time);
    ctx.items = items;

    let info = if ctx.url.trim().is_empty() {
        t("No active track.")
    } else {
        tf("Bookmarks: {} | Current time: {}", &[&ctx.items.len(), &format_time_ms(ctx.current_pos_ms)])
    };
    set_text(ctx.lbl_info, &info);

    listbox_clear(ctx.list);
    if ctx.items.is_empty() {
        listbox_add(ctx.list, &t("No bookmarks for this track yet."));
    } else {
        for bm in &ctx.items {
            listbox_add(ctx.list, &format_bookmark_row(bm.time, &bm.desc));
        }
        let sel = target_sel.unwrap_or(0).min(ctx.items.len() - 1);
        listbox_set_sel(ctx.list, sel);
    }

    let has_items = !ctx.items.is_empty();
    let can_add = !ctx.url.trim().is_empty();
    set_enabled(ctx.btn_jump, has_items, ctx.list);
    set_enabled(ctx.btn_add, can_add, ctx.list);
    set_enabled(ctx.btn_rename, has_items, ctx.list);
    set_enabled(ctx.btn_delete, has_items, ctx.list);
}

fn bookmarks_delete_selected(ctx: &mut BookmarksCtx) {
    let Some(sel) = listbox_get_sel(ctx.list) else {
        return;
    };
    if sel >= ctx.items.len() {
        return;
    }
    let deleted_desc = ctx.items[sel].desc.clone();
    if let Ok(mut st) = ctx.state.lock() {
        if let Some(list) = st.settings.playback_bookmarks.get_mut(&ctx.url) {
            list.sort_by_key(|b| b.time);
            if sel < list.len() {
                list.remove(sel);
            }
            if list.is_empty() {
                st.settings.playback_bookmarks.remove(&ctx.url);
            }
        }
        save_settings(&st.settings);
    }
    refresh_bookmarks_ui(ctx, Some(sel));
    nvda::speak(&tf("Deleted bookmark {}", &[&deleted_desc]));
}

unsafe extern "system" fn bookmarks_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_VKEYTOITEM => {
            let vkey = (wparam.0 & 0xFFFF) as u16;
            if vkey == VK_DELETE.0 {
                BM_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        bookmarks_delete_selected(ctx);
                    }
                });
                return LRESULT(-2);
            }
            return LRESULT(-1);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_OK | ID_BM_LIST if id == ID_OK || code == 2 => {
                    let mut should_close = false;
                    BM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                if let Some(bm) = ctx.items.get(sel) {
                                    ctx.selected_ms = Some(bm.time);
                                    should_close = true;
                                }
                            }
                        }
                    });
                    if should_close {
                        close_dialog(hwnd);
                    }
                    return LRESULT(0);
                }
                ID_BM_ADD => {
                    let add_info = BM_CTX.with(|c| {
                        c.borrow().as_ref().and_then(|ctx| {
                            if ctx.url.trim().is_empty() {
                                None
                            } else {
                                Some((ctx.font, ctx.url.clone(), ctx.current_pos_ms.max(0)))
                            }
                        })
                    });
                    if let Some((font, url, pos_ms)) = add_info {
                        let default_label = tf("Bookmark at {}", &[&format_time_ms(pos_ms)]);
                        if let Some(desc) = show_input_dialog(
                            hwnd,
                            font,
                            &t("Add Bookmark"),
                            &t("Enter a note for this bookmark:"),
                            &default_label,
                        ) {
                            BM_CTX.with(|c| {
                                if let Some(ctx) = c.borrow_mut().as_mut() {
                                    let mut new_idx = 0usize;
                                    if let Ok(mut st) = ctx.state.lock() {
                                        let list = st
                                            .settings
                                            .playback_bookmarks
                                            .entry(url)
                                            .or_default();
                                        list.push(BookmarkItem {
                                            time: pos_ms,
                                            desc: desc.clone(),
                                        });
                                        list.sort_by_key(|b| b.time);
                                        if list.len() > MAX_BOOKMARKS_PER_VIDEO {
                                            list.truncate(MAX_BOOKMARKS_PER_VIDEO);
                                        }
                                        new_idx = list
                                            .iter()
                                            .position(|b| b.time == pos_ms && b.desc == desc)
                                            .unwrap_or(0);
                                        save_settings(&st.settings);
                                        sound_fx::play(&st.settings, "bookmark_added");
                                    }
                                    refresh_bookmarks_ui(ctx, Some(new_idx));
                                    nvda::speak(&tf("Added bookmark at {}", &[&format_time_ms(pos_ms)]));
                                }
                            });
                        }
                    }
                    return LRESULT(0);
                }
                ID_BM_RENAME => {
                    let rename_info = BM_CTX.with(|c| {
                        c.borrow().as_ref().and_then(|ctx| {
                            let sel = listbox_get_sel(ctx.list)?;
                            let bm = ctx.items.get(sel)?;
                            Some((ctx.font, sel, bm.desc.clone()))
                        })
                    });
                    if let Some((font, sel, old_desc)) = rename_info {
                        if let Some(new_desc) = show_input_dialog(
                            hwnd,
                            font,
                            &t("Rename Bookmark"),
                            &t("Enter a new label for this bookmark:"),
                            &old_desc,
                        ) {
                            BM_CTX.with(|c| {
                                if let Some(ctx) = c.borrow_mut().as_mut() {
                                    if let Ok(mut st) = ctx.state.lock() {
                                        if let Some(list) =
                                            st.settings.playback_bookmarks.get_mut(&ctx.url)
                                        {
                                            list.sort_by_key(|b| b.time);
                                            if let Some(entry) = list.get_mut(sel) {
                                                entry.desc = new_desc.clone();
                                            }
                                        }
                                        save_settings(&st.settings);
                                    }
                                    refresh_bookmarks_ui(ctx, Some(sel));
                                    nvda::speak(&tf("Renamed bookmark to {}", &[&new_desc]));
                                }
                            });
                        }
                    }
                    return LRESULT(0);
                }
                ID_BM_DELETE => {
                    BM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            bookmarks_delete_selected(ctx);
                        }
                    });
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(
                None,
                windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_bookmarks_manager_dialog(
    parent: HWND,
    font: HFONT,
    state: SharedState,
    current_url: &str,
    current_pos_ms: i64,
) -> Option<i64> {
    ensure_dialog_class("TuneviaBookmarksMgrDlg", bookmarks_proc);
    let dlg = create_modal_window(
        parent,
        "TuneviaBookmarksMgrDlg",
        &t("Playback Bookmarks"),
        590,
        435,
    );
    if dlg.0.is_null() {
        return None;
    }

    let lbl_info = create_control(
        "STATIC",
        "",
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        12,
        546,
        22,
        dlg,
        0,
        font,
    );
    let list = create_control(
        "LISTBOX",
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WS_BORDER
            | WS_VSCROLL
            | WINDOW_STYLE((LBS_NOTIFY | LBS_WANTKEYBOARDINPUT) as u32),
        WINDOW_EX_STYLE(0),
        14,
        40,
        546,
        280,
        dlg,
        ID_BM_LIST,
        font,
    );

    let btn_jump = create_control(
        "BUTTON",
        &t("Jump"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        14,
        334,
        78,
        30,
        dlg,
        ID_OK,
        font,
    );
    let btn_add = create_control(
        "BUTTON",
        &t("Add at Current Time..."),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        98,
        334,
        162,
        30,
        dlg,
        ID_BM_ADD,
        font,
    );
    let btn_rename = create_control(
        "BUTTON",
        &t("Rename..."),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        266,
        334,
        92,
        30,
        dlg,
        ID_BM_RENAME,
        font,
    );
    let btn_delete = create_control(
        "BUTTON",
        &t("Delete"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        364,
        334,
        82,
        30,
        dlg,
        ID_BM_DELETE,
        font,
    );
    create_control(
        "BUTTON",
        &t("Close"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        480,
        334,
        80,
        30,
        dlg,
        ID_CANCEL,
        font,
    );

    let count = BM_CTX.with(|c| {
        let mut ctx = BookmarksCtx {
            font,
            state,
            url: current_url.to_string(),
            current_pos_ms,
            lbl_info,
            list,
            btn_jump,
            btn_add,
            btn_rename,
            btn_delete,
            items: Vec::new(),
            selected_ms: None,
        };
        refresh_bookmarks_ui(&mut ctx, Some(0));
        let n = ctx.items.len();
        *c.borrow_mut() = Some(ctx);
        n
    });

    nvda::speak(&tf("Bookmarks opened, {} item(s)", &[&count]));
    unsafe {
        let _ = SetFocus(list);
    }
    run_modal_loop(parent, dlg);
    BM_CTX.with(|c| c.borrow_mut().take().and_then(|ctx| ctx.selected_ms))
}

// --- Per-Event Sound Settings Dialog ---

const ID_SS_LIST: isize = 841;
const ID_SS_ENABLE: isize = 842;
const ID_SS_VOL: isize = 843;
const ID_SS_TEST: isize = 844;

struct SoundSettingsCtx {
    state: SharedState,
    list: HWND,
    chk_enable: HWND,
    lbl_vol: HWND,
    sld_vol: HWND,
}

thread_local! {
    static SS_CTX: RefCell<Option<SoundSettingsCtx>> = const { RefCell::new(None) };
}

fn format_sound_event_row(description: &str, enabled: bool, volume: i32) -> String {
    format!(
        "{} [{} | {}%]",
        description,
        if enabled { t("On") } else { t("Off") },
        volume
    )
}

fn populate_sound_events_list(ctx: &SoundSettingsCtx, select_idx: usize) {
    let rows: Vec<String> = {
        let st = ctx.state.lock().unwrap();
        SOUND_EVENTS
            .iter()
            .map(|ev| {
                let cfg = st.settings.sound_settings.get(ev.key);
                let en = cfg.map(|c| c.enabled).unwrap_or(true);
                let vol = cfg.map(|c| c.volume).unwrap_or(100);
                format_sound_event_row(&t(ev.description), en, vol)
            })
            .collect()
    };
    listbox_clear(ctx.list);
    for r in &rows {
        listbox_add(ctx.list, r);
    }
    if !rows.is_empty() {
        listbox_set_sel(ctx.list, select_idx.min(rows.len() - 1));
    }
}

fn sync_sound_event_controls(ctx: &SoundSettingsCtx) {
    let sel = listbox_get_sel(ctx.list).unwrap_or(0);
    let Some(ev) = SOUND_EVENTS.get(sel) else {
        return;
    };
    let (enabled, volume) = {
        let st = ctx.state.lock().unwrap();
        st.settings
            .sound_settings
            .get(ev.key)
            .map(|c| (c.enabled, c.volume))
            .unwrap_or((true, 100))
    };
    checkbox_set(ctx.chk_enable, enabled);
    trackbar_set_pos(ctx.sld_vol, volume);
    set_text(ctx.lbl_vol, &format!("{}: {}%", t("Event Volume"), volume));
}

fn persist_selected_sound_event(ctx: &SoundSettingsCtx, rebuild_list: bool) {
    let sel = listbox_get_sel(ctx.list).unwrap_or(0);
    let Some(ev) = SOUND_EVENTS.get(sel) else {
        return;
    };
    let enabled = checkbox_get(ctx.chk_enable);
    let volume = trackbar_get_pos(ctx.sld_vol).clamp(0, 100);
    set_text(ctx.lbl_vol, &format!("{}: {}%", t("Event Volume"), volume));
    if let Ok(mut st) = ctx.state.lock() {
        st.settings.sound_settings.insert(
            ev.key.to_string(),
            SoundEventSetting { enabled, volume },
        );
        save_settings(&st.settings);
    }
    if rebuild_list {
        populate_sound_events_list(ctx, sel);
    }
}

unsafe extern "system" fn sound_settings_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HSCROLL => {
            SS_CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    persist_selected_sound_event(ctx, false);
                }
            });
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_SS_LIST if code == 1 => {
                    SS_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            sync_sound_event_controls(ctx);
                        }
                    });
                    return LRESULT(0);
                }
                ID_SS_ENABLE => {
                    SS_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            persist_selected_sound_event(ctx, true);
                            let on = checkbox_get(ctx.chk_enable);
                            nvda::speak(&t(if on { "Sound enabled" } else { "Sound disabled" }));
                        }
                    });
                    return LRESULT(0);
                }
                ID_SS_TEST => {
                    let preview_and_key = SS_CTX.with(|c| {
                        c.borrow().as_ref().and_then(|ctx| {
                            let sel = listbox_get_sel(ctx.list).unwrap_or(0);
                            let ev = SOUND_EVENTS.get(sel)?;
                            let vol = trackbar_get_pos(ctx.sld_vol).clamp(0, 100);
                            let mut preview = ctx.state.lock().ok()?.settings.clone();
                            preview.sound_effects_enabled = true;
                            if preview.sound_effects_volume <= 0 {
                                preview.sound_effects_volume = 100;
                            }
                            preview.sound_settings.insert(
                                ev.key.to_string(),
                                SoundEventSetting {
                                    enabled: true,
                                    volume: vol,
                                },
                            );
                            Some((preview, ev.key))
                        })
                    });
                    if let Some((preview, key)) = preview_and_key {
                        sound_fx::play(&preview, key);
                    }
                    return LRESULT(0);
                }
                ID_OK | ID_CANCEL => {
                    SS_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            persist_selected_sound_event(ctx, false);
                        }
                    });
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(
                None,
                windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_sound_settings_dialog(parent: HWND, font: HFONT, state: SharedState) {
    ensure_dialog_class("TuneviaSoundSettingsDlg", sound_settings_proc);
    let dlg = create_modal_window(
        parent,
        "TuneviaSoundSettingsDlg",
        &t("Per-Event Sound Settings"),
        560,
        470,
    );
    if dlg.0.is_null() {
        return;
    }

    create_control(
        "STATIC",
        &t("Select a sound event to enable, disable, or adjust its volume:"),
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        12,
        516,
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
        38,
        516,
        245,
        dlg,
        ID_SS_LIST,
        font,
    );
    let chk_enable = create_control(
        "BUTTON",
        &t("Enable this sound event"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
        WINDOW_EX_STYLE(0),
        14,
        294,
        260,
        24,
        dlg,
        ID_SS_ENABLE,
        font,
    );
    let lbl_vol = create_control(
        "STATIC",
        &t("Event Volume: 100%"),
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        328,
        155,
        22,
        dlg,
        0,
        font,
    );
    let sld_vol = create_control(
        "msctls_trackbar32",
        &t("Event Volume"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        174,
        324,
        356,
        28,
        dlg,
        ID_SS_VOL,
        font,
    );
    trackbar_setup(sld_vol, 0, 100, 100);

    create_control(
        "BUTTON",
        &t("Test Sound"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        14,
        374,
        115,
        30,
        dlg,
        ID_SS_TEST,
        font,
    );
    create_control(
        "BUTTON",
        &t("Close"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        430,
        374,
        100,
        30,
        dlg,
        ID_OK,
        font,
    );

    SS_CTX.with(|c| {
        let ctx = SoundSettingsCtx {
            state,
            list,
            chk_enable,
            lbl_vol,
            sld_vol,
        };
        populate_sound_events_list(&ctx, 0);
        sync_sound_event_controls(&ctx);
        *c.borrow_mut() = Some(ctx);
    });

    nvda::speak(&t("Per-Event Sound Settings opened"));
    unsafe {
        let _ = SetFocus(list);
    }
    run_modal_loop(parent, dlg);
    SS_CTX.with(|c| {
        *c.borrow_mut() = None;
    });
}

// --- Structured Video Comments Dialog ---

const ID_CMT_LIST: isize = 861;
const ID_CMT_COPY_TEXT: isize = 862;
const ID_CMT_COPY_AUTHOR: isize = 863;

struct CommentsCtx {
    font: HFONT,
    comments: Vec<CommentItem>,
    list: HWND,
}

thread_local! {
    static COMMENTS_CTX: RefCell<Option<CommentsCtx>> = const { RefCell::new(None) };
}

fn format_comment_row(comment: &CommentItem) -> String {
    let author = if comment.author.trim().is_empty() {
        "Unknown"
    } else {
        comment.author.trim()
    };
    let likes_str = if comment.likes == 1 {
        "1 like".to_string()
    } else {
        tf("{} likes", &[&comment.likes])
    };
    let collapsed: String = comment
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let preview: String = if collapsed.chars().count() > 110 {
        let mut s: String = collapsed.chars().take(107).collect();
        s.push_str("...");
        s
    } else {
        collapsed
    };
    format!("{} ({}): {}", author, likes_str, preview)
}

fn format_comment_full(comment: &CommentItem) -> String {
    let author = if comment.author.trim().is_empty() {
        "Unknown"
    } else {
        comment.author.trim()
    };
    tf("Author: {}\nLikes: {}\n\n{}", &[&author, &comment.likes, &comment.text])
}

unsafe extern "system" fn comments_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_OK | ID_CMT_LIST if id == ID_OK || code == 2 => {
                    let selected = COMMENTS_CTX.with(|c| {
                        c.borrow().as_ref().and_then(|ctx| {
                            let sel = listbox_get_sel(ctx.list)?;
                            let item = ctx.comments.get(sel)?.clone();
                            Some((ctx.font, item))
                        })
                    });
                    if let Some((font, item)) = selected {
                        let author = if item.author.trim().is_empty() {
                            "Unknown".to_string()
                        } else {
                            item.author.trim().to_string()
                        };
                        show_text_viewer(
                            hwnd,
                            font,
                            &tf("Comment by {}", &[&author]),
                            &format_comment_full(&item),
                        );
                    }
                    return LRESULT(0);
                }
                ID_CMT_COPY_TEXT => {
                    COMMENTS_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                if let Some(item) = ctx.comments.get(sel) {
                                    copy_text_to_clipboard(&item.text);
                                    nvda::speak(&t("Comment copied to clipboard."));
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_CMT_COPY_AUTHOR => {
                    COMMENTS_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                if let Some(item) = ctx.comments.get(sel) {
                                    copy_text_to_clipboard(&item.author);
                                    nvda::speak(&t("Author name copied to clipboard."));
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(
                None,
                windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_comments_dialog(parent: HWND, font: HFONT, comments: &[CommentItem]) {
    ensure_dialog_class("TuneviaCommentsDlg", comments_proc);
    let title = format!("{} ({})", t("Video Comments"), comments.len());
    let dlg = create_modal_window(parent, "TuneviaCommentsDlg", &title, 640, 470);
    if dlg.0.is_null() {
        return;
    }

    create_control(
        "STATIC",
        &t("Select a comment and press Enter to read the full text:"),
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        12,
        596,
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
        596,
        325,
        dlg,
        ID_CMT_LIST,
        font,
    );

    let btn_read = create_control(
        "BUTTON",
        &t("Read Full Comment"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        14,
        378,
        150,
        30,
        dlg,
        ID_OK,
        font,
    );
    let btn_copy = create_control(
        "BUTTON",
        &t("Copy Comment"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        172,
        378,
        122,
        30,
        dlg,
        ID_CMT_COPY_TEXT,
        font,
    );
    let btn_author = create_control(
        "BUTTON",
        &t("Copy Author"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        302,
        378,
        112,
        30,
        dlg,
        ID_CMT_COPY_AUTHOR,
        font,
    );
    create_control(
        "BUTTON",
        &t("Close"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        520,
        378,
        90,
        30,
        dlg,
        ID_CANCEL,
        font,
    );

    if comments.is_empty() {
        listbox_add(list, &t("No comments available for this video."));
        unsafe {
            let _ = EnableWindow(btn_read, false);
            let _ = EnableWindow(btn_copy, false);
            let _ = EnableWindow(btn_author, false);
        }
    } else {
        for c in comments {
            listbox_add(list, &format_comment_row(c));
        }
        listbox_set_sel(list, 0);
    }

    COMMENTS_CTX.with(|c| {
        *c.borrow_mut() = Some(CommentsCtx {
            font,
            comments: comments.to_vec(),
            list,
        });
    });

    nvda::speak(&tf("Video comments opened, {} comment(s)", &[&comments.len()]));
    unsafe {
        let _ = SetFocus(list);
    }
    run_modal_loop(parent, dlg);
    COMMENTS_CTX.with(|c| {
        *c.borrow_mut() = None;
    });
}

// --- Tab Management Dialog ---

const ID_TM_LIST: isize = 881;
const ID_TM_UP: isize = 882;
const ID_TM_DOWN: isize = 883;
const ID_TM_TOGGLE: isize = 884;
const ID_TM_RESET: isize = 885;

struct TabMgmtCtx {
    state: SharedState,
    entries: Vec<(String, bool)>,
    list: HWND,
    btn_up: HWND,
    btn_down: HWND,
    btn_toggle: HWND,
    saved: bool,
}

thread_local! {
    static TM_CTX: RefCell<Option<TabMgmtCtx>> = const { RefCell::new(None) };
}

fn is_required_tab(key: &str) -> bool {
    matches!(key, "youtube" | "audio_player" | "settings" | "help")
}

fn format_tab_entry_row(key: &str, visible: bool) -> String {
    let status = if is_required_tab(key) {
        t("Required")
    } else if visible {
        t("Visible")
    } else {
        t("Hidden")
    };
    format!("{} [{}]", t(tab_display_name(key)), status)
}

fn update_tab_mgmt_buttons(ctx: &TabMgmtCtx) {
    let sel = listbox_get_sel(ctx.list);
    let len = ctx.entries.len();
    let can_up = sel.map(|i| i > 0).unwrap_or(false);
    let can_down = sel.map(|i| i + 1 < len).unwrap_or(false);
    let can_toggle = sel
        .and_then(|i| ctx.entries.get(i))
        .map(|(k, _)| !is_required_tab(k))
        .unwrap_or(false);
    set_enabled(ctx.btn_up, can_up, ctx.list);
    set_enabled(ctx.btn_down, can_down, ctx.list);
    set_enabled(ctx.btn_toggle, can_toggle, ctx.list);
}

fn refresh_tab_mgmt_ui(ctx: &TabMgmtCtx, target_sel: usize) {
    listbox_clear(ctx.list);
    for (key, vis) in &ctx.entries {
        listbox_add(ctx.list, &format_tab_entry_row(key, *vis));
    }
    if !ctx.entries.is_empty() {
        listbox_set_sel(ctx.list, target_sel.min(ctx.entries.len() - 1));
    }
    update_tab_mgmt_buttons(ctx);
}

unsafe extern "system" fn tab_mgmt_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_TM_LIST if code == 1 => {
                    TM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            update_tab_mgmt_buttons(ctx);
                        }
                    });
                    return LRESULT(0);
                }
                ID_TM_UP => {
                    TM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                if sel > 0 && sel < ctx.entries.len() {
                                    ctx.entries.swap(sel, sel - 1);
                                    let name = tab_display_name(&ctx.entries[sel - 1].0);
                                    refresh_tab_mgmt_ui(ctx, sel - 1);
                                    nvda::speak(&tf("Moved {} up to position {}", &[&name, &sel]));
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_TM_DOWN => {
                    TM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                if sel + 1 < ctx.entries.len() {
                                    ctx.entries.swap(sel, sel + 1);
                                    let name = tab_display_name(&ctx.entries[sel + 1].0);
                                    refresh_tab_mgmt_ui(ctx, sel + 1);
                                    nvda::speak(&tf("Moved {} down to position {}", &[&name, &(sel + 2)]));
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_TM_TOGGLE | ID_TM_LIST if id == ID_TM_TOGGLE || code == 2 => {
                    TM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            if let Some(sel) = listbox_get_sel(ctx.list) {
                                if let Some((key, vis)) = ctx.entries.get_mut(sel) {
                                    if is_required_tab(key) {
                                        nvda::speak(&t("This tab is required and cannot be hidden."));
                                    } else {
                                        *vis = !*vis;
                                        let label = format!(
                                            "{}: {}",
                                            t(tab_display_name(key)),
                                            t(if *vis { "Visible" } else { "Hidden" })
                                        );
                                        refresh_tab_mgmt_ui(ctx, sel);
                                        nvda::speak(&label);
                                    }
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                ID_TM_RESET => {
                    TM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            ctx.entries = DEFAULT_TAB_ORDER
                                .iter()
                                .map(|k| ((*k).to_string(), true))
                                .collect();
                            refresh_tab_mgmt_ui(ctx, 0);
                            nvda::speak(&t("Tab order and visibility reset to default."));
                        }
                    });
                    return LRESULT(0);
                }
                ID_OK => {
                    TM_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            let order: Vec<String> =
                                ctx.entries.iter().map(|(k, _)| k.clone()).collect();
                            let visible: Vec<String> = ctx
                                .entries
                                .iter()
                                .filter(|(k, vis)| *vis || is_required_tab(k))
                                .map(|(k, _)| k.clone())
                                .collect();
                            if let Ok(mut st) = ctx.state.lock() {
                                st.settings.tab_order = order;
                                st.settings.visible_tabs = visible;
                                save_settings(&st.settings);
                            }
                            ctx.saved = true;
                            nvda::speak(&t(
                                "Tab layout saved. Changes apply immediately or after restarting Tunevia.",
                            ));
                        }
                    });
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            close_dialog(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(
                None,
                windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_tab_management_dialog(parent: HWND, font: HFONT, state: SharedState) -> bool {
    ensure_dialog_class("TuneviaTabMgmtDlg", tab_mgmt_proc);
    let dlg = create_modal_window(
        parent,
        "TuneviaTabMgmtDlg",
        &t("Manage Tabs"),
        540,
        435,
    );
    if dlg.0.is_null() {
        return false;
    }

    let entries: Vec<(String, bool)> = {
        let st = state.lock().unwrap();
        let mut keys: Vec<String> = st
            .settings
            .tab_order
            .iter()
            .filter(|k| DEFAULT_TAB_ORDER.contains(&k.as_str()))
            .cloned()
            .collect();
        for &def_key in DEFAULT_TAB_ORDER {
            if !keys.iter().any(|k| k == def_key) {
                keys.push(def_key.to_string());
            }
        }
        keys.into_iter()
            .map(|k| {
                let vis = is_required_tab(&k)
                    || st.settings.visible_tabs.is_empty()
                    || st.settings.visible_tabs.contains(&k);
                (k, vis)
            })
            .collect()
    };

    create_control(
        "STATIC",
        &t("Reorder tabs or toggle visibility. Core tabs remain visible."),
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        12,
        496,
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
        365,
        285,
        dlg,
        ID_TM_LIST,
        font,
    );

    let btn_up = create_control(
        "BUTTON",
        &t("Move Up"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        390,
        40,
        120,
        30,
        dlg,
        ID_TM_UP,
        font,
    );
    let btn_down = create_control(
        "BUTTON",
        &t("Move Down"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        390,
        78,
        120,
        30,
        dlg,
        ID_TM_DOWN,
        font,
    );
    let btn_toggle = create_control(
        "BUTTON",
        &t("Show/Hide"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        390,
        116,
        120,
        30,
        dlg,
        ID_TM_TOGGLE,
        font,
    );
    create_control(
        "BUTTON",
        &t("Reset Default"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        390,
        154,
        120,
        30,
        dlg,
        ID_TM_RESET,
        font,
    );

    create_control(
        "BUTTON",
        &t("Save"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        320,
        340,
        90,
        30,
        dlg,
        ID_OK,
        font,
    );
    create_control(
        "BUTTON",
        &t("Cancel"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        420,
        340,
        90,
        30,
        dlg,
        ID_CANCEL,
        font,
    );

    TM_CTX.with(|c| {
        let ctx = TabMgmtCtx {
            state,
            entries,
            list,
            btn_up,
            btn_down,
            btn_toggle,
            saved: false,
        };
        refresh_tab_mgmt_ui(&ctx, 0);
        *c.borrow_mut() = Some(ctx);
    });

    nvda::speak(&t("Manage Tabs dialog opened"));
    unsafe {
        let _ = SetFocus(list);
    }
    run_modal_loop(parent, dlg);
    TM_CTX.with(|c| c.borrow_mut().take().map(|ctx| ctx.saved).unwrap_or(false))
}

// --- First-Launch Onboarding Wizard ---

const ONBOARDING_PRESETS: &[(&str, &str)] = &[
    (
        "recommended",
        "Recommended: Balanced setup with YouTube, Discovery, Lyrics, and audio tools.",
    ),
    (
        "music_player",
        "Music Player: Fast, lightweight setup focused on YouTube search and playback.",
    ),
    (
        "music_discovery",
        "Music + Discovery: Playback plus Discovery charts, Radar, and Radio Mode.",
    ),
    (
        "power_user",
        "Power User: All features enabled including Downloader, Equalizer, and Spatial Audio.",
    ),
];

const ID_OB_LIST: isize = 901;
const ID_OB_SFX: isize = 902;
const ID_OB_RECOMMENDED: isize = 903;

struct OnboardingCtx {
    state: SharedState,
    list: HWND,
    chk_sfx: HWND,
    completed: bool,
}

thread_local! {
    static OB_CTX: RefCell<Option<OnboardingCtx>> = const { RefCell::new(None) };
}

fn finish_onboarding_with_preset(ctx: &mut OnboardingCtx, preset_id: &str) {
    let sfx_enabled = checkbox_get(ctx.chk_sfx);
    if let Ok(mut st) = ctx.state.lock() {
        features::apply_preset(&mut st.settings, preset_id);
        st.settings.sound_effects_enabled = sfx_enabled;
        features::set_feature_enabled(&mut st.settings, features::FEATURE_SOUND_EFFECTS, sfx_enabled);
        st.settings.first_launch_completed = true;
        save_settings(&st.settings);
    }
    ctx.completed = true;
    nvda::speak(&t("Setup complete. Welcome to Tunevia."));
}

unsafe extern "system" fn onboarding_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_OK | ID_OB_LIST if id == ID_OK || code == 2 => {
                    OB_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            let sel = listbox_get_sel(ctx.list).unwrap_or(0);
                            let preset_id = ONBOARDING_PRESETS
                                .get(sel)
                                .map(|(id, _)| *id)
                                .unwrap_or("recommended");
                            finish_onboarding_with_preset(ctx, preset_id);
                        }
                    });
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                ID_OB_RECOMMENDED => {
                    OB_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            finish_onboarding_with_preset(ctx, "recommended");
                        }
                    });
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                ID_OB_SFX => {
                    OB_CTX.with(|c| {
                        if let Some(ctx) = c.borrow().as_ref() {
                            let on = checkbox_get(ctx.chk_sfx);
                            nvda::speak(&t(if on {
                                "UI sound effects enabled"
                            } else {
                                "UI sound effects disabled"
                            }));
                        }
                    });
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    OB_CTX.with(|c| {
                        if let Some(ctx) = c.borrow_mut().as_mut() {
                            if !ctx.completed {
                                finish_onboarding_with_preset(ctx, "recommended");
                            }
                        }
                    });
                    close_dialog(hwnd);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            OB_CTX.with(|c| {
                if let Some(ctx) = c.borrow_mut().as_mut() {
                    if !ctx.completed {
                        finish_onboarding_with_preset(ctx, "recommended");
                    }
                }
            });
            close_dialog(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = PostMessageW(
                None,
                windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn show_onboarding_dialog(parent: HWND, font: HFONT, state: SharedState) {
    ensure_dialog_class("TuneviaOnboardingDlg", onboarding_proc);
    let dlg = create_modal_window(
        parent,
        "TuneviaOnboardingDlg",
        &t("Welcome to Tunevia - Initial Setup"),
        600,
        365,
    );
    if dlg.0.is_null() {
        return;
    }

    let initial_sfx = state
        .lock()
        .map(|st| st.settings.sound_effects_enabled)
        .unwrap_or(true);

    create_control(
        "STATIC",
        &t("Welcome to Tunevia! Choose how you want to use Tunevia. You can change any setting later in the Settings tab."),
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        12,
        556,
        38,
        dlg,
        0,
        font,
    );
    create_control(
        "STATIC",
        &t("Choose a usage preset:"),
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
        14,
        56,
        300,
        20,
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
        80,
        556,
        135,
        dlg,
        ID_OB_LIST,
        font,
    );
    for (_, desc) in ONBOARDING_PRESETS {
        listbox_add(list, &t(desc));
    }
    listbox_set_sel(list, 0);

    let chk_sfx = create_control(
        "BUTTON",
        &t("Enable UI sound effects for navigation and actions"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
        WINDOW_EX_STYLE(0),
        14,
        226,
        420,
        24,
        dlg,
        ID_OB_SFX,
        font,
    );
    checkbox_set(chk_sfx, initial_sfx);

    create_control(
        "BUTTON",
        &t("Use Recommended"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        14,
        270,
        150,
        32,
        dlg,
        ID_OB_RECOMMENDED,
        font,
    );
    create_control(
        "BUTTON",
        &t("Finish Setup"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        450,
        270,
        120,
        32,
        dlg,
        ID_OK,
        font,
    );

    OB_CTX.with(|c| {
        *c.borrow_mut() = Some(OnboardingCtx {
            state,
            list,
            chk_sfx,
            completed: false,
        });
    });

    nvda::speak(&t(
        "Welcome to Tunevia initial setup. Choose a preset and select Finish Setup.",
    ));
    unsafe {
        let _ = SetFocus(list);
    }
    run_modal_loop(parent, dlg);
    OB_CTX.with(|c| {
        *c.borrow_mut() = None;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_comment_row_and_truncates_cleanly() {
        let short = CommentItem {
            author: "Alice".to_string(),
            text: "Great\n  track!".to_string(),
            likes: 1,
        };
        assert_eq!(format_comment_row(&short), "Alice (1 like): Great track!");

        let long_text = "a".repeat(140);
        let long = CommentItem {
            author: String::new(),
            text: long_text,
            likes: 42,
        };
        let row = format_comment_row(&long);
        assert!(row.starts_with("Unknown (42 likes): "));
        assert!(row.ends_with("..."));
    }

    #[test]
    fn formats_queue_row_and_tab_requirements() {
        let track = TrackItem {
            id: "abc".into(),
            title: "Song Title".into(),
            uploader: "Artist".into(),
            url: "https://www.youtube.com/watch?v=abc".into(),
            duration: 185,
            duration_string: "03:05".into(),
            channel_id: String::new(),
            channel_url: String::new(),
            timestamp: String::new(),
            source: String::new(),
        };
        assert_eq!(format_queue_row(0, &track), "1. Song Title - Artist (03:05)");

        assert!(is_required_tab("youtube"));
        assert!(is_required_tab("audio_player"));
        assert!(is_required_tab("settings"));
        assert!(is_required_tab("help"));
        assert!(!is_required_tab("discovery"));
        assert!(!is_required_tab("radar"));
        assert!(is_builtin_eq_preset("flat"));
        assert!(!is_builtin_eq_preset("My Custom EQ"));
    }
}
