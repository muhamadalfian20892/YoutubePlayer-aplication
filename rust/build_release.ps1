<#
.SYNOPSIS
    Stages and packages Tunevia Windows release artifacts (.zip, Inno Setup .exe, and .sha256 files).
.DESCRIPTION
    Windows PowerShell 5.1 compatible release packaging script for Tunevia.
    Produces four release artifacts inside rust\dist\:
      - Tunevia-v<Version>-Windows.zip
      - Tunevia-v<Version>-Windows.zip.sha256
      - Tunevia-v<Version>-Setup.exe
      - Tunevia-v<Version>-Setup.exe.sha256
.PARAMETER Version
    Release version string (e.g. "2.0.0"). Defaults to the version in rust\Cargo.toml.
.PARAMETER ExePath
    Optional explicit path to Tunevia.exe. Defaults to rust\Tunevia.exe, then rust\dist\Tunevia.exe.
.PARAMETER SkipInstaller
    Skip compiling the Inno Setup installer (produces only the portable/auto-updater ZIP and its SHA-256).
#>
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$ExePath = "",
    [switch]$SkipInstaller
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RustRoot = $PSScriptRoot
$CargoTomlPath = Join-Path $RustRoot "Cargo.toml"
$DistDir = Join-Path $RustRoot "dist"
$StageRoot = Join-Path $DistDir "release_stage"
$StageAppDir = Join-Path $StageRoot "Tunevia"
$IssPath = Join-Path (Join-Path $RustRoot "installer") "Tunevia.iss"

function Get-CargoVersion {
    param([string]$TomlPath)
    if (-not (Test-Path -LiteralPath $TomlPath)) {
        throw "Cargo.toml not found at: $TomlPath"
    }
    $inPackage = $false
    foreach ($line in (Get-Content -LiteralPath $TomlPath)) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[(.+)\]$') {
            $inPackage = ($Matches[1].Trim() -eq 'package')
            continue
        }
        if ($inPackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1].Trim()
        }
    }
    throw "Could not parse package version from: $TomlPath"
}

