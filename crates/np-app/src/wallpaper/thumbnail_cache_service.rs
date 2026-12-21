//! Port of the legacy `src/wallpaper/thumbnail_cache_service.h/.cpp`.
//!
//! Wallpaper thumbnail disk cache: `<cacheDir>/<sha1hex>.png`.
//! Key = SHA-1(sourcePath + '|' + modificationTime); PNG decoding/scaling is
//! performed through WIC inside this service.

use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Foundation::SIZE as WIN_SIZE;
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ, HPALETTE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapDecoder, IWICBitmapSource, IWICImagingFactory, WICBitmapEncoderNoCache,
    WICBitmapIgnoreAlpha, WICBitmapInterpolationModeFant, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::utils::wide_to_utf8;

/// Standard SHA-1 (FIPS 180-4) over raw bytes.
fn sha1(message: &[u8]) -> [u8; 20] {
    let mut bytes = message.to_vec();
    let bit_length = (bytes.len() as u64).wrapping_mul(8);
    bytes.push(0x80);
    while bytes.len() % 64 != 56 {
        bytes.push(0x00);
    }
    for i in (0..8).rev() {
        bytes.push((bit_length >> (i * 8)) as u8);
    }

    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    for offset in (0..bytes.len()).step_by(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = ((bytes[offset + i * 4] as u32) << 24)
                | ((bytes[offset + i * 4 + 1] as u32) << 16)
                | ((bytes[offset + i * 4 + 2] as u32) << 8)
                | (bytes[offset + i * 4 + 3] as u32);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = if i < 20 {
                ((b & c) | ((!b) & d), 0x5A827999)
            } else if i < 40 {
                (b ^ c ^ d, 0x6ED9EBA1)
            } else if i < 60 {
                ((b & c) | (b & d) | (c & d), 0x8F1BBCDC)
            } else {
                (b ^ c ^ d, 0xCA62C1D6)
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    for i in 0..5 {
        digest[i * 4] = (h[i] >> 24) as u8;
        digest[i * 4 + 1] = (h[i] >> 16) as u8;
        digest[i * 4 + 2] = (h[i] >> 8) as u8;
        digest[i * 4 + 3] = h[i] as u8;
    }
    digest
}

fn to_hex(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for &byte in data {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0xF) as usize] as char);
    }
    out
}

/// Computes the thumbnail cache key: 40-char lowercase hex SHA-1(path|mtime).
pub fn compute_thumbnail_cache_key(source_path: &str, modification_time: i64) -> String {
    let material = format!("{}|{}", wide_to_utf8(source_path), modification_time);
    to_hex(&sha1(material.as_bytes()))
}

fn key_is_valid(key: &str) -> bool {
    key.len() == 40
        && !key
            .chars()
            .any(|ch| ch == '\\' || ch == '/' || ch == '.' || ch == ',' || ch == ':')
}

fn key_to_path(cache_dir: &str, key: &str) -> PathBuf {
    Path::new(cache_dir).join(format!("{}.png", key))
}

fn filetime_of(path: &str) -> Option<i64> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut data = windows::Win32::Storage::FileSystem::WIN32_FILE_ATTRIBUTE_DATA::default();
    let ok = unsafe {
        windows::Win32::Storage::FileSystem::GetFileAttributesExW(
            PCWSTR(wide.as_ptr()),
            windows::Win32::Storage::FileSystem::GetFileExInfoStandard,
            &mut data as *mut _ as *mut c_void,
        )
    };
    if ok.is_err() {
        return None;
    }
    let ft = data.ftLastWriteTime;
    Some(((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) as i64)
}

/// Wallpaper thumbnail disk cache.
#[derive(Debug, Clone)]
pub struct ThumbnailCacheService {
    cache_dir: String,
}

impl ThumbnailCacheService {
    /// `cache_dir` is created automatically when missing.
    pub fn new(cache_dir: String) -> Self {
        let _ = std::fs::create_dir_all(&cache_dir);
        Self { cache_dir }
    }

