# Writes the licenses of all Rust packages that are compiled into Tunevia.exe to one file.
param([string]$Output = "$PSScriptRoot/components.txt")
$ErrorActionPreference = "Stop"

$metadata = cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }

# Follow normal dependencies only. Build and test tools are not part of the program.
$nodes = @{}
foreach ($node in $metadata.resolve.nodes) { $nodes[$node.id] = $node }
$used = @{}
$queue = [System.Collections.Generic.Queue[string]]::new()
$queue.Enqueue($metadata.resolve.root)
while ($queue.Count -gt 0) {
    $id = $queue.Dequeue()
    if ($used.ContainsKey($id)) { continue }
    $used[$id] = $true
    foreach ($dep in $nodes[$id].deps) {
        if ($dep.dep_kinds | Where-Object { $null -eq $_.kind }) { $queue.Enqueue($dep.pkg) }
    }
}

$packages = $metadata.packages | Where-Object { $used.ContainsKey($_.id) -and $_.id -ne $metadata.resolve.root } | Sort-Object name, version
$text = [System.Text.StringBuilder]::new()
[void]$text.AppendLine("Tunevia.exe contains the following open source packages. Thank you to everyone who made them.")
[void]$text.AppendLine("It also contains the Rust standard library (MIT or Apache-2.0, https://www.rust-lang.org).")
[void]$text.AppendLine()
$shared = [ordered]@{}
foreach ($package in $packages) {
    $name = "$($package.name) $($package.version)"
    [void]$text.AppendLine("$name - $($package.license) - $($package.repository)")
    $folder = Split-Path $package.manifest_path -Parent
    $files = @(Get-ChildItem -LiteralPath $folder -File | Where-Object { $_.Name -match '^(licen[sc]e|copying|copyright|notice|unlicense)' -and $_.Extension -notin '.rs', '.html' })
    if ($files.Count -eq 0) { Write-Warning "$name has no license file ($($package.license), $($package.authors -join ', '))" }
    foreach ($file in $files) {
        $content = [System.IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
        if (-not $shared.Contains($content)) { $shared[$content] = [System.Collections.Generic.List[string]]::new() }
        $shared[$content].Add($name)
    }
}
# The script that unlocks some videos lists its own licenses at its top.
$solver = [System.IO.File]::ReadAllText("$PSScriptRoot/../src/network/solver/yt.solver.lib.min.js")
$header = $solver.Substring(0, $solver.IndexOf("*/")) -replace '(?m)^(/\*!| \* ?)', ''
$shared[$header.Trim()] = [System.Collections.Generic.List[string]]@("yt-dlp EJS solver")

foreach ($content in $shared.Keys) {
    [void]$text.AppendLine()
    [void]$text.AppendLine("=" * 70)
    [void]$text.AppendLine("License of: " + (($shared[$content] | Select-Object -Unique) -join ", "))
    [void]$text.AppendLine("=" * 70)
    [void]$text.AppendLine($content)
}
$path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
[System.IO.File]::WriteAllText($path, $text.ToString().Replace("`r`n", "`n").Replace("`n", "`r`n"), [System.Text.UTF8Encoding]::new($false))
Write-Host "$($packages.Count) packages, $($shared.Count) license texts"
