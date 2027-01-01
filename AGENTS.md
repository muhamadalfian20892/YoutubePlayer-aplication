# Tunevia Agent Guide

This guide explains how the Tunevia native Windows codebase in the repository root is structured (with the archived Python v1.x codebase kept in `legacy/`), which architectural invariants and platform pitfalls must stay intact, and how to build, localize, test, and release changes safely.

## Project Layout

### Rust Application (`Cargo.toml`, `build.rs`, `tunevia.manifest`, `src/`)
- `build.rs` & `tunevia.manifest`: Embeds Windows Common Controls v6 and Per-Monitor DPI manifest into `Tunevia.exe`.
- `src/main.rs`: Windows entry point (`windows_subsystem = "windows"` in release builds).
- `src/core/constants.rs`: App metadata (`2.0.0`), limits, EQ presets, spatial presets, 12 sound events, 10 default tab keys (`youtube`, `discovery`, `radar`, `audio_player`, `history`, `favorites`, `lyrics`, `settings`, `help`, `account`), and global hotkey IDs.
- `src/core/paths.rs`: Resource path resolver (`libs/`, `_internal/`, exe directory), portable mode check (`portable.dat` / `portable.txt`), `%APPDATA%/tunevia`, VLC `plugins.dat` mtime sync, and `cleanup_legacy_pyinstaller_internal()` (safely deletes leftover v1.7.5 PyInstaller `_internal/` on startup after verifying non-symlink, root runtime files, and >=2 PyInstaller fingerprints).
- `src/core/i18n.rs`: GNU gettext `.mo` binary catalog loader (`t("...")`) supporting English (`en`) and Indonesian (`id`).
- `src/core/nvda.rs`: Dynamic FFI client for `nvdaControllerClient64.dll` / `32.dll`, verbosity filtering (`off`, `quiet`, `default`, `verbose`), braille output, and non-blocking beep.
- `src/core/settings.rs`: `AppSettings` loader, atomic writer, and `save_settings_debounced` (350 ms coalesced background writer superseded by synchronous `save_settings`). Preserves unknown JSON fields via `#[serde(flatten)]` and strips removed legacy tabs such as `"stats"` from `tab_order` and `visible_tabs`, plus the keys of removed features (`night_mode_enabled`, `nvda_ducking_enabled`), on load.
- `src/core/features.rs`: Feature registry, dependency resolution, and tab visibility gating across the 10 active tabs (Stats and Open Local Audio are intentionally removed).
- `src/core/playlists.rs`: Local `playlists.json` CRUD used inside the Favorites tab (create, rename, delete, reorder, add/remove tracks, play all).
- `src/core/updater.rs`: GitHub Releases check, semantic version comparison, `pick_release_asset()` (prefers `.zip` over `.exe` with case-insensitive `.sha256` matching), SHA-256 verification, Zip-Slip safe extractor with single top-level `Tunevia/` unwrapping, `robocopy /E` swap script preserving user files (`portable.dat`, `portable.txt`, `youtube_player_settings.json`, `playlists.json`, `cookies.txt`, `www.youtube.com_cookies.txt`, `data/`), `.exe` direct installer launch, and screen-reader release notes sanitizer.
- `src/core/utils.rs`: Duration/filesize formatting, filename sanitization, lyrics title cleaning, YouTube ID extraction, M3U/M3U8/PLS import and export, and Win32 clipboard helpers.
- `src/audio/dsp.rs`: Post-FIFO 48 kHz `f32` DSP pipeline (`SpatialAudioProcessor`) with a built-in 10-band DF2T biquad Equalizer + preamp (`eq_preamp_gain` mapped `-12 dB..+12 dB`), mid-side stereo widener, 4-tap prime-spaced reverb ring buffer, 135 Hz low-pass bass boost, 200 Hz vocal clarity, smooth RMS loudness leveler, mono sum, LibVLC-matched cubic volume curve, and C1 soft-clipper. Runs right before audio output so EQ/Spatial/DSP toggles take effect in ~40-60 ms without restarting LibVLC or shifting playback timestamps.
- `src/audio/winmm.rs`: Windows WinMM `waveOut` (`WinMmOutput`) with `CALLBACK_EVENT` event-driven 4 x 20 ms slots (`NUM_SLOTS = 4`, `SLOT_MS = 20`, `PREBUFFER_SLOTS = 2`, `MAX_FIFO_MS = 320`), 32-bit IEEE float output with automatic 16-bit PCM fallback, post-FIFO DSP processing, and stereo hardware device matching (`match_device_index`).
- `src/audio/sound_fx.rs`: Background `rodio` mixer for all 12 UI sound effects in `sound/` with 50 ms per-event throttle and master/per-event volume scaling.
- `src/audio/vlc.rs`: Dynamic FFI binding to `libvlc.dll` and `libvlccore.dll`, serialized `vlc-ctrl` command worker, audio device enumeration, video `HWND` attachment, 48 kHz `S16N` PCM `amem` callback routing into `SpatialAudioProcessor` -> `WinMmOutput`, safe player recreation on DSP <-> Lossless/Video transitions, and WASAPI post-play volume enforcement.
- `src/network/innertube.rs`: Direct YouTube and YouTube Music InnerTube search (with gzip + retry), Live Search Suggestions, related videos, `@handle` channel browsing with Load More, playlists (`lockupViewModel` + legacy renderers), Discovery, `VISIONOS 1.02` fast audio resolution (session-cached `visitorData` that is replaced when YouTube refuses the end of a stream and kept for 12 hours once verified, `IOS`/`ANDROID` fallback, `audio/mp4` preference, last-16-KiB playability check in parallel with the head prefetch, 13+ language audio track extraction + HLS `#EXT-X-MEDIA` fallback), and direct Video Player resolution (separate `VISIONOS` H.264 up to 360p + AAC, or muxed `ANDROID` `video/mp4`).
- `src/network/tv_account.rs`: Default Google sign-in with a device code approved in the user's normal browser, TV-client (`TVHTML5`) requests with a bearer token, and parsers for TV pages. The client ID and secret are read from `youtube.com/tv` at sign-in and never hard-coded. The session (`account-tv.dat`) is DPAPI-encrypted.
- `src/network/account.rs`: Account entry point. Uses `tv_account.rs` when signed in that way, or else the browser session (`account.dat`, DPAPI-encrypted). Covers Home, Subscriptions, Watch Later, Liked Videos, Watch History, playlists, and channels, plus rating, saving, subscribing, and watch history sync. Also requests restricted videos as the TV app (`request_video`).
- `src/network/shorts.rs`: The endless Shorts feed (`reel/reel_item_watch`, then `reel/reel_watch_sequence`), personal when signed in. `Loader` reads the feed on one thread, and three others keep the next 8 Shorts resolved with their first 256 KiB in memory. Do not wait for whole Shorts, because that takes up to 15 seconds each on slow connections. Shorts that need the slow fallbacks are skipped.
- `src/network/player_script.rs`: Unlocks the streams of restricted videos by running YouTube's player script with the yt-dlp EJS solver (`src/network/solver/`, kept exactly as released) in a hidden, offline window of the installed browser. Never needs Node.js. The analysed player is cached in `player/`, and a newer solver is fetched from the official releases (SHA-256 checked) when the bundled one fails.
- `src/network/browser.rs`: Finds the installed Edge, Chrome, or Brave, and controls it without a window over the DevTools protocol.
- `src/network/browser_login.rs`: Google sign-in through the user's default browser (Chrome, Edge, or Brave, otherwise whichever is installed) with a separate profile per browser (`signin-browser/`). Cookies are read with a short headless run over the DevTools protocol. No WebView or browser component is shipped.
- `src/network/stream_proxy.rs`: Lazily started loopback HTTP/1.1 Range proxy (`127.0.0.1:0`) translating open-ended LibVLC byte-range requests into YouTube-native bounded `&range=` chunks (256 KiB first chunk, 1 MiB subsequent chunks) over keep-alive `reqwest`, with a 32-entry LRU registry, 4-entry RAM head cache (128 KiB prefetch), 16 preloaded Shorts (256 KiB each), and a bounded 4 MiB (16 x 256 KiB) sliding seek cache. Each connection downloads on its own `stream-proxy-fetch` thread into a bounded 2 MiB read-ahead buffer, remembers redirect targets, and resolves a new URL for the same bytes when YouTube refuses or stops answering the current one.
- `src/network/ytdlp.rs`: Single-flight stream resolver (direct InnerTube + local stream proxy for normal YouTube VODs with zero child process spawns, serialized `yt-dlp.exe` fallback trying no-JS `visionos,web_safari,ios` first), single serial pure-Rust prebuffer worker, signed-in account playback and downloads for restricted videos (`ERR_NEEDS_ACCOUNT` from `innertube.rs`, resolved by `resolve_audio_with_account` / `resolve_video_with_account`; `yt-dlp.exe` with cookies through standard input is only a second choice when a JS runtime happens to be installed), TurboStream 15-minute cache, chapters, comments, cancellable FFmpeg download pipeline (`download_media_cancellable`), and hardened `yt-dlp.exe` self-updater (`Accept-Encoding: identity` + PE header/size validation).
- `src/network/sponsorblock.rs`: SponsorBlock segment lookup and active-segment skip checks.
- `src/network/lyrics.rs`: LRCLIB lyrics lookup supporting title-only search ("I don't know artist name" candidate picker) with cleaned track titles.
- `src/ui/app.rs`: Native Win32 main window (`Rc<MainUi>`), 10 tabs (`Ctrl+1`..`Ctrl+9`, `Ctrl+0`; `Ctrl+J` opens Shorts inside My YouTube) using custom `"TuneviaTabPanel"` containers, menus, keyboard accelerators, Enter-to-play + `WM_CONTEXTMENU`, single-key Audio Player shortcuts (`Space`, `T`, `I`, `0`-`9`, arrows), global hotkeys, `TuneviaVideoWindow`, system tray right-click menu, Light/Dark theme brushes, and 500 ms playback/StreamGuard/SponsorBlock/Sleep Timer tick.
- `src/ui/app/account_tab.rs`: My YouTube tab (`account`), its context submenu, menu commands, and account events.
- `src/ui/app/shorts_panel.rs`: Shorts inside the My YouTube tab, selected in its Show box and usable without an account: the scrolling panel, its keys, looping, and continuous scrolling. `AppState::is_short` marks a track started here, which stays out of History and repeats or scrolls on when it ends. A 50 ms timer notices the end.
- `src/ui/dialogs.rs`: Native Win32 modal and modeless dialogs (Command Palette, 10-Band Equalizer with custom presets, Spatial Audio & DSP, Up-Next Queue Manager, Bookmarks Manager, Per-Event Sound Settings, Tab Management, First-Launch Onboarding, Downloader, Search History, Video Comments, list pickers, text viewer, input prompt) driven by `IsDialogMessageW` for full Tab and Escape keyboard navigation.
- `src/ui/state.rs`: `AppState` and `UiEvent` channel enum.
- `src/ui/win32_helpers.rs`: Win32 window, font, listbox, file/folder dialog, `subclass_readonly_multiline_edit` (Tab-escape subclass), and tray wrappers.

