import copy
import time
import json
import os
import shutil
import sys
import threading
import tempfile
import wx # Needed for wx.ACCEL_* constants

# Local application imports
import constants
import path_utils

_settings_lock = threading.Lock()
_SEARCH_CACHE_MAX_QUERIES = 20
_SEARCH_CACHE_MAX_ITEMS = 50
_SEARCH_CACHE_TTL_SECONDS = 86400
_SEARCH_CACHE_FIELDS = (
    'id', 'url', 'title', 'uploader', 'duration', 'duration_string',
    'channel_id', 'channel_url', 'upload_date', 'source',
)


def _trim_search_cache(cache_dict, max_entries=_SEARCH_CACHE_MAX_QUERIES, ttl_seconds=_SEARCH_CACHE_TTL_SECONDS):
    """Normalizes, trims fields, and expires entries in search_results_cache."""
    if not isinstance(cache_dict, dict):
        return {}
    now = time.time()
    cleaned = {}
    for q, val in cache_dict.items():
        if not isinstance(q, str):
            continue
        ts = now
        raw_items = None
        if isinstance(val, dict) and isinstance(val.get("results"), list):
            try:
                ts = float(val.get("ts", now))
            except (TypeError, ValueError):
                ts = now
            if now - ts > ttl_seconds:
                continue
            raw_items = val["results"]
        elif isinstance(val, list):
            raw_items = val
        else:
            continue

        slim_items = []
        for item in raw_items[:_SEARCH_CACHE_MAX_ITEMS]:
            if not isinstance(item, dict):
                continue
            slim = {k: item[k] for k in _SEARCH_CACHE_FIELDS if k in item and item[k] is not None}
            if slim:
                slim_items.append(slim)
        if slim_items:
            cleaned[q] = {"ts": ts, "results": slim_items}

    if len(cleaned) > max_entries:
        keys_to_keep = sorted(cleaned.keys(), key=lambda k: cleaned[k]["ts"])[-max_entries:]
        cleaned = {k: cleaned[k] for k in keys_to_keep}
    return cleaned

def get_settings_path():
    """Returns the persistent settings file path, prioritizing portable data dir or APPDATA in frozen builds."""
    if getattr(sys, 'frozen', False):
        base_dir = os.path.dirname(sys.executable)
    else:
        try:
            base_dir = os.path.dirname(os.path.abspath(__file__))
        except NameError:
            base_dir = os.path.dirname(os.path.abspath(sys.argv[0]))
    if os.path.exists(os.path.join(base_dir, 'portable.dat')) or os.path.exists(os.path.join(base_dir, 'portable.txt')):
        data_dir = os.path.join(base_dir, 'data')
        os.makedirs(data_dir, exist_ok=True)
        return os.path.join(data_dir, constants.SETTINGS_FILE_NAME)
    if getattr(sys, 'frozen', False):
        appdata = os.getenv('APPDATA') or os.getenv('LOCALAPPDATA')
        if appdata:
            tunevia_dir = os.path.join(appdata, 'tunevia')
        else:
            home = os.path.expanduser("~")
            tunevia_dir = os.path.join(home, ".tunevia") if home and home != "~" else os.path.abspath(os.path.join(os.getcwd(), ".tunevia"))
        os.makedirs(tunevia_dir, exist_ok=True)
        return os.path.join(tunevia_dir, constants.SETTINGS_FILE_NAME)
    return path_utils.get_resource_path(constants.SETTINGS_FILE_NAME)

def get_default_sound_settings():
    """Generates the default sound settings dictionary with all sounds enabled and at full volume."""
    return {key: {"enabled": True, "volume": 100} for key in constants.SOUND_EVENTS.keys()}

