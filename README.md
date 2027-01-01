# Tunevia

I built Tunevia as a Windows player for anyone who likes listening to YouTube with the keyboard close at hand. You can search for something, press Enter to play it, and keep listening while you move around Windows. I use native controls so the tabs, lists, and menus work with NVDA. Tunevia can also send speech and braille directly to NVDA, and you can choose how much it announces.

## Getting started

For a regular Windows installation, run the **Setup.exe** from the latest release. If you prefer to keep Tunevia in its own folder, extract the entire **Windows.zip** and open `Tunevia.exe` inside it. Keep the folders beside the executable together, since they contain the audio engine, translations, and other files Tunevia uses. [Download the latest release](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases/latest)

Tunevia keeps your settings, history, favorites, and playlists in `%APPDATA%\tunevia`. If you want those files to travel with the app, create an empty `portable.dat` or `portable.txt` next to `Tunevia.exe` before opening it. Tunevia will use the local `data/` folder.

If you're already using Tunevia, open **Help → Check for Updates…** and choose **Update Now**. Tunevia can download a smaller patch when one is available for your installed version. It reopens after applying a ZIP update, and Setup is also available for manual upgrades. [Browse all releases](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases)

## Finding something to play

I added YouTube and YouTube Music search, Discovery charts you can filter by country, and Radar for recommendations based on what you've been listening to. You can open video or playlist links directly, browse a channel by its `@handle`, or use **Start Radio** from a track's context menu. Radio can carry on with related videos once your current track finishes.

You can also sign in with your Google account in the My YouTube tab. It shows your recommendations, subscriptions, playlists, Watch Later, and watch history, and you can like videos or subscribe without leaving Tunevia. Sign-in uses the browser you already have, so Tunevia stays small.

The My YouTube tab also has an endless feed of Shorts, with or without signing in. Scroll with Up and Down, or turn on continuous scrolling and just listen.

Favorites and local playlists are there for things you want to come back to. The Up-Next Queue is handy when you already know what you want to hear next. History is searchable and can be exported as M3U or PLS. There are also lyrics, comments, chapters, bookmarks, a sleep timer, and a separate Video Player window.

## Listening and getting around

I built in a 10-band Equalizer with custom presets, Spatial Audio, and controls for bass, vocal clarity, and loudness. You can change playback speed, pick an output device or a language track when YouTube offers one, or turn on Lossless mode. Normal playback streams directly. Tunevia downloads `yt-dlp` when the Downloader or a playback fallback needs it.

- **Ctrl+1** through **Ctrl+9** and **Ctrl+0** switch tabs. **Ctrl+J** opens Shorts in My YouTube.
- **Enter** plays the selected item. **Shift+F10** or the **Applications** key opens its context menu.
- **Ctrl+K** opens the Command Palette. In Audio Player, **Space** plays or pauses and **T** reads the playback time.
- **Ctrl+E** opens the Equalizer, **Ctrl+Shift+Q** opens the queue, and **Ctrl+D** opens the Downloader.

Tunevia is available in English and Indonesian. For more shortcuts and settings, see the [English guide](docs/readme_en.txt) or [panduan Bahasa Indonesia](docs/readme_id.txt). I keep the release notes in the [English changelog](docs/changelog_en.txt) and [changelog Bahasa Indonesia](docs/changelog_id.txt).

## Building from source

From the repository root on Windows with Cargo installed:

```powershell
cargo test
cargo build --release
```

The [Windows build workflow](.github/workflows/rust-build.yml) also publishes a compiled executable as a CI artifact. See the [release guide](RELEASE.md) for the runtime files and packaging steps. The original Python version is archived in [legacy/](legacy/).

If something breaks, please include your Tunevia version and the steps to reproduce it. For a playback issue, the video link, timestamp, and whether you were in Audio Mode or the Video Player help me test the same situation. [Report an issue](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new)
