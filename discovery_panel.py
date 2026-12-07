# discovery_panel.py

import wx
import threading
import os

# my local stuff
import nvda
import utils
import constants
import settings_manager
import feature_manager
from translation_manager import _

class DiscoveryPanel(wx.Panel):
    """
    A wx.Panel that displays trending music and new releases from YouTube.
    """
    def __init__(self, parent, main_frame):
        super().__init__(parent)
        self.main_frame = main_frame
        self.is_loading = False
        self.has_loaded = False
        self._charts_state = "idle"
        self._new_releases_state = "idle"
        self._pending_prefetch_url = None
        self._prefetch_timer = wx.Timer(self)
        self.Bind(wx.EVT_TIMER, self._on_prefetch_timer, self._prefetch_timer)
        self.Bind(wx.EVT_WINDOW_DESTROY, self._on_destroy)

        self.InitUI()

    def _on_destroy(self, event):
        if event.GetEventObject() is self and hasattr(self, '_prefetch_timer') and self._prefetch_timer.IsRunning():
            self._prefetch_timer.Stop()
        event.Skip()

    def _on_prefetch_timer(self, event):
        if not self or not self._pending_prefetch_url:
            return
        url = self._pending_prefetch_url
        self._pending_prefetch_url = None
        if hasattr(self.main_frame, 'audio_player_panel'):
            self.main_frame.audio_player_panel.prefetch_stream_url(url)

    def InitUI(self):
        vbox = wx.BoxSizer(wx.VERTICAL)

        top_row = wx.BoxSizer(wx.HORIZONTAL)
        self.status_label = wx.StaticText(self, label="...")
        top_row.Add(self.status_label, 1, wx.ALIGN_CENTER_VERTICAL | wx.RIGHT, 10)
        self.refresh_button = wx.Button(self, label=_("Refresh"))
        self.refresh_button.SetName(_("Refresh"))
        top_row.Add(self.refresh_button, 0, wx.ALIGN_CENTER_VERTICAL)
        vbox.Add(top_row, 0, wx.ALL | wx.EXPAND, 10)

        # Holds the two lists
        list_area_sizer = wx.BoxSizer(wx.HORIZONTAL)
        
        # --- Trending List ---
        self.charts_box = wx.StaticBox(self, label="")
        charts_sizer = wx.StaticBoxSizer(self.charts_box, wx.VERTICAL)
        self.charts_list = wx.ListBox(self, style=wx.LB_SINGLE | wx.LB_HSCROLL | wx.WANTS_CHARS)
        charts_sizer.Add(self.charts_list, 1, wx.EXPAND | wx.ALL, 5)
        list_area_sizer.Add(charts_sizer, 1, wx.EXPAND | wx.RIGHT, 5)

        # --- New Releases List ---
        self.new_stuff_box = wx.StaticBox(self, label="")
        new_stuff_sizer = wx.StaticBoxSizer(self.new_stuff_box, wx.VERTICAL)
        self.new_releases_list = wx.ListBox(self, style=wx.LB_SINGLE | wx.LB_HSCROLL | wx.WANTS_CHARS)
        new_stuff_sizer.Add(self.new_releases_list, 1, wx.EXPAND | wx.ALL, 5)
        list_area_sizer.Add(new_stuff_sizer, 1, wx.EXPAND | wx.LEFT, 5)

        vbox.Add(list_area_sizer, 1, wx.EXPAND | wx.LEFT | wx.RIGHT | wx.BOTTOM, 10)

        self.SetSizer(vbox)
        
        # Event Bindings
        self.refresh_button.Bind(wx.EVT_BUTTON, self.on_refresh)
        self.charts_list.Bind(wx.EVT_LISTBOX, self.on_selection_change)
        self.new_releases_list.Bind(wx.EVT_LISTBOX, self.on_selection_change)
        self.charts_list.Bind(wx.EVT_LISTBOX_DCLICK, self.on_double_click)
        self.new_releases_list.Bind(wx.EVT_LISTBOX_DCLICK, self.on_double_click)
        self.charts_list.Bind(wx.EVT_KEY_DOWN, self.on_list_key_down)
        self.new_releases_list.Bind(wx.EVT_KEY_DOWN, self.on_list_key_down)
        self.charts_list.Bind(wx.EVT_CONTEXT_MENU, self.on_context_menu)
        self.new_releases_list.Bind(wx.EVT_CONTEXT_MENU, self.on_context_menu)

        self.retranslate_ui()

    def on_selection_change(self, event):
        list_ctrl = event.GetEventObject() if event else None
        if not isinstance(list_ctrl, wx.ListBox):
            return
        idx = list_ctrl.GetSelection()
        if idx != wx.NOT_FOUND:
            settings = getattr(self.main_frame, 'settings', {}) or {}
            utils.play_sound(settings, "list_navigate")
            nvda.speak(list_ctrl.GetString(idx), constants.NVDA_VERBOSITY_VERBOSE)
            data = list_ctrl.GetClientData(idx)
            if isinstance(data, dict) and data.get('url'):
                self._pending_prefetch_url = data['url']
                self._prefetch_timer.StartOnce(300)
        event.Skip()

    def on_refresh(self, event):
        if self.is_loading:
            return
        self.has_loaded = False
        self.load_discovery_data()

    def on_context_menu(self, event):
        list_ctrl = event.GetEventObject()
        pos = event.GetPosition()
        if pos != wx.DefaultPosition:
            item_index = list_ctrl.HitTest(list_ctrl.ScreenToClient(pos))
        else:
            item_index = list_ctrl.GetSelection()
        if item_index == wx.NOT_FOUND: return
        if item_index != list_ctrl.GetSelection():
            list_ctrl.SetSelection(item_index)

        selected_item_data = list_ctrl.GetClientData(item_index)
        if not selected_item_data: return

        menu = wx.Menu()
        play_item = menu.Append(wx.ID_ANY, _("Play Audio"))
        queue_item = menu.Append(wx.ID_ANY, _("Play Next (Add to Queue)"))
        fav_item = None
        settings = getattr(self.main_frame, 'settings', {}) or {}
        if feature_manager.is_feature_enabled(settings, feature_manager.FEATURE_FAVORITES):
            fav_item = menu.Append(wx.ID_ANY, _("Add to Favorites"))
        
        def on_play(e):
            self.on_double_click(event)
        
        def on_queue(e):
            self.main_frame.audio_player_panel.add_to_queue(selected_item_data, play_next=True)

        def on_fav(e):
            self.main_frame.add_to_favorites(selected_item_data)

        menu.Bind(wx.EVT_MENU, on_play, play_item)
        menu.Bind(wx.EVT_MENU, on_queue, queue_item)
        if fav_item:
            menu.Bind(wx.EVT_MENU, on_fav, fav_item)

        list_ctrl.PopupMenu(menu)
        menu.Destroy()
    
    def retranslate_ui(self):
        """Updates translatable text and layout."""
        self.refresh_button.SetLabel(_("Refresh"))
        self.refresh_button.SetName(_("Refresh"))
        self.charts_box.SetLabel(_("Trending Songs (Global)"))
        self.charts_list.SetName(_("Trending Songs (Global)"))
        self.new_stuff_box.SetLabel(_("New Releases"))
        self.new_releases_list.SetName(_("New Releases"))

        if self.charts_list.GetCount() == 0:
            self.charts_list.Append(_("Loading charts..."))
        if self.new_releases_list.GetCount() == 0:
            self.new_releases_list.Append(_("Loading new releases..."))

        self.Layout()

    def ensure_data_loaded(self):
        """Called when the tab is focused or accessed to lazily load data."""
        if not self.has_loaded and not self.is_loading:
            self.load_discovery_data()

    def load_discovery_data(self):
        """Fetches trending charts and new releases in a background thread."""
        if self.is_loading:
            return
        
        self.has_loaded = True
        self.is_loading = True
        self._charts_state = "loading"
        self._new_releases_state = "loading"
        self.refresh_button.Enable(False)
        self.charts_list.Clear()
        self.new_releases_list.Clear()
        self.charts_list.Append(_("Loading charts..."))
        self.new_releases_list.Append(_("Loading new releases..."))
        self.status_label.SetLabel(_("Loading Discovery charts and new releases..."))

        threading.Thread(target=self._load_discovery_thread, daemon=True).start()

    def get_ytdl_opts(self):
        opts = {
            'quiet': True,
            'no_warnings': True,
            'no_color': True,
            'skip_download': True,
            'extract_flat': 'in_playlist',
            'playlistend': 50,
            'socket_timeout': 8,
        }
        settings = getattr(self.main_frame, 'settings', {}) or {}
        cookie_file = settings_manager.get_effective_cookies_path(settings)
        if cookie_file and os.path.exists(cookie_file):
            opts['cookiefile'] = cookie_file
        return opts

    def _parse_ytm_items(self, items):
        """Normalize ytmusicapi explore/chart item dicts into playlist entry dicts."""
        parsed = []
        seen_ids = set()
        for item in (items or []):
            if not isinstance(item, dict):
                continue
            vid = item.get('videoId') or item.get('id')
            if not vid or vid in seen_ids:
                continue
            seen_ids.add(vid)

            artists = item.get('artists')
            uploader = ""
            if isinstance(artists, list) and artists:
                names = [a.get('name') for a in artists if isinstance(a, dict) and a.get('name')]
                uploader = ", ".join(names)
            if not uploader:
                uploader = item.get('uploader') or item.get('author') or _("Unknown")

            dur = item.get('duration_seconds')
            if dur is None and isinstance(item.get('duration'), (int, float)):
                dur = item.get('duration')

            parsed.append({
                'id': vid,
                'url': f"https://www.youtube.com/watch?v={vid}",
                'title': item.get('title') or _('Unknown Title'),
                'uploader': uploader,
                'duration': dur,
            })
        return parsed

    def _scrape_playlist_entries(self, url):
        """Fetch playlist entries synchronously via yt-dlp."""
        entries = []
        error = None
        try:
            import yt_dlp
            with yt_dlp.YoutubeDL(self.get_ytdl_opts()) as ydl:
                info = ydl.extract_info(url, download=False)
                if info and 'entries' in info:
                    entries = [item for item in info['entries'] if item]
                elif not info:
                    error = "Empty playlist response"
        except Exception as e:
            print(f"yt-dlp error on {url}: {e}")
            error = str(e)
        return entries, error

    def _load_discovery_thread(self):
        charts_entries = []
        new_entries = []
        charts_err = None
        new_err = None
        charts_playlist_url = constants.DISCOVERY_CHARTS_URL

        try:
            from ytmusicapi import YTMusic
            ytm = YTMusic()
            explore = ytm.get_explore() or {}
            charts_entries = self._parse_ytm_items((explore.get('trending') or {}).get('items'))
            new_entries = self._parse_ytm_items(explore.get('new_videos'))

            if not charts_entries:
                charts_data = ytm.get_charts('ZZ') or {}
                videos = charts_data.get('videos') or []
                if videos and isinstance(videos[0], dict) and videos[0].get('playlistId'):
                    charts_playlist_url = f"https://www.youtube.com/playlist?list={videos[0]['playlistId']}"
        except Exception as e:
            print(f"ytmusicapi discovery error: {e}")

        if not charts_entries:
            charts_entries, charts_err = self._scrape_playlist_entries(charts_playlist_url)
        if not new_entries:
            new_entries, new_err = self._scrape_playlist_entries(constants.DISCOVERY_NEW_RELEASES_URL)

        if wx.GetApp() is not None:
            wx.CallAfter(self._update_list, self.charts_list, charts_entries, charts_err)
            wx.CallAfter(self._update_list, self.new_releases_list, new_entries, new_err)

    def _scrape_playlist_thread(self, url, list_box):
        entries, error = self._scrape_playlist_entries(url)
        if wx.GetApp() is not None:
            wx.CallAfter(self._update_list, list_box, entries, error)

    def _update_list(self, list_box, entries, error):
        if not self or not list_box:
            return
        list_box.Clear()

        state = "error" if error else "done"
        if error:
            list_box.Append(_("Error loading playlist."))
        elif entries:
            for entry in entries:
                if 'url' not in entry and entry.get('id'):
                    entry['url'] = f"https://www.youtube.com/watch?v={entry['id']}"
                if not entry.get('url'):
                    continue

                title = entry.get('title', 'N/A')
                uploader = entry.get('uploader', 'Unknown')
                duration = utils.format_duration(entry.get('duration'))
                
                display_str = f"{title}. duration: {duration} uploaded by {uploader}"
                list_box.Append(display_str, clientData=entry)
        else:
            list_box.Append(_("No items found in playlist."))

        if list_box is self.charts_list:
            self._charts_state = state
        elif list_box is self.new_releases_list:
            self._new_releases_state = state

        if not self.is_loading:
            return

        if "loading" not in (self._charts_state, self._new_releases_state):
            self.is_loading = False
            self.refresh_button.Enable(True)
            if self._charts_state == "error" or self._new_releases_state == "error":
                self.has_loaded = False
                self.status_label.SetLabel(_("Some Discovery playlists failed to load. Press Refresh to retry."))
            else:
                self.has_loaded = True
                self.status_label.SetLabel(_("Discovery playlists loaded."))

    def on_list_key_down(self, event):
        keyCode = event.GetKeyCode()
        if keyCode in (wx.WXK_RETURN, wx.WXK_NUMPAD_ENTER):
            self.on_double_click(event)
        elif keyCode == wx.WXK_TAB:
            flags = wx.NavigationKeyEvent.IsBackward if event.ShiftDown() else wx.NavigationKeyEvent.IsForward
            event.GetEventObject().Navigate(flags)
        else:
            event.Skip()

    def on_double_click(self, event):
        clicked_list = event.GetEventObject() if event else None
        if not isinstance(clicked_list, wx.ListBox):
            clicked_list = self.FindFocus()
            if not isinstance(clicked_list, wx.ListBox):
                clicked_list = self.charts_list if self.charts_list.GetSelection() != wx.NOT_FOUND else self.new_releases_list
        selected_idx = clicked_list.GetSelection() if clicked_list else wx.NOT_FOUND
        if selected_idx == wx.NOT_FOUND:
            return
            
        vid_data = clicked_list.GetClientData(selected_idx)
        if not vid_data or 'url' not in vid_data:
            return

        nvda.speak(_("Loading track..."))
        # Tell the main window to play it.
        self.main_frame.request_audio_play(
            vid_data['url'],
            vid_data.get('title', _('Unknown Title')),
            vid_data.get('uploader', _('Unknown Artist')),
            index=None,
            duration=vid_data.get('duration'),
            upload_date=vid_data.get('upload_date')
        )