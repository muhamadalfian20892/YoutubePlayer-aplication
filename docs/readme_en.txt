T U N E V I A
=============

Version: 2.1.0
Author: Muhamad Alfian


HELLO AND WELCOME
-----------------
Hey there. I'm Muhamad Alfian, the guy who spends way too much time coding this project. Thank you for downloading Tunevia. I want to take some time to properly explain what this program is, why I built it, and how everything inside it actually works.

I am totally blind, and I rely on a screen reader called NVDA to use my computer every single day. I started making Tunevia because I was getting really annoyed with using regular web browsers to listen to YouTube. Browsers eat up so much RAM, the tabs get lost when you have fifty things open, and the web interfaces are a nightmare for screen reader users when you just want to listen to music in the background while you work.

So, I decided to build a dedicated desktop program myself. The goal was simple: make something that connects directly to YouTube and YouTube Music, loads fast, plays audio without loading heavy video files unless you want to, and is 100 percent accessible using just a keyboard.

This readme file is long because I want to explain every part of the program to you. I want you to know what every button does and how the system works behind the scenes.


BEFORE YOU START: THE SETUP
---------------------------
Tunevia 2.0.0 is a standalone native Windows desktop application, so you do not need to install Python or any extra runtime packages to run it. It typically uses around 20 to 38 MB of RAM while playing audio.

First, Tunevia uses the VLC Media Player engine to decode audio and video. You do not need to install VLC on your computer, because the required VLC files sit right inside the 'libs' folder next to Tunevia.exe.

Second, normal YouTube audio playback now streams directly through Tunevia's built-in streaming engine with local chunked buffering. That means you do not have to wait for external yt-dlp or Node processes to launch every time you play a song, and tracks usually start in under a second.

Third, Tunevia still uses yt-dlp (alongside ffmpeg.exe in 'libs') for the Downloader window and as an automatic fallback if a specific YouTube video needs extra handling. You do not have to install yt-dlp yourself; Tunevia downloads yt-dlp.exe automatically when needed.

Finally, if you want to keep Tunevia completely portable on a USB drive or inside one folder, create an empty file named 'portable.dat' or 'portable.txt' right next to Tunevia.exe. Tunevia will store all settings, history, favorites, and playlists in a local 'data' folder instead of '%APPDATA%\tunevia'.


THE MAIN INTERFACE
------------------
When you open Tunevia, you see a classic, clean Windows interface with 10 tabs across the top. You can click any tab with the mouse, or hold Control and press 1 through 9 (`Ctrl + 1` to `Ctrl + 9`) to jump straight to that tab. Control and 0 (`Ctrl + 0`) opens the tenth, and `Ctrl + J` opens Shorts in the same tab.

On your very first launch, Tunevia opens an Onboarding dialog so you can pick a preset (such as Recommended Settings, Music Player, Music + Discovery, or Power User) and choose whether you want UI sound effects turned on. You can change any of those choices later in Settings.

Let's walk through all 10 tabs and what you can do in each one.


TAB 1: YOUTUBE SEARCH (Ctrl + 1)
--------------------------------
This is your starting point. At the top is the search bar. You can type a song name, podcast, or artist, paste a direct YouTube link, paste a full YouTube Playlist URL to load the whole list, or type a channel `@handle` to browse that channel's uploads (with a Load More button to keep loading older uploads).

Tunevia also keeps a Search History so you can jump back to previous searches quickly, and you can turn on Live Search Suggestions in Settings if you want autocomplete ideas while typing.

When you press Enter, the list below fills with results showing the title, duration, and channel name. Pressing Enter on any track plays it right away.

Pressing the Applications key, `Shift + F10`, or right-clicking any item opens the native context menu:
- Play Audio: Loads the audio stream and starts playing right away.
- Add to Queue: Adds the track to your Up-Next Queue.
- Download with Downloader: Sends the video over to the Downloader window.
- Add to Favorites: Saves the track to your Favorites tab.
- Add to Local Playlist: Adds the track directly into one of your local playlists inside Favorites.
- View videos by this uploader: Runs a channel search to show uploads from that channel.
- Start Radio: Plays the track and builds a continuous queue of similar songs.
- Copy Link: Copies the YouTube URL to your clipboard.

Tunevia also caches search results in memory during your session, so repeating the same search loads right away.


TAB 2: DISCOVERY (Ctrl + 2)
---------------------------
When you want to see what is popular without searching, open Discovery. Tunevia loads two lists side by side: "Trending Songs (Global)" and "New Releases", with a Refresh button at the top.

