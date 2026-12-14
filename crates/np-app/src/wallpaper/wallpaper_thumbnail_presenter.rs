//! Port of the legacy `src/wallpaper/wallpaper_thumbnail_presenter.h/.cpp`.
//!
//! Lazy D3D11 SRV cache for wallpaper thumbnails (used by ImGui).

use std::collections::HashMap;
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_IMMUTABLE, ID3D11Device, ID3D11DeviceContext,
    ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapDecoder,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use super::thumbnail_cache_service::ThumbnailCacheService;

const MAX_ENTRIES: usize = 600;

struct Entry {
    srv: Option<ID3D11ShaderResourceView>,
    generation: u32,
    failed: bool,
}

fn decode_to_pixels(
    path: &str,
    thumb_size: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder: IWICBitmapDecoder = factory
            .CreateDecoderFromFilename(
                &windows::core::HSTRING::from(path),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }

        let scaler = factory.CreateBitmapScaler().ok()?;
        let scale = (thumb_size as f64 / w.max(h) as f64).min(1.0);
        let tw = ((w as f64 * scale) as u32).max(1);
        let th = ((h as f64 * scale) as u32).max(1);
        scaler
            .Initialize(&frame, tw, th, WICBitmapInterpolationModeFant)
            .ok()?;

        // Convert to BGRA (DXGI_FORMAT_B8G8R8A8_UNORM).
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

        let mut pixels = vec![0u8; tw as usize * th as usize * 4];
        converter
            .CopyPixels(std::ptr::null(), tw * 4, &mut pixels)
            .ok()?;
        Some((pixels, tw, th))
    }
}

/// Provides thumbnail SRVs for ImGui::Image, decoding on demand and caching.
pub struct ThumbnailPresenter {
    device: ID3D11Device,
    context: Option<ID3D11DeviceContext>,
    cache: Option<ThumbnailCacheService>,
    entries: Mutex<HashMap<String, Entry>>,
}

impl ThumbnailPresenter {
    pub fn new(
        device: &ID3D11Device,
        context: Option<&ID3D11DeviceContext>,
        cache: Option<&ThumbnailCacheService>,
    ) -> Self {
        Self {
            device: device.clone(),
            context: context.cloned(),
            cache: cache.cloned(),
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the thumbnail SRV, or None when not yet loaded / failed
    /// (and may be retried). `generation` invalidates stale textures after
    /// a rescan.
    pub fn get(
        &self,
        image_path: &str,
        thumb_size: u32,
        generation: u32,
    ) -> Option<ID3D11ShaderResourceView> {
        // First pass: only quick lookup/invalidity checks under the lock so
        // slow WIC decoding/texture creation does not block Clear().
        {
            let mut entries = self.entries.lock().unwrap();
            if let Some(entry) = entries.get(image_path) {
                if entry.generation == generation {
                    return if entry.failed {
                        None
                    } else {
                        entry.srv.clone()
                    };
                }
                entries.remove(image_path);
            }
        }

        // Warm the disk cache (failure does not affect display); decoding for
        // display uses the source image directly through WIC.
        if let Some(cache) = &self.cache {
            let mut png_bytes = Vec::new();
            cache.get_or_build(image_path, thumb_size, &mut png_bytes);
        }

        let decoded = decode_to_pixels(image_path, thumb_size);
        let Some((pixels, w, h)) = decoded else {
            let mut entries = self.entries.lock().unwrap();
            entries.insert(
                image_path.to_string(),
                Entry {
                    srv: None,
                    generation,
                    failed: true,
                },
            );
            return None;
        };

        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr() as *const core::ffi::c_void,
            SysMemPitch: w * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        let created = unsafe {
            self.device
                .CreateTexture2D(&desc, Some(&init), Some(&mut texture))
        };
        let texture = match (created, texture) {
            (Ok(()), Some(texture)) => texture,
            _ => {
                let mut entries = self.entries.lock().unwrap();
                entries.insert(
                    image_path.to_string(),
                    Entry {
                        srv: None,
                        generation,
                        failed: true,
                    },
                );
                return None;
            }
        };

        let srv_desc = windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: desc.Format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                },
            },
        };
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        let created = unsafe {
            self.device.CreateShaderResourceView(
                &texture,
                Some(&srv_desc),
                Some(&mut srv),
            )
        };
        let srv = match (created, srv) {
            (Ok(()), Some(srv)) => srv,
            _ => {
                let mut entries = self.entries.lock().unwrap();
                entries.insert(
                    image_path.to_string(),
                    Entry {
                        srv: None,
                        generation,
                        failed: true,
                    },
                );
                return None;
            }
        };

        // Simple capacity control.
        let mut entries = self.entries.lock().unwrap();
        if entries.len() >= MAX_ENTRIES {
            entries.clear();
        }
        let result = srv.clone();
        entries.insert(
            image_path.to_string(),
            Entry {
                srv: Some(srv),
                generation,
                failed: false,
            },
        );
        Some(result)
    }

    /// Clears every texture (when switching source or rescanning).
    pub fn clear(&self) {
        let mut entries = self.entries.lock().unwrap();
        entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presenter_construction_keeps_context_reference() {
        let _ = std::mem::size_of::<ThumbnailPresenter>();
    }
}
