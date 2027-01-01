# Tunevia

[Klik di sini untuk membaca README ini dalam Bahasa Indonesia](README.id.md)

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

## Privacy

Tunevia has no server of its own, no ads, and no tracking. Your settings, history, and playlists stay on your computer. If you sign in, Tunevia never sees your password, and your sign-in is stored encrypted on your computer too.

It only connects to what it needs: YouTube and Google to find and play videos, GitHub for updates and the download tool, SponsorBlock to find sponsor segments, and LRCLIB for lyrics. SponsorBlock receives the ID of the video you play, and you can turn it off in Settings.

## Disclaimer

- Tunevia is an independent project. It isn't made, sponsored, or endorsed by YouTube or Google. YouTube and YouTube Music are trademarks of Google LLC.
- The videos and music belong to the people who made them. Tunevia doesn't host or sell any of it.
- Please only download what you're allowed to keep, such as your own videos or ones whose owner gives permission. You're responsible for following [YouTube's Terms of Service](https://www.youtube.com/t/terms) and the laws where you live.
- Tunevia comes without any warranty. YouTube can change at any time, so something may stop working until I update the app.

If you own the rights to something in this repository and think it shouldn't be here, please [open an issue](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose) and I'll look into it.

## Helping out

You don't have to be a programmer to help. Reporting a bug, suggesting an idea, or improving the translation all make a difference. The [contributing guide](CONTRIBUTING.md) explains each of them step by step, including how to open your first pull request.

If something breaks, [tell me about it here](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose). The form asks for everything I need. If you found a security problem, please read the [security page](SECURITY.md) first.

If you want to build Tunevia yourself, you'll find that in the contributing guide too. The original Python version is archived in [legacy/](legacy/).

## Huge thanks

Tunevia stands on the work of many people who share what they make:

- **VideoLAN** for VLC, which plays the sound and video
- **FFmpeg** and **Gyan Doshi**, who makes the Windows version, for converting downloads
- **yt-dlp** and everyone who keeps it working, for downloads and for opening difficult videos
- **NV Access** and the **NVDA** community, for the screen reader that started all of this
- **SponsorBlock** and everyone who marks sponsor segments there
- **LRCLIB** for the lyrics
- **Pixabay** and its creators, for most of the sound effects

And thank you to everyone who tests Tunevia, sends bug reports, and tells their friends about it.

## License

Copyright (C) 2025-2027 Muhamad Alfian and the Tunevia contributors.

Tunevia is free and open source under the [GNU General Public License, version 3 or later](LICENSE). In short:

- You can use Tunevia for free, for anything you like.
- You can share it, look at how it works, and change it.
- If you share your own version, it has to stay open source under the same license, with its source code available.

That summary is only here to help, and the license itself is what counts. Tunevia 2.0.4 and earlier were released under the MIT License, and those versions keep it. The sound effects and the projects that come with Tunevia have their own licenses, which are listed in [licenses/README.txt](licenses/README.txt).