def load_settings():
    """
    Loads settings from the JSON file.
    Validates data types and values, falling back to defaults for invalid entries.
    Returns a dictionary of settings.
    """
    defaults = {
        "download_dir": os.path.expanduser("~"),
        "download_audio_format": "mp3",
        "volume": constants.DEFAULT_VOLUME_PERCENT,
        "seek_interval": constants.DEFAULT_SEEK_INTERVAL_SECONDS,
        "autoplay_enabled": False,
        "playback_rate": constants.DEFAULT_PLAYBACK_RATE_FLOAT,
        "auto_fetch_lyrics": False,
        "remember_playback_position": False,
        "enable_player_shortcuts": True,
        "preferred_audio_language": constants.DEFAULT_PREFERRED_AUDIO_LANGUAGE,
        "language": constants.DEFAULT_UI_LANGUAGE,
        "search_mode": "youtube", # Can be 'youtube' or 'ytmusic'
        "audio_output_device": "",
        "window_size": [800, 700],
        "window_position": [-1, -1],
        "play_history": [],
        "playback_positions": {},
        "youtube_search_history": [],
        "search_results_cache": {},
        "mic_permission_granted": None, # Can be None (not asked), True (granted), or False (denied)
        "sound_effects_enabled": True,
        "sound_effects_volume": 100,
        "sound_settings": get_default_sound_settings(),
        "hotkey_config": {},
        "audio_normalization": False,
        "mono_audio": False,
        "spatial_audio_enabled": False,
        "spatial_audio_preset": constants.DEFAULT_SPATIAL_PRESET,
        "spatial_audio_width": constants.DEFAULT_SPATIAL_WIDTH,
        "spatial_audio_room_size": constants.DEFAULT_SPATIAL_ROOM,
        "spatial_audio_depth": constants.DEFAULT_SPATIAL_DEPTH,
        "auto_check_updates": True,
        "lossless_mode": False,
        "prefer_high_bitrate_audio": True,
        "bass_boost": constants.DEFAULT_BASS_BOOST,
        "vocal_clarity_enabled": False,
        "night_mode_enabled": False,
        "nvda_ducking_enabled": False,
        "equalizer_enabled": False,
        "equalizer_preamp": constants.DEFAULT_PREAMP_PERCENT,
        "equalizer_bands": constants.EQUALIZER_PRESETS["Flat"],
        "equalizer_presets": {}, # User-saved custom presets
        "equalizer_preset_name": "Flat",
        "playback_bookmarks": {}, # { "video_url": [{"time": 12345, "desc": "Note"}, ...], ... }
        "theme": constants.DEFAULT_THEME,
        "always_on_top": False,
        "minimize_to_tray": False,
        "shuffle_mode": False,
        "repeat_mode": constants.REPEAT_MODE_NONE,
        "download_queue": [], # Persisted download queue items
        # New in 1.5.8
        "nvda_verbosity": constants.DEFAULT_NVDA_VERBOSITY,
        "last_run_version": "0.0.0",
        "monitor_clipboard_for_urls": False,
        "comment_fetch_limit": constants.DEFAULT_COMMENT_FETCH_LIMIT,
        # Feature Manager & First Launch
        "first_launch_completed": False,
        "enabled_features": {},
        "enable_search_suggestions": True,
        "favorites": [],
        "tab_order": list(constants.DEFAULT_TAB_ORDER),
        "visible_tabs": list(constants.DEFAULT_TAB_ORDER),
        "cookies_file_path": "",
        "cookies_disabled": False,
        "enable_sponsorblock": True,
    }

    settings_path = get_settings_path()

    if not os.path.exists(settings_path):
        res = copy.deepcopy(defaults)
        import feature_manager
        feature_manager.sync_all_features(res)
        return res

    try:
        with open(settings_path, "r", encoding="utf-8") as f:
            loaded = json.load(f)
        if not isinstance(loaded, dict):
            raise json.JSONDecodeError("Settings root must be a JSON object", "", 0)

        validated = copy.deepcopy(defaults)
        for key, default_val in defaults.items():
            if key in loaded:
                val = loaded[key]
                # Apply specific validation rules
                if key == "sound_settings" and isinstance(val, dict):
                    # This handles the old format (bool) and the new format (dict)
                    current_sound_settings = get_default_sound_settings()
                    for skey, sval in val.items():
                        if skey not in current_sound_settings:
                            continue
                        if isinstance(sval, bool): # Old format
                            current_sound_settings[skey]["enabled"] = sval
                        elif isinstance(sval, dict): # New format
                            if "enabled" in sval and isinstance(sval["enabled"], bool):
                                current_sound_settings[skey]["enabled"] = sval["enabled"]
                            if "volume" in sval and isinstance(sval["volume"], (int, float)):
                                current_sound_settings[skey]["volume"] = max(0, min(100, int(sval["volume"])))
                    validated[key] = current_sound_settings
                elif key == "sound_effects_volume" and isinstance(val, (int, float)):
                    validated[key] = max(0, min(100, int(val)))
                elif key == "hotkey_config" and isinstance(val, dict):
                    validated_config = {}
                    for action_key, key_combo in val.items():
                        if action_key in constants.CUSTOMIZABLE_ACTIONS and isinstance(key_combo, (list, tuple)) and len(key_combo) == 2:
                            validated_config[action_key] = tuple(key_combo)
                    validated[key] = validated_config
                elif key == "volume" and isinstance(val, (int, float)):
                    validated[key] = max(constants.MIN_VOLUME_PERCENT, min(constants.MAX_VOLUME_PERCENT, int(val)))
                elif key == "seek_interval" and isinstance(val, (int, float)):
                    validated[key] = max(constants.MIN_SEEK_INTERVAL_SECONDS, min(constants.MAX_SEEK_INTERVAL_SECONDS, int(val)))
                elif key == "playback_rate" and isinstance(val, (int, float)):
                    validated[key] = max(constants.MIN_PLAYBACK_RATE_FLOAT, min(constants.MAX_PLAYBACK_RATE_FLOAT, float(val)))
                elif key in [
                    "autoplay_enabled", "auto_fetch_lyrics", "remember_playback_position",
                    "enable_player_shortcuts", "audio_normalization", "mono_audio",
                    "spatial_audio_enabled", "equalizer_enabled", "sound_effects_enabled",
                    "enable_sponsorblock", "auto_check_updates", "lossless_mode",
                    "prefer_high_bitrate_audio", "vocal_clarity_enabled",
                    "night_mode_enabled", "nvda_ducking_enabled",
                ] and isinstance(val, bool):
                    validated[key] = bool(val)
                elif key == "bass_boost" and isinstance(val, (int, float)):
                    validated[key] = max(constants.BASS_BOOST_MIN, min(constants.BASS_BOOST_MAX, int(val)))
                elif key == "spatial_audio_preset" and isinstance(val, str):
                    validated[key] = val
                elif key == "spatial_audio_width" and isinstance(val, (int, float)):
                    validated[key] = max(constants.SPATIAL_WIDTH_MIN, min(constants.SPATIAL_WIDTH_MAX, int(val)))
                elif key == "spatial_audio_room_size" and isinstance(val, (int, float)):
                    validated[key] = max(constants.SPATIAL_ROOM_MIN, min(constants.SPATIAL_ROOM_MAX, int(val)))
                elif key == "spatial_audio_depth" and isinstance(val, (int, float)):
                    validated[key] = max(constants.SPATIAL_DEPTH_MIN, min(constants.SPATIAL_DEPTH_MAX, int(val)))
                elif key == "mic_permission_granted" and (isinstance(val, bool) or val is None):
                    validated[key] = val
                elif key == "window_size" and isinstance(val, list) and len(val) == 2:
                    try:
                        validated[key] = [max(400, int(v)) for v in val]
                    except (TypeError, ValueError):
                        pass
                elif key == "window_position" and isinstance(val, list) and len(val) == 2:
                    try:
                        validated[key] = [int(v) for v in val]
                    except (TypeError, ValueError):
                        pass
                elif key in ["download_dir", "language", "audio_output_device"] and isinstance(val, str):
                    validated[key] = str(val) if val else default_val
                elif key == "preferred_audio_language" and isinstance(val, str):
                    validated[key] = val.strip().lower()
                elif key == "download_audio_format" and isinstance(val, str):
                    fmt = val.strip().lower()
                    validated[key] = fmt if fmt in ("mp3", "m4a", "opus", "flac", "wav") else default_val
                elif key == "search_mode" and isinstance(val, str) and val in ["youtube", "ytmusic"]:
                    validated[key] = val
                elif key == "play_history" and isinstance(val, list):
                    history = [item for item in val if isinstance(item, dict) and all(k in item for k in ['title', 'uploader', 'url', 'timestamp'])]
                    validated[key] = history[-constants.MAX_PLAY_HISTORY_ITEMS:]
                elif key == "playback_positions" and isinstance(val, dict):
                    positions = {k: int(v) for k, v in val.items() if isinstance(k, str) and isinstance(v, (int, float)) and v >= 0}
                    if len(positions) > constants.MAX_SAVED_POSITIONS:
                        keys_to_keep = list(positions.keys())[-constants.MAX_SAVED_POSITIONS:]
                        positions = {k: positions[k] for k in keys_to_keep}
                    validated[key] = positions
                elif key == "youtube_search_history" and isinstance(val, list):
                    search_hist = [str(item) for item in val if isinstance(item, str)]
                    validated[key] = search_hist[-constants.MAX_YT_SEARCH_HISTORY_ITEMS:]
                elif key == "search_results_cache" and isinstance(val, dict):
                    validated[key] = _trim_search_cache(val)
                elif key == "equalizer_preamp" and isinstance(val, (int, float)):
                    validated[key] = max(constants.PREAMP_MIN_PERCENT, min(constants.PREAMP_MAX_PERCENT, int(val)))
                elif key == "equalizer_bands" and isinstance(val, list) and len(val) == constants.EQUALIZER_BANDS:
                    validated[key] = [max(constants.EQUALIZER_MIN_GAIN, min(constants.EQUALIZER_MAX_GAIN, float(g))) for g in val]
                elif key == "equalizer_presets" and isinstance(val, dict):
                    validated[key] = val # Basic validation, more complex validation is tricky
                elif key == "equalizer_preset_name" and isinstance(val, str):
                    validated[key] = val
                elif key == "playback_bookmarks" and isinstance(val, dict):
                    validated[key] = val # Basic validation
                elif key == "theme" and isinstance(val, str) and val in [constants.THEME_LIGHT, constants.THEME_DARK]:
                    validated[key] = val
                elif key in ["always_on_top", "minimize_to_tray", "shuffle_mode", "monitor_clipboard_for_urls"] and isinstance(val, bool):
                    validated[key] = bool(val)
                elif key == "repeat_mode" and isinstance(val, int) and val in [constants.REPEAT_MODE_NONE, constants.REPEAT_MODE_ONE, constants.REPEAT_MODE_ALL]:
                    validated[key] = val
                elif key == "download_queue" and isinstance(val, list):
                    # Basic validation for queue items
                    queue = [item for item in val if isinstance(item, dict) and 'url' in item and 'status' in item]
                    validated[key] = queue
                # New in 1.5.8
                elif key == "nvda_verbosity" and isinstance(val, str) and val in constants.NVDA_VERBOSITY_LEVELS.keys():
                    validated[key] = val
                elif key == "last_run_version" and isinstance(val, str):
                    validated[key] = val
                elif key == "comment_fetch_limit":
                    if isinstance(val, int) and val > 0:
                        validated[key] = val
                    elif isinstance(val, str) and (val.lower() == "all" or (val.isdigit() and int(val) > 0)):
                        validated[key] = int(val) if val.isdigit() else "all"
                    else:
                        validated[key] = default_val
                elif key in ["first_launch_completed", "enable_search_suggestions", "cookies_disabled"] and isinstance(val, bool):
                    validated[key] = bool(val)
                elif key == "enabled_features" and isinstance(val, dict):
                    validated[key] = {str(k): bool(v) for k, v in val.items()}
                elif key == "favorites" and isinstance(val, list):
                    validated[key] = val
                elif key in ["tab_order", "visible_tabs"] and isinstance(val, list):
                    validated[key] = [str(x) for x in val]
                elif key == "cookies_file_path" and isinstance(val, str):
                    validated[key] = val
            else:
                pass

        # Preserve any additional unhandled keys from loaded
        for k, v in loaded.items():
            if k not in validated:
                validated[k] = v

        # Sync feature manager
        import feature_manager
        feature_manager.sync_all_features(validated)

        return validated
    except json.JSONDecodeError as e:
        print(f"Error decoding settings JSON: {e}. Backing up corrupt file and using defaults.")
        try:
            shutil.copy2(settings_path, settings_path + ".corrupt.bak")
        except OSError:
            pass
        res = copy.deepcopy(defaults)
        import feature_manager
        feature_manager.sync_all_features(res)
        return res
    except (IOError, OSError, Exception) as e:
        print(f"Error loading settings: {e}. Using defaults.")
        res = copy.deepcopy(defaults)
        import feature_manager
        feature_manager.sync_all_features(res)
        return res

