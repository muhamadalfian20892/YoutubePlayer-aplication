# Tunevia Windows release guide

This guide covers how Tunevia 2.0.0 release packages are built, how upgrades from Tunevia 1.7.5 work, and how to publish the release artifacts to GitHub Releases.

## Release artifacts

Each public release includes four files generated in `rust\dist\`:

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

1. A release build of `Tunevia.exe` placed at `rust\Tunevia.exe` or `rust\dist\Tunevia.exe`. Build it locally with `cargo build --release --manifest-path rust\Cargo.toml` or download the `Tunevia-Rust-Windows-x64` artifact from `.github/workflows/rust-build.yml`.
2. Runtime libraries in `rust\libs\`: `libvlc.dll`, `libvlccore.dll`, `nvdaControllerClient64.dll`, `ffmpeg.exe`, and `rust\libs\plugins\`.
3. Compiled translation catalog at `rust\locales\id\LC_MESSAGES\messages.mo`.
4. Application assets in `rust\sound\`, `rust\docs\`, and `rust\changelog\`.
5. Inno Setup 6 installed at `C:\Program Files (x86)\Inno Setup 6\ISCC.exe` (or `iscc` available on `PATH`).
6. GitHub CLI (`gh`) authenticated with release permissions for publishing.

## Building release artifacts

Run the packager from the repository root in Windows PowerShell:

```powershell
.\rust\build_release.ps1
```

By default the script reads the version from `rust\Cargo.toml`. You can override the version or point to a specific binary if needed:

```powershell
.\rust\build_release.ps1 -Version "2.0.0" -ExePath ".\rust\dist\Tunevia.exe"
```

The script validates all required runtime files, stages a clean copy under `rust\dist\release_stage\Tunevia\` (excluding `libs\bass\`, `.po` source files, logs, settings, cookies, and `data\`), builds `Tunevia-v2.0.0-Windows.zip`, compiles `Tunevia-v2.0.0-Setup.exe`, generates both `.sha256` files, and prints a summary table with sizes and hashes.

## Publishing to GitHub Releases

After verifying the four artifacts in `rust\dist\`, publish the release with `gh`:

```powershell
gh release create v2.0.0 `
  .\rust\dist\Tunevia-v2.0.0-Setup.exe `
  .\rust\dist\Tunevia-v2.0.0-Setup.exe.sha256 `
  .\rust\dist\Tunevia-v2.0.0-Windows.zip `
  .\rust\dist\Tunevia-v2.0.0-Windows.zip.sha256 `
  --title "Tunevia v2.0.0" `
  --notes-file .\rust\docs\changelog_en.txt
```

Attach all four files in the same release. Leaving out the `.zip` asset forces existing 1.7.5 users onto the manual installer instead of the in-app swapper, and leaving out `.sha256` files disables checksum verification during download.

## Local verification checks

Before publishing a tag, run these quick checks on the generated files:

```powershell
Get-Content .\rust\dist\Tunevia-v2.0.0-Windows.zip.sha256
Get-Content .\rust\dist\Tunevia-v2.0.0-Setup.exe.sha256
(Get-FileHash .\rust\dist\Tunevia-v2.0.0-Windows.zip -Algorithm SHA256).Hash.ToLower()
(Get-FileHash .\rust\dist\Tunevia-v2.0.0-Setup.exe -Algorithm SHA256).Hash.ToLower()
```

Confirm that a silent install to a temporary folder succeeds and exits with code 0, that `Tunevia.exe` launches cleanly from the installed path, and that `unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART` removes the installation cleanly.
