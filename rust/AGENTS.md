# Tunevia Rust agent guide

This guide explains how Tunevia Rust is structured, which invariants must stay intact, and how to build or verify changes safely.

## Project layout

- `src/main.rs`: Windows entry point (`windows_subsystem = "windows"` in release builds).
- `src/core/constants.rs`: App metadata, limits, EQ presets, spatial presets, sound events, tab keys, and global hotkey IDs.
- `src/core/paths.rs`: Resource path resolver (`libs/`, `_internal/`, exe directory), portable mode check (`portable.dat` / `portable.txt`), `%APPDATA%/tunevia`, and VLC `plugins.dat` mtime sync.
- `src/core/i18n.rs`: GNU gettext `.mo` binary catalog loader supporting English (`en`) and Indonesian (`id`).
- `src/core/nvda.rs`: Dynamic FFI client for `nvdaControllerClient64.dll` / `32.dll`, verbosity filtering (`off`, `quiet`, `default`, `verbose`), braille output, non-blocking beep, and speech hook for Smart NVDA Audio Ducking.
- `src/core/settings.rs`: `AppSettings` loader and atomic writer compatible with Tunevia Python's `youtube_player_settings.json`. Unknown JSON fields are preserved via `#[serde(flatten)]`.
- `src/core/features.rs`: Feature registry, dependency resolution, and tab visibility gating.
- `src/core/playlists.rs`: Local `playlists.json` CRUD and listening history top-played calculator.
- `src/core/updater.rs`: GitHub releases check, semantic version comparison, SHA-256 verification, Zip-Slip safe extractor, and screen-reader release notes sanitizer.
- `src/core/utils.rs`: Duration/filesize formatting, filename sanitization, lyrics title cleaning, YouTube ID extraction, M3U/M3U8/PLS import and export, and Win32 clipboard helpers.
- `src/audio/dsp.rs`: 48 kHz 32-bit float `SpatialAudioProcessor` (mid-side stereo widener, 4-tap prime-spaced reverb ring buffer, 135 Hz low-pass bass boost, 200 Hz vocal clarity, smooth RMS loudness leveler, night mode peak limiter, mono sum, NVDA ducking, and C1 soft-clipper).
- `src/audio/winmm.rs`: Windows WinMM `waveOut` 32-bit IEEE float stereo output for the DSP callback pipeline.
- `src/audio/sound_fx.rs`: Background `rodio` mixer for UI sound effects in `sound/` with 50 ms per-event throttle and master/per-event volume scaling.
- `src/audio/vlc.rs`: Dynamic FFI binding to `libvlc.dll` and `libvlccore.dll`, including 10-band equalizer, audio device enumeration, video `HWND` attachment, and PCM callback routing to `SpatialAudioProcessor` -> `WinMmOutput`.
- `src/network/innertube.rs`: Direct YouTube and YouTube Music InnerTube search, related videos, channel videos, playlists, search suggestions, and pure-Rust `VISIONOS` (with 30-min session-cached `visitorData`, `IOS`/`ANDROID` fallback, `audio/mp4` preference, and bounded `&range=0-16383` probing) fast audio stream resolution.
- `src/network/stream_proxy.rs`: Lazily started loopback HTTP/1.1 Range proxy (`127.0.0.1:0`) that translates LibVLC byte-range requests into YouTube-native bounded `&range=` chunks (256 KiB first chunk, 1 MiB subsequent chunks) over keep-alive `reqwest` with a 16-entry LRU registry and 2-entry (512 KiB max) RAM head cache.
- `src/network/ytdlp.rs`: Single-flight stream resolver (pure-Rust InnerTube + local stream proxy for YouTube audio, serialized `yt-dlp.exe` fallback trying no-JS `visionos,web_safari,ios` first), single serial pure-Rust prebuffer worker, TurboStream 15-minute cache, chapters, comments, and FFmpeg audio download pipeline.
- `src/network/sponsorblock.rs`: SponsorBlock segment lookup and active-segment skip checks.
- `src/network/lyrics.rs`: LRCLIB lyrics lookup with cleaned track titles.
- `src/ui/app.rs`: Native Win32 main window, 10 tabs, menus, keyboard accelerators, global hotkeys, system tray, Light/Dark theme brushes, and 500 ms playback/StreamGuard/SponsorBlock/Sleep Timer tick.
- `src/ui/dialogs.rs`: Native Win32 modal dialogs (Command Palette, 10-Band Equalizer, Spatial Audio & DSP, list pickers, text viewer, input prompt) using `IsDialogMessageW` for full Tab and Escape keyboard navigation.
- `src/ui/state.rs`: `AppState` and `UiEvent` channel enum.
- `src/ui/win32_helpers.rs`: Win32 window, font, listbox, file dialog, and tray wrappers.

## Non-negotiable invariants

1. Never mutate Win32 controls from a background thread. Send a `UiEvent` through `mpsc::Sender<UiEvent>` and wake the UI thread with `PostMessageW(hwnd, WM_APP_EVENT, 0, 0)`.
2. Preserve native Win32 accessibility for NVDA. Every control must have a clear label, `WS_TABSTOP` when interactive, and logical Tab order. Every modal dialog must run through `IsDialogMessageW` so Tab cycles and Escape closes cleanly.
3. Keep `nvda_verbosity = "off"` completely silent. Never bypass `core::nvda::speak_with` to call the DLL directly.
4. Keep `youtube_player_settings.json` backward compatible. Always use `#[serde(default)]` on new fields in `AppSettings` and keep `#[serde(flatten)] pub extra: HashMap<String, Value>`.
5. Never block startup on VLC, network requests, or sound preloading. Initialize VLC and sound effects on background threads after the main window is shown.
6. Handle missing runtime binaries gracefully. If `libvlc.dll` is absent, enter degraded mode and display a clear status message instead of panicking.
7. Validate untrusted archive paths against Zip-Slip before extraction, and never shell-inject user-supplied URLs or filenames. Pass arguments to `yt-dlp.exe` via `Command::arg`.

## Runtime assets layout

When distributing `Tunevia.exe`, place these siblings next to the executable (or inside `libs/`):

- `libs/libvlc.dll`, `libs/libvlccore.dll`, `libs/plugins/`
- `libs/nvdaControllerClient64.dll` (and `32.dll` for 32-bit builds)
- `libs/ffmpeg.exe`
- `locales/id/LC_MESSAGES/messages.mo`
- `sound/*.wav`, `sound/*.mp3`
- `docs/readme_en.txt`, `docs/readme_id.txt`

`yt-dlp.exe` is auto-downloaded to `%APPDATA%/tunevia/yt-dlp.exe` (or `data/yt-dlp.exe` in portable mode) on first stream or download if not already present.

## Building and testing

Run unit tests:

```powershell
cargo test --manifest-path rust/Cargo.toml
```

Build the Windows release binary:

```powershell
cargo build --release --manifest-path rust/Cargo.toml
```

GitHub Actions compiles and tests on `windows-latest` via `.github/workflows/rust-build.yml` and uploads `Tunevia.exe` as a workflow artifact.

## Editing guidelines

- Prefer `std` and existing Win32 APIs over adding crates.
- Keep new UI text concise, direct, and free of machine-dump tags like `[download] [12/50]`.
- Add a focused unit test whenever you change DSP math, settings normalization, feature gating, playlist parsing, InnerTube JSON parsing, or updater logic.
- Test both Light and Dark themes when adding new Win32 controls so text contrast stays readable.
