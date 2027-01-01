<#
.SYNOPSIS
    Stages and packages Tunevia Windows release artifacts (.zip, Inno Setup .exe, and .sha256 files).
.DESCRIPTION
    Windows PowerShell 5.1 compatible release packaging script for Tunevia.
    Produces four release artifacts inside dist\:
      - Tunevia-v<Version>-Windows.zip
      - Tunevia-v<Version>-Windows.zip.sha256
      - Tunevia-v<Version>-Setup.exe
      - Tunevia-v<Version>-Setup.exe.sha256
.PARAMETER Version
    Release version string (e.g. "2.0.0"). Defaults to the version in Cargo.toml.
.PARAMETER ExePath
    Optional explicit path to Tunevia.exe. Defaults to Tunevia.exe, then dist\Tunevia.exe.
.PARAMETER SkipInstaller
    Skip compiling the Inno Setup installer (produces only the portable/auto-updater ZIP and its SHA-256).
.PARAMETER BaseZip
    Optional verified full ZIPs of earlier releases. Also produces a version-specific partial update for each.
#>
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$ExePath = "",
    [switch]$SkipInstaller,
    [string[]]$BaseZip = @()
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
        [string]$DestinationZip,
        [System.IO.FileInfo[]]$Files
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
        if (-not $Files) {
            $Files = Get-ChildItem -LiteralPath $basePath -Recurse -File
        }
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
$licensesDir = Join-Path $RustRoot "licenses"
$licensePath = Join-Path $RustRoot "LICENSE"

$missing = New-Object System.Collections.Generic.List[string]
if ($null -eq $resolvedExe) {
    $missing.Add("Tunevia.exe (or dist\Tunevia.exe)")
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
        $missing.Add("libs\$libFile")
    }
}

if (-not (Test-Path -LiteralPath $pluginsDir -PathType Container)) {
    $missing.Add("libs\plugins\")
} else {
    $pluginCount = (Get-ChildItem -LiteralPath $pluginsDir -Recurse -File | Measure-Object).Count
    if ($pluginCount -eq 0) {
        $missing.Add("libs\plugins\ (directory is empty)")
    }
}

if (-not (Test-Path -LiteralPath $idMoPath -PathType Leaf)) {
    $missing.Add("locales\id\LC_MESSAGES\messages.mo")
}

foreach ($dirCheck in @(
    @{ Path = $soundDir; Label = "sound\" },
    @{ Path = $docsDir; Label = "docs\" },
    @{ Path = $changelogDir; Label = "changelog\" }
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

foreach ($required in @($licensePath, (Join-Path $licensesDir "components.txt"))) {
    if (-not (Test-Path -LiteralPath $required -PathType Leaf)) { $missing.Add($required) }
}

if (-not $SkipInstaller -and -not (Test-Path -LiteralPath $IssPath -PathType Leaf)) {
    $missing.Add("installer\Tunevia.iss")
}

if ($missing.Count -gt 0) {
    $msg = "Missing required release inputs:`n - " + ($missing -join "`n - ")
    throw $msg
}

Write-Host "Using binary: $resolvedExe"

# 3. Stage a clean runtime bundle under dist\release_stage\Tunevia\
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

# The licenses have to come with every copy
Copy-Item -LiteralPath $licensePath -Destination (Join-Path $StageAppDir "LICENSE.txt") -Force
$stageLicensesDir = Join-Path $StageAppDir "licenses"
New-Item -ItemType Directory -Path $stageLicensesDir -Force | Out-Null
Copy-Item -Path (Join-Path $licensesDir "*.txt") -Destination $stageLicensesDir -Force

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

# 5. Build optional partial updates using the verified release bundles as baselines
foreach ($base in $BaseZip) {
    $baselinePath = (Resolve-Path -LiteralPath $base).Path
    if ([IO.Path]::GetFileName($baselinePath) -notmatch '^Tunevia-v(\d+\.\d+\.\d+)-Windows\.zip$') {
        throw "Expected an official Tunevia Windows ZIP for -BaseZip."
    }
    $baseVersion = $Matches[1]
    if ([version]$baseVersion -ge [version]$Version) {
        throw "The baseline version must be earlier than the target version."
    }

    $archive = [System.IO.Compression.ZipFile]::OpenRead($baselinePath)
    $changed = New-Object System.Collections.Generic.List[System.IO.FileInfo]
    try {
        $prefix = (Resolve-Path -LiteralPath $StageAppDir).Path.Length + 1
        $current = @{}
        $previous = @{}
        foreach ($entry in $archive.Entries) {
            if ($entry.Name) { $previous[$entry.FullName.Replace('\', '/')] = $entry }
        }
        if (-not $previous.ContainsKey("Tunevia/Tunevia.exe")) {
            throw "Expected Tunevia/Tunevia.exe in the baseline archive."
        }
        foreach ($file in $stagedFiles) {
            $key = "Tunevia/" + $file.FullName.Substring($prefix).Replace('\', '/')
            $current[$key] = $true
            $entry = $previous[$key]
            if ($null -eq $entry -or $entry.Length -ne $file.Length) {
                $changed.Add($file)
                continue
            }
            $stream = $entry.Open()
            try {
                if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne
                    (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash) {
                    $changed.Add($file)
                }
            } finally {
                $stream.Dispose()
            }
        }
        $removed = @($previous.Keys | Where-Object { -not $current.ContainsKey($_) })
    } finally {
        $archive.Dispose()
    }

    if ($removed.Count -gt 0) {
        Write-Host "Skipping the partial update because the runtime file set removed files."
    } elseif ($changed.Count -gt 0) {
        $patchName = "Update-v$Version-From-v$baseVersion"
        if ($changed.Count -eq 1 -and $changed[0].FullName -eq (Join-Path $StageAppDir "Tunevia.exe")) {
            $patchPath = Join-Path $DistDir "$patchName-Binary-Patch.exe"
            Copy-Item -LiteralPath $changed[0].FullName -Destination $patchPath -Force
        } else {
            $patchPath = Join-Path $DistDir "$patchName-Patch.zip"
            $binary = Get-Item -LiteralPath (Join-Path $StageAppDir "Tunevia.exe")
            if ($changed.FullName -notcontains $binary.FullName) { $changed.Add($binary) }
            New-ReleaseZip -SourceRootDir $StageAppDir -RootFolderName "Tunevia" -DestinationZip $patchPath -Files $changed.ToArray()
        }
        $patchSha = Write-Sha256File -FilePath $patchPath
        Write-Host "Partial update: $patchPath"
        Write-Host "Checksum: $($patchSha.ShaPath)"
    }
}

# 6. Compile Inno Setup 6 Installer + SHA-256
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