### Packaging, Assets, Localization, and Archive
- `installer/Tunevia.iss`: Inno Setup 6.2.2+ installer script (`#if VER >= 0x06030000` switches `x64compatible` vs `x64`, `PrivilegesRequired=lowest` + `dialog`, `lzma2/ultra64`, `[InstallDelete]` removes legacy `{app}\_internal`).
- `build_release.ps1`: Windows PowerShell 5.1 release packager generating `dist/Tunevia-v<ver>-Windows.zip`, `dist/Tunevia-v<ver>-Setup.exe`, and BOM-free `.sha256` files.
- `LICENSE`, `licenses/`: The license of Tunevia, credits, and the licenses of everything that ships with it. `build_release.ps1` packs them as `LICENSE.txt` and `licenses/`.
- `README.md`, `README.id.md`, `CONTRIBUTING.md`, `CONTRIBUTING.id.md`, `SECURITY.md`: Pages for people on GitHub. Keep the English and Indonesian versions the same.
- `RELEASE.md`: Full release packaging, 1.7.5 upgrade path, and `gh release create` guide.
- `.github/workflows/rust-build.yml`: GitHub Actions CI (`windows-latest`) running `cargo test --verbose`, `cargo build --release --target x86_64-pc-windows-msvc`, and uploading `Tunevia-Rust-Windows-x64`.
- `locales/id/LC_MESSAGES/messages.po` & `messages.mo`: Bahasa Indonesia gettext catalog (100% UI string coverage).
- `docs/`: User guides and changelogs (`readme_en.txt`, `readme_id.txt`, `changelog_en.txt`, `changelog_id.txt`), plus `changelog/en.txt`.
- `sound/`: 12 UI earcon audio files (`.wav` / `.mp3`).
- `libs/`: Tracked `nvdaControllerClient32.dll` and `nvdaControllerClient64.dll`; gitignored runtime binaries (`libvlc.dll`, `libvlccore.dll`, `plugins/`, `ffmpeg.exe`) live here locally.
- `legacy/`: Archived Python v1.x codebase (`wxPython` + `python-vlc` + PyInstaller). Keep as historical reference only; do not add new features there.

