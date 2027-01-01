//! The My YouTube tab and every action that needs the signed-in account. Shorts are part of the tab
//! too, but work without an account, so `shorts_panel` handles them.

use super::*;
use crate::core::settings::AppSettings;
use crate::network::account::{self, Entry, PageResult, Rating, Section, SignInStep, View};
use crate::network::tv_account;
use crate::ui::state::AccountAction;

const SIGN_IN_WINDOW: &str = "Your browser opens for sign-in. Sign in with Google there. The window closes by itself when you are done. If it stays open, close it.";
const ERR_SIGN_IN_FIRST: &str = "Sign in to your YouTube account first. You can do that in the My YouTube tab.";

/// How long a section opens again without asking YouTube.
const KEEP_SECTION_FOR: Duration = Duration::from_secs(10 * 60);
/// The next page starts loading this many rows before the end of the list.
const LOAD_AHEAD_ROWS: usize = 8;

/// Where Shorts are in the list of sections, right after Home.
const SHORTS_ROW: usize = 1;

/// What the tab can show, in order. `None` stands for Shorts.
fn choices() -> Vec<Option<Section>> {
    let mut choices: Vec<_> = Section::ALL.into_iter().map(Some).collect();
    choices.insert(SHORTS_ROW, None);
    choices
}

struct BackPage {
    view: View,
    entries: Vec<Entry>,
    next_page: Option<String>,
    selected: usize,
}

pub(super) struct AccountTab {
    section: HWND,
    refresh_btn: HWND,
    back_btn: HWND,
    sign_in_btn: HWND,
    cookies_btn: HWND,
    status: HWND,
    pub(super) list: HWND,
    play_all_btn: HWND,
    more_btn: HWND,
    sync_check: HWND,

    view: RefCell<View>,
    entries: RefCell<Vec<Entry>>,
    next_page: RefCell<Option<String>>,
    back: RefCell<Vec<BackPage>>,
    /// Sections that were open before, and when they were left.
    kept: RefCell<Vec<(Instant, BackPage)>>,
    /// Answers that carry an older number belong to a page the user already left.
    request_id: Cell<u64>,
    loading: Cell<bool>,
    /// The next page is loading by itself, so nothing is announced.
    quiet: Cell<bool>,
    loaded: Cell<bool>,
    signing_in: Cell<bool>,
    expired: Cell<bool>,
    last_synced: RefCell<String>,
}

impl AccountTab {
    /// An empty tab, used when the feature is turned off.
    pub(super) fn hidden() -> Self {
        let none = HWND::default();
        Self {
            section: none,
            refresh_btn: none,
            back_btn: none,
            sign_in_btn: none,
            cookies_btn: none,
            status: none,
            list: none,
            play_all_btn: none,
            more_btn: none,
            sync_check: none,
            view: RefCell::new(View::Section(Section::Home)),
            entries: RefCell::new(Vec::new()),
            next_page: RefCell::new(None),
            back: RefCell::new(Vec::new()),
            kept: RefCell::new(Vec::new()),
            request_id: Cell::new(0),
            loading: Cell::new(false),
            quiet: Cell::new(false),
            loaded: Cell::new(false),
            signing_in: Cell::new(false),
            expired: Cell::new(false),
            last_synced: RefCell::new(String::new()),
        }
    }

    pub(super) fn build(p: HWND, font: HFONT, settings: &AppSettings) -> (Self, ShortsPanel) {
        let button = |text: &str, x: i32, y: i32, w: i32, h: i32, id: isize| {
            create_control("BUTTON", &t(text), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), x, y, w, h, p, id, font)
        };
        create_control("STATIC", &t("Show:"), WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 9, 70, 22, p, 0, font);
        let section = create_control("COMBOBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), 82, 5, 200, 240, p, IDC_ACC_SECTION, font);
        for choice in choices() {
            combobox_add(section, &t(choice.map_or("Shorts", Section::name)));
        }
        combobox_set_sel(section, 0);
        let status = create_control("STATIC", "", WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), 8, 38, 822, 22, p, 0, font);
        let list = create_control("LISTBOX", "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 62, 822, 386, p, IDC_ACC_LIST, font);
        subclass_track_listbox(list);
        let play_all_btn = button("Play All", 8, 456, 100, 30, IDC_ACC_PLAY_ALL);
        let back_btn = button("Back", 114, 456, 90, 30, IDC_ACC_BACK);
        let more_btn = button("Load More", 210, 456, 150, 30, IDC_ACC_MORE);
        let refresh_btn = button("Refresh", 366, 456, 100, 30, IDC_ACC_REFRESH);
        // Only one of the two is visible, so the Tab key goes from the sections to the list in both.
        let shorts = ShortsPanel::build(p, font, settings.shorts_auto_scroll);
        // What is rarely needed comes last, so the list is one Tab away from the sections.
        let sync_check = create_control("BUTTON", &t("Add what I play to my YouTube watch history"), WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 497, 440, 24, p, IDC_ACC_SYNC, font);
        let sign_in_btn = button("Sign in with Google", 454, 494, 184, 30, IDC_ACC_SIGN_IN);
        let cookies_btn = button("Import cookies.txt...", 644, 494, 180, 30, IDC_ACC_COOKIES);
        checkbox_set(sync_check, settings.sync_watch_history);
        let tab = Self {
            section,
            refresh_btn,
            back_btn,
            sign_in_btn,
            cookies_btn,
            status,
            list,
            play_all_btn,
            more_btn,
            sync_check,
            ..Self::hidden()
        };
        (tab, shorts)
    }

