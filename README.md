# Tunevia

Tunevia is an accessible YouTube audio player for Windows with native controls, keyboard-first navigation, a 48 kHz real-time audio engine, and direct NVDA screen reader support.

## Features

- Keyboard-first Windows interface with 9 tabs (`Ctrl+1` through `Ctrl+9`), Command Palette (`Ctrl+K`), single-key Audio Player shortcuts (`Space`, `T`, `I`, `0`-`9`, arrow keys), native context menus (`Apps` / `Shift+F10`), and global media hotkeys (`Alt+Shift+...`).
- Direct NVDA speech and braille support via `nvdaControllerClient64.dll` with configurable verbosity (`off`, `quiet`, `default`, `verbose`) and Smart NVDA Audio Ducking (`Ctrl+Shift+D`).
- Direct YouTube streaming with local chunked buffering, fast seeking backed by a 2 MB sliding cache, multi-language Audio Track switching (13+ languages) with Preferred Audio Language support, and automatic fallback when needed.
- Real-time 48 kHz audio engine with a built-in 10-band Equalizer (`Ctrl+E`) and custom presets, Spatial Audio (`Ctrl+Shift+S` / `Ctrl+Shift+E`, including Subtle Air, Studio Wide, Concert Hall, 3D Headphones, and Ultra Wide), Bass Boost (`Ctrl+Shift+B`), Vocal Clarity (`Ctrl+Shift+V`), Night Mode (`Ctrl+Shift+N`), Mono (`Ctrl+M`), loudness normalization, playback speed (0.25x to 2.0x), custom audio output device selection, and Lossless Bit-Perfect bypass (`Ctrl+Shift+L`).
- YouTube and YouTube Music search with Search History and optional Live Search Suggestions, channel `@handle` browsing with Load More, Playlist URL loading, Related Videos, Discovery charts, multi-artist Radar, Radio mode, Favorites with Local Playlists management, searchable History with `.m3u` and `.pls` export, Up-Next Queue (`Ctrl+Shift+Q`), Bookmarks (`Ctrl+B`), Chapters (`Ctrl+H`, `Ctrl+[`, `Ctrl+]`), A-B Loop (`Ctrl+Shift+A`), Sleep Timer with fade-out (`Ctrl+Shift+Z`), SponsorBlock auto-skip, LRCLIB Lyrics with title-only search, Video Comments, Video Player window, YouTube Downloader (`Ctrl+D`) with batch links, Cancel Download, and Open Folder, Per-Event Sound Settings (12 UI sounds), Tab Management, First-Launch Onboarding presets, Light/Dark themes, System Tray menu, Portable Mode, built-in Update installer, and English/Indonesian UI.

## Running

1. Place `Tunevia.exe` in a folder containing `libs/` (`libvlc.dll`, `libvlccore.dll`, `plugins/`, `nvdaControllerClient64.dll`, `ffmpeg.exe`), `locales/`, `sound/`, and `docs/`.
2. Launch `Tunevia.exe`. Normal YouTube playback streams directly without spawning `yt-dlp`; if you use the Downloader or a fallback stream requires it, Tunevia downloads `yt-dlp.exe` automatically when not already installed.
3. Place an empty `portable.dat` or `portable.txt` file next to `Tunevia.exe` to store all settings and data in a local `data/` folder instead of `%APPDATA%\tunevia`.

## Building

From the repository root with Cargo installed:

```powershell
cargo test
cargo build --release
```

Or run `.github/workflows/rust-build.yml` on GitHub Actions to build and test on `windows-latest` and download the compiled `Tunevia.exe` artifact.

The previous Python (v1.x) source code is archived in `legacy/`.