function Resolve-TuneviaExe {
    param([string]$ExplicitPath)
    if (-not [string]::IsNullOrWhiteSpace($ExplicitPath)) {
        if (-not (Test-Path -LiteralPath $ExplicitPath -PathType Leaf)) {
            throw "Specified Tunevia.exe not found: $ExplicitPath"
        }
        return (Resolve-Path -LiteralPath $ExplicitPath).Path
    }

    $candidates = @(
        (Join-Path $RustRoot "Tunevia.exe"),
        (Join-Path $DistDir "Tunevia.exe"),
        (Join-Path $RustRoot "target\x86_64-pc-windows-msvc\release\Tunevia.exe"),
        (Join-Path $RustRoot "target\release\Tunevia.exe")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    return $null
}

function Find-IsccExe {
    $cmd = Get-Command "iscc" -ErrorAction SilentlyContinue
    if ($null -ne $cmd -and -not [string]::IsNullOrWhiteSpace($cmd.Source)) {
        return $cmd.Source
    }
    $knownPaths = @(
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe"
    )
    foreach ($p in $knownPaths) {
        if (Test-Path -LiteralPath $p -PathType Leaf) {
            return $p
        }
    }
    return $null
}

function Write-Sha256File {
    param([string]$FilePath)
    $resolved = (Resolve-Path -LiteralPath $FilePath).Path
    $hash = (Get-FileHash -LiteralPath $resolved -Algorithm SHA256).Hash.ToLowerInvariant()
    $fileName = [System.IO.Path]::GetFileName($resolved)
    $shaPath = "$resolved.sha256"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($shaPath, "$hash  $fileName`n", $utf8NoBom)
    return [PSCustomObject]@{
        Hash = $hash
        ShaPath = $shaPath
    }
}

function New-ReleaseZip {
    param(
        [string]$SourceRootDir,
        [string]$RootFolderName,
        [string]$DestinationZip
    )
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem

    if (Test-Path -LiteralPath $DestinationZip) {
        Remove-Item -LiteralPath $DestinationZip -Force
    }

    $basePath = (Resolve-Path -LiteralPath $SourceRootDir).Path.TrimEnd('\', '/')
    $baseLen = $basePath.Length + 1

    $archive = [System.IO.Compression.ZipFile]::Open($DestinationZip, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        $files = Get-ChildItem -LiteralPath $basePath -Recurse -File
        foreach ($f in $files) {
            $rel = $f.FullName.Substring($baseLen).Replace('\', '/')
            $entryName = "$RootFolderName/$rel"
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive,
                $f.FullName,
                $entryName,
                [System.IO.Compression.CompressionLevel]::Optimal
            ) | Out-Null
        }
    }
    finally {
        $archive.Dispose()
    }
}

# 1. Resolve version
if ([string]::IsNullOrWhiteSpace($Version)) {
    $Version = Get-CargoVersion -TomlPath $CargoTomlPath
}
$Version = $Version.Trim().TrimStart('v', 'V')
if ([string]::IsNullOrWhiteSpace($Version)) {
    throw "Release version must not be empty."
}

Write-Host "Packaging Tunevia v$Version..." -ForegroundColor Cyan

# 2. Validate required runtime inputs
$resolvedExe = Resolve-TuneviaExe -ExplicitPath $ExePath
$libsDir = Join-Path $RustRoot "libs"
$pluginsDir = Join-Path $libsDir "plugins"
$localesDir = Join-Path $RustRoot "locales"
$idMoPath = Join-Path $localesDir "id\LC_MESSAGES\messages.mo"
$soundDir = Join-Path $RustRoot "sound"
$docsDir = Join-Path $RustRoot "docs"
$changelogDir = Join-Path $RustRoot "changelog"

$missing = New-Object System.Collections.Generic.List[string]
if ($null -eq $resolvedExe) {
    $missing.Add("rust\Tunevia.exe (or rust\dist\Tunevia.exe)")
}

$requiredLibFiles = @(
    "libvlc.dll",
    "libvlccore.dll",
    "nvdaControllerClient64.dll",
    "ffmpeg.exe"
)
foreach ($libFile in $requiredLibFiles) {
    $full = Join-Path $libsDir $libFile
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        $missing.Add("rust\libs\$libFile")
    }
}

if (-not (Test-Path -LiteralPath $pluginsDir -PathType Container)) {
    $missing.Add("rust\libs\plugins\")
} else {
    $pluginCount = (Get-ChildItem -LiteralPath $pluginsDir -Recurse -File | Measure-Object).Count
    if ($pluginCount -eq 0) {
        $missing.Add("rust\libs\plugins\ (directory is empty)")
    }
}

if (-not (Test-Path -LiteralPath $idMoPath -PathType Leaf)) {
    $missing.Add("rust\locales\id\LC_MESSAGES\messages.mo")
}

foreach ($dirCheck in @(
    @{ Path = $soundDir; Label = "rust\sound\" },
    @{ Path = $docsDir; Label = "rust\docs\" },
    @{ Path = $changelogDir; Label = "rust\changelog\" }
)) {
    if (-not (Test-Path -LiteralPath $dirCheck.Path -PathType Container)) {
        $missing.Add($dirCheck.Label)
    } else {
        $count = (Get-ChildItem -LiteralPath $dirCheck.Path -Recurse -File | Measure-Object).Count
        if ($count -eq 0) {
            $missing.Add("$($dirCheck.Label) (directory is empty)")
        }
    }
}

if (-not $SkipInstaller -and -not (Test-Path -LiteralPath $IssPath -PathType Leaf)) {
    $missing.Add("rust\installer\Tunevia.iss")
}

if ($missing.Count -gt 0) {
    $msg = "Missing required release inputs:`n - " + ($missing -join "`n - ")
    throw $msg
}

Write-Host "Using binary: $resolvedExe"

# 3. Stage a clean runtime bundle under rust\dist\release_stage\Tunevia\
if (-not (Test-Path -LiteralPath $DistDir)) {
    New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
}
if (Test-Path -LiteralPath $StageRoot) {
    Remove-Item -LiteralPath $StageRoot -Recurse -Force
}

$stageLibsDir = Join-Path $StageAppDir "libs"
$stagePluginsDir = Join-Path $stageLibsDir "plugins"
$stageLocalesDir = Join-Path $StageAppDir "locales"
$stageSoundDir = Join-Path $StageAppDir "sound"
$stageDocsDir = Join-Path $StageAppDir "docs"
$stageChangelogDir = Join-Path $StageAppDir "changelog"

foreach ($d in @($StageAppDir, $stageLibsDir, $stagePluginsDir, $stageLocalesDir, $stageSoundDir, $stageDocsDir, $stageChangelogDir)) {
    New-Item -ItemType Directory -Path $d -Force | Out-Null
}

# Copy executable
Copy-Item -LiteralPath $resolvedExe -Destination (Join-Path $StageAppDir "Tunevia.exe") -Force

# Copy required runtime DLLs and ffmpeg (explicit allow-list excludes libs\bass\ and unused files)
foreach ($libFile in $requiredLibFiles) {
    Copy-Item -LiteralPath (Join-Path $libsDir $libFile) -Destination (Join-Path $stageLibsDir $libFile) -Force
}

# Copy VLC plugins recursively (excluding any stray .log files)
$pluginsBaseLen = (Resolve-Path -LiteralPath $pluginsDir).Path.TrimEnd('\', '/').Length + 1
Get-ChildItem -LiteralPath $pluginsDir -Recurse -File | Where-Object { $_.Extension -ne ".log" } | ForEach-Object {
    $rel = $_.FullName.Substring($pluginsBaseLen)
    $dest = Join-Path $stagePluginsDir $rel
    $destParent = Split-Path -Path $dest -Parent
    if (-not (Test-Path -LiteralPath $destParent)) {
        New-Item -ItemType Directory -Path $destParent -Force | Out-Null
    }
    Copy-Item -LiteralPath $_.FullName -Destination $dest -Force
}

# Copy compiled gettext catalogs (*.mo only; excludes *.po source files)
$localesBaseLen = (Resolve-Path -LiteralPath $localesDir).Path.TrimEnd('\', '/').Length + 1
Get-ChildItem -LiteralPath $localesDir -Recurse -File -Filter "*.mo" | ForEach-Object {
    $rel = $_.FullName.Substring($localesBaseLen)
    $dest = Join-Path $stageLocalesDir $rel
    $destParent = Split-Path -Path $dest -Parent
    if (-not (Test-Path -LiteralPath $destParent)) {
        New-Item -ItemType Directory -Path $destParent -Force | Out-Null
    }
    Copy-Item -LiteralPath $_.FullName -Destination $dest -Force
}

# Copy sound, docs, and changelog assets (excluding *.log)
foreach ($pair in @(
    @{ Src = $soundDir; Dst = $stageSoundDir },
    @{ Src = $docsDir; Dst = $stageDocsDir },
    @{ Src = $changelogDir; Dst = $stageChangelogDir }
)) {
    $srcBaseLen = (Resolve-Path -LiteralPath $pair.Src).Path.TrimEnd('\', '/').Length + 1
    Get-ChildItem -LiteralPath $pair.Src -Recurse -File | Where-Object { $_.Extension -ne ".log" } | ForEach-Object {
        $rel = $_.FullName.Substring($srcBaseLen)
        $dest = Join-Path $pair.Dst $rel
        $destParent = Split-Path -Path $dest -Parent
        if (-not (Test-Path -LiteralPath $destParent)) {
            New-Item -ItemType Directory -Path $destParent -Force | Out-Null
        }
        Copy-Item -LiteralPath $_.FullName -Destination $dest -Force
    }
}

# Sanity check: ensure no excluded user/dev files are in the staging tree
$forbiddenPatterns = @(
    "youtube_player_settings.json",
    "cookies.txt",
    "www.youtube.com_cookies.txt",
    "portable.dat",
    "portable.txt",
    "playlists.json"
)
$stagedFiles = Get-ChildItem -LiteralPath $StageAppDir -Recurse -File
foreach ($sf in $stagedFiles) {
    if ($forbiddenPatterns -contains $sf.Name -or $sf.Extension -eq ".log" -or $sf.Extension -eq ".po") {
        throw "Forbidden file found in release stage: $($sf.FullName)"
    }
}
if (Test-Path -LiteralPath (Join-Path $stageLibsDir "bass")) {
    throw "Forbidden directory found in release stage: libs\bass"
}
if (Test-Path -LiteralPath (Join-Path $StageAppDir "data")) {
    throw "Forbidden directory found in release stage: data"
}

Write-Host "Staged $($stagedFiles.Count) runtime files in $StageAppDir"

# 4. Build Portable / Auto-Updater ZIP + SHA-256
$zipName = "Tunevia-v$Version-Windows.zip"
$zipPath = Join-Path $DistDir $zipName
Write-Host "Creating $zipName..."
New-ReleaseZip -SourceRootDir $StageAppDir -RootFolderName "Tunevia" -DestinationZip $zipPath
$zipSha = Write-Sha256File -FilePath $zipPath

$artifacts = New-Object System.Collections.Generic.List[object]
$artifacts.Add([PSCustomObject]@{
    Artifact = $zipName
    SizeMB   = [Math]::Round((Get-Item -LiteralPath $zipPath).Length / 1MB, 2)
    Bytes    = (Get-Item -LiteralPath $zipPath).Length
    SHA256   = $zipSha.Hash
    Path     = $zipPath
})
$artifacts.Add([PSCustomObject]@{
    Artifact = "$zipName.sha256"
    SizeMB   = [Math]::Round((Get-Item -LiteralPath $zipSha.ShaPath).Length / 1MB, 4)
    Bytes    = (Get-Item -LiteralPath $zipSha.ShaPath).Length
    SHA256   = (Get-FileHash -LiteralPath $zipSha.ShaPath -Algorithm SHA256).Hash.ToLowerInvariant()
    Path     = $zipSha.ShaPath
})

# 5. Compile Inno Setup 6 Installer + SHA-256
if (-not $SkipInstaller) {
    $isccExe = Find-IsccExe
    if ($null -eq $isccExe) {
        throw "Inno Setup 6 compiler (ISCC.exe) not found in PATH or 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'. Install Inno Setup 6 or re-run with -SkipInstaller."
    }

    $setupName = "Tunevia-v$Version-Setup.exe"
    $setupPath = Join-Path $DistDir $setupName
    if (Test-Path -LiteralPath $setupPath) {
        Remove-Item -LiteralPath $setupPath -Force
    }

    Write-Host "Compiling $setupName using $isccExe..."
    & $isccExe "/Q" "/DAppVersion=$Version" "/DStageDir=$StageAppDir" "/DOutputDir=$DistDir" $IssPath
    if ($LASTEXITCODE -ne 0) {
        throw "ISCC.exe failed with exit code $LASTEXITCODE"
    }
    if (-not (Test-Path -LiteralPath $setupPath -PathType Leaf)) {
        throw "Expected installer output not found: $setupPath"
    }

    $setupSha = Write-Sha256File -FilePath $setupPath
    $artifacts.Add([PSCustomObject]@{
        Artifact = $setupName
        SizeMB   = [Math]::Round((Get-Item -LiteralPath $setupPath).Length / 1MB, 2)
        Bytes    = (Get-Item -LiteralPath $setupPath).Length
        SHA256   = $setupSha.Hash
        Path     = $setupPath
    })
    $artifacts.Add([PSCustomObject]@{
        Artifact = "$setupName.sha256"
        SizeMB   = [Math]::Round((Get-Item -LiteralPath $setupSha.ShaPath).Length / 1MB, 4)
        Bytes    = (Get-Item -LiteralPath $setupSha.ShaPath).Length
        SHA256   = (Get-FileHash -LiteralPath $setupSha.ShaPath -Algorithm SHA256).Hash.ToLowerInvariant()
        Path     = $setupSha.ShaPath
    })
}

# 6. Print crisp summary table
Write-Host ""
Write-Host "Release artifacts created in ${DistDir}:" -ForegroundColor Green
$artifacts | Format-Table -Property Artifact, @{Label="Size (MB)"; Expression={$_.SizeMB}; Align="Right"}, Bytes, SHA256 -AutoSize
