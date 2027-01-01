# Tunevia Windows release guide

This guide covers how Tunevia 2.0.0 release packages are built, how upgrades from Tunevia 1.7.5 work, and how to publish the release artifacts to GitHub Releases.

## The easy way

Update the version in `Cargo.toml`, the changelogs, and the user guides, and merge everything into `main`. Then open **Actions → Prepare a release** on GitHub and choose **Run workflow**. It builds the packages, tests installing and upgrading, and leaves a draft release. Read the draft, then publish it. The rest of this guide explains what happens in there and how to do it by hand.

## Release artifacts

For updates from Tunevia 2.0.1 or later, pass the verified ZIP of a previous
release to `build_release.ps1 -BaseZip <path>`. The script compares the runtime
files and produces a version-specific executable if only `Tunevia.exe` changed,
or a ZIP containing the updated executable and changed runtime files. Upload the
partial asset with its SHA-256 file alongside the full ZIP, Setup, and their
checksums. The updater uses the partial asset only when its source version
matches the installed version and its checksum is available.

Each public release includes four files generated in `dist\`:

- `Tunevia-v2.0.0-Setup.exe`: Inno Setup 6 installer for new installations and manual upgrades.
- `Tunevia-v2.0.0-Setup.exe.sha256`: SHA-256 checksum for the installer.
- `Tunevia-v2.0.0-Windows.zip`: Self-contained portable archive with a `Tunevia/` top-level folder, used for portable installations and in-app auto-updates.
- `Tunevia-v2.0.0-Windows.zip.sha256`: SHA-256 checksum for the portable archive.

Checksum files use the standard `<64-char-lowercase-hex>  <filename>` format with no UTF-8 BOM, which matches both Tunevia 1.7.5 (`updater.py`) and Tunevia 2.0.0 (`updater.rs`).

## How upgrades work

### Installer path (`Tunevia-v2.0.0-Setup.exe`)

New users and users who upgrade manually run `Tunevia-v2.0.0-Setup.exe`. By default it installs per-user into `{autopf}\Tunevia` without requiring administrator rights, and offers an option to install for all users.

During an upgrade over Tunevia 1.7.5, the installer closes any running instance of `Tunevia.exe` and removes the legacy PyInstaller `_internal/` directory via `[InstallDelete]`. User settings in `%APPDATA%\tunevia` and portable files (`portable.dat`, `portable.txt`, `data/`, `cookies.txt`, `www.youtube.com_cookies.txt`, `youtube_player_settings.json`) are left untouched.

### In-app auto-updater and portable path (`Tunevia-v2.0.0-Windows.zip`)

Both the 1.7.5 Python updater (`updater.py`) and the 2.0.0 Rust updater (`updater.rs`) query GitHub Releases and pick the `.zip` asset over the `.exe` asset when both are attached. The updater downloads `Tunevia-v2.0.0-Windows.zip`, verifies it against `Tunevia-v2.0.0-Windows.zip.sha256`, unwraps the `Tunevia/` root directory, and copies the new runtime files into the application folder while skipping `portable.dat`, `portable.txt`, `youtube_player_settings.json`, `www.youtube.com_cookies.txt`, `cookies.txt`, and `data/`.

When Tunevia 2.0.0 starts after an in-app upgrade from 1.7.5, it detects and removes the leftover legacy PyInstaller `_internal/` directory automatically. Portable users who extract `Tunevia-v2.0.0-Windows.zip` manually over an existing folder get the same cleanup on first launch.

## Prerequisites

Make sure the following items are present on the Windows build machine before packaging:

1. A release build of `Tunevia.exe` placed at `Tunevia.exe` or `dist\Tunevia.exe`. Build it locally with `cargo build --release` or download the `Tunevia-Rust-Windows-x64` artifact from `.github/workflows/rust-build.yml`.
2. Runtime libraries in `libs\`: `libvlc.dll`, `libvlccore.dll`, `nvdaControllerClient64.dll`, `ffmpeg.exe`, and `libs\plugins\`.
3. Compiled translation catalog at `locales\id\LC_MESSAGES\messages.mo`.
4. Application assets in `sound\`, `docs\`, and `changelog\`.
5. `LICENSE` and `licenses\`. Copy `components.txt` from the same CI artifact as `Tunevia.exe` into `licenses\`, so that it matches the build. If you update VLC or FFmpeg, change the versions and source links in `licenses\README.txt`.
6. Inno Setup 6 installed at `C:\Program Files (x86)\Inno Setup 6\ISCC.exe` (or `iscc` available on `PATH`).
7. GitHub CLI (`gh`) authenticated with release permissions for publishing.

## Building release artifacts

Run the packager from the repository root in Windows PowerShell:

```powershell
.\build_release.ps1
```

By default the script reads the version from `Cargo.toml`. You can override the version or point to a specific binary if needed:

```powershell
.\build_release.ps1 -Version "2.0.0" -ExePath ".\dist\Tunevia.exe"
```

The script validates all required runtime files, stages a clean copy under `dist\release_stage\Tunevia\` (excluding `libs\bass\`, `.po` source files, logs, settings, cookies, and `data\`), builds `Tunevia-v2.0.0-Windows.zip`, compiles `Tunevia-v2.0.0-Setup.exe`, generates both `.sha256` files, and prints a summary table with sizes and hashes.

## Publishing to GitHub Releases

After verifying the four artifacts in `dist\`, publish the release with `gh` (using the current version's section from `docs\changelog_en.txt` as release notes):

```powershell
gh release create v2.0.0 `
  .\dist\Tunevia-v2.0.0-Setup.exe `
  .\dist\Tunevia-v2.0.0-Setup.exe.sha256 `
  .\dist\Tunevia-v2.0.0-Windows.zip `
  .\dist\Tunevia-v2.0.0-Windows.zip.sha256 `
  --title "Tunevia v2.0.0" `
  --notes-file .\release_notes_v2.0.0.txt
```

Attach all four files in the same release. Leaving out the `.zip` asset forces existing 1.7.5 users onto the manual installer instead of the in-app swapper, and leaving out `.sha256` files disables checksum verification during download.

## Local verification checks

Before publishing a tag, run these quick checks on the generated files:

```powershell
Get-Content .\dist\Tunevia-v2.0.0-Windows.zip.sha256
Get-Content .\dist\Tunevia-v2.0.0-Setup.exe.sha256
(Get-FileHash .\dist\Tunevia-v2.0.0-Windows.zip -Algorithm SHA256).Hash.ToLower()
(Get-FileHash .\dist\Tunevia-v2.0.0-Setup.exe -Algorithm SHA256).Hash.ToLower()
```

Confirm that a silent install to a temporary folder succeeds and exits with code 0, that `Tunevia.exe` launches cleanly from the installed path, and that `unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART` removes the installation cleanly.
