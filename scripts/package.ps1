<#
.SYNOPSIS
    Builds the NeatPane portable package (rewrite branch, np-app).

.DESCRIPTION
    Builds the release host (np-app) and the taskbar hook DLL, stages the
    executable and every runtime component next to it, writes the package
    under artifacts\v<version>\, zips it and writes a SHA-256 checksum.

    Runtime components that must not be missing:
      - mpv-2.dll              video wallpapers load it via LoadLibrary
      - NeatPaneTaskbarHook.dll taskbar accent / XAML hook
      - widgets\ and lang\      built-in widgets and language catalogs
      - version.json           About page / update check version

    The script is derived from the legacy TidyDesktop package_portable.ps1 so
    the portable layout stays 1:1.

.PARAMETER Version
    Overrides the version read from version.json (A.B.C.D).

.PARAMETER Output
    Output directory. Defaults to artifacts\v<version>.

.PARAMETER SkipBuild
    Reuses an existing release build.

.PARAMETER MpvDll
    Path to the libmpv runtime. Defaults to mpv_dev\mpv-2.dll.

.EXAMPLE
    ./scripts/package.ps1

.EXAMPLE
    ./scripts/package.ps1 -MpvDll E:\Apps\Util\TidyDesktop-portable-x64-1.3.12.0\mpv-2.dll
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$Output,
    [switch]$SkipBuild,
    [string]$MpvDll
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $versionJson = Join-Path $root "version.json"
    if (-not $Version) {
        if (Test-Path -LiteralPath $versionJson -PathType Leaf) {
            $Version = (Get-Content -LiteralPath $versionJson -Encoding UTF8 -Raw |
                ConvertFrom-Json).version
        }
        else {
            $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
            $package = $metadata.packages | Where-Object { $_.name -eq "np-app" } |
                Select-Object -First 1
            if (-not $package) {
                throw "np-app package not found in Cargo metadata"
            }
            $Version = $package.version
        }
    }
    if ($Version -notmatch '^\d+\.\d+\.\d+\.\d+$') {
        throw "version must use A.B.C.D format, got '$Version'"
    }

    if ([string]::IsNullOrWhiteSpace($Output)) {
        $Output = Join-Path $root "artifacts\v$Version"
    }
    $Output = [System.IO.Path]::GetFullPath($Output)

    if (-not $SkipBuild) {
        Write-Host "Building np-app (release)..."
        cargo build --release -p np-app
        if ($LASTEXITCODE -ne 0) {
            throw "np-app release build failed"
        }
        # The hook DLL is a standalone workspace with a static CRT; share the
        # main target directory so packaging picks everything from one place.
        Push-Location (Join-Path $root "crates/hook-dll")
        try {
            cargo build --release --target-dir (Join-Path $root "target")
            if ($LASTEXITCODE -ne 0) {
                throw "taskbar hook build failed"
            }
        }
        finally {
            Pop-Location
        }
    }

    $exe = Join-Path $root "target/release/neatpane-next.exe"
    $hook = Join-Path $root "target/release/hook_dll.dll"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw "missing $exe; run a release build first"
    }
    if (-not (Test-Path -LiteralPath $hook -PathType Leaf)) {
        throw "missing $hook; build crates/hook-dll first"
    }

    if (-not $MpvDll) {
        foreach ($candidate in @(
            (Join-Path $root "mpv_dev\mpv-2.dll"),
            (Join-Path $root "mpv_dev\libmpv-2.dll")
        )) {
            if (Test-Path -LiteralPath $candidate -PathType Leaf) {
                $MpvDll = $candidate
                break
            }
        }
    }
    if ([string]::IsNullOrWhiteSpace($MpvDll)) {
        throw ("mpv-2.dll was not found. Put the libmpv runtime in mpv_dev\mpv-2.dll " +
            "or pass -MpvDll <path>. Video wallpapers fail without it.")
    }
    $MpvDll = [System.IO.Path]::GetFullPath($MpvDll)
    if (-not (Test-Path -LiteralPath $MpvDll -PathType Leaf)) {
        throw "mpv-2.dll not found: $MpvDll"
    }
    # Git LFS pointer defense: a 1KB text pointer must never ship as the DLL.
    $mpvLength = (Get-Item -LiteralPath $MpvDll).Length
    if ($mpvLength -lt 1MB) {
        throw ("mpv-2.dll is only $mpvLength bytes - Git LFS pointer not resolved " +
            "(checkout without lfs?). Aborting.")
    }

    $stageName = "NeatPane-portable-x64-$Version"
    $stage = Join-Path $Output "staging\portable"
    $zip = Join-Path $Output "$stageName.zip"
    $checksumFile = Join-Path $Output "SHA256SUMS.txt"

    if (Test-Path -LiteralPath (Join-Path $Output "staging")) {
        Remove-Item -LiteralPath (Join-Path $Output "staging") -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null

    $requiredFiles = @(
        (Join-Path $root "LICENSE"),
        (Join-Path $root "NOTICE"),
        (Join-Path $root "README.md")
    )
    $optionalFiles = @(
        (Join-Path $root "THIRD_PARTY_NOTICES.md"),
        (Join-Path $root "README.en.md")
    )

    Copy-Item -LiteralPath $exe -Destination (Join-Path $stage "NeatPane.exe") -Force
    Copy-Item -LiteralPath $hook -Destination (Join-Path $stage "NeatPaneTaskbarHook.dll") -Force
    Copy-Item -LiteralPath $MpvDll -Destination (Join-Path $stage "mpv-2.dll") -Force
    foreach ($file in $requiredFiles) {
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
            throw "Required package file was not found: $file"
        }
        Copy-Item -LiteralPath $file -Destination $stage -Force
    }
    foreach ($file in $optionalFiles) {
        if (Test-Path -LiteralPath $file -PathType Leaf) {
            Copy-Item -LiteralPath $file -Destination $stage -Force
        }
    }

    foreach ($directory in @("widgets", "lang")) {
        $source = Join-Path $root $directory
        if (-not (Test-Path -LiteralPath $source -PathType Container)) {
            throw "Required runtime directory was not found: $source"
        }
        Copy-Item -LiteralPath $source -Destination (Join-Path $stage $directory) -Recurse -Force
    }

    $versionText = @{ version = $Version; target = "win-x64"; executable = "NeatPane.exe" } |
        ConvertTo-Json -Compress
    [IO.File]::WriteAllText(
        (Join-Path $stage "version.json"),
        $versionText,
        (New-Object System.Text.UTF8Encoding($false))
    )

    if (Test-Path -LiteralPath $zip -PathType Leaf) {
        Remove-Item -LiteralPath $zip -Force
    }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal

    $hash = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
    "$hash  $([System.IO.Path]::GetFileName($zip))" |
        Set-Content -LiteralPath $checksumFile -Encoding ascii

    Remove-Item -LiteralPath (Join-Path $Output "staging") -Recurse -Force

    Write-Host ""
    Write-Host "Portable package prepared:"
    Write-Host "  Portable: $zip"
    Write-Host "  Checksum: $checksumFile"
}
finally {
    Pop-Location
}