    fn signed_in(&self) -> bool {
        account::is_signed_in() && !self.expired.get()
    }

}

fn view_name(view: &View) -> String {
    match view {
        View::Section(section) => t(section.name()),
        View::Playlist { title, .. } | View::Channel { title, .. } => title.clone(),
    }
}

/// The playlist a list stands for, when videos can be removed from it.
fn playlist_id(view: &View) -> Option<&str> {
    match view {
        View::Playlist { id, .. } => Some(id),
        View::Section(Section::WatchLater) => Some("WL"),
        View::Section(Section::Liked) => Some("LL"),
        _ => None,
    }
}

/// The address of a playlist or channel on YouTube, when it has one.
fn entry_link(entry: &Entry) -> Option<String> {
    match entry {
        Entry::Video(track) => Some(track.url.clone()),
        Entry::Playlist { id, .. } => Some(format!("https://www.youtube.com/playlist?list={id}")),
        Entry::Channel { id, .. } if id.starts_with("UC") => Some(format!("https://www.youtube.com/channel/{id}")),
        Entry::Channel { .. } => None,
    }
}

fn entry_view(entry: &Entry) -> Option<View> {
    match entry {
        Entry::Video(_) => None,
        Entry::Playlist { id, title, .. } => Some(View::Playlist { id: id.clone(), title: title.clone() }),
        Entry::Channel { id, title } => Some(View::Channel { id: id.clone(), title: title.clone() }),
    }
}

fn videos(entries: &[Entry]) -> Vec<TrackItem> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Video(track) => Some(track.clone()),
            _ => None,
        })
        .collect()
}

fn entry_row(entry: &Entry) -> String {
    match entry {
        Entry::Video(track) if track.duration_string.is_empty() => format!("{} - {}", track.title, track.uploader),
        Entry::Video(track) => format!("{} - {} ({})", track.title, track.uploader, track.duration_string),
        Entry::Playlist { title, count, .. } if count.is_empty() => title.clone(),
        Entry::Playlist { title, count, .. } => format!("{} ({})", title, count),
        Entry::Channel { title, .. } => title.clone(),
    }
}

/// Adds a page to a list. YouTube sometimes repeats videos on the next page.
fn append_new_entries(entries: &mut Vec<Entry>, page: Vec<Entry>) -> usize {
    fn key(entry: &Entry) -> &str {
        match entry {
            Entry::Video(track) => &track.url,
            Entry::Playlist { id, .. } | Entry::Channel { id, .. } => id,
        }
    }
    let before = entries.len();
    let mut seen: HashSet<String> = entries.iter().map(|e| key(e).to_string()).collect();
    entries.extend(page.into_iter().filter(|e| seen.insert(key(e).to_string())));
    entries.len() - before
}

impl MainUi {
    pub(super) fn first_account_control(&self) -> HWND {
        if self.shorts.open.get() {
            self.shorts.list
        } else if self.acc.signed_in() {
            self.acc.list
        } else {
            self.acc.sign_in_btn
        }
    }

    /// Ctrl+J: opens the tab with Shorts selected.
    pub(super) fn open_shorts_section(&self) {
        if !self.acc.section.0.is_null() {
            combobox_set_sel(self.acc.section, SHORTS_ROW);
            self.apply_account_section();
        }
        self.handle_command(CMD_YT_OPEN);
    }

