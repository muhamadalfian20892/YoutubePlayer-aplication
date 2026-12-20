# Tunevia (Rust Native Win32 Edition)

Tunevia is an accessible YouTube and local audio player for Windows, built in Rust with native Win32 controls, LibVLC FFI, a 48 kHz 32-bit float DSP engine, and direct NVDA Controller Client support.

## Features

- Native Win32 interface designed for keyboard navigation and NVDA screen readers, with 10 tabs, Command Palette (`Ctrl+K`), local shortcuts, and global media hotkeys (`Alt+Shift+...`).
- Direct `nvdaControllerClient64.dll` speech and braille feedback with configurable verbosity (`off`, `quiet`, `default`, `verbose`) and Smart NVDA Audio Ducking (`Ctrl+Shift+D`).
- 48 kHz 32-bit float DSP pipeline in pure Rust: Spatial Audio stereo widener and room processor (`Ctrl+Shift+S` / `Ctrl+Shift+E`), 135 Hz Bass Boost (`Ctrl+Shift+B`), Vocal Clarity (`Ctrl+Shift+V`), Night Listening limiter (`Ctrl+Shift+N`), Mono toggle (`Ctrl+M`), and smooth RMS loudness normalization.
- 10-band Equalizer (`Ctrl+E`), custom audio output device selector, playback speed control (0.5x to 2.0x), and Lossless Bit-Perfect bypass (`Ctrl+Shift+L`) for local FLAC, WAV, AIFF, WavPack, APE, and ALAC files (`Ctrl+O`).
- Direct YouTube and YouTube Music InnerTube search, related videos, channel video browser, Discovery charts, Radar recommendations, TurboStream 15-minute stream caching, StreamGuard playback watchdog, SponsorBlock auto-skip, Chapters (`Ctrl+H`, `Ctrl+[`, `Ctrl+]`), Bookmarks (`Ctrl+B`), A-B Loop (`Ctrl+Shift+A`), Sleep Timer with fade-out (`Ctrl+Shift+Z`), Up-Next Queue (`Ctrl+Shift+Q`), LRCLIB Lyrics, Downloader (`Ctrl+D`), Video Player window, System Tray, Light/Dark themes, Portable Mode, and Bilingual English/Indonesian UI.

## Running

1. Place `Tunevia.exe` in a folder containing `libs/` (`libvlc.dll`, `libvlccore.dll`, `plugins/`, `nvdaControllerClient64.dll`, `ffmpeg.exe`), `locales/`, `sound/`, and `docs/`.
2. Launch `Tunevia.exe`. On first YouTube playback or download, Tunevia downloads `yt-dlp.exe` automatically if it is not already installed.
3. Place an empty `portable.dat` or `portable.txt` file next to `Tunevia.exe` to store all settings and data in a local `data/` folder instead of `%APPDATA%\tunevia`.

## Building

Locally with Rust installed:

```powershell
cargo test --manifest-path rust/Cargo.toml
cargo build --release --manifest-path rust/Cargo.toml
```

Or trigger the GitHub Actions workflow `.github/workflows/rust-build.yml` to build and test on `windows-latest` and download the compiled `Tunevia.exe` artifact.
