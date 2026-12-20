use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, HFONT, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE,
    FW_NORMAL, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{TBM_SETPOS, TBM_SETRANGEMAX, TBM_SETRANGEMIN};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_MENU, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, SHBrowseForFolderW, SHGetPathFromIDListW, SetWindowSubclass, ShellExecuteW,
    Shell_NotifyIconW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, NIF_ICON,
    NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyIcon, GetAncestor, GetNextDlgTabItem, GetWindowTextLengthW,
    GetWindowTextW, LoadIconW, LoadImageW, MessageBoxW, SendMessageW, SetWindowTextW, BM_GETCHECK,
    BM_SETCHECK, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL, DLGC_WANTARROWS,
    GA_ROOT, HICON, IDI_APPLICATION, IDYES, IMAGE_ICON, LB_ADDSTRING, LB_GETCURSEL,
    LB_RESETCONTENT, LB_SETCURSEL, LR_DEFAULTSIZE, LR_LOADFROMFILE, MB_ICONERROR,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, SW_SHOWNORMAL, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_GETDLGCODE, WM_KEYDOWN, WM_SETFONT, WM_USER,
};

pub const WM_APP_EVENT: u32 = WM_USER + 100;
pub const WM_TRAY_ICON: u32 = WM_USER + 101;
pub const WM_DL_REFRESH: u32 = WM_USER + 102;
pub const TRAY_ICON_ID: u32 = 1;
pub const TBM_GETPOS: u32 = WM_USER;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn create_ui_font() -> HFONT {
    let face = wide("Segoe UI");
    unsafe {
        CreateFontW(
            -15,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

pub fn apply_font(hwnd: HWND, font: HFONT) {
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    }
}

pub fn create_control(
    class_name: &str,
    text: &str,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    parent: HWND,
    id: isize,
    font: HFONT,
) -> HWND {
    let cls = wide(class_name);
    let txt = wide(text);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hwnd = CreateWindowExW(
            ex_style,
            PCWSTR(cls.as_ptr()),
            PCWSTR(txt.as_ptr()),
            style,
            x,
            y,
            w,
            h,
            parent,
            windows::Win32::UI::WindowsAndMessaging::HMENU(id as *mut _),
            hinst,
            None,
        )
        .unwrap_or_default();
        if !hwnd.0.is_null() {
            apply_font(hwnd, font);
        }
        hwnd
    }
}

pub fn set_text(hwnd: HWND, text: &str) {
    let w = wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

pub fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

pub fn listbox_clear(hwnd: HWND) {
    unsafe {
        SendMessageW(hwnd, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
    }
}

pub fn listbox_add(hwnd: HWND, text: &str) {
    let w = wide(text);
    unsafe {
        SendMessageW(hwnd, LB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
    }
}

pub fn listbox_get_sel(hwnd: HWND) -> Option<usize> {
    let idx = unsafe { SendMessageW(hwnd, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    if idx >= 0 {
        Some(idx as usize)
    } else {
        None
    }
}

pub fn listbox_set_sel(hwnd: HWND, idx: usize) {
    unsafe {
        SendMessageW(hwnd, LB_SETCURSEL, WPARAM(idx), LPARAM(0));
    }
}

pub fn checkbox_get(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    unsafe { SendMessageW(hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1 }
}

pub fn checkbox_set(hwnd: HWND, checked: bool) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        SendMessageW(hwnd, BM_SETCHECK, WPARAM(if checked { 1 } else { 0 }), LPARAM(0));
    }
}

pub fn combobox_clear(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        SendMessageW(hwnd, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
    }
}

pub fn combobox_add(hwnd: HWND, text: &str) {
    if hwnd.0.is_null() {
        return;
    }
    let w = wide(text);
    unsafe {
        SendMessageW(hwnd, CB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
    }
}

pub fn combobox_get_sel(hwnd: HWND) -> Option<usize> {
    if hwnd.0.is_null() {
        return None;
    }
    let idx = unsafe { SendMessageW(hwnd, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    if idx >= 0 {
        Some(idx as usize)
    } else {
        None
    }
}

pub fn combobox_set_sel(hwnd: HWND, idx: usize) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        SendMessageW(hwnd, CB_SETCURSEL, WPARAM(idx), LPARAM(0));
    }
}

pub fn trackbar_setup(hwnd: HWND, min: i32, max: i32, pos: i32) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        SendMessageW(hwnd, TBM_SETRANGEMIN, WPARAM(0), LPARAM(min as isize));
        SendMessageW(hwnd, TBM_SETRANGEMAX, WPARAM(0), LPARAM(max as isize));
        SendMessageW(hwnd, TBM_SETPOS, WPARAM(1), LPARAM(pos as isize));
    }
}

pub fn trackbar_get_pos(hwnd: HWND) -> i32 {
    if hwnd.0.is_null() {
        return 0;
    }
    unsafe { SendMessageW(hwnd, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32 }
}

pub fn trackbar_set_pos(hwnd: HWND, pos: i32) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        SendMessageW(hwnd, TBM_SETPOS, WPARAM(1), LPARAM(pos as isize));
    }
}

pub fn browse_folder_dialog(parent: HWND, title: &str) -> Option<PathBuf> {
    let title_w = wide(title);
    let bi = BROWSEINFOW {
        hwndOwner: parent,
        lpszTitle: PCWSTR(title_w.as_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..Default::default()
    };
    unsafe {
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, &mut buf).as_bool();
        CoTaskMemFree(Some(pidl as *const _));
        if !ok {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
    }
}

pub fn show_info(parent: HWND, title: &str, msg: &str) {
    let t = wide(title);
    let m = wide(msg);
    unsafe {
        MessageBoxW(parent, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONINFORMATION);
    }
}

pub fn show_error(parent: HWND, title: &str, msg: &str) {
    let t = wide(title);
    let m = wide(msg);
    unsafe {
        MessageBoxW(parent, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

pub fn ask_yes_no(parent: HWND, title: &str, msg: &str) -> bool {
    let t = wide(title);
    let m = wide(msg);
    unsafe {
        MessageBoxW(
            parent,
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }
}

pub fn open_url_in_browser(url: &str) {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || !(trimmed.starts_with("http://") || trimmed.starts_with("https://"))
    {
        return;
    }
    let op = wide("open");
    let target = wide(trimmed);
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_folder_in_explorer(path: &Path) {
    let target_str = path.to_string_lossy();
    if target_str.trim().is_empty() {
        return;
    }
    let op = wide("open");
    let target = wide(&target_str);
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn parse_open_files_buffer(buf: &[u16]) -> Vec<PathBuf> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    while start < buf.len() {
        let rel_end = buf[start..]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(buf.len() - start);
        if rel_end == 0 {
            break;
        }
        parts.push(String::from_utf16_lossy(&buf[start..start + rel_end]));
        start += rel_end + 1;
    }
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => {
            let dir = PathBuf::from(&parts[0]);
            parts[1..].iter().map(|name| dir.join(name)).collect()
        }
    }
}

pub fn open_files_dialog(parent: HWND, title: &str, filter: &str) -> Vec<PathBuf> {
    let mut file_buf = vec![0u16; 65536];
    let title_w = wide(title);
    let filter_w: Vec<u16> = filter.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: parent,
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_ALLOWMULTISELECT | OFN_EXPLORER,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
    if !ok {
        return Vec::new();
    }
    parse_open_files_buffer(&file_buf)
}

pub fn open_file_dialog(parent: HWND, title: &str, filter: &str) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 1024];
    let title_w = wide(title);
    let filter_w: Vec<u16> = filter.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: parent,
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
    if !ok {
        return None;
    }
    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..end])))
}

pub fn save_file_dialog(parent: HWND, title: &str, default_name: &str, filter: &str) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 1024];
    for (i, ch) in default_name.encode_utf16().take(1020).enumerate() {
        file_buf[i] = ch;
    }
    let title_w = wide(title);
    let filter_w: Vec<u16> = filter.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: parent,
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let ok = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !ok {
        return None;
    }
    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..end])))
}