    /// Sets the buttons and the list of the tab to match the account.
    pub(super) fn refresh_account_controls(&self) {
        let acc = &self.acc;
        if acc.list.0.is_null() {
            return;
        }
        let signed_in = acc.signed_in();
        set_text(acc.sign_in_btn, &t(if signed_in { "Sign Out" } else { "Sign in with Google" }));
        let can_go_back = signed_in && !acc.back.borrow().is_empty();
        let has_more = signed_in && acc.next_page.borrow().is_some();
        let has_videos = signed_in && acc.entries.borrow().iter().any(|e| matches!(e, Entry::Video(_)));
        for (ctrl, on) in [
            (acc.refresh_btn, signed_in),
            (acc.back_btn, can_go_back),
            (acc.play_all_btn, has_videos),
            (acc.more_btn, has_more),
            (acc.sync_check, signed_in),
            (acc.cookies_btn, !signed_in),
        ] {
            unsafe {
                // Keyboard input goes nowhere when the focused control is disabled.
                if !on && GetFocus() == ctrl {
                    let _ = SetFocus(acc.list);
                }
                let _ = EnableWindow(ctrl, on);
            }
        }
        let shorts_open = self.shorts.open.get();
        for (ctrl, visible) in [
            (acc.status, true),
            (acc.list, true),
            (acc.play_all_btn, true),
            (acc.back_btn, true),
            (acc.more_btn, true),
            (acc.refresh_btn, true),
            (acc.sync_check, true),
            (acc.sign_in_btn, true),
            (acc.cookies_btn, !signed_in),
        ] {
            unsafe {
                let _ = ShowWindow(ctrl, if visible && !shorts_open { SW_SHOW } else { SW_HIDE });
            }
        }
        self.shorts.show_controls(shorts_open);
        if !signed_in {
            let text = t(if acc.expired.get() {
                account::ERR_SIGNED_OUT
            } else {
                "Sign in to see your recommendations, subscriptions, playlists, and watch history. Shorts also work without signing in."
            });
            set_text(acc.status, &text);
            listbox_clear(acc.list);
            listbox_add(acc.list, &text);
        }
    }

    /// Called when the tab opens. The first time, this loads the home page.
    pub(super) fn open_account_tab(&self) {
        self.refresh_account_controls();
        if self.shorts.open.get() {
            self.open_shorts();
        } else if self.acc.signed_in() && !self.acc.loaded.get() && !self.acc.loading.get() {
            self.load_account_page(false, false);
        }
    }

    fn render_account_list(&self, selected: usize) {
        let acc = &self.acc;
        let rows: Vec<String> = acc.entries.borrow().iter().map(entry_row).collect();
        listbox_clear(acc.list);
        if rows.is_empty() {
            listbox_add(acc.list, &t("Nothing here yet."));
        }
        for row in &rows {
            listbox_add(acc.list, row);
        }
        listbox_set_sel(acc.list, selected.min(rows.len().saturating_sub(1)));
        set_text(acc.status, &self.account_summary());
        self.refresh_account_controls();
    }

    fn account_summary(&self) -> String {
        let count = self.acc.entries.borrow().len();
        tf("{}: {} items", &[&view_name(&self.acc.view.borrow()), &count])
    }

