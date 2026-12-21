# Tunevia agent guide

This guide explains how the native Windows codebase in the repository root is structured (with the archived Python v1.x codebase kept in `legacy/`), which invariants must stay intact, and how to build or verify changes safely.

## Project layout

- `src/main.rs`: Windows entry point (`windows_subsystem = "windows"` in release builds).
- `src/core/constants.rs`: App metadata (`2.0.0`), limits, EQ presets, spatial presets, 12 sound events, 9 default tab keys (`youtube`, `discovery`, `radar`, `audio_player`, `history`, `favorites`, `lyrics`, `settings`, `help`), and global hotkey IDs.
- `src/core/paths.rs`: Resource path resolver (`libs/`, `_internal/`, exe directory), portable mode check (`portable.dat` / `portable.txt`), `%APPDATA%/tunevia`, and VLC `plugins.dat` mtime sync.
- `src/core/i18n.rs`: GNU gettext `.mo` binary catalog loader supporting English (`en`) and Indonesian (`id`).
- `src/core/nvda.rs`: Dynamic FFI client for `nvdaControllerClient64.dll` / `32.dll`, verbosity filtering (`off`, `quiet`, `default`, `verbose`), braille output, non-blocking beep, and speech hook for Smart NVDA Audio Ducking.
- `src/core/settings.rs`: `AppSettings` loader, atomic writer, and `save_settings_debounced` (350 ms coalesced background writer superseded by synchronous `save_settings`). Preserves unknown JSON fields via `#[serde(flatten)]` and strips removed legacy tabs such as `"stats"` from `tab_order` and `visible_tabs` on load.
- `src/core/features.rs`: Feature registry, dependency resolution, and tab visibility gating across the 9 active tabs (Stats and Open Local Audio are removed).
- `src/core/playlists.rs`: Local `playlists.json` CRUD used inside the Favorites tab (create, rename, delete, reorder, add/remove tracks, play all).
- `src/core/updater.rs`: GitHub releases check, semantic version comparison, SHA-256 verification, Zip-Slip safe extractor, and screen-reader release notes sanitizer.
- `src/core/utils.rs`: Duration/filesize formatting, filename sanitization, lyrics title cleaning, YouTube ID extraction, M3U/M3U8/PLS import and export, and Win32 clipboard helpers.
- `src/audio/dsp.rs`: Post-FIFO 48 kHz `S16N` DSP pipeline (`SpatialAudioProcessor`) with a built-in 10-band biquad Equalizer + preamp (`eq_preamp_gain` mapped `-12 dB..+12 dB`), mid-side stereo widener, 4-tap prime-spaced reverb ring buffer, 135 Hz low-pass bass boost, 200 Hz vocal clarity, smooth RMS loudness leveler, night mode peak limiter, mono sum, Smart NVDA Audio Ducking, and C1 soft-clipper. Runs right before audio output so EQ/Spatial/DSP toggles take effect in ~40-60 ms without restarting LibVLC or shifting playback timestamps.
- `src/audio/winmm.rs`: Windows WinMM `waveOut` (`WinMmOutput`) with 4 x 20 ms (`NUM_SLOTS = 4`, `SLOT_MS = 20`, `PREBUFFER_SLOTS = 2`, `MAX_FIFO_MS = 320`) event-driven slots, 32-bit IEEE float output with automatic 16-bit PCM fallback, and stereo hardware device matching (`match_device_index`).
- `src/audio/sound_fx.rs`: Background `rodio` mixer for all 12 UI sound effects in `sound/` with 50 ms per-event throttle and master/per-event volume scaling.
- `src/audio/vlc.rs`: Dynamic FFI binding to `libvlc.dll` and `libvlccore.dll`, audio device enumeration, video `HWND` attachment, 48 kHz `S16N` PCM callback routing into post-FIFO `SpatialAudioProcessor` -> `WinMmOutput`, and clean Lossless Bit-Perfect bypass when DSP is bypassed.
- `src/network/innertube.rs`: Direct YouTube and YouTube Music InnerTube search, Live Search Suggestions, related videos, `@handle` channel browsing with Load More, playlists, Discovery, and native `VISIONOS 1.02` (30-min session-cached `visitorData`, `IOS`/`ANDROID` fallback, `audio/mp4` preference, bounded `&range=0-16383` probe, and 13+ language audio track extraction with Preferred Audio Language selection) fast audio stream resolution.
- `src/network/stream_proxy.rs`: Lazily started loopback HTTP/1.1 Range proxy (`127.0.0.1:0`) translating open-ended LibVLC byte-range requests into YouTube-native bounded `&range=` chunks (256 KiB first chunk, 1 MiB subsequent chunks) over keep-alive `reqwest`, with a 16-entry LRU registry, 2-entry (512 KiB max) RAM head cache, and bounded 2 MiB (8 x 256 KiB) per-stream sliding seek cache.
- `src/network/ytdlp.rs`: Single-flight stream resolver (direct InnerTube + local stream proxy for YouTube audio, serialized `yt-dlp.exe` fallback trying no-JS `visionos,web_safari,ios` first), single serial prebuffer worker, TurboStream 15-minute cache, chapters, comments, and FFmpeg download pipeline.
- `src/network/sponsorblock.rs`: SponsorBlock segment lookup and active-segment skip checks.
- `src/network/lyrics.rs`: LRCLIB lyrics lookup supporting title-only search (blank artist allowed) with cleaned track titles.
- `src/ui/app.rs`: Native Win32 main window, 9 tabs (`Ctrl+1`..`Ctrl+9`), menus, keyboard accelerators, single-key Audio Player shortcuts, global hotkeys, system tray right-click menu, Light/Dark theme brushes, and 500 ms playback/StreamGuard/SponsorBlock/Sleep Timer tick.
- `src/ui/dialogs.rs`: Native Win32 modal and modeless dialogs (Command Palette, 10-Band Equalizer, Spatial Audio & DSP, Up-Next Queue Manager, Bookmarks Manager, Per-Event Sound Settings, Tab Management, First-Launch Onboarding, Downloader, Video Comments, list pickers, text viewer, input prompt) using `IsDialogMessageW` for full Tab and Escape keyboard navigation.
- `src/ui/state.rs`: `AppState` and `UiEvent` channel enum.
- `src/ui/win32_helpers.rs`: Win32 window, font, listbox, file/folder dialog, readonly multiline edit Tab-escape subclass, and tray wrappers.

