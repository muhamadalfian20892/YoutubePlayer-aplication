import io
import json
import math
import os
import struct
import tempfile
import time
import unittest
import zipfile
from unittest.mock import MagicMock, patch

import wx

import constants
import feature_manager
import nvda
import settings_manager
import spatial_audio
import updater
import utils
import yt_dlp_manager
import audio_player_panel
import downloader_panel
import lyrics_panel
import onboarding_dialog
import settings_panel
import stats_panel
import ui_components
import video_comments_dialog


def _make_sine_pcm_s16(sample_rate=48000, duration_s=0.1, freq_l=440.0, freq_r=440.0, amp=12000):
    n = int(sample_rate * duration_s)
    buf = bytearray(n * 4)
    for i in range(n):
        t = i / sample_rate
        l_val = max(-32767, min(32767, int(amp * math.sin(2.0 * math.pi * freq_l * t))))
        r_val = max(-32767, min(32767, int(amp * math.sin(2.0 * math.pi * freq_r * t))))
        struct.pack_into("<hh", buf, i * 4, l_val, r_val)
    return bytes(buf)


def _default_settings():
    with tempfile.TemporaryDirectory() as tmpdir:
        missing = os.path.join(tmpdir, "missing_settings.json")
        with patch.object(settings_manager, "get_settings_path", return_value=missing):
            return settings_manager.load_settings()


def _rms_s16(pcm_bytes):
    samples = struct.unpack(f"<{len(pcm_bytes) // 2}h", pcm_bytes)
    if not samples:
        return 0.0
    return math.sqrt(sum(s * s for s in samples) / len(samples))


