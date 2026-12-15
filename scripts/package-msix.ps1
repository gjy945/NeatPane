<#
.SYNOPSIS
    Builds an unsigned MSIX package from the release output.

.DESCRIPTION
    Stages the executable, widgets and manifest, generates the required logo
    images, and packs them with MakeAppx from the Windows SDK. The package is
    unsigned; install it with a development certificate or sign it with
    signtool before distribution.

.PARAMETER Version
    Four-part package version. Defaults to the Cargo version plus ".0".

.PARAMETER SkipBuild
    Reuses an existing release build.
#>
[CmdletBinding()]
param(
    [string]$Version,
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $SkipBuild) {
        cargo build --release -p td-app
        if ($LASTEXITCODE -ne 0) { throw "release build failed" }
    }
    if (-not $Version) {
        $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
        $package = $metadata.packages | Where-Object { $_.name -eq "td-app" } | Select-Object -First 1
        $Version = "$($package.version).0"
    }

    Add-Type -AssemblyName System.Drawing
    $out = Join-Path $root "artifacts"
    $stage = Join-Path $out "msix\NeatPane"
    $msix = Join-Path $out "NeatPane-$Version-x64.msix"
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "Assets") | Out-Null
    New-Item -ItemType Directory -Force -Path $out | Out-Null

    Copy-Item (Join-Path $root "target\release\neatpane.exe") (Join-Path $stage "NeatPane.exe")
    if (Test-Path (Join-Path $root "widgets")) {
        Copy-Item (Join-Path $root "widgets") (Join-Path $stage "widgets") -Recurse
    }
    if (Test-Path (Join-Path $root "lang")) {
        Copy-Item (Join-Path $root "lang") (Join-Path $stage "lang") -Recurse
    }
    if (Test-Path (Join-Path $root "assets\web-settings")) {
        $webSettingsStage = Join-Path $stage "data\web-settings"
        New-Item -ItemType Directory -Force -Path $webSettingsStage | Out-Null
        Copy-Item (Join-Path $root "assets\web-settings\*") $webSettingsStage -Recurse
    }
    $manifest = Get-Content (Join-Path $root "packaging\AppxManifest.xml") -Raw
    $manifest = $manifest -replace 'Version="0\.1\.0\.0"', "Version=`"$Version`""
    [IO.File]::WriteAllText((Join-Path $stage "AppxManifest.xml"), $manifest, (New-Object System.Text.UTF8Encoding($false)))

    $logos = @{
        "StoreLogo.png" = 50
        "Square44x44Logo.png" = 44
        "Square150x150Logo.png" = 150
        "Wide310x150Logo.png" = $null
    }
    foreach ($name in $logos.Keys) {
        $width = if ($logos[$name]) { $logos[$name] } else { 310 }
        $height = if ($logos[$name]) { $logos[$name] } else { 150 }
        $bitmap = New-Object System.Drawing.Bitmap $width, $height
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        $graphics.Clear([System.Drawing.Color]::FromArgb(32, 36, 44))
        $brush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(96, 165, 250))
        $size = [Math]::Floor([Math]::Min($width, $height) * 0.5)
        $graphics.FillEllipse($brush, [Math]::Floor(($width - $size) / 2), [Math]::Floor(($height - $size) / 2), $size, $size)
        $graphics.Dispose()
        $bitmap.Save((Join-Path $stage "Assets\$name"), [System.Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
    }

    $makeappx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $makeappx) {
        Write-Warning "MakeAppx.exe was not found; staged package is under $stage"
        return
    }
    & $makeappx.FullName pack /d $stage /p $msix /o
    if ($LASTEXITCODE -ne 0) { throw "MakeAppx failed" }
    $hash = (Get-FileHash $msix -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$msix.sha256", "$hash  $(Split-Path -Leaf $msix)", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "msix:   $msix"
    Write-Host "sha256: $hash"
}
finally {
    Pop-Location
}
