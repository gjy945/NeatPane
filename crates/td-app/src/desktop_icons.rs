//! Shell icon extraction for desktop items.
//!
//! The shell returns an `HBITMAP` for a parsing name; WIC converts it to
//! premultiplied BGRA so the renderer can upload it as a Direct2D bitmap.
//! Failures fall back to the renderer's category tiles.

use std::collections::HashMap;
use std::sync::Arc;

use td_core::DesktopItem;
use td_render::IconImage;
use windows::core::{IUnknown, PCWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HGDIOBJ, HPALETTE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICFormatConverter,
    IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICBitmapUsePremultipliedAlpha, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, IBindCtx, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
};

const ICON_PIXELS: u32 = 96;

/// Loads one shell icon per item, keyed by item id.
///
/// Items whose icon cannot be extracted are omitted, so the renderer draws its
/// colored category tile instead.
#[must_use]
pub fn load_icons(items: &[DesktopItem]) -> HashMap<String, Arc<IconImage>> {
    let Some(factory) = wic_factory() else {
        return HashMap::new();
    };

    let mut icons = HashMap::with_capacity(items.len());
    for item in items {
        if let Some(icon) = load_icon(&factory, &item.source) {
            icons.insert(item.id.clone(), icon);
        }
    }
    icons
}

fn wic_factory() -> Option<IWICImagingFactory> {
    // SAFETY: COM is initialized by `DesktopSession` before icons are loaded.
    // The imaging factory is an in-process COM object.
    unsafe {
        CoCreateInstance(
            &CLSID_WICImagingFactory,
            None::<&IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
    }
    .ok()
}

fn load_icon(factory: &IWICImagingFactory, source: &str) -> Option<Arc<IconImage>> {
    let wide: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated and the bind context is optional.
    let item: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>) }.ok()?;
    let size = SIZE {
        cx: ICON_PIXELS as i32,
        cy: ICON_PIXELS as i32,
    };
    // SAFETY: the shell item is live and `SIIGBF_ICONONLY` requests an icon.
    let hbitmap = unsafe { item.GetImage(size, SIIGBF_ICONONLY) }.ok()?;
    let icon = convert(factory, hbitmap);
    // SAFETY: `GetImage` transfers ownership of the bitmap to the caller.
    let _ = unsafe { DeleteObject(HGDIOBJ(hbitmap.0)) };
    icon
}

fn convert(factory: &IWICImagingFactory, hbitmap: HBITMAP) -> Option<Arc<IconImage>> {
    // SAFETY: the bitmap handle is valid until it is deleted by the caller; the
    // WIC objects live for the duration of the conversion.
    unsafe {
        let source = factory
            .CreateBitmapFromHBITMAP(hbitmap, HPALETTE::default(), WICBitmapUsePremultipliedAlpha)
            .ok()?;
        let converter: IWICFormatConverter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let mut width = 0u32;
        let mut height = 0u32;
        converter.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 {
            return None;
        }

        let mut pixels = vec![
            0u8;
            (width as usize)
                .checked_mul(height as usize)?
                .checked_mul(4)?
        ];
        let rect = WICRect {
            X: 0,
            Y: 0,
            Width: width as i32,
            Height: height as i32,
        };
        converter
            .CopyPixels(&rect, width.checked_mul(4)?, &mut pixels)
            .ok()?;
        IconImage::new(width, height, pixels).map(Arc::new)
    }
}