class TestCategory1AudioAndDSP(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = wx.GetApp() or wx.App(False)

    def _make_panel(self):
        frame = wx.Frame(None)
        main_frame = MagicMock()
        main_frame.settings = _default_settings()
        main_frame.video_frame = None
        main_frame.youtube_panel = MagicMock()
        panel = audio_player_panel.AudioPlayerPanel(frame, main_frame)
        return frame, panel

    def test_pick_audio_stream_rejects_drc_multichannel_and_muxed(self):
        frame, panel = self._make_panel()
        try:
            panel.main_frame.settings["lossless_mode"] = True
            panel.main_frame.settings["preferred_audio_language"] = ""
            url, fmt_id = panel._pick_audio_stream({
                "formats": [
                    {"format_id": "251-drc", "url": "https://ex/251drc", "acodec": "opus", "vcodec": "none", "abr": 195, "audio_channels": 2},
                    {"format_id": "256", "url": "https://ex/256_51", "acodec": "mp4a.40.5", "vcodec": "none", "abr": 192, "audio_channels": 6},
                    {"format_id": "22", "url": "https://ex/22mux", "acodec": "mp4a.40.2", "vcodec": "avc1", "abr": 192, "audio_channels": 2},
                    {"format_id": "251", "url": "https://ex/251", "acodec": "opus", "vcodec": "none", "abr": 140, "audio_channels": 2},
                ]
            })
            self.assertEqual(fmt_id, "251")
            self.assertEqual(url, "https://ex/251")
        finally:
            panel.cleanup_on_exit()
            frame.Destroy()

    def test_pick_audio_stream_original_vs_explicit_language(self):
        frame, panel = self._make_panel()
        try:
            panel.main_frame.settings["lossless_mode"] = False
            formats = [
                {"format_id": "251-en", "url": "https://ex/en_dub", "acodec": "opus", "vcodec": "none", "abr": 160, "language": "en", "language_preference": 1, "format_note": "English (auto-dubbed)"},
                {"format_id": "251-orig", "url": "https://ex/orig", "acodec": "opus", "vcodec": "none", "abr": 135, "language": "ja", "language_preference": 10, "format_note": "original"},
            ]
            # Default preferred_audio_language == "" keeps original language track over auto-dub
            panel.main_frame.settings["preferred_audio_language"] = ""
            _, fmt_orig = panel._pick_audio_stream({"formats": formats})
            self.assertEqual(fmt_orig, "251-orig")

            # Explicit preferred_audio_language == "en" selects English track
            panel.main_frame.settings["preferred_audio_language"] = "en"
            _, fmt_en = panel._pick_audio_stream({"formats": formats})
            self.assertEqual(fmt_en, "251-en")
        finally:
            panel.cleanup_on_exit()
            frame.Destroy()

    def test_dsp_float_pipeline_soft_clip_bass_lp_and_normalizer(self):
        # 1. Float 32 soft clipper bounds >1.0 peaks smoothly without NaN
        proc = spatial_audio.SpatialAudioProcessor(48000)
        proc.configure(volume_percent=200)
        loud_f32 = struct.pack("<ff", 1.8, -1.8) * 100
        out_f32 = proc.process_chunk_f32(loud_f32)
        vals = struct.unpack(f"<{len(out_f32) // 4}f", out_f32)
        self.assertTrue(all(not math.isnan(v) and -1.0 <= v <= 1.0 for v in vals))

        # 2. True LP Bass Boost boosts 100Hz without boosting 12kHz comb alias
        low_pcm = _make_sine_pcm_s16(48000, 0.15, 100.0, 100.0, amp=8000)
        high_pcm = _make_sine_pcm_s16(48000, 0.15, 12000.0, 12000.0, amp=8000)

        p_flat = spatial_audio.SpatialAudioProcessor(48000)
        p_flat.configure(bass_boost=0, volume_percent=100)
        p_bass = spatial_audio.SpatialAudioProcessor(48000)
        p_bass.configure(bass_boost=80, volume_percent=100)

        low_ratio = _rms_s16(p_bass.process_chunk(low_pcm)) / max(1.0, _rms_s16(p_flat.process_chunk(low_pcm)))
        p_flat.reset()
        p_bass.reset()
        high_ratio = _rms_s16(p_bass.process_chunk(high_pcm)) / max(1.0, _rms_s16(p_flat.process_chunk(high_pcm)))
        self.assertGreater(low_ratio, high_ratio * 1.25)

        # 3. Smoothed multi-second normalizer does not pump wildly on short transient
        p_norm = spatial_audio.SpatialAudioProcessor(48000)
        p_norm.configure(normalization_enabled=True, volume_percent=100)
        p_norm.process_chunk(_make_sine_pcm_s16(48000, 0.05, 440.0, 440.0, amp=1500))
        gain_before = p_norm._norm_gain
        p_norm.process_chunk(_make_sine_pcm_s16(48000, 0.025, 440.0, 440.0, amp=30000))
        gain_after = p_norm._norm_gain
        self.assertGreaterEqual(gain_after, 0.7)
        self.assertLessEqual(gain_after, 1.5)
        self.assertLess(abs(gain_before - gain_after), 0.35)

        # 4. Ultra Wide out-of-phase stereo stays bounded safely
        p_ultra = spatial_audio.SpatialAudioProcessor(48000)
        p_ultra.configure(spatial_enabled=True, width=225, room_size=45, depth=55, volume_percent=100)
        oop = bytearray(480 * 4)
        for i in range(480):
            s = int(28000 * math.sin(2.0 * math.pi * 500.0 * i / 48000))
            struct.pack_into("<hh", oop, i * 4, s, -s)
        out_u = p_ultra.process_chunk_f32(bytes(oop))
        u_vals = struct.unpack(f"<{len(out_u) // 4}f", out_u)
        self.assertTrue(all(-1.0 <= v <= 1.0 for v in u_vals))

    def test_eq_preamp_safe_clamping(self):
        frame, panel = self._make_panel()
        try:
            mock_eq = MagicMock()
            panel.equalizer = mock_eq
            panel.player = MagicMock()
            panel.apply_equalizer_settings({"enabled": True, "preamp": 200, "bands": [0.0] * 10})
            self.assertEqual(mock_eq.set_preamp.call_args[0][0], constants.EQUALIZER_PREAMP_MAX_DB)
            panel.apply_equalizer_settings({"enabled": True, "preamp": 100, "bands": [0.0] * 10})
            self.assertAlmostEqual(mock_eq.set_preamp.call_args[0][0], 0.0)
            panel.apply_equalizer_settings({"enabled": True, "preamp": 0, "bands": [0.0] * 10})
            self.assertEqual(mock_eq.set_preamp.call_args[0][0], constants.EQUALIZER_PREAMP_MIN_DB)
        finally:
            panel.cleanup_on_exit()
            frame.Destroy()

    def test_seamless_lossless_abort_keeps_active_player_alive(self):
        frame, panel = self._make_panel()
        try:
            panel.is_loaded = True
            panel.is_playing = True
            panel._using_dsp_output = True
            panel.main_frame.settings["lossless_mode"] = False
            panel.current_audio_format_id = "140"
            panel.audio_url = "https://ex/140.m4a"
            panel.available_audio_tracks = [
                {"id": "140", "url": "https://ex/140.m4a", "bitrate": 128, "acodec": "mp4a.40.2", "asr": 44100},
                {"id": "251", "url": "https://ex/251_403.webm", "bitrate": 160, "acodec": "opus", "asr": 48000},
            ]
            with patch.object(panel, "_start_seamless_stream_swap", return_value=False), \
                 patch.object(panel.player, "stop") as mock_stop, \
                 patch("audio_player_panel.nvda.speak"):
                panel.on_toggle_lossless_mode(None)
            # Active playback never stopped and audio_url remains safe on failed swap
            mock_stop.assert_not_called()
            self.assertEqual(panel.audio_url, "https://ex/140.m4a")
        finally:
            panel.cleanup_on_exit()
            frame.Destroy()

    def test_sponsorblock_clear_cache_invalidation_cooldown_seek_repeat_sleep(self):
        frame, panel = self._make_panel()
        try:
            # SponsorBlock clears on stop
            panel.sponsor_segments = [{"segment": [10, 20], "category": "sponsor"}]
            panel._skipped_sponsor_segments.add((10, 20))
            panel.stop_playback(silent=True)
            self.assertEqual(panel.sponsor_segments, [])
            self.assertEqual(len(panel._skipped_sponsor_segments), 0)

            # Cache invalidation
            test_url = "https://www.youtube.com/watch?v=cacheinv"
            audio_player_panel._stream_url_cache[test_url] = {"audio_url": "https://ex/bad"}
            panel.invalidate_cached_stream(test_url)
            self.assertNotIn(test_url, audio_player_panel._stream_url_cache)

            # Refresh cooldown prevents thread storms
            panel._last_url_refresh_attempt = time.time()
            with patch("audio_player_panel.threading.Thread") as mock_thread:
                panel._refresh_signed_stream_url_background()
            mock_thread.assert_not_called()

            # seek_to(..., announce=False) suppresses Seek announcement
            panel.is_loaded = True
            with patch.object(panel.player, "get_length", return_value=60000), \
                 patch.object(panel.player, "set_time"), \
                 patch("audio_player_panel.nvda.speak") as mock_speak:
                panel.seek_to(15000, announce=False)
            mock_speak.assert_not_called()

            # Repeat One on local file replays local file and does NOT jump to YouTube search
            panel._last_seek_time = 0.0
            panel._last_valid_pos_ms = 0
            panel._target_seek_pos = None
            panel._is_seeking = False
            panel.is_local_file = True
            panel.local_file_path = "C:\\music\\song.flac"
            panel.main_frame.settings["repeat_mode"] = constants.REPEAT_MODE_ONE
            with patch.object(panel, "load_and_play_local") as mock_local, \
                 patch("audio_player_panel.nvda.speak"):
                panel.vlc_on_finished(None)
            mock_local.assert_called_once_with("C:\\music\\song.flac")

            # Local file EOF with REPEAT_MODE_NONE and empty queue stops cleanly without jumping to YouTube
            panel.main_frame.settings["repeat_mode"] = constants.REPEAT_MODE_NONE
            panel.main_frame.settings["autoplay_enabled"] = True
            panel.up_next_queue = []
            panel.main_frame.youtube_panel.reset_mock()
            with patch("audio_player_panel.nvda.speak"):
                panel.vlc_on_finished(None)
            panel.main_frame.youtube_panel.get_next_track_info.assert_not_called()

            # Sleep timer volume restore & expired timer cleanup on stop_playback
            panel.volume_slider.SetValue(85)
            panel.spatial_processor.configure(volume_percent=20)
            panel._sleep_end_time = time.time() - 1.0
            panel._sleep_timer_minutes = 15
            panel.stop_playback(silent=True)
            self.assertEqual(panel.spatial_processor.volume_percent, 85)
            self.assertIsNone(panel._sleep_end_time)
            self.assertEqual(panel._sleep_timer_minutes, 0)
        finally:
            panel.cleanup_on_exit()
            frame.Destroy()


class TestCategory2CoreAndWorkers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = wx.GetApp() or wx.App(False)

    def test_settings_manager_defaults_backup_and_cache_trim(self):
        self.assertEqual(constants.DEFAULT_PREFERRED_AUDIO_LANGUAGE, "")
        defaults = _default_settings()
        self.assertEqual(defaults["preferred_audio_language"], "")
        self.assertFalse(defaults["cookies_disabled"])

        with tempfile.TemporaryDirectory() as tmpdir:
            s_path = os.path.join(tmpdir, "youtube_player_settings.json")
            with open(s_path, "w", encoding="utf-8") as f:
                f.write("{corrupt json!!!")
            with patch.object(settings_manager, "get_settings_path", return_value=s_path):
                loaded = settings_manager.load_settings()
            self.assertTrue(os.path.exists(s_path + ".corrupt.bak"))
            self.assertEqual(loaded["preferred_audio_language"], "")

            now = time.time()
            cache = {
                "stale": {"ts": now - 90000, "results": [{"id": "1", "formats": ["huge"]}]},
                "fresh": {"ts": now, "results": [{"id": "2", "title": "Song", "url": "https://u", "uploader": "A", "formats": ["huge"]}]},
            }
            cache = settings_manager._trim_search_cache(cache)
            self.assertNotIn("stale", cache)
            self.assertIn("fresh", cache)
            self.assertNotIn("formats", cache["fresh"]["results"][0])

    def test_utils_sanitize_pls_and_video_id(self):
        self.assertEqual(utils.sanitize_filename(None), "lyrics")
        self.assertEqual(utils.sanitize_filename("CON"), "_CON")
        self.assertEqual(utils.sanitize_filename("hello.  "), "hello")

        with tempfile.TemporaryDirectory() as tmpdir:
            pls = os.path.join(tmpdir, "test.pls")
            with open(pls, "w", encoding="utf-8") as f:
                f.write("[PLAYLIST]\nNumberOfEntries=1\nFile1=https://example.com/100%song.mp3\nTitle1=100% Test\n")
            parsed = utils.parse_playlist_file(pls)
            self.assertEqual(len(parsed), 1)
            self.assertIn("100%", parsed[0]["title"])

        self.assertIsNone(utils.get_youtube_video_id("https://www.youtube.com/channel/UC1234567890123456789012"))
        self.assertEqual(utils.get_youtube_video_id("https://youtu.be/dQw4w9WgXcQ"), "dQw4w9WgXcQ")

    def test_updater_and_ytdlp_security_guards(self):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("../../evil.txt", "pwned")
        buf.seek(0)
        with tempfile.TemporaryDirectory() as tmpdir:
            with zipfile.ZipFile(buf, "r") as zf:
                with self.assertRaises(ValueError):
                    updater._safe_extract_zip(zf, tmpdir)

        mock_resp = MagicMock()
        mock_resp.json.return_value = {"tag_name": ";rm -rf /", "zipball_url": "https://example.com/x.zip"}
        mock_resp.raise_for_status.return_value = None
        with tempfile.TemporaryDirectory() as tmpdir:
            with patch.object(yt_dlp_manager, "get_app_data_path", return_value=tmpdir), \
                 patch("requests.get", return_value=mock_resp):
                ok, _msg = yt_dlp_manager._perform_download_and_install(progress_callback=lambda m: None)
        self.assertFalse(ok)

    def test_lyrics_clean_and_downloader_archive(self):
        frame = wx.Frame(None)
        main_frame = MagicMock()
        main_frame.settings = _default_settings()
        try:
            lp = lyrics_panel.LyricsSearchPanel(frame, main_frame)
            raw = "2 ContributorsSong Lyrics\nVerse 1 line\nYou might also like\nVerse 2 preserved!"
            cleaned = lp._clean_lyrics(raw)
            self.assertIn("Verse 1 line", cleaned)
            self.assertIn("Verse 2 preserved!", cleaned)
            self.assertNotIn("2 Contributors", cleaned)

            dp = downloader_panel.YoutubeDLPanel(frame, main_frame)
            with tempfile.TemporaryDirectory() as tmpdir:
                f_mp3 = os.path.join(tmpdir, "track.mp3")
                with open(f_mp3, "w") as f:
                    f.write("data")
                dp._save_download_archive(tmpdir, {"dQw4w9WgXcQ|audio:mp3": f_mp3})
                loaded = dp._load_download_archive(tmpdir)
                self.assertIn("dQw4w9WgXcQ|audio:mp3", loaded)
                self.assertNotIn("dQw4w9WgXcQ|video:mp4", loaded)
        finally:
            frame.Destroy()


class TestCategory3UIFeaturesAndPanels(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = wx.GetApp() or wx.App(False)

    def test_feature_manager_core_lock_and_settings_panel(self):
        s = _default_settings()
        feature_manager.sync_all_features(s)
        feature_manager.set_feature_enabled(s, feature_manager.FEATURE_YOUTUBE_SEARCH, False)
        self.assertTrue(feature_manager.is_feature_enabled(s, feature_manager.FEATURE_YOUTUBE_SEARCH))

        frame = wx.Frame(None)
        main_frame = MagicMock()
        main_frame.settings = s
        try:
            sp = settings_panel.SettingsPanel(frame, main_frame)
            # Core checkbox must be disabled & checked
            self.assertFalse(sp.fm_checkboxes[feature_manager.FEATURE_YOUTUBE_SEARCH].IsEnabled())
            self.assertTrue(sp.fm_checkboxes[feature_manager.FEATURE_YOUTUBE_SEARCH].GetValue())

            # Disabled feature's visible tab stays preserved when saving tab config
            s["tab_order"] = ["youtube", "radar", "settings"]
            s["visible_tabs"] = ["youtube", "radar", "settings"]
            feature_manager.set_feature_enabled(s, feature_manager.FEATURE_RADAR, False)
            sp._populate_tabs_list()
            sp._save_tab_config()
            self.assertIn("radar", s["tab_order"])
            self.assertIn("radar", s["visible_tabs"])

            # Clear cookies sets cookies_disabled=True
            sp.on_clear_cookies(None)
            self.assertTrue(s["cookies_disabled"])
        finally:
            frame.Destroy()

    def test_onboarding_comments_ui_dialogs_and_stats(self):
        s = _default_settings()
        feature_manager.sync_all_features(s)
        frame = wx.Frame(None)
        frame.settings = s
        frame.audio_player_panel = MagicMock()
        main_frame = MagicMock()
        main_frame.settings = s
        main_frame.audio_player_panel = frame.audio_player_panel
        try:
            ob = onboarding_dialog.OnboardingDialog(frame, s)
            self.assertEqual(ob.preset_choices[0], feature_manager.PRESET_RECOMMENDED)
            self.assertFalse(ob.feature_checkboxes[feature_manager.FEATURE_YOUTUBE_SEARCH].IsEnabled())
            ob.Destroy()

            # VideoCommentsDialog cache keys by (video_url, str_limit)
            cache_key = ("https://youtu.be/cachetest11", str(constants.DEFAULT_COMMENT_FETCH_LIMIT))
            video_comments_dialog._COMMENTS_CACHE[cache_key] = [{"author": "Tester", "text": "Nice fix!"}]
            try:
                vc_dlg = video_comments_dialog.VideoCommentsDialog(frame, "https://youtu.be/cachetest11", "Test Video")
                self.assertEqual(len(vc_dlg.displayed_comments), 1)
                vc_dlg.Destroy()
            finally:
                video_comments_dialog._COMMENTS_CACHE.pop(cache_key, None)

            # VK mapping renders F1 and Left accurately for global shortcuts
            ks_dlg = ui_components.KeyboardShortcutsDialog(frame, {})
            self.assertEqual(ks_dlg.format_shortcut(constants.MOD_CONTROL | constants.MOD_ALT, 0x70, "global"), "Ctrl+Alt+F1")
            self.assertEqual(ks_dlg.format_shortcut(constants.MOD_ALT | constants.MOD_SHIFT, constants.VK_LEFT, "global"), "Alt+Shift+Left")
            ks_dlg.Destroy()

            # EqualizerDialog blocks "---" and preserves EQUALIZER_PRESETS
            eq_before = list(constants.EQUALIZER_PRESETS["Flat"])
            eq_dlg = ui_components.EqualizerDialog(frame, {"enabled": True, "preamp": 100, "bands": eq_before, "custom_presets": {"Mine": [1.0] * 10}})
            eq_dlg.preset_choice.SetStringSelection("---")
            eq_dlg.on_preset_select(None)
            self.assertNotEqual(eq_dlg.settings["preset_name"], "---")
            eq_dlg.Destroy()
            self.assertEqual(constants.EQUALIZER_PRESETS["Flat"], eq_before)

            # SpatialAudioDialog restores mono_audio on Cancel
            s["mono_audio"] = True
            sp_dlg = ui_components.SpatialAudioDialog(frame, {"enabled": False, "preset": "Concert Hall", "width": 175, "room_size": 55, "depth": 45})
            s["mono_audio"] = False
            sp_dlg.on_cancel(None)
            self.assertTrue(s["mono_audio"])
            sp_dlg.Destroy()

            # StatsPanel excludes "Direct Link" placeholder and uses listening_stats
            s["play_history"] = [
                {"title": "Stream", "uploader": "Direct Link", "url": "https://ex/1", "duration": 100},
                {"title": "Track A", "uploader": "Real Artist", "url": "https://ex/2", "duration": 200},
            ]
            s["listening_stats"] = {"total_seconds": 7200, "music_seconds": 5400, "video_seconds": 1800}
            stp = stats_panel.StatsPanel(frame, main_frame)
            stp.calculate_stats()
            artists_items = [stp.top_artists_list.GetString(i) for i in range(stp.top_artists_list.GetCount())]
            self.assertFalse(any("Direct Link" in a for a in artists_items))
            self.assertTrue(any("Real Artist" in a for a in artists_items))
            self.assertIn("2h 0m", stp.stats_text_ctrl.GetValue())
            self.assertIsInstance(stp.habits_label, wx.TextCtrl)
        finally:
            frame.Destroy()

    def test_runtime_bugfixes_clipboard_tray_ansi_discovery(self):
        """Regression tests for clipboard reader, Win+M tray skip, ANSI/_playback_failed cleanup, and Discovery parsing."""
        import types
        import tunevia
        import audio_player_panel
        import discovery_panel
        import utils
        import nvda

        # 1. _read_clipboard_text_safe & on_clipboard_check_timer do not raise AttributeError
        dummy = types.SimpleNamespace(
            settings={"monitor_clipboard_for_urls": True, "enabled_features": ["clipboard_detection"]},
            _clipboard_dialog_open=False,
            last_clipboard_url="",
            _read_clipboard_text_safe=lambda: "not-a-youtube-url",
        )
        tunevia.MainFrame.on_clipboard_check_timer(dummy, None)
        with patch.object(wx.TheClipboard, "Open", return_value=False):
            self.assertEqual(tunevia.MainFrame._read_clipboard_text_safe(dummy), "")

        # 2. Win+M (_is_win_key_down=True) skips hiding window to tray in on_iconize
        scheduled = []
        tray_calls = []
        win_dummy = types.SimpleNamespace(
            settings={"minimize_to_tray": True, "enabled_features": ["system_tray"]},
            _is_win_key_down=lambda: True,
            _is_desktop_foreground=lambda: False,
            setup_taskbar_icon=lambda: tray_calls.append("tray"),
            Hide=lambda: tray_calls.append("hide"),
        )
        ev = types.SimpleNamespace(IsIconized=lambda: True, Skip=lambda: None)
        with patch.object(wx, "CallLater", side_effect=lambda ms, fn, *a: scheduled.append((ms, fn))):
            tunevia.MainFrame.on_iconize(win_dummy, ev)
        self.assertEqual(tray_calls, [])
        self.assertEqual(len(scheduled), 1)
        self.assertEqual(scheduled[0][0], 500)

        # 3. _playback_failed strips ANSI codes and avoids wxEndBusyCursor assertion when cursor not busy
        statuses = []
        dialogs = []
        player_dummy = types.SimpleNamespace(
            _is_recovering=True,
            _disable_controls=lambda: None,
            update_status=lambda msg: statuses.append(msg),
            main_frame=types.SimpleNamespace(update_window_title=lambda: None),
        )
        with patch.object(wx, "IsBusy", return_value=False), \
             patch.object(wx, "EndBusyCursor") as end_busy, \
             patch.object(utils, "show_error_dialog", side_effect=lambda p, msg, title: dialogs.append((title, msg))), \
             patch.object(nvda, "speak"):
            audio_player_panel.AudioPlayerPanel._playback_failed(
                player_dummy, "\x1b[0;31mERROR:\x1b[0m [youtube] IPOOugf0QeU: failed"
            )
            wx.YieldIfNeeded()
        end_busy.assert_not_called()
        self.assertFalse(any("\x1b" in s for s in statuses))
        self.assertIn("ERROR: [youtube] IPOOugf0QeU: failed", dialogs[0][1])

        # 4. DiscoveryPanel._parse_ytm_items normalizes ytmusicapi items with deduplication
        frame = wx.Frame(None)
        try:
            dp = discovery_panel.DiscoveryPanel(frame, frame)
            parsed = dp._parse_ytm_items([
                {"videoId": "abc123", "title": "Song 1", "artists": [{"name": "Artist A"}, {"name": "Artist B"}], "duration_seconds": 185},
                {"videoId": "abc123", "title": "Duplicate"},
                {"title": "Missing ID"},
            ])
            self.assertEqual(len(parsed), 1)
            self.assertEqual(parsed[0]["url"], "https://www.youtube.com/watch?v=abc123")
            self.assertEqual(parsed[0]["uploader"], "Artist A, Artist B")
            self.assertEqual(parsed[0]["duration"], 185)
        finally:
            frame.Destroy()

    def test_s16n_to_f32_dsp_and_winmm_input_bits(self):
        """Regression tests for S16N->float32 DSP conversion, NaN sanitization, and WinMM input_bits sizing."""
        import math
        import struct
        import spatial_audio

        proc = spatial_audio.SpatialAudioProcessor(sample_rate=48000)
        proc.configure(
            spatial_enabled=True,
            width=175,
            room_size=55,
            depth=45,
            normalization_enabled=True,
            volume_percent=85,
        )

        # 440 Hz 16-bit stereo sine wave (1200 frames = 25ms)
        n_frames = 1200
        samples_s16 = []
        for i in range(n_frames):
            val = int(round(16000.0 * math.sin(2.0 * math.pi * 440.0 * i / 48000.0)))
            samples_s16.extend((val, val))
        pcm_in = struct.pack(f"<{n_frames * 2}h", *samples_s16)

        out_f32 = proc.process_s16_to_f32(pcm_in)
        self.assertEqual(len(out_f32), len(pcm_in) * 2)
        floats = struct.unpack(f"<{n_frames * 2}f", out_f32)
        self.assertTrue(all(math.isfinite(v) for v in floats))
        peak = max(abs(v) for v in floats)
        self.assertGreater(peak, 0.1)
        self.assertLess(peak, 1.0)

        # _process_float_samples sanitizes NaN input without poisoning subsequent frames
        proc.reset()
        out_nan = proc._process_float_samples([float("nan"), float("nan"), 0.25, -0.25])
        self.assertEqual(len(out_nan), 4)
        self.assertTrue(all(math.isfinite(v) for v in out_nan))
        self.assertEqual(out_nan[0], 0.0)
        self.assertEqual(out_nan[1], 0.0)
        self.assertGreater(abs(out_nan[2]), 0.01)

        # WinMMOutput.open(..., use_float=True, input_bits=16) tracks _in_slot_bytes independently from _slot_bytes
        wo = spatial_audio.WinMMOutput()
        if wo.open(sample_rate=48000, channels=2, bits=32, use_float=True, input_bits=16):
            try:
                if wo.is_float:
                    self.assertEqual(wo._in_slot_bytes, wo._slot_bytes // 2)
                else:
                    self.assertEqual(wo._in_slot_bytes, wo._slot_bytes)
            finally:
                wo.close()

    def test_js_runtime_opts_and_audio_extraction_fallback(self):
        """Regression tests for JS runtime auto-detection and multi-client audio extraction fallback."""
        import shutil
        import types
        import yt_dlp_manager
        import audio_player_panel

        # 1. Auto-detection finds node/deno and caches safely; returns {} when absent
        with patch.object(shutil, "which", side_effect=lambda exe: f"C:\\tools\\{exe}.exe" if exe == "node" else None):
            opts = yt_dlp_manager.get_js_runtime_opts(force_refresh=True)
        self.assertEqual(opts.get("js_runtimes"), {"node": {"path": "C:\\tools\\node.exe"}})
        self.assertEqual(opts.get("remote_components"), ["ejs:github"])

        with patch.object(shutil, "which", return_value=None):
            empty_opts = yt_dlp_manager.get_js_runtime_opts(force_refresh=True)
        self.assertEqual(empty_opts, {})
        yt_dlp_manager.get_js_runtime_opts(force_refresh=True)

        # 2. _extract_audio_info_with_fallback recovers after recoverable client unavailability
        calls = []
        class _FakeYDL:
            def __init__(self, ydl_opts):
                self.opts = ydl_opts
            def __enter__(self):
                return self
            def __exit__(self, *a):
                return False
            def extract_info(self, url, download=False):
                calls.append(dict(self.opts))
                if len(calls) == 1:
                    raise RuntimeError("ERROR: [youtube] BKpyh5Ss6SQ: This video is not available")
                return {"title": "OK", "url": "https://cdn.example/audio.webm", "acodec": "opus", "format_id": "251"}

        dummy = types.SimpleNamespace(
            _current_request_id=1,
            _get_shared_ydl=lambda o: _FakeYDL(o),
            _pick_audio_stream=lambda info: (info.get("url"), info.get("format_id")),
            _is_recoverable_ytdlp_error=audio_player_panel.AudioPlayerPanel._is_recoverable_ytdlp_error,
        )
        info = audio_player_panel.AudioPlayerPanel._extract_audio_info_with_fallback(
            dummy, "https://www.youtube.com/watch?v=BKpyh5Ss6SQ", {"cookiefile": "ck.txt"}, request_id=1
        )
        self.assertEqual(info["title"], "OK")
        self.assertGreaterEqual(len(calls), 2)

        # 3. Permanent unavailability (e.g. Private video) stops immediately without useless retries
        perm_calls = []
        class _PrivateYDL:
            def __init__(self, ydl_opts):
                pass
            def __enter__(self):
                return self
            def __exit__(self, *a):
                return False
            def extract_info(self, url, download=False):
                perm_calls.append(1)
                raise RuntimeError("ERROR: [youtube] xyz: Private video. Sign in if you've been granted access to this video")

        dummy_perm = types.SimpleNamespace(
            _current_request_id=1,
            _get_shared_ydl=lambda o: _PrivateYDL(o),
            _pick_audio_stream=lambda info: (info.get("url"), info.get("format_id")),
            _is_recoverable_ytdlp_error=audio_player_panel.AudioPlayerPanel._is_recoverable_ytdlp_error,
        )
        with self.assertRaises(RuntimeError):
            audio_player_panel.AudioPlayerPanel._extract_audio_info_with_fallback(
                dummy_perm, "https://www.youtube.com/watch?v=xyz", {"cookiefile": "ck.txt"}, request_id=1
            )
        self.assertEqual(len(perm_calls), 1)


if __name__ == "__main__":
    unittest.main()