Press Enter on any song to play it, or open the context menu with the Applications key, `Shift + F10`, or right-click to queue, favorite, add to a playlist, or download it.


TAB 3: RADAR (Ctrl + 3)
-----------------------
Radar helps you discover new music based on your own listening history inside Tunevia, without account tracking.

Press the "Scan" button and Tunevia looks across multiple artists and songs from your recent play history, asks YouTube for related tracks, and filters out songs you have already listened to. You get a fresh list of recommendations tailored to what you have been playing lately.


TAB 4: AUDIO PLAYER (Ctrl + 4)
------------------------------
This is the control center for playback. At the top is a status box showing what is currently playing, the channel name, and playback details.

Below that are the Seek Bar and Volume slider, followed by Play/Pause, Stop, Previous Track, and Next Track buttons.

When you are inside the Audio Player tab, single-key shortcuts make keyboard control fast:
- Space: Play or pause.
- Left / Right Arrow: Rewind or fast-forward by your configured seek interval. Seeking is backed by a 2 MB sliding cache, so jumping around responds right away.
- Up / Down Arrow: Raise or lower volume.
- 0 through 9: Jump directly to 0% through 90% of the current track.
- T: Speak the current time and total duration through NVDA.
- I: Speak detailed stream info, codec, bitrate, sample rate, and active audio effects.

Below the main controls are your audio and playback tools:
- Playback Speed: Adjust playback speed from 0.25x up to 2.0x.
- Audio Output Device: Pick the exact Windows speaker or headphone device you want Tunevia to send audio to.
- Equalizer (Ctrl + E): Opens the built-in 10-band Equalizer running in real time at 48 kHz. You can pick built-in presets, save and delete custom presets, and adjust the Pre-amp slider (0 to 200 percent, mapped across -12 dB to +12 dB with 100 percent at 0 dB). Changes apply right before audio output in about 40 to 60 ms without restarting playback or making the timestamp jump.
- Audio Track: When a YouTube video includes multiple language tracks (supporting 13 or more languages), this lets you switch languages on the fly. Ctrl + Shift + T opens the same list from anywhere, also for Shorts and in the Video Player window. The list says which track is the original and which ones are dubs. Tunevia always starts with the original audio, unless you choose a Preferred Audio Language in Settings.
- Lossless Mode (Ctrl + Shift + L): Enables high-bitrate YouTube streaming and clean Lossless Bit-Perfect bypass when you want untouched audio output.
- Shuffle (Ctrl + S) and Repeat (Ctrl + R): Toggle shuffle or cycle between Repeat Off, Repeat One, and Repeat All.
- Mono Audio (Ctrl + M): Forces stereo audio into a single mono channel.
- Spatial Audio (Ctrl + Shift + S to toggle, Ctrl + Shift + E for settings): Widen the soundstage and add room depth in real time at 48 kHz using five presets (Subtle Air, Studio Wide, Concert Hall, 3D Headphones, Ultra Wide) or live Width (100-250%), Room Size (0-100%), and 3D Depth (0-100%) sliders.
- Enhanced DSP Toggles: Cycle Bass Boost (Ctrl + Shift + B) and toggle Vocal Clarity (Ctrl + Shift + V).
- Playback Utilities: Set A-B Loop points (Ctrl + Shift + A), open Sleep Timer with fade-out (Ctrl + Shift + Z), manage your Up-Next Queue (Ctrl + Shift + Q), jump between Chapters (Ctrl + H, Ctrl + [ / Ctrl + ]), or open Bookmarks (Ctrl + B) to save and revisit timestamps with notes.
- Show Video: By default, Tunevia streams audio only to save bandwidth and RAM. Click Show Video when you want to watch the video in a separate Video Player window, and close it to return cleanly to audio-only playback.


TAB 5: HISTORY (Ctrl + 5)
-------------------------
Every track you play is saved in History. At the top is a search and filter bar so you can type part of a title or channel name and narrow the list down right away. You can replay items with Enter, copy links with `Ctrl + C` or the context menu, or export your history as an `.m3u` or `.pls` playlist file.


TAB 6: FAVORITES (Ctrl + 6)
---------------------------
Favorites holds both your saved favorite tracks and your Local Playlists.

Right inside this tab, you can manage custom local playlists: create new playlists, rename or delete them, reorder tracks inside a playlist, remove individual items, or play an entire playlist from start to finish. You can also add tracks to any local playlist straight from the context menu in Search, Discovery, Radar, or History.


