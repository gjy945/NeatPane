<#
.SYNOPSIS
    Builds an unsigned MSIX package from the release output.

.DESCRIPTION
    Stages the executable, widgets and manifest, generates the required logo
    images, and packs them with MakeAppx from the Windows SDK. The package is
    unsigned; install it with a development certificate or sign it with
    signtool before distribution.

.PARAMETER Version
    Four-part package version. Defaults to version.json (falling back to the
    Cargo version plus ".0").

.PARAMETER SkipBuild
    Reuses an existing release build.

.PARAMETER CertificateThumbprint
    Optional SHA-1 thumbprint of a code-signing certificate in
    Cert:\CurrentUser\My. When supplied, the packed MSIX is signed with
    signtool and the SHA-256 file is generated after signing.
#>
[CmdletBinding()]
param(
    [string]$Version,
    [switch]$SkipBuild,
    [string]$CertificateThumbprint
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $SkipBuild) {
        cargo build --release -p np-app
        if ($LASTEXITCODE -ne 0) { throw "release build failed" }
    }
    if (-not $Version) {
        $versionJson = Join-Path $root "version.json"
        if (Test-Path -LiteralPath $versionJson -PathType Leaf) {
            $Version = (Get-Content -LiteralPath $versionJson -Encoding UTF8 -Raw |
                ConvertFrom-Json).version
        }
        else {
            $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
            $package = $metadata.packages | Where-Object { $_.name -eq "np-app" } | Select-Object -First 1
            $Version = "$($package.version).0"
        }
    }
    if ($Version -notmatch '^\d+\.\d+\.\d+\.\d+$') {
        throw "version must use A.B.C.D format, got '$Version'"
    }

    Add-Type -AssemblyName System.Drawing
    $out = Join-Path $root "artifacts\v$Version"
    $staging = Join-Path $out "staging"
    $stage = Join-Path $staging "msix\NeatPane"
    $msix = Join-Path $out "NeatPane-$Version-x64.msix"
    if (Test-Path $staging) { Remove-Item -Recurse -Force $staging }
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "Assets") | Out-Null
    New-Item -ItemType Directory -Force -Path $out | Out-Null

    Copy-Item (Join-Path $root "target\release\neatpane-next.exe") (Join-Path $stage "NeatPane.exe")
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
    # Read the UTF-8 manifest explicitly: Windows PowerShell 5.1 otherwise
    # decodes it with the ANSI/GBK code page and double-encodes the Chinese
    # display name into mojibake.
    $manifest = Get-Content -LiteralPath (Join-Path $root "packaging\AppxManifest.xml") -Encoding UTF8 -Raw
    $manifest = $manifest -replace 'Version="0\.1\.0\.0"', "Version=`"$Version`""
    [IO.File]::WriteAllText((Join-Path $stage "AppxManifest.xml"), $manifest, (New-Object System.Text.UTF8Encoding($false)))

    # Tile art comes from the same icon.ico the app embeds, so the Store
    # listing never drifts from the exe/tray branding.
    $appIcon = [System.Drawing.Icon]::new((Join-Path $root "crates\np-app\assets\icons\icon.ico"), 256, 256)
    $iconBitmap = $appIcon.ToBitmap()
    # Average the icon border so wide tiles blend into the artwork instead of
    # showing a seam against a single sampled corner.
    $edgeR = 0; $edgeG = 0; $edgeB = 0; $edgeCount = 0
    $last = $iconBitmap.Width - 1
    for ($i = 0; $i -le $last; $i += 4) {
        foreach ($pixel in @(
            $iconBitmap.GetPixel($i, 0),
            $iconBitmap.GetPixel($i, $last),
            $iconBitmap.GetPixel(0, $i),
            $iconBitmap.GetPixel($last, $i)
        )) {
            $edgeR += $pixel.R; $edgeG += $pixel.G; $edgeB += $pixel.B; $edgeCount++
        }
    }
    $background = [System.Drawing.Color]::FromArgb(
        [Math]::Round($edgeR / $edgeCount),
        [Math]::Round($edgeG / $edgeCount),
        [Math]::Round($edgeB / $edgeCount)
    )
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
        $graphics.Clear($background)
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $graphics.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        if ($width -eq $height) {
            $graphics.DrawImage($iconBitmap, 0, 0, $width, $height)
        } else {
            $side = $height
            $graphics.DrawImage($iconBitmap, [Math]::Floor(($width - $side) / 2), 0, $side, $side)
        }
        $graphics.Dispose()
        $bitmap.Save((Join-Path $stage "Assets\$name"), [System.Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
    }
    $iconBitmap.Dispose()
    $appIcon.Dispose()

    $makeappx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $makeappx) {
        Write-Warning "MakeAppx.exe was not found; staged package is under $stage"
        return
    }
    & $makeappx.FullName pack /d $stage /p $msix /o
    if ($LASTEXITCODE -ne 0) { throw "MakeAppx failed" }
    if ($CertificateThumbprint) {
        $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1
        if (-not $signtool) {
            throw "signtool.exe was not found; install the Windows SDK or omit -CertificateThumbprint"
        }
        $thumb = ($CertificateThumbprint -replace '\s', '').ToUpperInvariant()
        & $signtool.FullName sign /fd SHA256 /sha1 $thumb $msix
        if ($LASTEXITCODE -ne 0) { throw "signtool sign failed" }
        Write-Host "signed: certificate $thumb"
    }
    $hash = (Get-FileHash $msix -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$msix.sha256", "$hash  $(Split-Path -Leaf $msix)", (New-Object System.Text.UTF8Encoding($false)))
    Remove-Item -LiteralPath $staging -Recurse -Force
    Write-Host "msix:   $msix"
    Write-Host "sha256: $hash"
}
finally {
    Pop-Location
}