    pub fn cache_dir(&self) -> &str {
        &self.cache_dir
    }

    /// Reads the cache. Returns false on miss or corrupt file.
    pub fn get(&self, key: &str, png_bytes: &mut Vec<u8>) -> bool {
        if !key_is_valid(key) {
            return false;
        }
        let Ok(bytes) = std::fs::read(key_to_path(&self.cache_dir, key)) else {
            return false;
        };
        *png_bytes = bytes;
        png_bytes.len() > 8 && png_bytes.starts_with(b"\x89PNG")
    }

    /// Writes the cache. Invalid keys (path separators) return false.
    pub fn put(&self, key: &str, png_bytes: &[u8]) -> bool {
        if !key_is_valid(key) {
            return false;
        }
        let _ = std::fs::create_dir_all(&self.cache_dir);
        let Ok(mut file) = std::fs::File::create(key_to_path(&self.cache_dir, key)) else {
            return false;
        };
        let _ = file.write_all(png_bytes);
        true
    }

    /// Builds a thumbnail PNG for `source_path`, hitting disk cache when
    /// possible. Returns false on corrupt images without writing the cache.
    pub fn get_or_build(
        &self,
        source_path: &str,
        thumb_size: u32,
        png_bytes: &mut Vec<u8>,
    ) -> bool {
        let Some(mtime) = filetime_of(source_path) else {
            return false;
        };
        let key = compute_thumbnail_cache_key(source_path, mtime);
        if self.get(&key, png_bytes) {
            return true;
        }
        let Some(bytes) = build_thumbnail_png(source_path, thumb_size) else {
            return false;
        };
        *png_bytes = bytes;
        self.put(&key, png_bytes)
    }
}

fn wide_path(path: &str) -> HSTRING {
    HSTRING::from(path)
}

/// 图片走 WIC 解码；WIC 无法解码的格式（如视频）回退到 Windows Shell 缩略图。
pub(crate) fn build_thumbnail_png(source_path: &str, thumb_size: u32) -> Option<Vec<u8>> {
    build_thumbnail_png_wic(source_path, thumb_size)
        .or_else(|| build_thumbnail_png_shell(source_path, thumb_size))
}

fn encode_scaled_png(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    thumb_size: u32,
) -> Option<Vec<u8>> {
    let mut width = 0u32;
    let mut height = 0u32;
    unsafe { source.GetSize(&mut width, &mut height) }.ok()?;
    if width == 0 || height == 0 {
        return None;
    }

    // Scale into thumb_size preserving aspect ratio (only downscaling).
    let scale = (thumb_size as f64 / width.max(height) as f64).min(1.0);
    let target_width = ((width as f64 * scale) as u32).max(1);
    let target_height = ((height as f64 * scale) as u32).max(1);

    let scaler = unsafe { factory.CreateBitmapScaler() }.ok()?;
    unsafe {
        scaler
            .Initialize(
                source,
                target_width,
                target_height,
                WICBitmapInterpolationModeFant,
            )
            .ok()?;
    }

    // Encode to a PNG memory block through an OLE memory stream.
    unsafe {
        let ole_stream =
            CreateStreamOnHGlobal(windows::Win32::Foundation::HGLOBAL::default(), true).ok()?;
        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .ok()?;
        encoder
            .Initialize(&ole_stream, WICBitmapEncoderNoCache)
            .ok()?;

        let mut frame_encode = None;
        let mut props = None;
        encoder.CreateNewFrame(&mut frame_encode, &mut props).ok()?;
        let frame_encode = frame_encode?;
        frame_encode.Initialize(props.as_ref()).ok()?;
        frame_encode.SetSize(target_width, target_height).ok()?;

        let mut pixel_format = GUID_WICPixelFormat32bppBGRA;
        frame_encode.SetPixelFormat(&mut pixel_format).ok()?;
        frame_encode.WriteSource(&scaler, std::ptr::null()).ok()?;
        frame_encode.Commit().ok()?;
        encoder.Commit().ok()?;

        // Read the encoded bytes back from the memory stream.
        let global = GetHGlobalFromStream(&ole_stream).ok()?;
        let size = GlobalSize(global);
        if size == 0 {
            return None;
        }
        let locked = GlobalLock(global) as *const u8;
        if locked.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(locked, size).to_vec();
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}

fn build_thumbnail_png_wic(source_path: &str, thumb_size: u32) -> Option<Vec<u8>> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder: IWICBitmapDecoder = factory
            .CreateDecoderFromFilename(
                &wide_path(source_path),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let source: IWICBitmapSource =
            windows::core::Interface::cast::<IWICBitmapSource>(&frame).ok()?;
        encode_scaled_png(&factory, &source, thumb_size)
    }
}