TAB 7: LYRICS (Ctrl + 7) - PLEASE READ THIS PART
------------------------------------------------
The Lyrics tab has a large read-only text box where you can read lyrics comfortably with NVDA (and press Tab to move out of the box cleanly at any time). At the bottom are manual search inputs powered by LRCLIB. You can type a song title by itself without needing to enter an artist name, though adding the artist still helps narrow down common titles. You can also save lyrics to a text file.

In Settings, there is an option called "Auto-fetch lyrics". When it is turned on, Tunevia automatically searches for lyrics whenever a track starts playing.

Just be aware that auto-fetch cannot always tell whether a YouTube video is a song or someone talking. If you listen to podcasts, tutorials, or video essays, Tunevia will still clean the video title and try looking it up. If you mostly listen to non-music videos, leave Auto-fetch turned OFF and use the manual search boxes when you want lyrics for a song.


TAB 8: SETTINGS (Ctrl + 8)
--------------------------
Settings are grouped into categories in the left sidebar so you can jump to what you need without wading through one giant page:
- Feature Manager and Onboarding Presets: Turn optional features and tabs on or off, or re-apply presets anytime.
- Tab Management: Choose which tabs are visible and reorder them however you like.
- Per-Event Sound Settings: Configure master sound volume and toggle or adjust volume individually for all 12 UI sound events.
- Accessibility and General: Switch between English and Indonesian, set NVDA speech verbosity (Off, Quiet, Default, Verbose), choose Light or Dark theme, enable Always on Top, Minimize to System Tray, or Clipboard Link Monitoring.
- Search, Playback, and Downloader: Pick search mode (YouTube or YouTube Music), toggle Live Search Suggestions, set your seek interval, enable SponsorBlock auto-skip, toggle Audio Normalization, set Preferred Audio Language, load a `cookies.txt` file for age-restricted videos, and set the Comment Fetch Limit.


TAB 9: HELP (Ctrl + 9)
----------------------
A built-in viewer for the user guide and keyboard shortcuts, alongside menu actions for opening the full Readme, reading the Changelog, checking for app updates with the built-in Update installer, and viewing About info.


TAB 10: MY YOUTUBE (Ctrl + 0)
-----------------------------
Sign in with your Google account to use YouTube the way you're used to. Press Sign in with Google and your usual browser opens. Choose your account, allow access, and go back to Tunevia. Google may call it YouTube on TV, because this is the sign-in YouTube uses on TVs. If Google asks for a code, it's shown on the My YouTube tab. If you closed the page by accident, press Sign in with Google again. Tunevia never sees your password, and the sign-in is stored encrypted for your Windows user only. You can also press Import cookies.txt and pick a file you exported from your browser.

- Show: Choose Home, Shorts, Subscriptions, Watch Later, Liked Videos, Watch History, Your Playlists, or Subscribed Channels.
- Enter plays a video, or opens a playlist or channel. Backspace or the Back button takes you back to the previous list.
- Play All plays the first video and adds the rest to the Up-Next Queue. Load More adds the next page, but it also loads by itself before you reach the end of the list.
- The context menu of a playlist or channel has Open, Play All, Copy Link, and Open in Browser.
- Delete removes the selected video from Watch Later, Liked Videos, or the playlist you have open.
- The context menu of every track list has a My YouTube submenu for likes, Watch Later, YouTube playlists, and subscriptions.
- Ctrl + L likes the video that's playing, and Ctrl + Shift + W saves it to Watch Later.
- What you play is added to your YouTube watch history. Uncheck the box at the bottom of the tab if you don't want that.

Google can end a sign-in at any time. If that happens, Tunevia tells you to sign in again.


SHORTS IN MY YOUTUBE (Ctrl + J)
-------------------------------
An endless feed of YouTube Shorts. Choose Shorts under Show on the My YouTube tab, or press Ctrl + J from anywhere in Tunevia. You don't have to sign in for this. If you're signed in, Tunevia asks YouTube for the Shorts of your account. Ctrl + J puts the focus in the scrolling panel, and the first Short starts by itself unless something else is playing.

- Down goes to the next Short, and Up goes back to the one before.
- Space or Enter pauses and continues. If something else is playing, it starts the selected Short.
- Left and Right rewind and fast forward. T tells you the time, and 0 to 9 jump to a position.
- Tab takes you out of the panel. The Short keeps playing.
- Continuous scrolling: A Short normally repeats until you scroll on. Check this box and Tunevia goes to the next one by itself when a Short ends. Your choice is remembered.
- Alt + Shift + N and Alt + Shift + B also go to the next and previous Short, even when you're in another program.
- Ctrl + Shift + T changes the audio track when a Short has dubs. Tunevia starts with the original audio.
- The context menu has the same actions as every other track list. Shorts aren't added to History.


