<#
.SYNOPSIS
    Builds the NeatPane portable package.

.DESCRIPTION
    Builds the release host and taskbar hook DLL, stages the executable with the
    license and readme files, writes version.json, zips the folder under
    artifacts\, and writes a SHA-256 checksum next to the archive.

.PARAMETER Version
    Overrides the version read from Cargo metadata.

.PARAMETER Output
    Output directory. Defaults to artifacts.

.PARAMETER SkipBuild
    Reuses an existing release build.

.EXAMPLE
    ./scripts/package.ps1
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$Output = "artifacts",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $Version) {
        $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
        $package = $metadata.packages | Where-Object { $_.name -eq "td-app" } | Select-Object -First 1
        if (-not $package) {
            throw "td-app package not found in Cargo metadata"
        }
        $Version = $package.version
    }

    if (-not $SkipBuild) {
        cargo build --release -p td-app
        if ($LASTEXITCODE -ne 0) {
            throw "release build failed"
        }
        # The hook DLL is a standalone workspace with a static CRT; share the
        # main target directory so packaging picks it up from one place.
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

    $exe = Join-Path $root "target/release/neatpane.exe"
    $hook = Join-Path $root "target/release/hook_dll.dll"
    if (-not (Test-Path $exe)) {
        throw "missing $exe; run a release build first"
    }

    $Output = Join-Path $root $Output
    $stageName = "NeatPane-v$Version-win-x64"
    $stage = Join-Path $Output $stageName
    $zip = Join-Path $Output "$stageName.zip"
    $checksumFile = "$zip.sha256"

    if (Test-Path $stage) {
        Remove-Item -Recurse -Force $stage
    }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    New-Item -ItemType Directory -Force -Path $Output | Out-Null

    Copy-Item $exe (Join-Path $stage "NeatPane.exe")
    if (Test-Path $hook) {
        Copy-Item $hook (Join-Path $stage "NeatPaneTaskbarHook.dll")
    }
    foreach ($file in @("LICENSE", "NOTICE", "README.md", "README.en.md")) {
        $source = Join-Path $root $file
        if (Test-Path $source) {
            Copy-Item $source (Join-Path $stage $file)
        }
    }

    $widgets = Join-Path $root "widgets"
    if (Test-Path $widgets) {
        Copy-Item $widgets (Join-Path $stage "widgets") -Recurse
    }

    $lang = Join-Path $root "lang"
    if (Test-Path $lang) {
        Copy-Item $lang (Join-Path $stage "lang") -Recurse
    }

    $webSettings = Join-Path $root "assets\web-settings"
    if (Test-Path $webSettings) {
        $webSettingsStage = Join-Path $stage "data\web-settings"
        New-Item -ItemType Directory -Force -Path $webSettingsStage | Out-Null
        Copy-Item (Join-Path $webSettings "*") $webSettingsStage -Recurse
    }

    $versionJson = @{ version = $Version; target = "win-x64"; executable = "NeatPane.exe" } |
        ConvertTo-Json -Compress
    [IO.File]::WriteAllText(
        (Join-Path $stage "version.json"),
        $versionJson,
        (New-Object System.Text.UTF8Encoding($false))
    )

    if (Test-Path $zip) {
        Remove-Item -Force $zip
    }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal -Force

    $hash = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
    $checksum = "$hash  $([IO.Path]::GetFileName($zip))"
    [IO.File]::WriteAllText(
        $checksumFile,
        $checksum,
        (New-Object System.Text.UTF8Encoding($false))
    )

    Write-Host "package: $zip"
    Write-Host "sha256:  $checksum"
}
finally {
    Pop-Location
}