fn load_tray_icon() -> (HICON, bool) {
    for rel in ["app.ico", "assets/app.ico"] {
        let p = crate::core::paths::get_resource_path(rel);
        if p.is_file() {
            let w = wide(&p.to_string_lossy());
            let loaded = unsafe {
                LoadImageW(
                    None,
                    PCWSTR(w.as_ptr()),
                    IMAGE_ICON,
                    0,
                    0,
                    LR_LOADFROMFILE | LR_DEFAULTSIZE,
                )
            };
            if let Ok(handle) = loaded {
                if !handle.0.is_null() {
                    return (HICON(handle.0), true);
                }
            }
        }
    }
    let fallback = unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
    (fallback, false)
}

pub fn add_or_update_tray(hwnd: HWND, tip: &str, add: bool) {
    let (hicon, owned) = load_tray_icon();
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: hicon,
        ..Default::default()
    };
    for (i, ch) in tip.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = ch;
    }
    unsafe {
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &nid);
        if owned {
            let _ = DestroyIcon(hicon);
        }
    }
}

pub fn remove_tray(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

unsafe extern "system" fn readonly_multiline_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    _ref_data: usize,
) -> LRESULT {
    match msg {
        WM_GETDLGCODE => {
            return LRESULT(DLGC_WANTARROWS as isize);
        }
        WM_KEYDOWN if wparam.0 == VK_TAB.0 as usize => {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            if !ctrl && !alt {
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let root = GetAncestor(hwnd, GA_ROOT);
                if !root.0.is_null() {
                    if let Ok(next) = GetNextDlgTabItem(root, hwnd, shift) {
                        if !next.0.is_null() && next != hwnd {
                            let _ = SetFocus(next);
                        }
                    }
                }
                return LRESULT(0);
            }
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// Prevents IsDialogMessageW from trapping Tab or hanging on multiline ES_READONLY EDIT controls.
pub fn subclass_readonly_multiline_edit(hwnd: HWND) {
    if !hwnd.0.is_null() {
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(readonly_multiline_edit_proc), 99, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_null_list(items: &[&str]) -> Vec<u16> {
        let mut out = Vec::new();
        for item in items {
            out.extend(item.encode_utf16());
            out.push(0);
        }
        out.push(0);
        out
    }

    #[test]
    fn parse_open_files_handles_single_and_multi() {
        assert!(parse_open_files_buffer(&[0, 0]).is_empty());

        let single = encode_null_list(&["C:\\Music\\song.flac"]);
        assert_eq!(
            parse_open_files_buffer(&single),
            vec![PathBuf::from("C:\\Music\\song.flac")]
        );

        let multi = encode_null_list(&["C:\\Music", "a.mp3", "b.flac"]);
        assert_eq!(
            parse_open_files_buffer(&multi),
            vec![
                PathBuf::from("C:\\Music\\a.mp3"),
                PathBuf::from("C:\\Music\\b.flac"),
            ]
        );
    }
}
