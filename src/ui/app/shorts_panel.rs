//! Shorts on the My YouTube tab: a panel that scrolls through an endless feed.

use super::*;
use crate::network::account::Rating;
use crate::network::shorts::{AudioChoice, Loader, Short, AHEAD};
use crate::ui::state::AccountAction;

/// Shorts whose selection changes faster than this are only passed by.
const SCROLL_PAUSE: Duration = Duration::from_millis(250);
/// Playing this long counts as watched.
const WATCHED_AFTER_MS: i64 = 3_000;
/// A Short that stops this long before its end was interrupted.
const CUT_OFF_MS: i64 = 2_000;

pub(super) struct ShortsPanel {
    pub(super) list: HWND,
    auto_check: HWND,
    /// Everything that is only visible while Shorts are selected on the tab.
    controls: Vec<HWND>,
    /// Shorts are selected on the tab, instead of a section of the account.
    pub(super) open: Cell<bool>,

    items: RefCell<Vec<Short>>,
    loader: RefCell<Option<Loader>>,
    /// Answers with another number belong to an older list.
    generation: Cell<u64>,
    current: Cell<Option<usize>>,
    /// The user wants the next Short, which is not ready yet.
    waiting: Cell<bool>,
    /// The current Short was heard, so its end is not the end of the one before it.
    heard: Cell<bool>,
    last_pos_ms: Cell<i64>,
    last_scroll: Cell<Option<Instant>>,
}

impl ShortsPanel {
    /// An empty panel, used when the My YouTube tab is turned off.
    pub(super) fn hidden() -> Self {
        let none = HWND::default();
        Self {
            list: none,
            auto_check: none,
            controls: Vec::new(),
            open: Cell::new(false),
            items: RefCell::new(Vec::new()),
            loader: RefCell::new(None),
            generation: Cell::new(0),
            current: Cell::new(None),
            waiting: Cell::new(false),
            heard: Cell::new(false),
            last_pos_ms: Cell::new(0),
            last_scroll: Cell::new(None),
        }
    }

    /// The panel is created hidden, because the tab opens with a section of the account.
    pub(super) fn build(p: HWND, font: HFONT, auto_scroll: bool) -> Self {
        let button = |text: &str, x: i32, w: i32, id: isize| {
            create_control("BUTTON", &t(text), WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), x, 456, w, 30, p, id, font)
        };
        let hint = create_control("STATIC", &t("Up and Down scroll, Space pauses, Left and Right rewind and fast forward."), WS_CHILD, WINDOW_EX_STYLE(0), 8, 38, 822, 22, p, 0, font);
        let label = create_control("STATIC", &t("Scrolling panel:"), WS_CHILD, WINDOW_EX_STYLE(0), 8, 62, 300, 20, p, 0, font);
        let list = create_control("LISTBOX", "", WS_CHILD | WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), WINDOW_EX_STYLE(0), 8, 84, 822, 364, p, IDC_SH_LIST, font);
        subclass_track_listbox(list);
        unsafe {
            let _ = SetWindowSubclass(list, Some(panel_keys_proc), 2, 0);
        }
        let auto_check = create_control("BUTTON", &t("Continuous scrolling"), WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), 8, 459, 230, 24, p, IDC_SH_AUTO, font);
        checkbox_set(auto_check, auto_scroll);
        let like_btn = button("Like (Ctrl+L)", 246, 130, IDC_SH_LIKE);
        let comments_btn = button("Comments", 384, 120, IDC_SH_COMMENTS);
        let refresh_btn = button("New Shorts", 512, 130, IDC_SH_REFRESH);
        let controls = vec![hint, label, list, auto_check, like_btn, comments_btn, refresh_btn];
        Self { list, auto_check, controls, ..Self::hidden() }
    }

    pub(super) fn show_controls(&self, visible: bool) {
        for &ctrl in &self.controls {
            unsafe {
                let _ = ShowWindow(ctrl, if visible { SW_SHOW } else { SW_HIDE });
            }
        }
    }
}

