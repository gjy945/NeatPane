//! Samples the average luminance of the top strip of the current desktop
//! wallpaper so the Shell Bar can switch between Light and Dark tokens
//! automatically (in addition to `AppsUseLightTheme`).

use std::path::PathBuf;

use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapDecoder,
    IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

/// Luminance threshold (0..1) separating Light and Dark bar themes.
pub const LIGHT_THEME_LUMINANCE_THRESHOLD: f32 = 0.52;

const SAMPLE_WIDTH: u32 = 64;
const SAMPLE_HEIGHT: u32 = 64;
/// Only the top strip of the wallpaper sits behind the docked bar.
const TOP_STRIP_FRACTION: usize = 6; // top 1/6 ≈ 16.7%

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn registry_wallpaper_path() -> Option<PathBuf> {
    let sub_key = wide("Control Panel\\Desktop");
    let mut key = HKEY::default();
    // SAFETY: key name is NUL-terminated and `key` receives the handle.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub_key.as_ptr()), Some(0), KEY_READ, &mut key) }
        .is_err()
    {
        return None;
    }
    let value_name = wide("Wallpaper");
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let mut value_type = Default::default();
    // SAFETY: buffers are writable and sized in bytes.
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    // SAFETY: closes the handle opened above.
    let _ = unsafe { RegCloseKey(key) };
    if status.is_err() || value_type != REG_SZ || size < 4 {
        return None;
    }
    let units = ((size as usize) / 2).min(buffer.len());
    let end = buffer[..units].iter().position(|&unit| unit == 0).unwrap_or(units);
    let path = String::from_utf16_lossy(&buffer[..end]);
    if path.trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

fn spi_wallpaper_path() -> Option<PathBuf> {
    let mut buffer = [0u16; 520];
    // SAFETY: buffer is writable and sized in UTF-16 units.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buffer.len() as u32,
            Some(buffer.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_err() {
        return None;
    }
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    let path = String::from_utf16_lossy(&buffer[..end]);
    if path.trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

fn transcoded_wallpaper_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    let path = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Themes")
        .join("TranscodedWallpaper");
    path.exists().then_some(path)
}

fn candidate_wallpaper_paths() -> Vec<PathBuf> {
    // Windows keeps a transcoded copy of the active wallpaper (including
    // slideshows); the registry/SPI paths cover older/custom setups.
    let mut paths = Vec::new();
    if let Some(path) = transcoded_wallpaper_path() {
        paths.push(path);
    }
    if let Some(path) = registry_wallpaper_path() {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    if let Some(path) = spi_wallpaper_path() {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// Average perceived luminance (0..1) of the top strip of a BGRA bitmap.
pub fn top_strip_luminance(bgra: &[u8], width: u32, height: u32) -> Option<f32> {
    let width = width as usize;
    let height = height as usize;
    if width == 0 || height == 0 || bgra.len() < width * height * 4 {
        return None;
    }
    let rows = (height / TOP_STRIP_FRACTION).max(1).min(height);
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for row in 0..rows {
        for col in 0..width {
            let offset = (row * width + col) * 4;
            let b = bgra[offset] as f64 / 255.0;
            let g = bgra[offset + 1] as f64 / 255.0;
            let r = bgra[offset + 2] as f64 / 255.0;
            sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
            count += 1;
        }
    }
    (count > 0).then(|| (sum / count as f64) as f32)
}

/// Whether the wallpaper top strip should use Light tokens.
pub fn light_theme_for_luminance(luminance: f32) -> bool {
    luminance >= LIGHT_THEME_LUMINANCE_THRESHOLD
}

fn decode_top_luminance(path: &std::path::Path) -> Option<f32> {
    // SAFETY: COM/WIC calls follow the standard factory pipeline and all
    // buffers outlive their calls.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let path_text = path.to_string_lossy();
        let path_string = HSTRING::from(path_text.as_ref());
        let decoder: IWICBitmapDecoder = factory
            .CreateDecoderFromFilename(
                &path_string,
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let source: IWICBitmapSource = frame.cast().ok()?;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(
                &source,
                SAMPLE_WIDTH,
                SAMPLE_HEIGHT,
                WICBitmapInterpolationModeFant,
            )
            .ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut pixels = vec![0u8; (SAMPLE_WIDTH * SAMPLE_HEIGHT * 4) as usize];
        converter
            .CopyPixels(
                std::ptr::null(),
                SAMPLE_WIDTH * 4,
                &mut pixels,
            )
            .ok()?;
        top_strip_luminance(&pixels, SAMPLE_WIDTH, SAMPLE_HEIGHT)
    }
}

/// Decodes the current wallpaper and returns the top-strip average luminance.
/// Returns `None` when no wallpaper file is available (solid color, slideshow
/// without a transcoded copy, or decode failure); callers then fall back to
/// the system light/dark setting.
pub fn sample_top_wallpaper_luminance() -> Option<f32> {
    for path in candidate_wallpaper_paths() {
        if let Some(luma) = decode_top_luminance(&path) {
            return Some(luma);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_distinguishes_bright_and_dark_top_strips() {
        let mut white = vec![0u8; 8 * 8 * 4];
        for px in white.chunks_exact_mut(4) {
            px[0] = 245;
            px[1] = 245;
            px[2] = 245;
            px[3] = 255;
        }
        let mut black = vec![0u8; 8 * 8 * 4];
        for px in black.chunks_exact_mut(4) {
            px[0] = 12;
            px[1] = 10;
            px[2] = 8;
            px[3] = 255;
        }
        let lw = top_strip_luminance(&white, 8, 8).unwrap();
        let lb = top_strip_luminance(&black, 8, 8).unwrap();
        assert!(lw > 0.9 && light_theme_for_luminance(lw));
        assert!(lb < 0.1 && !light_theme_for_luminance(lb));
    }

    #[test]
    fn only_top_rows_affect_luminance() {
        // Top strip white, lower rows black: luminance must stay bright.
        let (w, h) = (12u32, 12u32);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for row in 0..h as usize {
            let bright = row < 2; // 12 / 6 = 2 rows sampled
            for col in 0..w as usize {
                let offset = (row * w as usize + col) * 4;
                let v = if bright { 240 } else { 0 };
                pixels[offset] = v;
                pixels[offset + 1] = v;
                pixels[offset + 2] = v;
                pixels[offset + 3] = 255;
            }
        }
        let luma = top_strip_luminance(&pixels, w, h).unwrap();
        assert!(luma > 0.85);
    }

    #[test]
    fn short_buffers_are_rejected() {
        assert_eq!(top_strip_luminance(&[0u8; 4], 8, 8), None);
        assert_eq!(top_strip_luminance(&[], 0, 0), None);
    }
}