## Non-Negotiable Invariants

1. **UI thread isolation**: Never mutate Win32 controls from a background thread. Send a `UiEvent` through `mpsc::Sender<UiEvent>` and wake the UI thread with `PostMessageW(hwnd, WM_APP_EVENT, 0, 0)`.
2. **Win32 re-entrancy safety**: Never hold a `RefCell` borrow across any Win32 call (`SetWindowTextW`, `ShowWindow`, `SendMessageW`, etc.) because Windows synchronously re-enters `wnd_proc` (e.g. `WM_CTLCOLORSTATIC`). Access UI state through `Rc<MainUi>` (`current_ui()`) and keep theme flags lock-free (`is_dark: Cell<bool>`).
3. **Native Win32 accessibility for NVDA**:
   - Every interactive control must have a clear label, `WS_TABSTOP`, and logical Tab order.
   - Tab container panels MUST use the custom `"TuneviaTabPanel"` class (never `"STATIC"`, which makes NVDA read all child controls as one wall of text). Clear `WS_EX_CONTROLPARENT` on hidden panels and restore it on the active panel.
   - Every modal dialog must pump `IsDialogMessageW` so Tab cycles and Escape closes cleanly.
   - Every read-only multiline `EDIT` box must apply `subclass_readonly_multiline_edit` (`WM_GETDLGCODE` returning `DLGC_WANTARROWS` without `DLGC_WANTTAB`) so Tab escapes cleanly.