/// 通过 Shell（缩略图提供程序）获取视频等媒体的首帧预览。
fn build_thumbnail_png_shell(source_path: &str, thumb_size: u32) -> Option<Vec<u8>> {
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
        SIIGBF_THUMBNAILONLY,
    };
    let wide: Vec<u16> = source_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let bitmap = item
            .GetImage(
                WIN_SIZE {
                    cx: thumb_size as i32,
                    cy: thumb_size as i32,
                },
                SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        if bitmap.0.is_null() {
            return None;
        }
        let result = (|| -> Option<Vec<u8>> {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let wic_bitmap = factory
                .CreateBitmapFromHBITMAP(bitmap, HPALETTE::default(), WICBitmapIgnoreAlpha)
                .ok()?;
            let source: IWICBitmapSource =
                windows::core::Interface::cast::<IWICBitmapSource>(&wic_bitmap).ok()?;
            encode_scaled_png(&factory, &source, thumb_size)
        })();
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        result
    }
}

/// Default cache directory: `%AppData%/NeatPane/Cache/WallpaperThumb`.
pub fn get_default_thumbnail_cache_directory() -> String {
    let Ok(app_data) =
        (unsafe { SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None) })
    else {
        return String::new();
    };
    let base = unsafe { app_data.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(app_data.0 as *const c_void)) };
    Path::new(&base)
        .join("NeatPane")
        .join("Cache")
        .join("WallpaperThumb")
        .to_string_lossy()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_known_vector() {
        assert_eq!(
            to_hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            to_hex(&sha1(b"")),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
    }

    #[test]
    fn cache_key_is_sha1_of_path_and_mtime() {
        let key = compute_thumbnail_cache_key("C:\\a.png", 123);
        assert_eq!(key.len(), 40);
        assert!(key
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()));
        let expected = to_hex(&sha1(b"C:\\a.png|123"));
        assert_eq!(key, expected);
    }

    #[test]
    fn cache_put_get_roundtrip_and_invalid_keys() {
        let dir = std::env::temp_dir().join(format!("neatpane_thumb_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let service = ThumbnailCacheService::new(dir.to_string_lossy().to_string());
        let key = "a".repeat(40);
        let png = b"\x89PNG\r\n\x1a\npayload".to_vec();
        assert!(!service.get(&key, &mut Vec::new()));
        assert!(service.put(&key, &png));
        let mut out = Vec::new();
        assert!(service.get(&key, &mut out));
        assert_eq!(out, png);
        // Invalid keys.
        assert!(!service.put("short", &png));
        assert!(!service.get("a/b", &mut Vec::new()));
        let bad_key = format!("{}x", "a".repeat(39));
        assert!(service.put(&bad_key, b"notapngdata"));
        assert!(!service.get(&bad_key, &mut Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_or_build_missing_file_returns_false() {
        let service = ThumbnailCacheService::new(
            std::env::temp_dir()
                .join("neatpane_thumb_test_missing")
                .to_string_lossy()
                .to_string(),
        );
        let mut bytes = Vec::new();
        assert!(!service.get_or_build("Z:\\definitely\\missing\\image.png", 64, &mut bytes));
    }
}