/// The keys of the scrolling panel that a list box does not have itself.
unsafe extern "system" fn panel_keys_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    _ref_data: usize,
) -> LRESULT {
    // Typing letters would jump to another Short.
    if msg == WM_CHAR {
        return LRESULT(0);
    }
    if msg == WM_KEYDOWN && GetKeyState(VK_CONTROL.0 as i32) >= 0 {
        if let Some(ui) = current_ui() {
            if ui.handle_shorts_key(VIRTUAL_KEY(wparam.0 as u16)) {
                return LRESULT(0);
            }
        }
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

fn short_row(short: &Short) -> String {
    format!("{} - {}", short.track.title, short.track.uploader)
}

/// YouTube only gives the length in whole seconds, which can be more than the sound has.
pub(super) fn was_cut_off(position_ms: i64, short: Option<&TrackItem>) -> bool {
    short.is_some_and(|short| short.duration as i64 * 1000 - position_ms > CUT_OFF_MS)
}

/// Earlier and later Shorts that the user can reach with one key.
fn neighbours(idx: usize, len: usize) -> Vec<usize> {
    [idx + 1, idx.wrapping_sub(1)].into_iter().filter(|i| *i < len).collect()
}

impl MainUi {
    /// The first time, this starts loading Shorts.
    pub(super) fn open_shorts(&self) {
        if self.shorts.loader.borrow().is_none() {
            self.load_new_shorts();
        }
    }

    fn shorts_audio_choice(&self) -> AudioChoice {
        let st = self.state.lock().unwrap();
        AudioChoice {
            high_bitrate: st.settings.prefer_high_bitrate_audio,
            language: st.settings.preferred_audio_language.clone(),
        }
    }

    fn load_new_shorts(&self) {
        let audio = self.shorts_audio_choice();
        let generation = {
            let mut loader = self.shorts.loader.borrow_mut();
            let loader = loader.get_or_insert_with(|| {
                let tx = self.tx.clone();
                let hwnd_raw = self.hwnd.0 as isize;
                Loader::start(move |generation, result| {
                    Self::post_event_from_bg(hwnd_raw, &tx, UiEvent::ShortReady { generation, result });
                })
            });
            loader.restart(audio)
        };
        self.shorts.generation.set(generation);
        self.shorts.items.borrow_mut().clear();
        self.shorts.current.set(None);
        self.shorts.waiting.set(false);
        listbox_clear(self.shorts.list);
        let message = t("Loading Shorts...");
        listbox_add(self.shorts.list, &message);
        listbox_set_sel(self.shorts.list, 0);
        self.set_status(&message);
    }

    pub(super) fn on_short_ready(&self, generation: u64, result: Result<Short, String>) {
        let tab = &self.shorts;
        if generation != tab.generation.get() {
            return;
        }
        let short = match result {
            Ok(short) => short,
            Err(e) => {
                // With Shorts left to scroll through, this only matters at the end of the list.
                if tab.waiting.replace(false) || tab.items.borrow().is_empty() {
                    let message = t(&e);
                    if tab.items.borrow().is_empty() {
                        listbox_clear(tab.list);
                        listbox_add(tab.list, &message);
                        listbox_set_sel(tab.list, 0);
                    }
                    self.set_status(&message);
                    nvda::speak(&message);
                }
                return;
            }
        };
        let row = short_row(&short);
        let idx = {
            let mut items = tab.items.borrow_mut();
            items.push(short);
            items.len() - 1
        };
        if idx == 0 {
            listbox_clear(tab.list);
        }
        listbox_add(tab.list, &row);
        if idx == 0 || tab.waiting.get() {
            listbox_set_sel(tab.list, idx);
        }
        if tab.waiting.get() {
            self.start_short(idx);
        } else if idx == 0 {
            self.set_status(&t("Shorts are ready."));
            if unsafe { GetFocus() } == tab.list {
                self.start_short_if_quiet();
            }
        }
    }

    /// Starts the selected Short when the panel gets the focus, unless something else is playing.
    fn start_short_if_quiet(&self) {
        if self.shorts.current.get().is_some() && self.state.lock().unwrap().is_short {
            return;
        }
        let busy = {
            let st = self.state.lock().unwrap();
            let loading = st.current_track.is_some() && st.current_stream_url.is_none() && !st.is_track_ended;
            loading || st.vlc.as_ref().is_some_and(|vlc| vlc.is_playing())
        };
        if !busy {
            self.start_selected_short();
        }
    }

    /// Also runs when the user stopped scrolling.
    pub(super) fn start_selected_short(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_SHORTS_START_ID);
        }
        if let Some(idx) = listbox_get_sel(self.shorts.list) {
            self.start_short(idx);
        }
    }

    fn start_short(&self, idx: usize) {
        let tab = &self.shorts;
        let (short, nearby) = {
            let items = tab.items.borrow();
            let Some(short) = items.get(idx).cloned() else {
                return;
            };
            let nearby = neighbours(idx, items.len()).into_iter().map(|i| items[i].stream.stream_url.clone()).collect();
            (short, nearby)
        };
        tab.current.set(Some(idx));
        tab.waiting.set(false);
        tab.heard.set(false);
        tab.last_pos_ms.set(0);
        if let Some(loader) = tab.loader.borrow().as_ref() {
            loader.set_audio(self.shorts_audio_choice());
            loader.prepare(idx + 1 + AHEAD, nearby);
        }

        let video_mode = self.video_hwnd.get().is_some();
        let request_id = self.next_stream_request();
        self.url_refresh_in_flight.set(false);
        {
            let mut st = self.state.lock().unwrap();
            let was_short = st.is_short;
            if let Some(last) = st.current_track.as_ref().filter(|_| !was_short) {
                remember_previous_track(&mut self.previous_tracks.borrow_mut(), last);
            }
            st.radio_mode = false;
            st.begin_track(&short.track, video_mode, Some(0));
            st.is_short = true;
        }
        unsafe {
            SetTimer(self.hwnd, TIMER_SHORTS_ID, 50, None);
        }
        let Short { track, stream } = short;
        if video_mode || !stream_proxy::is_proxy_url_registered(&stream.stream_url) {
            self.resolve_track(request_id, track, video_mode);
            return;
        }
        Self::post_event_from_bg(
            self.hwnd.0 as isize,
            &self.tx,
            UiEvent::StreamResolved {
                request_id,
                track,
                stream_url: stream.stream_url,
                video_audio_url: None,
                chapters: Vec::new(),
                audio_tracks: stream.audio_tracks,
                active_audio_track_id: stream.active_audio_track_id,
                user_agent: stream.user_agent,
                video_mode: false,
            },
        );
    }

    /// Moves to the next or previous Short.
    pub(super) fn scroll_shorts(&self, forward: bool) {
        let tab = &self.shorts;
        let len = tab.items.borrow().len();
        let current = tab.current.get().or_else(|| listbox_get_sel(tab.list)).unwrap_or(0);
        if !forward && current == 0 {
            nvda::speak(&t("This is the first Short."));
            return;
        }
        let target = if forward { current + 1 } else { current - 1 };
        if target < len {
            listbox_set_sel(tab.list, target);
            self.start_short(target);
        } else {
            self.wait_for_next_short();
        }
    }

    /// Starts the next Short as soon as there is one.
    fn wait_for_next_short(&self) {
        let tab = &self.shorts;
        if !tab.waiting.replace(true) {
            let message = t("Loading the next Short...");
            self.set_status(&message);
            nvda::speak(&message);
        }
        if let Some(loader) = tab.loader.borrow().as_ref() {
            loader.prepare(tab.items.borrow().len() + AHEAD, Vec::new());
        }
    }

    /// Runs often while a Short plays, because its end must not be followed by silence.
    pub(super) fn on_shorts_tick(&self) {
        let tab = &self.shorts;
        let mut watched = None;
        let ended = {
            let st = self.state.lock().unwrap();
            if !st.is_short {
                drop(st);
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_SHORTS_ID);
                }
                return;
            }
            let Some(vlc) = &st.vlc else {
                return;
            };
            match vlc.state() {
                PlayerState::Playing => {
                    tab.heard.set(true);
                    let pos = vlc.get_time_ms();
                    if tab.last_pos_ms.get() < WATCHED_AFTER_MS && pos >= WATCHED_AFTER_MS {
                        watched = st.current_track.clone();
                    }
                    tab.last_pos_ms.set(pos);
                    false
                }
                PlayerState::Ended => {
                    // The sleep timer and connection problems are handled by the normal timer.
                    tab.heard.get()
                        && !st.sleep_end_of_track
                        && !st.is_track_ended
                        && !was_cut_off(tab.last_pos_ms.get(), st.current_track.as_ref())
                }
                _ => false,
            }
        };
        if let Some(track) = watched {
            self.sync_watch_history(&track);
        }
        if ended {
            self.on_short_ended();
        }
    }

    /// Plays the Short again, or the next one when continuous scrolling is on.
    pub(super) fn on_short_ended(&self) {
        self.shorts.heard.set(false);
        let auto_scroll = self.state.lock().unwrap().settings.shorts_auto_scroll;
        if auto_scroll {
            self.scroll_shorts(true);
        } else if let Some(idx) = self.shorts.current.get() {
            self.start_short(idx);
        }
    }

    fn handle_shorts_key(&self, key: VIRTUAL_KEY) -> bool {
        let tab = &self.shorts;
        match key {
            VK_SPACE => self.toggle_short(),
            VK_LEFT => self.handle_command(CMD_REWIND),
            VK_RIGHT => self.handle_command(CMD_FFWD),
            // The list box stops at its last row, but the feed goes on.
            VK_DOWN if listbox_get_sel(tab.list).is_some_and(|idx| idx + 1 >= tab.items.borrow().len()) => {
                self.wait_for_next_short();
            }
            _ => return false,
        }
        true
    }

    /// Space and Enter: pauses or continues the selected Short, or starts it when it is not playing.
    fn toggle_short(&self) {
        let selected = listbox_get_sel(self.shorts.list);
        let playing = self.state.lock().unwrap().is_short && self.shorts.current.get() == selected;
        if playing {
            self.handle_command(CMD_PLAY_PAUSE);
        } else {
            self.start_selected_short();
        }
    }

    fn on_short_selected(&self) {
        // Only the Short where the user stops has to start when a key is held down.
        let now = Instant::now();
        let passing = self.shorts.last_scroll.replace(Some(now)).is_some_and(|at| now.duration_since(at) < SCROLL_PAUSE);
        if passing {
            unsafe {
                SetTimer(self.hwnd, TIMER_SHORTS_START_ID, SCROLL_PAUSE.as_millis() as u32, None);
            }
        } else {
            self.start_selected_short();
        }
    }

    pub(super) fn short_track(&self, idx: usize) -> Option<TrackItem> {
        self.shorts.items.borrow().get(idx).map(|short| short.track.clone())
    }

    pub(super) fn handle_shorts_control(&self, id: isize, code: u32) {
        match id {
            IDC_SH_LIST if code == LBN_SELCHANGE => self.on_short_selected(),
            IDC_SH_LIST if code == LBN_DBLCLK => self.toggle_short(),
            IDC_SH_LIST if code == LBN_SETFOCUS => self.start_short_if_quiet(),
            IDC_SH_AUTO => {
                let on = checkbox_get(self.shorts.auto_check);
                let mut st = self.state.lock().unwrap();
                st.settings.shorts_auto_scroll = on;
                save_settings_debounced(&st.settings);
            }
            IDC_SH_LIKE | IDC_SH_COMMENTS => {
                let Some(track) = listbox_get_sel(self.shorts.list).and_then(|idx| self.short_track(idx)) else {
                    nvda::speak(&t("No track currently playing"));
                    return;
                };
                if id == IDC_SH_LIKE {
                    self.run_account_action(track, AccountAction::Rate(Rating::Like));
                } else {
                    self.load_comments(track.url);
                }
            }
            IDC_SH_REFRESH => {
                self.load_new_shorts();
                // The first new Short replaces the one that is playing.
                self.shorts.waiting.set(true);
                nvda::speak(&t("Loading Shorts..."));
                unsafe {
                    let _ = SetFocus(self.shorts.list);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_shorts_that_stop_early() {
        let short = TrackItem { duration: 15, ..TrackItem::default() };
        assert!(!was_cut_off(14_200, Some(&short)));
        assert!(was_cut_off(9_000, Some(&short)));
        assert!(!was_cut_off(0, Some(&TrackItem { duration: 1, ..TrackItem::default() })));
    }

    #[test]
    fn keeps_the_shorts_next_to_the_current_one_ready() {
        assert_eq!(neighbours(0, 3), [1]);
        assert_eq!(neighbours(1, 3), [2, 0]);
        assert_eq!(neighbours(2, 3), [1]);
        assert!(neighbours(0, 1).is_empty());
    }
}
