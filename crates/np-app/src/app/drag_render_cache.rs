//! Port of legacy `src/app/drag_render_cache.cpp`.
//!
//! Cached off-screen surface used while rendering a drag preview.

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_INTERPOLATION_MODE,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// Bitmap and device context reused across drag-preview frames.
#[derive(Default)]
pub struct DragRenderCache {
    bitmap: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
    revision: u64,
    context: Option<ID2D1DeviceContext>,
}

/// Rectangle helper matching `D2D1::RectF`.
fn rect_f(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

impl DragRenderCache {
    /// Legacy `Reset`.
    pub fn reset(&mut self) {
        self.bitmap = None;
        self.width = 0;
        self.height = 0;
        self.revision = 0;
        if let Some(context) = &self.context {
            // SAFETY: clears the target on the cache-owned context.
            unsafe { context.SetTarget(None::<&windows::Win32::Graphics::Direct2D::ID2D1Image>) };
        }
    }

    /// Legacy `Ensure`.
    pub fn ensure(
        &mut self,
        device: Option<&ID2D1Device>,
        pixel_size: D2D_SIZE_U,
        revision: u64,
        draw_static: Option<&dyn Fn(&ID2D1DeviceContext)>,
    ) -> bool {
        let (Some(device), Some(draw_static)) = (device, draw_static) else {
            return false;
        };
        if pixel_size.width == 0 || pixel_size.height == 0 {
            return false;
        }

        if self.bitmap.is_some()
            && self.width == pixel_size.width
            && self.height == pixel_size.height
            && self.revision == revision
        {
            return true;
        }

        if self.context.is_none() {
            // SAFETY: creates a cache-owned device context.
            let Ok(context) = (unsafe { device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) })
            else {
                return false;
            };
            self.context = Some(context);
        }
        let Some(context) = self.context.clone() else {
            return false;
        };

        self.bitmap = None;
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 0.0,
            dpiY: 0.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        // SAFETY: creates the cache target bitmap.
        let Ok(bitmap) = (unsafe {
            context.CreateBitmap(pixel_size, None, 0, &properties)
        }) else {
            return false;
        };
        self.bitmap = Some(bitmap.clone());

        // SAFETY: draws the static scene into the cache surface.
        unsafe {
            context.SetTarget(&bitmap);
            context.SetDpi(96.0, 96.0);
            context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            context.BeginDraw();
            let clear = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            };
            context.Clear(Some(&clear));
        }
        draw_static(&context);
        // SAFETY: closes the cache draw batch.
        let draw_result = unsafe {
            let result = context.EndDraw(None, None);
            context.SetTarget(None::<&windows::Win32::Graphics::Direct2D::ID2D1Image>);
            result
        };
        if draw_result.is_err() {
            self.bitmap = None;
            return false;
        }

        self.width = pixel_size.width;
        self.height = pixel_size.height;
        self.revision = revision;
        true
    }

    /// Legacy `Draw`: blits the cache at the origin.
    pub fn draw(&self, context: Option<&ID2D1DeviceContext>) {
        let (Some(context), Some(bitmap)) = (context, &self.bitmap) else {
            return;
        };
        // SAFETY: plain bitmap size query.
        let size: D2D_SIZE_F = unsafe { bitmap.GetSize() };
        let destination = rect_f(0.0, 0.0, size.width, size.height);
        // SAFETY: draws the cache-owned bitmap.
        unsafe {
            context.DrawBitmap(
                bitmap,
                Some(&destination),
                1.0,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
                None,
            );
        }
    }

    /// Legacy `DrawAt`.
    pub fn draw_at(
        &self,
        context: Option<&ID2D1DeviceContext>,
        destination: windows_numerics::Vector2,
        interpolation: D2D1_INTERPOLATION_MODE,
    ) -> bool {
        let (Some(context), Some(bitmap)) = (context, &self.bitmap) else {
            return false;
        };
        // SAFETY: plain bitmap size query.
        let size: D2D_SIZE_F = unsafe { bitmap.GetSize() };
        let destination = rect_f(
            destination.X,
            destination.Y,
            destination.X + size.width,
            destination.Y + size.height,
        );
        // SAFETY: draws the cache-owned bitmap.
        unsafe {
            context.DrawBitmap(bitmap, Some(&destination), 1.0, interpolation, None, None);
        }
        true
    }
}