THE DOWNLOADER WINDOW (Ctrl + D)
--------------------------------
Open the Downloader from `Ctrl + D`, the YouTube Search tab, any track's context menu ("Download with Downloader"), the menu bar, or the Command Palette.

The Downloader handles queues and batch downloads. Add single URLs or click Add Links to paste multiple links or import a `.txt` list of URLs all at once. Choose Audio Only (MP3, M4A, Opus, WAV, or FLAC) or Video with your preferred resolution, pick a destination folder, click Open Folder to jump straight to your saved files, pause or resume the queue, or press Cancel Download to stop an active download cleanly.


COMMAND PALETTE (Ctrl + K)
--------------------------
Press `Ctrl + K` anywhere in Tunevia to open a searchable list of actions. Type "dark" to switch themes, "shuffle" to toggle shuffle, "sound" for Sound Settings, "queue" for the Up-Next Queue, "down" for the Downloader, or "update" to check for updates, then press Enter.


GLOBAL HOTKEYS
--------------
Control Tunevia from anywhere in Windows while it runs in the background:
- Alt + Shift + P: Play or Pause.
- Alt + Shift + N: Next track.
- Alt + Shift + B: Previous track.
- Alt + Shift + W: Show or Hide the Tunevia window.
- Alt + Shift + Up / Down Arrow: Volume up or down.
- Alt + Shift + Left / Right Arrow: Rewind or fast-forward.

You can customize these shortcuts in Settings.


SYSTEM TRAY
-----------
When Minimize to System Tray is enabled, Tunevia stays neatly tucked in the Windows notification area. Right-clicking the tray icon opens a quick menu to restore the window, Play/Pause, skip to Next or Previous track, or Exit Tunevia.


VIDEO COMMENTS VIEWER
---------------------
While a video is playing, you can open the Video Comments window to read comments as a clean text list without browser clutter. Press Enter on any comment to read or copy the full text.


A NOTE ON BUGS AND AGE-RESTRICTED VIDEOS
----------------------------------------
I build Tunevia in my spare time, so if a YouTube video fails to play or skips, most of the time it is because the video is Age-Restricted or requires signing in. Sign in on the My YouTube tab and Tunevia will open those videos with your account. This takes a little longer than usual, especially the first time. There's nothing extra to install, because Tunevia uses the Edge, Chrome, or Brave that's already on your computer in the background. Your account also has to be allowed to watch the video, so YouTube may ask you to confirm your age on its website first. You can also export a `cookies.txt` file from your browser and select it in Settings.


LICENSE, PRIVACY, AND DISCLAIMER
--------------------------------
Tunevia is free, and it's open source under the GNU General Public License, version 3 or later. You can use it, share it, and change it. If you share a changed version, its source code has to stay open too. The full license is in LICENSE.txt next to Tunevia.exe, and the 'licenses' folder lists the other projects that come with Tunevia.

Tunevia is an independent project. It isn't made, sponsored, or endorsed by YouTube or Google. YouTube and YouTube Music are trademarks of Google LLC.

The videos and music belong to the people who made them. Tunevia doesn't host any of it. Please only download what you're allowed to keep, such as your own videos or ones whose owner gives permission, and follow YouTube's Terms of Service and the laws where you live. Tunevia comes without any warranty, so you use it at your own risk.

Tunevia has no server of its own, no ads, and no tracking. Your settings, history, and sign-in stay on your computer. It connects to YouTube and Google to play videos, to GitHub for updates and the download tool, to SponsorBlock to find sponsor segments, and to LRCLIB when you look up lyrics. You can turn SponsorBlock and the automatic update check off in Settings.


THANK YOU
---------
Tunevia wouldn't exist without VLC from VideoLAN, FFmpeg, yt-dlp, NVDA from NV Access, SponsorBlock and everyone who marks segments there, and LRCLIB. Huge thanks to all of them, and to everyone who tests Tunevia and sends bug reports.


CONTACT AND OPEN SOURCE
-----------------------
Tunevia is completely open source. I built it to make listening to YouTube fast, light, and genuinely usable for everyone, especially blind and low-vision users who rely on NVDA and the keyboard. If you know how to code and want to look at how the audio engine, YouTube streaming, or NVDA integration works, the source code is all yours to read, modify, and improve.

If you run into a bug or have an idea for a feature, feel free to reach out:

Email: hafiyanajah@gmail.com
GitHub: muhamadalfian20892

Thank you for giving Tunevia a try. I hope you enjoy listening with it as much as I enjoyed building it.

- Muhamad Alfian
