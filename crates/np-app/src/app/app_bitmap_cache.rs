//! Port of the legacy `src/app/app_bitmap_cache.cpp` cache half.
//!
//! HBITMAP pixel extraction, Direct2D bitmap caching and the icon
//! beautification pixel pipeline via `app_icon_beautify`.

use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1Bitmap1, ID2D1RenderTarget, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_PROPERTIES1,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};

use crate::app::desktop_app::DesktopApp;

/// Extracted BGRA pixels of one bitmap.
pub(crate) struct IconPixelBuffer {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u32>,
}

fn pixel_alpha(pixel: u32) -> u32 {
    (pixel >> 24) & 0xff
}

/// Forces fully transparent pixels to zero and premultiplies partial alpha.
fn normalize_premultiplied_bgra(pixels: &mut [u32]) {
    let mut has_alpha = false;
    let mut has_visible_color = false;
    for &pixel in pixels.iter() {
        if pixel_alpha(pixel) != 0 {
            has_alpha = true;
        }
        if (pixel & 0x00ff_ffff) != 0 {
            has_visible_color = true;
        }
    }
    if !has_alpha && has_visible_color {
        for pixel in pixels.iter_mut() {
            if (*pixel & 0x00ff_ffff) != 0 {
                *pixel |= 0xff00_0000;
            }
        }
    }
    let mut needs_premultiply = false;
    for &pixel in pixels.iter() {
        let alpha = pixel_alpha(pixel);
        if alpha == 0 || alpha == 255 {
            continue;
        }
        if ((pixel >> 16) & 0xff) > alpha
            || ((pixel >> 8) & 0xff) > alpha
            || (pixel & 0xff) > alpha
        {
            needs_premultiply = true;
            break;
        }
    }
    for pixel in pixels.iter_mut() {
        let alpha = pixel_alpha(*pixel);
        if alpha == 0 {
            *pixel = 0;
            continue;
        }
        if !needs_premultiply || alpha == 255 {
            continue;
        }
        let red = (*pixel >> 16) & 0xff;
        let green = (*pixel >> 8) & 0xff;
        let blue = *pixel & 0xff;
        *pixel = (alpha << 24)
            | (((red * alpha + 127) / 255) << 16)
            | (((green * alpha + 127) / 255) << 8)
            | ((blue * alpha + 127) / 255);
    }
}

/// Legacy `ReadHBitmapPixels`.
pub(crate) fn read_hbitmap_pixels(bitmap: HBITMAP) -> Option<IconPixelBuffer> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut info = BITMAP::default();
    // SAFETY: `info` is a writable BITMAP buffer.
    let copied = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut info as *mut BITMAP).cast()),
        )
    };
    if copied == 0 {
        return None;
    }
    let width = info.bmWidth;
    let height = info.bmHeight.abs();
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut pixels = vec![0u32; width as usize * height as usize];

    if !info.bmBits.is_null() && info.bmBitsPixel == 32 {
        let stride = info.bmWidthBytes.unsigned_abs() as usize;
        // SAFETY: the DIB owns `width * height` BGRA pixels with `stride` bytes per row.
        let source = unsafe { std::slice::from_raw_parts(info.bmBits.cast::<u8>(), stride * height as usize) };
        for y in 0..height as usize {
            let row = &source[y * stride..y * stride + width as usize * 4];
            for (x, chunk) in row.chunks_exact(4).enumerate() {
                pixels[y * width as usize + x] =
                    u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            }
        }
        normalize_premultiplied_bgra(&mut pixels);
        return Some(IconPixelBuffer {
            width,
            height,
            pixels,
        });
    }

    // SAFETY: plain GDI screen DC acquisition.
    let screen_dc = unsafe { GetDC(None) };
    if screen_dc.is_invalid() {
        return None;
    }
    let mut bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: the DC and pixel buffer are valid for the call.
    let ok = unsafe {
        GetDIBits(
            screen_dc,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut bitmap_info,
            DIB_RGB_COLORS,
        )
    } != 0;
    // SAFETY: releases the acquired DC.
    unsafe {
        let _ = ReleaseDC(Some(HWND(std::ptr::null_mut())), screen_dc);
    }
    if !ok {
        return None;
    }
    normalize_premultiplied_bgra(&mut pixels);
    Some(IconPixelBuffer {
        width,
        height,
        pixels,
    })
}