4. **Silent `nvda_verbosity = "off"`**: Never bypass `core::nvda::speak_with` to call the NVDA DLL directly.
5. **Settings compatibility & responsiveness**: Always use `#[serde(default)]` on new fields in `AppSettings`, keep `#[serde(flatten)] pub extra: HashMap<String, Value>`, and use `save_settings_debounced` for frequent slider/toggle changes so rapid input never stalls the UI thread.
6. **Non-blocking startup & graceful degradation**: Never block startup on VLC, network requests, sound preloading, or `_internal/` cleanup. Run those on background threads after `ShowWindow`. If `libvlc.dll` is absent, enter degraded mode and display a clear status message instead of panicking.
7. **Security**: Never write account cookies or tokens to disk unencrypted, never log them, and send them only to `youtube.com` hosts. Validate untrusted archive paths against Zip-Slip before extraction, never delete symlinks during `_internal/` cleanup, and never shell-inject user-supplied URLs or filenames (pass arguments to `yt-dlp.exe` via `Command::arg`).
8. **Branding**: Keep user-facing UI strings, `README.md`, and `docs/readme_*.txt` free of "Rust Edition" / "Rust Native" branding; present the application simply as "Tunevia". Window titles and the About window show only the name and version, and the author is named only in the README files.
9. **License**: Tunevia is `GPL-3.0-or-later`, because it ships GPL parts of VLC and FFmpeg. Do not add code, libraries, or sounds without a compatible license and a known origin. `licenses/README.txt` lists everything that ships with the app, and CI regenerates `licenses/components.txt` from the crates with `licenses/collect.ps1`.

## Critical Platform & Engine Gotchas