    /// Loads the first page, or with `append` the next one. `quiet` is for pages nobody asked for.
    fn load_account_page(&self, append: bool, quiet: bool) {
        let acc = &self.acc;
        if !acc.signed_in() {
            nvda::speak(&t(ERR_SIGN_IN_FIRST));
            return;
        }
        let token = if append { acc.next_page.borrow().clone() } else { None };
        if append && (token.is_none() || acc.loading.get()) {
            return;
        }
        let request_id = acc.request_id.get().wrapping_add(1);
        acc.request_id.set(request_id);
        acc.loading.set(true);
        acc.quiet.set(quiet);
        let view = acc.view.borrow().clone();
        let message = tf("Loading {}...", &[&view_name(&view)]);
        if !quiet {
            set_text(acc.status, &message);
            nvda::speak(&message);
        }
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let result = account::load_view(&view, token.as_deref());
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountPage { request_id, append, result });
        });
    }

    pub(super) fn on_account_page(&self, request_id: u64, append: bool, result: PageResult) {
        let acc = &self.acc;
        if request_id != acc.request_id.get() {
            return;
        }
        acc.loading.set(false);
        match result {
            Ok((page, next)) => {
                acc.loaded.set(true);
                let (shown, added) = {
                    let mut entries = acc.entries.borrow_mut();
                    if !append {
                        entries.clear();
                    }
                    (entries.len(), append_new_entries(&mut entries, page))
                };
                // A next page without anything new would only repeat itself.
                acc.next_page.replace(next.filter(|_| !append || added > 0));
                if append && shown > 0 {
                    // Rows are only added, so the screen reader stays where it is.
                    let rows: Vec<String> = acc.entries.borrow()[shown..].iter().map(entry_row).collect();
                    for row in &rows {
                        listbox_add(acc.list, row);
                    }
                    set_text(acc.status, &self.account_summary());
                    self.refresh_account_controls();
                } else {
                    self.render_account_list(0);
                }
                if !acc.quiet.get() && !self.shorts.open.get() {
                    nvda::speak(&if append {
                        tf("Loaded {} more", &[&added])
                    } else {
                        self.account_summary()
                    });
                }
            }
            // The user can still load this page with the button.
            Err(e) if acc.quiet.get() && e != account::ERR_SIGNED_OUT => {}
            Err(e) => self.on_account_error(&e),
        }
    }

    fn on_account_error(&self, error: &str) {
        if error == account::ERR_SIGNED_OUT {
            self.acc.expired.set(true);
            self.acc.entries.borrow_mut().clear();
            self.acc.kept.borrow_mut().clear();
            self.acc.back.borrow_mut().clear();
            self.refresh_account_controls();
        } else if !self.acc.status.0.is_null() {
            set_text(self.acc.status, &t(error));
        }
        self.set_status(&t(error));
        nvda::speak(&t(error));
        if let Ok(st) = self.state.lock() {
            sound_fx::play(&st.settings, "error");
        }
    }

    /// Waits a moment before loading, so the arrow keys can move through the sections freely.
    pub(super) fn debounce_account_section(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_ACCOUNT_ID);
            SetTimer(self.hwnd, TIMER_ACCOUNT_ID, 500, None);
        }
    }

    pub(super) fn apply_account_section(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_ACCOUNT_ID);
        }
        let Some(choice) = combobox_get_sel(self.acc.section).and_then(|i| choices().get(i).copied()) else {
            return;
        };
        if self.shorts.open.replace(choice.is_none()) != choice.is_none() {
            self.refresh_account_controls();
        }
        let Some(section) = choice else {
            self.open_shorts();
            return;
        };
        let view = View::Section(section);
        if !self.acc.signed_in() {
            self.acc.view.replace(view);
            return;
        }
        if *self.acc.view.borrow() == view && self.acc.loaded.get() {
            return;
        }
        self.keep_account_section();
        let kept = {
            let mut kept = self.acc.kept.borrow_mut();
            kept.retain(|(left, _)| left.elapsed() < KEEP_SECTION_FOR);
            kept.iter().position(|(_, page)| page.view == view).map(|idx| kept.remove(idx).1)
        };
        match kept {
            Some(page) => self.show_account_page(page),
            None => {
                self.acc.view.replace(view);
                self.start_new_account_view();
            }
        }
    }

    /// Remembers the open section, so coming back to it is instant.
    fn keep_account_section(&self) {
        let acc = &self.acc;
        let opened_from = {
            let mut back = acc.back.borrow_mut();
            let first = (!back.is_empty()).then(|| back.swap_remove(0));
            back.clear();
            first
        };
        let page = opened_from.unwrap_or_else(|| BackPage {
            view: acc.view.borrow().clone(),
            entries: acc.entries.take(),
            next_page: acc.next_page.take(),
            selected: listbox_get_sel(acc.list).unwrap_or(0),
        });
        // The watch history changes with every video.
        let changes_often = page.view == View::Section(Section::History);
        if !page.entries.is_empty() && !changes_often && matches!(page.view, View::Section(_)) {
            acc.kept.borrow_mut().push((Instant::now(), page));
        }
    }

    fn start_new_account_view(&self) {
        self.acc.entries.borrow_mut().clear();
        self.acc.next_page.replace(None);
        self.acc.loaded.set(false);
        if matches!(*self.acc.view.borrow(), View::Section(_)) {
            self.acc.back.borrow_mut().clear();
        }
        listbox_clear(self.acc.list);
        self.load_account_page(false, false);
        self.refresh_account_controls();
    }

    fn open_account_entry(&self, selected: usize) {
        let Some(entry) = self.acc.entries.borrow().get(selected).cloned() else {
            return;
        };
        let Some(view) = entry_view(&entry) else {
            if let Entry::Video(track) = entry {
                self.play_track(track, false);
            }
            return;
        };
        let page = BackPage {
            view: self.acc.view.replace(view),
            entries: self.acc.entries.take(),
            next_page: self.acc.next_page.take(),
            selected,
        };
        self.acc.back.borrow_mut().push(page);
        self.start_new_account_view();
    }

    pub(super) fn account_go_back(&self) {
        let page = self.acc.back.borrow_mut().pop();
        if let Some(page) = page {
            self.show_account_page(page);
        }
    }

    fn show_account_page(&self, page: BackPage) {
        // An answer for the page that is being left must not replace this list.
        self.acc.request_id.set(self.acc.request_id.get().wrapping_add(1));
        self.acc.loading.set(false);
        self.acc.loaded.set(true);
        self.acc.view.replace(page.view);
        self.acc.entries.replace(page.entries);
        self.acc.next_page.replace(page.next_page);
        self.render_account_list(page.selected);
        nvda::speak(&self.account_summary());
    }

    pub(super) fn account_track(&self, idx: usize) -> Option<TrackItem> {
        match self.acc.entries.borrow().get(idx) {
            Some(Entry::Video(track)) => Some(track.clone()),
            _ => None,
        }
    }

    fn play_all_account_tracks(&self) {
        let tracks = videos(&self.acc.entries.borrow());
        self.play_account_tracks(tracks);
    }

    fn play_account_tracks(&self, tracks: Vec<TrackItem>) {
        let mut tracks = tracks.into_iter();
        let Some(first) = tracks.next() else {
            nvda::speak(&t("No tracks to play"));
            return;
        };
        let queued = tracks.len();
        self.state.lock().unwrap().queue.extend(tracks);
        self.play_track(first, false);
        if queued > 0 {
            nvda::speak(&tf("Queued {} tracks", &[&queued]));
        }
    }

    /// Gets the next page before the user reaches the end, and the selected video before it is played.
    fn on_account_selection(&self) {
        let acc = &self.acc;
        let Some(selected) = listbox_get_sel(acc.list) else {
            return;
        };
        let near_end = selected + LOAD_AHEAD_ROWS >= acc.entries.borrow().len();
        if near_end && !acc.loading.get() && acc.next_page.borrow().is_some() {
            self.load_account_page(true, true);
        }
        unsafe {
            SetTimer(self.hwnd, TIMER_ACCOUNT_PRELOAD_ID, 600, None);
        }
    }

    /// Runs when the selection stays on a video for a moment.
    pub(super) fn preload_account_selection(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_ACCOUNT_PRELOAD_ID);
        }
        let Some(track) = listbox_get_sel(self.acc.list).and_then(|idx| self.account_track(idx)) else {
            return;
        };
        let (prefer_hi, language) = {
            let st = self.state.lock().unwrap();
            (st.settings.prefer_high_bitrate_audio, st.settings.preferred_audio_language.clone())
        };
        ytdlp::prebuffer_async_with_lang(track.url, None, prefer_hi, language);
    }

    /// The context menu of a playlist or channel. Videos have the same menu as in every other list.
    pub(super) fn show_account_entry_menu(&self, idx: usize, x: i32, y: i32) {
        const OPEN: usize = 1;
        const PLAY_ALL: usize = 2;
        const COPY_LINK: usize = 3;
        const IN_BROWSER: usize = 4;
        let Some(entry) = self.acc.entries.borrow().get(idx).cloned() else {
            return;
        };
        let Some(view) = entry_view(&entry) else {
            return;
        };
        let link = entry_link(&entry);
        let mut items = vec![(OPEN, "Open"), (PLAY_ALL, "Play All")];
        if link.is_some() {
            items.extend([(COPY_LINK, "Copy Link"), (IN_BROWSER, "Open in Browser")]);
        }
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            for (id, label) in items {
                let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(wide(&t(label)).as_ptr()));
            }
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN, x, y, 0, self.hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        };
        match (chosen, link) {
            (OPEN, _) => self.open_account_entry(idx),
            (PLAY_ALL, _) => {
                nvda::speak(&tf("Loading {}...", &[&view_name(&view)]));
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let result = account::load_view(&view, None).map(|(entries, _)| videos(&entries));
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountPlayAll(result));
                });
            }
            (COPY_LINK, Some(link)) => {
                if copy_text_to_clipboard(&link) {
                    nvda::speak(&t("Link copied to clipboard"));
                }
            }
            (IN_BROWSER, Some(link)) => open_url_in_browser(&link),
            _ => {}
        }
    }

    pub(super) fn on_account_play_all(&self, result: Result<Vec<TrackItem>, String>) {
        match result {
            Ok(tracks) => self.play_account_tracks(tracks),
            Err(e) => self.on_account_error(&e),
        }
    }

    pub(super) fn handle_account_control(&self, id: isize, code: u32) {
        match id {
            IDC_ACC_SECTION if code == 1 => self.debounce_account_section(),
            IDC_ACC_LIST if code == LBN_DBLCLK => {
                if let Some(idx) = listbox_get_sel(self.acc.list) {
                    self.open_account_entry(idx);
                }
            }
            IDC_ACC_LIST if code == LBN_SELCHANGE => self.on_account_selection(),
            IDC_ACC_REFRESH => self.load_account_page(false, false),
            IDC_ACC_BACK => self.account_go_back(),
            IDC_ACC_MORE => self.load_account_page(true, false),
            IDC_ACC_PLAY_ALL => self.play_all_account_tracks(),
            IDC_ACC_SYNC => {
                let on = checkbox_get(self.acc.sync_check);
                let mut st = self.state.lock().unwrap();
                st.settings.sync_watch_history = on;
                save_settings_debounced(&st.settings);
            }
            IDC_ACC_SIGN_IN if self.acc.signed_in() => self.sign_out_of_youtube(),
            IDC_ACC_SIGN_IN => self.start_google_sign_in(),
            IDC_ACC_COOKIES => {
                let filter = "Cookies Files (*.txt)\0*.txt\0All Files (*.*)\0*.*\0";
                if let Some(path) = open_file_dialog(self.hwnd, &t("Select cookies.txt File"), filter) {
                    self.start_sign_in(move || account::sign_in_with_file(&path));
                }
            }
            _ => {}
        }
    }

    fn start_sign_in(&self, sign_in: impl FnOnce() -> Result<String, String> + Send + 'static) {
        if self.acc.signing_in.replace(true) {
            nvda::speak(&t("The sign-in window is already open."));
            return;
        }
        tv_account::cancel_sign_in();
        set_text(self.acc.status, &t("Signing in..."));
        nvda::speak(&t("Signing in..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let result = sign_in();
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountSignIn(result));
        });
    }

    /// Signs in through the normal browser. Pressing the button again starts over, because nothing
    /// tells Tunevia when the page was closed.
    fn start_google_sign_in(&self) {
        if self.acc.signing_in.get() {
            nvda::speak(&t("The sign-in window is already open."));
            return;
        }
        set_text(self.acc.status, &t("Signing in..."));
        nvda::speak(&t("Signing in..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let result = account::sign_in_with_google(|step| match step {
                SignInStep::Approve { code, page } => {
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountSignInStep(Some(code.to_string())));
                    // The browser takes the focus, which would cut off what NVDA is saying.
                    std::thread::sleep(Duration::from_secs(4));
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountOpenBrowser(page.to_string()));
                }
                SignInStep::Window => Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountSignInStep(None)),
            });
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountSignIn(result));
        });
    }

    pub(super) fn on_account_sign_in_step(&self, code: Option<&str>) {
        let message = match code {
            Some(code) => tf(
                "Your browser opens. Choose your Google account there and allow access. Google may call it YouTube on TV. If it asks for a code, enter {}.",
                &[&code],
            ),
            None => t(SIGN_IN_WINDOW),
        };
        set_text(self.acc.status, &message);
        nvda::speak(&message);
    }

    pub(super) fn on_account_sign_in(&self, result: Result<String, String>) {
        if matches!(&result, Err(e) if e == tv_account::ERR_REPLACED) {
            return;
        }
        self.acc.signing_in.set(false);
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        match result {
            Ok(name) => {
                self.acc.expired.set(false);
                self.acc.kept.borrow_mut().clear();
                let message = tf("Signed in as {}", &[&name]);
                self.set_status(&message);
                nvda::speak(&message);
                self.acc.view.replace(View::Section(Section::Home));
                if self.shorts.open.get() {
                    // Home loads when the user goes there.
                    self.acc.loaded.set(false);
                    self.refresh_account_controls();
                    return;
                }
                combobox_set_sel(self.acc.section, 0);
                self.start_new_account_view();
                if self.active_tab_key() == Some("account") {
                    unsafe {
                        let _ = SetFocus(self.acc.list);
                    }
                }
            }
            Err(e) => self.on_account_error(&e),
        }
    }

    fn sign_out_of_youtube(&self) {
        let question = tf("Sign out of {}? Nothing changes on YouTube itself.", &[&account::account_name()]);
        if !ask_yes_no(self.hwnd, &t("Sign Out"), &question) {
            return;
        }
        account::sign_out();
        let acc = &self.acc;
        acc.request_id.set(acc.request_id.get().wrapping_add(1));
        acc.loading.set(false);
        acc.loaded.set(false);
        acc.entries.borrow_mut().clear();
        acc.back.borrow_mut().clear();
        acc.kept.borrow_mut().clear();
        acc.next_page.replace(None);
        acc.view.replace(View::Section(Section::Home));
        combobox_set_sel(acc.section, 0);
        self.refresh_account_controls();
        self.set_status(&t("Signed out"));
        nvda::speak(&t("Signed out"));
    }

    /// Runs an action in the background and reports the result with `UiEvent::AccountActionDone`.
    pub(super) fn run_account_action(&self, track: TrackItem, action: AccountAction) {
        if !self.acc.signed_in() {
            nvda::speak(&t(ERR_SIGN_IN_FIRST));
            return;
        }
        let Some(video_id) = get_youtube_video_id(&track.url) else {
            nvda::speak(&t("This only works for YouTube videos."));
            return;
        };
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let result = match &action {
                AccountAction::Rate(rating) => account::rate(&video_id, *rating),
                AccountAction::SaveTo { id, .. } => account::edit_playlist(id, &video_id, true),
                // Liked Videos changes only through the rating itself.
                AccountAction::RemoveFrom { id } if id == "LL" => account::rate(&video_id, Rating::None),
                AccountAction::RemoveFrom { id } => account::edit_playlist(id, &video_id, false),
                AccountAction::Subscribe(on) => account::set_subscribed(&track, &video_id, *on),
            };
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountActionDone { track, action, result });
        });
    }

    pub(super) fn on_account_action(&self, track: TrackItem, action: AccountAction, result: Result<(), String>) {
        if let Err(e) = result {
            self.on_account_error(&e);
            return;
        }
        // The change can belong to any of the other sections.
        self.acc.kept.borrow_mut().clear();
        let message = match &action {
            AccountAction::Rate(Rating::Like) => tf("Liked {}", &[&track.title]),
            AccountAction::Rate(Rating::Dislike) => tf("Disliked {}", &[&track.title]),
            AccountAction::Rate(Rating::None) => tf("Rating removed from {}", &[&track.title]),
            AccountAction::SaveTo { title, .. } => tf("Added {} to {}", &[&track.title, title]),
            AccountAction::RemoveFrom { .. } => tf("Removed {}", &[&track.title]),
            AccountAction::Subscribe(true) => tf("Subscribed to {}", &[&track.uploader]),
            AccountAction::Subscribe(false) => tf("Unsubscribed from {}", &[&track.uploader]),
        };
        if let AccountAction::RemoveFrom { id } = &action {
            let still_shown = playlist_id(&self.acc.view.borrow()) == Some(id.as_str());
            if still_shown {
                let selected = listbox_get_sel(self.acc.list).unwrap_or(0);
                self.acc
                    .entries
                    .borrow_mut()
                    .retain(|entry| !matches!(entry, Entry::Video(item) if item.url == track.url));
                self.render_account_list(selected);
            }
        }
        self.set_status(&message);
        nvda::speak(&message);
    }

    pub(super) fn save_to_watch_later(&self, track: TrackItem) {
        self.run_account_action(track, AccountAction::SaveTo { id: "WL".to_string(), title: t("Watch Later") });
    }

    /// Loads the playlists a video can be saved to. `on_account_save_targets` then asks which one.
    pub(super) fn pick_youtube_playlist(&self, track: TrackItem) {
        if !self.acc.signed_in() {
            nvda::speak(&t(ERR_SIGN_IN_FIRST));
            return;
        }
        let Some(video_id) = get_youtube_video_id(&track.url) else {
            nvda::speak(&t("This only works for YouTube videos."));
            return;
        };
        nvda::speak(&t("Loading your YouTube playlists..."));
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let result = account::playlists_to_save_to(&video_id);
            Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::AccountSaveTargets { track, result });
        });
    }

    pub(super) fn on_account_save_targets(&self, track: TrackItem, result: Result<Vec<(String, String)>, String>) {
        let targets = match result {
            Ok(targets) => targets,
            Err(e) => {
                self.on_account_error(&e);
                return;
            }
        };
        if targets.is_empty() {
            nvda::speak(&t("You have no YouTube playlists yet."));
            return;
        }
        let titles: Vec<String> = targets.iter().map(|(_, title)| title.clone()).collect();
        if let Some(idx) =
            show_list_picker(self.hwnd, self.font, &t("Save to YouTube Playlist"), &t("Select a playlist:"), &titles)
        {
            let (id, title) = targets[idx].clone();
            self.run_account_action(track, AccountAction::SaveTo { id, title });
        }
    }

    /// Runs an account command from the menu bar, a shortcut, or the Command Palette.
    pub(super) fn run_account_command(&self, cmd: usize) {
        let current = self.state.lock().unwrap().current_track.clone();
        let Some(track) = current else {
            nvda::speak(&t("No track currently playing"));
            return;
        };
        match cmd {
            CMD_YT_LIKE => self.run_account_action(track, AccountAction::Rate(Rating::Like)),
            CMD_YT_DISLIKE => self.run_account_action(track, AccountAction::Rate(Rating::Dislike)),
            CMD_YT_WATCH_LATER => self.save_to_watch_later(track),
            CMD_YT_SAVE_TO => self.pick_youtube_playlist(track),
            CMD_YT_SUBSCRIBE => self.run_account_action(track, AccountAction::Subscribe(true)),
            _ => {}
        }
    }

    /// Adds the account actions to a track's context menu as a submenu.
    pub(super) fn append_account_menu(&self, menu: HMENU, src: HWND) {
        if !self.acc.signed_in() {
            return;
        }
        let Ok(sub) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        let can_remove = src == self.acc.list && playlist_id(&self.acc.view.borrow()).is_some();
        let mut items = vec![
            (MENU_YT_LIKE, "Like"),
            (MENU_YT_DISLIKE, "Dislike"),
            (MENU_YT_UNRATE, "Remove Like or Dislike"),
            (MENU_YT_WATCH_LATER, "Save to Watch Later"),
            (MENU_YT_SAVE_TO, "Save to YouTube Playlist..."),
            (MENU_YT_SUBSCRIBE, "Subscribe to Channel"),
            (MENU_YT_UNSUBSCRIBE, "Unsubscribe from Channel"),
        ];
        if can_remove {
            items.push((MENU_YT_REMOVE, "Remove from This List"));
        }
        unsafe {
            for (id, label) in items {
                let _ = AppendMenuW(sub, MF_STRING, id, PCWSTR(wide(&t(label)).as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wide(&t("My YouTube")).as_ptr()));
        }
    }

    pub(super) fn run_account_menu_item(&self, chosen: usize, track: TrackItem) {
        match chosen {
            MENU_YT_LIKE => self.run_account_action(track, AccountAction::Rate(Rating::Like)),
            MENU_YT_DISLIKE => self.run_account_action(track, AccountAction::Rate(Rating::Dislike)),
            MENU_YT_UNRATE => self.run_account_action(track, AccountAction::Rate(Rating::None)),
            MENU_YT_WATCH_LATER => self.save_to_watch_later(track),
            MENU_YT_SAVE_TO => self.pick_youtube_playlist(track),
            MENU_YT_SUBSCRIBE => self.run_account_action(track, AccountAction::Subscribe(true)),
            MENU_YT_UNSUBSCRIBE => self.run_account_action(track, AccountAction::Subscribe(false)),
            MENU_YT_REMOVE => self.remove_from_account_list(track),
            _ => {}
        }
    }

    fn remove_from_account_list(&self, track: TrackItem) {
        let id = playlist_id(&self.acc.view.borrow()).map(str::to_string);
        if let Some(id) = id {
            self.run_account_action(track, AccountAction::RemoveFrom { id });
        }
    }

    /// Delete key in the list.
    pub(super) fn remove_selected_account_track(&self) {
        if let Some(track) = listbox_get_sel(self.acc.list).and_then(|idx| self.account_track(idx)) {
            self.remove_from_account_list(track);
        }
    }

    /// Adds a track that just started to the account's watch history, if the user wants that.
    pub(super) fn sync_watch_history(&self, track: &TrackItem) {
        let wanted = self.state.lock().unwrap().settings.sync_watch_history;
        if !wanted || self.acc.list.0.is_null() || !self.acc.signed_in() {
            return;
        }
        let Some(video_id) = get_youtube_video_id(&track.url) else {
            return;
        };
        if self.acc.last_synced.replace(video_id.clone()) == video_id {
            return;
        }
        std::thread::spawn(move || {
            let _ = account::add_to_watch_history(&video_id);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str) -> Entry {
        let url = format!("https://www.youtube.com/watch?v={id}");
        Entry::Video(serde_json::from_value(serde_json::json!({ "url": url, "title": id })).unwrap())
    }

    #[test]
    fn shorts_come_right_after_home() {
        let choices = choices();
        assert_eq!(choices[0], Some(Section::Home));
        assert_eq!(choices.iter().position(Option::is_none), Some(SHORTS_ROW));
        assert_eq!(choices.len(), Section::ALL.len() + 1);
    }

    #[test]
    fn next_page_skips_videos_that_are_already_listed() {
        let mut entries = vec![video("aaaaaaaaaaa"), video("bbbbbbbbbbb")];
        let added = append_new_entries(&mut entries, vec![video("bbbbbbbbbbb"), video("ccccccccccc")]);
        assert_eq!(added, 1);
        assert_eq!(entries.len(), 3);
    }

    #[test]
    fn playlists_and_channels_open_and_have_links() {
        let playlist = Entry::Playlist { id: "PL1".into(), title: "Mix".into(), count: String::new() };
        assert_eq!(entry_view(&playlist), Some(View::Playlist { id: "PL1".into(), title: "Mix".into() }));
        assert_eq!(entry_link(&playlist).as_deref(), Some("https://www.youtube.com/playlist?list=PL1"));
        let channel = |id: &str| Entry::Channel { id: id.into(), title: "Name".into() };
        assert_eq!(entry_link(&channel("UC123")).as_deref(), Some("https://www.youtube.com/channel/UC123"));
        assert_eq!(entry_link(&channel("page:abc")), None);
        assert_eq!(entry_view(&video("aaaaaaaaaaa")), None);
        assert_eq!(videos(&[playlist, video("aaaaaaaaaaa")]).len(), 1);
    }

    #[test]
    fn only_playlists_allow_removing_videos() {
        assert_eq!(playlist_id(&View::Section(Section::WatchLater)), Some("WL"));
        assert_eq!(playlist_id(&View::Section(Section::Liked)), Some("LL"));
        assert_eq!(playlist_id(&View::Section(Section::History)), None);
        assert_eq!(playlist_id(&View::Playlist { id: "PL1".into(), title: "Mix".into() }), Some("PL1"));
    }
}