## Non-negotiable invariants

1. Never mutate Win32 controls from a background thread. Send a `UiEvent` through `mpsc::Sender<UiEvent>` and wake the UI thread with `PostMessageW(hwnd, WM_APP_EVENT, 0, 0)`.
2. Preserve native Win32 accessibility for NVDA. Every control must have a clear label, `WS_TABSTOP` when interactive, and logical Tab order. Every modal dialog must run through `IsDialogMessageW` so Tab cycles and Escape closes cleanly, and read-only multiline edits must allow Tab to escape cleanly.
3. Keep `nvda_verbosity = "off"` completely silent. Never bypass `core::nvda::speak_with` to call the DLL directly.
4. Keep `youtube_player_settings.json` backward compatible. Always use `#[serde(default)]` on new fields in `AppSettings`, keep `#[serde(flatten)] pub extra: HashMap<String, Value>`, and use `save_settings_debounced` for frequent slider/toggle changes so rapid input never stalls the UI thread.
5. Never block startup on VLC, network requests, or sound preloading. Initialize VLC and sound effects on background threads after the main window is shown.
6. Handle missing runtime binaries gracefully. If `libvlc.dll` is absent, enter degraded mode and display a clear status message instead of panicking.
7. Validate untrusted archive paths against Zip-Slip before extraction, and never shell-inject user-supplied URLs or filenames. Pass arguments to `yt-dlp.exe` via `Command::arg`.
8. Keep user-facing UI strings and user docs free of "Rust Edition" / "Rust Native" branding; present the application simply as "Tunevia".

## Runtime assets layout

When distributing `Tunevia.exe`, place these siblings next to the executable (or inside `libs/`):

- `libs/libvlc.dll`, `libs/libvlccore.dll`, `libs/plugins/`
- `libs/nvdaControllerClient64.dll` (and `32.dll` for 32-bit builds)
- `libs/ffmpeg.exe`
- `locales/id/LC_MESSAGES/messages.mo`
- `sound/*.wav`, `sound/*.mp3`
- `docs/readme_en.txt`, `docs/readme_id.txt`, `docs/changelog_en.txt`, `docs/changelog_id.txt`

`yt-dlp.exe` is auto-downloaded to `%APPDATA%/tunevia/yt-dlp.exe` (or `data/yt-dlp.exe` in portable mode) on first download or fallback stream if not already present.

## Building and testing

Run unit tests:

```powershell
cargo test
```

Build the Windows release binary:

```powershell
cargo build --release
```

GitHub Actions compiles and tests on `windows-latest` via `.github/workflows/rust-build.yml` and uploads `Tunevia.exe` as a workflow artifact.

## Editing guidelines

- Prefer `std` and existing Win32 APIs over adding crates.
- Keep new UI text concise, direct, and free of machine-dump tags like `[download] [12/50]`.
- Add a focused unit test whenever you change DSP math, settings normalization, feature gating, playlist parsing, InnerTube JSON parsing, stream proxy caching, or updater logic.
- Test both Light and Dark themes when adding new Win32 controls so text contrast stays readable.