- **LibVLC 3.x `amem` PCM format**: LibVLC `amem` callbacks on Windows ALWAYS deliver 16-bit signed little-endian stereo PCM (`"S16N"`, 4 bytes/frame), even if `"FL32"` is requested. Always decode `i16 -> f32` before feeding `SpatialAudioProcessor`. Treating the callback buffer as `f32` causes loud static noise and access violations (`0xC0000005`) in `VCRUNTIME140.dll`.
- **LibVLC callback teardown**: Once `libvlc_audio_set_callbacks` is bound on a `libvlc_media_player_t`, passing `NULL` callbacks does not reliably detach `amem` (audio goes silent). Switching between DSP (`amem` -> `WinMmOutput`) and Lossless Bit-Perfect or Video output MUST stop the old player, drain callbacks, recreate `libvlc_media_player_t`, re-apply `SetHwnd` if video is active, and re-apply WASAPI volume after playback starts.
- **Zero-restart EQ/DSP**: Never use `libvlc_media_player_set_equalizer` for EQ changes (it triggers `aout_Restart` and causes playback timestamp jumps). Keep all 10 EQ bands, preamp, spatial, and DSP filters inside `SpatialAudioProcessor` post-FIFO in `winmm.rs`.
- **YouTube GVS throttling & PO-token boundary**: Open-ended `Range: bytes=0-` requests are throttled to ~25 KB/s by YouTube, and `IOS` client streams can return HTTP 403 at byte 262,144. `VISIONOS` sessions can also land in an experiment that serves about the first 1 MiB (~65 s of 128 kbps audio) and returns 403 for the rest of every normal video. This is decided by `visitorData`, so probe the **end** of the stream and replace `visitorData` when it is refused instead of falling back to `yt-dlp.exe`. Keep `VISIONOS 1.02` + session-cached `visitorData`, and route playback through `stream_proxy.rs` bounded `&range=` chunks so normal VODs never spawn `yt-dlp.exe` or `node.exe`.
- **Never drain a YouTube response at playback speed**: Holding an upstream response open while LibVLC plays makes requests hit their deadline every few seconds, and after a few minutes of reconnects YouTube stops answering that URL (playback in v2.0.3 went silent for ~43 s around minute 5). Request a chunk only when the read-ahead buffer has room for all of it, and read it at full speed.
- **YouTube's default audio can be a dub**: `audioIsDefault` and HLS `DEFAULT=YES` follow the listener's language. `ANDROID` and `IOS` mark the automatic English dub of an Indonesian video as the default. Find the original with `audio_kind` (`acont=original` in the URL's `xtags`, or a track ID ending in `.4`), and apply the user's choice in `UiEvent::StreamResolved`, because Shorts and renewed streams are resolved without it.
- **Never depend on one YouTube playlist or page**: Playlists and `FEmusic_*` pages disappear without notice (Discovery's New Releases loaded 0 tracks for this reason). Use `first_with_tracks` with several sources and end with a normal search.
- **Playback before LibVLC is ready**: A track can resolve before `VlcEngine::init` finishes on slow machines. `waiting_for_engine` keeps it and plays it on `VlcReady`; do not report an error while `vlc_error` is `None`.
- **HTTP decoding**: Keep `reqwest`'s `"gzip"` feature enabled (with retry in `innertube.rs`) to avoid `"Invalid search response: error decoding response body"`, and keep `Accept-Encoding: identity` when downloading `yt-dlp.exe` binaries.

## Localization & Documentation

- Wrap all user-facing strings in `t("...")` (`src/core/i18n.rs`). For text with values use `tf("Added {} to {}", &[&title, &name])`, never `format!("...")`, because a formatted string is never found in the catalog.
- When adding or modifying UI strings, update `locales/id/LC_MESSAGES/messages.po` and recompile `locales/id/LC_MESSAGES/messages.mo` so Bahasa Indonesia stays at 100% coverage.
- Language switches in Settings must refresh both active UI controls and the Win32 menu bar.
- Keep user-facing changelogs (`docs/changelog_en.txt`, `docs/changelog_id.txt`, `changelog/en.txt`) in the personal, tab-indented narrative style used for v2.0.0.

## Runtime Assets Layout

When distributing `Tunevia.exe`, place these siblings next to the executable:

- `libs/libvlc.dll`, `libs/libvlccore.dll`, `libs/plugins/`
- `libs/nvdaControllerClient64.dll` (and `32.dll` for 32-bit builds)
- `libs/ffmpeg.exe`
- `locales/id/LC_MESSAGES/messages.mo`
- `sound/*.wav`, `sound/*.mp3`
- `docs/readme_en.txt`, `docs/readme_id.txt`, `docs/changelog_en.txt`, `docs/changelog_id.txt`
- `changelog/en.txt`

`yt-dlp.exe` is auto-downloaded to `%APPDATA%/tunevia/yt-dlp.exe` (or `data/yt-dlp.exe` in portable mode) on first download or fallback stream if not already present.

## Building, Testing, and Releasing

### Unit Tests & Binary Build
If Cargo is installed locally:

```powershell
cargo test
cargo build --release
```

If working on a low-spec Windows machine without a local Rust toolchain, push to GitHub and let `.github/workflows/rust-build.yml` run `cargo test --verbose` and `cargo build --release --target x86_64-pc-windows-msvc` on `windows-latest`, then download `Tunevia-Rust-Windows-x64` via `gh run download`.

### Live GUI Verification (Required After Updates)
Unit tests and CI compilation alone are not enough. After any meaningful change to UI, audio/DSP, streaming, localization, settings, or packaging, download or build the updated `Tunevia.exe` and verify it live against the real running Windows GUI before finishing:

1. **Isolate user data and keep tests silent**:
   - Point `APPDATA` to a fresh temporary directory so the user's real settings, favorites, history, playlists, and cookies are never touched.
   - Pre-seed `<temp APPDATA>\tunevia\youtube_player_settings.json` with `"nvda_verbosity": "off"`, `"sound_effects_enabled": false`, `"auto_fetch_lyrics": false`, and `"onboarding_completed": true` (add `"language": "id"` when verifying Bahasa Indonesia).
2. **Drive and inspect live Win32 controls programmatically**:
   - Control and inspect the running `Tunevia.exe` using Windows UI Automation (`System.Windows.Automation` in PowerShell) and/or Win32 P/Invoke (`FindWindowW`, `EnumChildWindows`, `GetWindowTextW`, `SendMessageW`/`PostMessageW`, `WM_COMMAND`, `LB_GETCOUNT`/`LB_GETTEXT`, `TCM_GETCURSEL`, `IsWindowVisible`), or desktop/NVDA MCP tools when available.
   - Verify the scenarios touched by your change on the live app:
     - **Startup & clean exit**: Main window (`Tunevia v...`) appears, audio engine reports ready, stays responsive with 0 crashes, and exits cleanly via `CloseMainWindow()` (exit code `0`).
     - **Navigation & accessibility**: `Ctrl+1`..`Ctrl+9` and `Ctrl+0` tab switching updates the visible `"TuneviaTabPanel"` (hidden panels have `WS_EX_CONTROLPARENT` cleared), Tab cycles cleanly and escapes read-only multiline `EDIT` boxes, and dialogs close cleanly with `Escape`.
     - **YouTube search, playback & resource usage**: Entering a search query populates results, starting a normal YouTube VOD advances playback position smoothly with `0` spawned `yt-dlp.exe` or `node.exe` child processes, and RAM/CPU stay low (~20-50 MB Working Set).
     - **Audio/DSP & hotkeys**: Toggling EQ, Spatial Audio (`Ctrl+Shift+S`), Lossless (`Ctrl+Shift+L`), volume, seeking, and play/pause (`Alt+Shift+P`) responds immediately without UI freezes or playback timestamp jumps.
     - **Localization**: When UI strings change, launch with `"language": "id"` and verify live window/control/menu labels are translated with no untranslated English leaks.
3. **Clean up afterward**:
   - Terminate any test `Tunevia.exe` processes and delete all temporary `APPDATA` and scratch directories when done.

### Release Packaging & Publishing
1. Place the verified release `Tunevia.exe` at `Tunevia.exe` or `dist\Tunevia.exe`.
2. Run `.\build_release.ps1` (Windows PowerShell 5.1 + Inno Setup 6) to build `dist\Tunevia-v<ver>-Windows.zip`, `dist\Tunevia-v<ver>-Setup.exe`, and their BOM-free `.sha256` files.
3. Verify hashes and test both an Inno Setup silent install/uninstall and a simulated ZIP `robocopy` upgrade over a mock `_internal/` folder.
4. Publish all 4 assets together to GitHub Releases using only the current version's section from `docs\changelog_en.txt` as the release notes (see `RELEASE.md`). Both v1.7.5 and v2.0.0 in-app updaters depend on the `.zip` + `.sha256` pair being attached.

## Editing Guidelines

- Prefer `std` and existing Win32 APIs over adding crates.
- Keep new UI text concise, direct, and free of machine-dump tags like `[download] [12/50]`.
- Add a focused unit test whenever you change DSP math, settings normalization, feature gating, playlist parsing, InnerTube JSON parsing, stream proxy caching, `_internal/` cleanup, or updater logic.
- Test both Light and Dark themes when adding new Win32 controls so text contrast stays readable.