impl DesktopApp {
    /// Legacy `GetD2DIconCacheKey`.
    #[must_use]
    pub(crate) fn get_d2d_icon_cache_key(bitmap: HBITMAP, beautified: bool) -> usize {
        let key = bitmap.0 as usize;
        if !beautified {
            return key;
        }
        key ^ 0x9e37_79b9_7f4a_7c15usize
    }

    /// Legacy `EraseD2DIconCacheForBitmap`.
    pub(crate) fn erase_d2d_icon_cache_for_bitmap(&self, bitmap: HBITMAP) {
        if bitmap.is_invalid() {
            return;
        }
        self.d2d_icon_cache
            .borrow_mut()
            .remove(&Self::get_d2d_icon_cache_key(bitmap, false));
        self.d2d_icon_cache
            .borrow_mut()
            .remove(&Self::get_d2d_icon_cache_key(bitmap, true));
    }

    /// Legacy `CreateD2DBitmapFromHBitmap`.
    #[must_use]
    pub(crate) fn create_d2d_bitmap_from_hbitmap(
        &self,
        bitmap: HBITMAP,
        beautify: bool,
    ) -> Option<ID2D1Bitmap1> {
        if bitmap.is_invalid() {
            return None;
        }
        let context = self.d2d_context.as_ref()?;
        let buffer = read_hbitmap_pixels(bitmap)?;
        let mut pixels = buffer.pixels;
        if beautify {
            pixels = crate::app::app_icon_beautify::beautify_icon_pixels(
                &pixels,
                buffer.width,
                buffer.height,
                self,
            );
        }
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..D2D1_BITMAP_PROPERTIES1::default()
        };
        // SAFETY: the pixel buffer lives through the call; D2D copies it.
        let created = unsafe {
            context.CreateBitmap(
                D2D_SIZE_U {
                    width: buffer.width as u32,
                    height: buffer.height as u32,
                },
                Some(pixels.as_ptr().cast()),
                (buffer.width * 4) as u32,
                &properties,
            )
        };
        created.ok()
    }

    /// Legacy `GetOrCreateD2DBitmap(HBITMAP, bool)`.
    #[must_use]
    pub(crate) fn get_or_create_d2d_bitmap(
        &self,
        bitmap: HBITMAP,
        beautify: bool,
    ) -> Option<ID2D1Bitmap1> {
        if bitmap.is_invalid() {
            return None;
        }
        let key = Self::get_d2d_icon_cache_key(bitmap, beautify);
        if let Some(cached) = self.d2d_icon_cache.borrow().get(&key) {
            return Some(cached.clone());
        }
        let created = self.create_d2d_bitmap_from_hbitmap(bitmap, beautify)?;
        self.d2d_icon_cache
            .borrow_mut()
            .insert(key, created.clone());
        Some(created)
    }

    /// Legacy `GetOrCreateD2DBitmap(HBITMAP)` using the beautify setting.
    #[must_use]
    pub(crate) fn get_or_create_d2d_bitmap_default(
        &self,
        bitmap: HBITMAP,
    ) -> Option<ID2D1Bitmap1> {
        self.get_or_create_d2d_bitmap(bitmap, self.icon_beautify_enabled)
    }

    /// Legacy `GetOrCreateD2DBitmap(ID2D1RenderTarget*, HBITMAP)`.
    #[must_use]
    pub(crate) fn get_or_create_d2d_bitmap_for_target(
        &self,
        target: &ID2D1RenderTarget,
        bitmap: HBITMAP,
    ) -> Option<ID2D1Bitmap> {
        if bitmap.is_invalid() {
            return None;
        }
        let _ = target;
        let created = self.get_or_create_d2d_bitmap_default(bitmap)?;
        windows::core::Interface::cast::<ID2D1Bitmap>(&created).ok()
    }

    /// Size of a cached bitmap in device pixels.
    #[must_use]
    pub(crate) fn d2d_bitmap_pixel_size(bitmap: &ID2D1Bitmap) -> SIZE {
        // SAFETY: plain COM getter on a live bitmap.
        let size = unsafe { bitmap.GetPixelSize() };
        SIZE {
            cx: size.width as i32,
            cy: size.height as i32,
        }
    }
}