def save_settings(settings_data):
    """
    Saves the provided settings dictionary to the JSON file.
    Performs final validation/cleanup before writing.
    """
    settings_path = get_settings_path()
    if not isinstance(settings_data, dict):
        return

    with _settings_lock:
        try:
            # Snapshot so concurrent mutations by other threads never cause RuntimeError during json.dump
            snap = copy.deepcopy(settings_data)

            if not isinstance(snap.get("sound_effects_enabled"), bool):
                snap["sound_effects_enabled"] = True

            if not isinstance(snap.get("sound_effects_volume"), (int, float)):
                snap["sound_effects_volume"] = 100
            else:
                snap["sound_effects_volume"] = max(0, min(100, int(snap["sound_effects_volume"])))

            if not isinstance(snap.get("play_history"), list):
                snap["play_history"] = []
            elif len(snap["play_history"]) > constants.MAX_PLAY_HISTORY_ITEMS:
                snap["play_history"] = snap["play_history"][-constants.MAX_PLAY_HISTORY_ITEMS:]

            if not isinstance(snap.get("playback_positions"), dict):
                snap["playback_positions"] = {}
            elif len(snap["playback_positions"]) > constants.MAX_SAVED_POSITIONS:
                keys_to_keep = list(snap["playback_positions"].keys())[-constants.MAX_SAVED_POSITIONS:]
                snap["playback_positions"] = {k: snap["playback_positions"][k] for k in keys_to_keep}

            if not isinstance(snap.get("youtube_search_history"), list):
                snap["youtube_search_history"] = []
            elif len(snap["youtube_search_history"]) > constants.MAX_YT_SEARCH_HISTORY_ITEMS:
                snap["youtube_search_history"] = snap["youtube_search_history"][-constants.MAX_YT_SEARCH_HISTORY_ITEMS:]

            snap["search_results_cache"] = _trim_search_cache(snap.get("search_results_cache"))

            if "mic_permission_granted" not in snap or snap["mic_permission_granted"] not in [True, False, None]:
                snap["mic_permission_granted"] = None

            if not isinstance(snap.get("sound_settings"), dict):
                snap["sound_settings"] = get_default_sound_settings()

            if not isinstance(snap.get("language"), str) or not snap.get("language"):
                snap["language"] = constants.DEFAULT_UI_LANGUAGE

            if not isinstance(snap.get("preferred_audio_language"), str):
                snap["preferred_audio_language"] = constants.DEFAULT_PREFERRED_AUDIO_LANGUAGE
            else:
                snap["preferred_audio_language"] = snap["preferred_audio_language"].strip().lower()

            if not isinstance(snap.get("audio_output_device"), str):
                snap["audio_output_device"] = ""

            if not isinstance(snap.get("download_audio_format"), str) or snap["download_audio_format"].lower() not in ("mp3", "m4a", "opus", "flac", "wav"):
                snap["download_audio_format"] = "mp3"
            else:
                snap["download_audio_format"] = snap["download_audio_format"].lower()

            if not isinstance(snap.get("cookies_disabled"), bool):
                snap["cookies_disabled"] = False

            if not isinstance(snap.get("hotkey_config"), dict):
                snap["hotkey_config"] = {}

            if snap.get("search_mode") not in ["youtube", "ytmusic"]:
                snap["search_mode"] = "youtube"

            if not isinstance(snap.get("playback_bookmarks"), dict):
                snap["playback_bookmarks"] = {}
            total_bookmarks = sum(len(v) for v in snap["playback_bookmarks"].values() if isinstance(v, list))
            if total_bookmarks > constants.MAX_TOTAL_BOOKMARKS:
                keys_to_trim = list(snap["playback_bookmarks"].keys())
                while total_bookmarks > constants.MAX_TOTAL_BOOKMARKS and keys_to_trim:
                    key = keys_to_trim.pop(0)
                    b_list = snap["playback_bookmarks"].get(key, [])
                    num_in_key = len(b_list) if isinstance(b_list, list) else 0
                    del snap["playback_bookmarks"][key]
                    total_bookmarks -= num_in_key

            if snap.get("theme") not in [constants.THEME_LIGHT, constants.THEME_DARK]:
                snap["theme"] = constants.DEFAULT_THEME
            if not isinstance(snap.get("always_on_top"), bool):
                snap["always_on_top"] = False
            if not isinstance(snap.get("minimize_to_tray"), bool):
                snap["minimize_to_tray"] = False
            if not isinstance(snap.get("monitor_clipboard_for_urls"), bool):
                snap["monitor_clipboard_for_urls"] = False
            if not isinstance(snap.get("shuffle_mode"), bool):
                snap["shuffle_mode"] = False
            if snap.get("repeat_mode") not in [constants.REPEAT_MODE_NONE, constants.REPEAT_MODE_ONE, constants.REPEAT_MODE_ALL]:
                snap["repeat_mode"] = constants.REPEAT_MODE_NONE
            if not isinstance(snap.get("download_queue"), list):
                snap["download_queue"] = []

            if snap.get("nvda_verbosity") not in constants.NVDA_VERBOSITY_LEVELS.keys():
                snap["nvda_verbosity"] = constants.DEFAULT_NVDA_VERBOSITY
            if not isinstance(snap.get("last_run_version"), str):
                snap["last_run_version"] = "0.0.0"

            c_limit = snap.get("comment_fetch_limit")
            if isinstance(c_limit, int) and c_limit > 0:
                pass
            elif isinstance(c_limit, str) and (c_limit.lower() == "all" or (c_limit.isdigit() and int(c_limit) > 0)):
                snap["comment_fetch_limit"] = int(c_limit) if c_limit.isdigit() else "all"
            else:
                snap["comment_fetch_limit"] = constants.DEFAULT_COMMENT_FETCH_LIMIT

            preamp = snap.get("equalizer_preamp", constants.DEFAULT_PREAMP_PERCENT)
            if isinstance(preamp, (int, float)):
                snap["equalizer_preamp"] = max(constants.PREAMP_MIN_PERCENT, min(constants.PREAMP_MAX_PERCENT, int(preamp)))
            else:
                snap["equalizer_preamp"] = constants.DEFAULT_PREAMP_PERCENT

            if not (isinstance(snap.get("window_size"), list) and len(snap["window_size"]) == 2):
                snap["window_size"] = [800, 700]
            else:
                try:
                    snap["window_size"] = [max(400, int(v)) for v in snap["window_size"]]
                except (TypeError, ValueError):
                    snap["window_size"] = [800, 700]

            if not (isinstance(snap.get("window_position"), list) and len(snap["window_position"]) == 2):
                snap["window_position"] = [-1, -1]
            else:
                try:
                    snap["window_position"] = [int(v) for v in snap["window_position"]]
                except (TypeError, ValueError):
                    snap["window_position"] = [-1, -1]

            if not isinstance(snap.get("favorites"), list):
                snap["favorites"] = []
            if not isinstance(snap.get("enabled_features"), dict):
                snap["enabled_features"] = {}
            if not isinstance(snap.get("first_launch_completed"), bool):
                snap["first_launch_completed"] = False

            if not isinstance(snap.get("spatial_audio_enabled"), bool):
                snap["spatial_audio_enabled"] = False
            if not isinstance(snap.get("spatial_audio_preset"), str):
                snap["spatial_audio_preset"] = constants.DEFAULT_SPATIAL_PRESET
            for bkey, bdef in (
                ("auto_check_updates", True),
                ("lossless_mode", False),
                ("prefer_high_bitrate_audio", True),
                ("vocal_clarity_enabled", False),
                ("night_mode_enabled", False),
                ("nvda_ducking_enabled", False),
            ):
                if not isinstance(snap.get(bkey), bool):
                    snap[bkey] = bdef
            bb_val = snap.get("bass_boost", constants.DEFAULT_BASS_BOOST)
            if isinstance(bb_val, (int, float)):
                snap["bass_boost"] = max(constants.BASS_BOOST_MIN, min(constants.BASS_BOOST_MAX, int(bb_val)))
            else:
                snap["bass_boost"] = constants.DEFAULT_BASS_BOOST
            for skey, smin, smax, sdef in [
                ("spatial_audio_width", constants.SPATIAL_WIDTH_MIN, constants.SPATIAL_WIDTH_MAX, constants.DEFAULT_SPATIAL_WIDTH),
                ("spatial_audio_room_size", constants.SPATIAL_ROOM_MIN, constants.SPATIAL_ROOM_MAX, constants.DEFAULT_SPATIAL_ROOM),
                ("spatial_audio_depth", constants.SPATIAL_DEPTH_MIN, constants.SPATIAL_DEPTH_MAX, constants.DEFAULT_SPATIAL_DEPTH),
            ]:
                sval = snap.get(skey)
                if isinstance(sval, (int, float)):
                    snap[skey] = max(smin, min(smax, int(sval)))
                else:
                    snap[skey] = sdef

            # Keep caller dict updated with trimmed values without breaking references
            settings_data["search_results_cache"] = snap["search_results_cache"]
            settings_data["play_history"] = snap["play_history"]

            dir_name = os.path.dirname(settings_path)
            if dir_name:
                os.makedirs(dir_name, exist_ok=True)
            tmp_path = settings_path + ".tmp"
            with open(tmp_path, "w", encoding="utf-8") as f:
                json.dump(snap, f, indent=4, ensure_ascii=False)
                f.flush()
                os.fsync(f.fileno())

            replaced = False
            for attempt in range(12):
                try:
                    os.replace(tmp_path, settings_path)
                    replaced = True
                    break
                except (PermissionError, OSError):
                    time.sleep(0.02 * (attempt + 1))
            if not replaced:
                print("Error saving settings: Could not atomically replace settings file (file locked).")
                try:
                    if os.path.exists(tmp_path):
                        os.remove(tmp_path)
                except OSError:
                    pass
        except Exception as e:
            print(f"Error saving settings: {e}")


def get_effective_cookies_path(settings=None):
    """
    Returns a valid cookies file path if configured, or auto-detects
    any existing cookies.txt in the application directory unless explicitly disabled.
    """
    if settings and settings.get("cookies_disabled", False):
        return ""

    if settings:
        configured = settings.get("cookies_file_path", "").strip()
        if configured and os.path.isfile(configured):
            return configured

    settings_dir = os.path.dirname(get_settings_path())
    candidates = [
        path_utils.get_resource_path("cookies.txt"),
        path_utils.get_resource_path("www.youtube.com_cookies.txt"),
        os.path.join(settings_dir, "cookies.txt"),
        os.path.join(settings_dir, "www.youtube.com_cookies.txt"),
    ]
    for c in candidates:
        if c and os.path.isfile(c) and os.path.getsize(c) > 0:
            return c
    return ""
