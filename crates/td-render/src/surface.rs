//! One D3D11/Direct2D/DirectComposition surface per monitor.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Arc, OnceLock};

use td_core::{Dpi, Rect};
use windows::core::{Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::POINTL;
use windows::Win32::Foundation::{
    GetLastError, D2DERR_RECREATE_TARGET, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HMODULE, HWND,
    LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1Image,
    ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteInlineObject, IDWriteTextFormat,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIFactory2, IDXGIOutput, IDXGISurface, IDXGISwapChain1,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP,
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{MK_CONTROL, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowPos, CS_DBLCLKS,
    HWND_TOP, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_ERASEBKGND,
    WM_MOUSEACTIVATE, WNDCLASSW, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_VISIBLE,
};

use std::cell::RefCell;

use windows::core::implement;
use windows::Win32::System::SystemServices::MK_SHIFT;

use crate::{
    DesktopSurface, IconImage, ItemKind, ItemVisual, RenderError, SurfaceConfig, WidgetDraw,
    WidgetVisual,
};

thread_local! {
    /// Files dropped by Explorer are queued here and drained by the session.
    static DROP_QUEUE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Removes and returns the files dropped since the last call.
pub(crate) fn take_dropped_files() -> Vec<String> {
    DROP_QUEUE.with(|queue| std::mem::take(&mut *queue.borrow_mut()))
}

const SURFACE_CLASS: &str = "NeatPaneDesktopSurface";

/// A composition surface covering one monitor.
pub(crate) struct WindowsSurface {
    host: HWND,
    hwnd: HWND,
    bounds: Rect,
    dpi: Dpi,
    width: u32,
    height: u32,
    transparent: bool,
    items: Vec<ItemVisual>,
    widgets: Vec<WidgetVisual>,
    icon_cache: HashMap<String, CachedIcon>,
    _bitmap: Option<ID2D1Bitmap1>,
    dcomp_visual: IDCompositionVisual,
    dcomp_target: IDCompositionTarget,
    dcomp_device: IDCompositionDevice,
    d2d_target: ID2D1RenderTarget,
    d2d_context: ID2D1DeviceContext,
    _dwrite_factory: IDWriteFactory,
    text_format: IDWriteTextFormat,
    item_text_format: IDWriteTextFormat,
    item_ellipsis: IDWriteInlineObject,
    style: td_core::DesktopStyle,
    panel_title_format: IDWriteTextFormat,
    widget_text_format: IDWriteTextFormat,
    draw_text_formats: RefCell<HashMap<(u32, bool, bool), IDWriteTextFormat>>,
    swap_chain: IDXGISwapChain1,
    _device: ID3D11Device,
    vsync: bool,
    drop_target: Option<IDropTarget>,
    _ellipsis: IDWriteInlineObject,
}

struct CachedIcon {
    pointer: usize,
    bitmap: ID2D1Bitmap1,
}

pub(crate) fn create_surface(
    host: *mut c_void,
    config: &SurfaceConfig,
) -> Result<WindowsSurface, RenderError> {
    let host = HWND(host);
    let width = config.target.bounds.width();
    let height = config.target.bounds.height();
    if width == 0 || height == 0 {
        return Err(RenderError::Platform("empty monitor bounds".into()));
    }

    let (x, y) = position_for(host, config.target.bounds)?;
    let hwnd = create_child_window(host, x, y, width as i32, height as i32)?;
    match build_surface(host, hwnd, config) {
        Ok(surface) => Ok(surface),
        Err(error) => {
            // SAFETY: `hwnd` was created above and is not owned by a surface.
            let _ = unsafe { DestroyWindow(hwnd) };
            Err(error)
        }
    }
}

impl DesktopSurface for WindowsSurface {
    fn resize(&mut self, bounds: Rect, dpi: Dpi) -> Result<(), RenderError> {
        let width = bounds.width();
        let height = bounds.height();
        if width == 0 || height == 0 {
            return Err(RenderError::Platform("empty monitor bounds".into()));
        }

        let (x, y) = position_for(self.host, bounds)?;
        // SAFETY: `self.hwnd` is a live child window and the flags only move
        // and resize it without changing activation or z-order.
        unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                width as i32,
                height as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
        .map_err(platform)?;

        // SAFETY: release the D2D target before resizing its back buffer.
        unsafe { self.d2d_context.SetTarget(None::<&ID2D1Image>) };
        self._bitmap = None;

        if width != self.width || height != self.height {
            // SAFETY: no D2D target references the swap chain buffers now.
            unsafe {
                self.swap_chain.ResizeBuffers(
                    0,
                    width,
                    height,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
            }
            .map_err(platform)?;
            self.width = width;
            self.height = height;
        }

        self.bounds = bounds;
        self.dpi = dpi;
        // SAFETY: the render target is live and used on the creating thread.
        unsafe { self.d2d_target.SetDpi(dpi.x as f32, dpi.y as f32) };
        self.attach_back_buffer()?;
        self.render()?;
        // SAFETY: the composition device is live and used on the creating thread.
        unsafe { self.dcomp_device.Commit() }.map_err(platform)?;
        Ok(())
    }

    fn set_items(&mut self, items: Vec<ItemVisual>) {
        self.icon_cache.retain(|id, cached| {
            items.iter().any(|item| {
                item.id == *id
                    && item
                        .icon
                        .as_ref()
                        .is_some_and(|icon| Arc::as_ptr(icon) as usize == cached.pointer)
            })
        });
        self.items = items;
        self.build_icon_cache();
    }

    fn set_widgets(&mut self, widgets: Vec<WidgetVisual>) {
        self.widgets = widgets;
    }

    fn present(&mut self) -> Result<(), RenderError> {
        self.refresh_style();
        self.render()?;
        let interval = if self.vsync { 1 } else { 0 };
        // SAFETY: the swap chain is live and owned by this surface.
        let result = unsafe { self.swap_chain.Present(interval, DXGI_PRESENT(0)) };
        if result.is_err() {
            if result == DXGI_ERROR_DEVICE_REMOVED || result == DXGI_ERROR_DEVICE_RESET {
                return Err(RenderError::DeviceLost);
            }
            return Err(RenderError::Platform(
                windows::core::Error::from_hresult(result).to_string(),
            ));
        }
        Ok(())
    }

    fn native_handle(&self) -> usize {
        self.hwnd.0 as usize
    }
}

impl Drop for WindowsSurface {
    fn drop(&mut self) {
        // SAFETY: release the composition target and the D2D target before the
        // child window and the COM objects are dropped.
        unsafe {
            if self.drop_target.is_some() {
                let _ = RevokeDragDrop(self.hwnd);
            }
            self.d2d_context.SetTarget(None::<&ID2D1Image>);
            self._bitmap = None;
            let _ = self.dcomp_target.SetRoot(None::<&IDCompositionVisual>);
            let _ = self
                .dcomp_visual
                .SetContent(None::<&windows::core::IUnknown>);
            let _ = self.dcomp_device.Commit();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn build_surface(
    host: HWND,
    hwnd: HWND,
    config: &SurfaceConfig,
) -> Result<WindowsSurface, RenderError> {
    let target = &config.target;
    let width = target.bounds.width();
    let height = target.bounds.height();
    let device = create_d3d_device()?;
    let dxgi_device: IDXGIDevice = device.cast().map_err(platform)?;
    // SAFETY: the D3D11 device is live and on the creating thread.
    let adapter = unsafe { dxgi_device.GetAdapter() }.map_err(platform)?;
    // SAFETY: the adapter belongs to this device; the factory is queried from it.
    let factory: IDXGIFactory2 = unsafe { adapter.GetParent() }.map_err(platform)?;

    let description = DXGI_SWAP_CHAIN_DESC1 {
        Width: width,
        Height: height,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: BOOL(0),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: 0,
    };
    // SAFETY: the device and factory are live; `None` means no output
    // restriction, which is what a desktop surface wants.
    let swap_chain = unsafe {
        factory.CreateSwapChainForComposition(&device, &description, None::<&IDXGIOutput>)
    }
    .map_err(platform)?;

    // SAFETY: the factory is live and used on the creating thread.
    let d2d_factory: ID2D1Factory1 =
        unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.map_err(platform)?;
    // SAFETY: the DXGI device is live and compatible with D2D interop.
    let d2d_device: ID2D1Device =
        unsafe { d2d_factory.CreateDevice(&dxgi_device) }.map_err(platform)?;
    // SAFETY: the D2D device is live and used on the creating thread.
    let d2d_context = unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
        .map_err(platform)?;
    let d2d_target: ID2D1RenderTarget = d2d_context.cast().map_err(platform)?;
    // SAFETY: the render target is live and used on the creating thread.
    unsafe { d2d_target.SetDpi(target.dpi.x as f32, target.dpi.y as f32) };

    // SAFETY: the shared DirectWrite factory and its text format are created
    // on this thread and used only by this surface.
    let dwrite_factory: IDWriteFactory =
        unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(platform)?;
    let text_format = unsafe {
        dwrite_factory.CreateTextFormat(
            windows::core::w!("Segoe UI"),
            None::<&windows::Win32::Graphics::DirectWrite::IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            12.0,
            windows::core::w!("zh-CN"),
        )
    }
    .map_err(platform)?;
    // SAFETY: the text format belongs to this factory and is not shared across
    // threads.
    let ellipsis: IDWriteInlineObject =
        unsafe { dwrite_factory.CreateEllipsisTrimmingSign(&text_format) }.map_err(platform)?;
    // SAFETY: the text format and trimming sign are created above and live as
    // long as the surface.
    unsafe {
        text_format
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)
            .map_err(platform)?;
        text_format
            .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)
            .map_err(platform)?;
        text_format
            .SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)
            .map_err(platform)?;
        text_format
            .SetTrimming(
                &windows::Win32::Graphics::DirectWrite::DWRITE_TRIMMING {
                    granularity:
                        windows::Win32::Graphics::DirectWrite::DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                &ellipsis,
            )
            .map_err(platform)?;
    }

    let style = td_core::DesktopStyle::load();
    let (item_text_format, item_ellipsis) = create_item_format(&dwrite_factory, style)?;

    let panel_title_format = unsafe {
        dwrite_factory.CreateTextFormat(
            windows::core::w!("Segoe UI"),
            None::<&windows::Win32::Graphics::DirectWrite::IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            12.0,
            windows::core::w!("zh-CN"),
        )
    }
    .map_err(platform)?;
    // SAFETY: the format belongs to this factory and is not shared across
    // threads.
    unsafe {
        panel_title_format
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)
            .map_err(platform)?;
        panel_title_format
            .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)
            .map_err(platform)?;
        panel_title_format
            .SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)
            .map_err(platform)?;
    }

    let widget_text_format = unsafe {
        dwrite_factory.CreateTextFormat(
            windows::core::w!("Segoe UI"),
            None::<&windows::Win32::Graphics::DirectWrite::IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            15.0,
            windows::core::w!("zh-CN"),
        )
    }
    .map_err(platform)?;
    // SAFETY: the format belongs to this factory and stays on this thread.
    unsafe {
        widget_text_format
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)
            .map_err(platform)?;
        widget_text_format
            .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)
            .map_err(platform)?;
        widget_text_format
            .SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)
            .map_err(platform)?;
    }

    // SAFETY: the DXGI device is live; DComp creation is on the same thread.
    let dcomp_device: IDCompositionDevice =
        unsafe { DCompositionCreateDevice(Some(&dxgi_device)) }.map_err(platform)?;
    // SAFETY: the child window is live and the composition device is live.
    let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, true) }.map_err(platform)?;
    // SAFETY: the composition device is live.
    let dcomp_visual = unsafe { dcomp_device.CreateVisual() }.map_err(platform)?;
    // SAFETY: both objects belong to the same composition device.
    unsafe { dcomp_target.SetRoot(&dcomp_visual) }.map_err(platform)?;
    // SAFETY: the swap chain is a composition swap chain created above.
    unsafe { dcomp_visual.SetContent(&swap_chain) }.map_err(platform)?;
    // SAFETY: the composition device is live.
    unsafe { dcomp_device.Commit() }.map_err(platform)?;

    let mut surface = WindowsSurface {
        host,
        hwnd,
        bounds: target.bounds,
        dpi: target.dpi,
        width,
        height,
        transparent: config.transparent,
        items: Vec::new(),
        widgets: Vec::new(),
        icon_cache: HashMap::new(),
        _device: device,
        swap_chain,
        d2d_context,
        d2d_target,
        _dwrite_factory: dwrite_factory,
        text_format,
        item_text_format,
        item_ellipsis,
        style,
        panel_title_format,
        widget_text_format,
        draw_text_formats: RefCell::new(HashMap::new()),
        dcomp_device,
        dcomp_target,
        dcomp_visual,
        _bitmap: None,
        vsync: config.vsync,
        drop_target: None,
        _ellipsis: ellipsis,
    };
    let drop_target: IDropTarget = SurfaceDropTarget.into();
    // SAFETY: `hwnd` is live and OLE is initialized on this thread; a failure
    // only disables file drops.
    if unsafe { RegisterDragDrop(hwnd, &drop_target) }.is_ok() {
        surface.drop_target = Some(drop_target);
    }
    surface.attach_back_buffer()?;
    Ok(surface)
}

/// Minimal OLE drop target accepting files from Explorer.
#[implement(IDropTarget)]
struct SurfaceDropTarget;

impl IDropTarget_Impl for SurfaceDropTarget_Impl {
    fn DragEnter(
        &self,
        data: windows::core::Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        _point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let allowed = unsafe { *effect };
        let desired = preferred_effect(keys) & allowed;
        // SAFETY: the shell passes a valid in/out effect pointer.
        unsafe {
            *effect = if has_files(&data) {
                desired
            } else {
                DROPEFFECT_NONE
            }
        };
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        _point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let allowed = unsafe { *effect };
        // SAFETY: the shell passes a valid in/out effect pointer.
        unsafe { *effect = preferred_effect(keys) & allowed };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn Drop(
        &self,
        data: windows::core::Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        _point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let allowed = unsafe { *effect };
        let chosen = preferred_effect(keys) & allowed;
        if chosen == DROPEFFECT_NONE {
            return Ok(());
        }
        let paths = read_paths(&data);
        if !paths.is_empty() {
            DROP_QUEUE.with(|queue| queue.borrow_mut().extend(paths));
        }
        // SAFETY: the shell passes a valid in/out effect pointer.
        unsafe { *effect = chosen };
        Ok(())
    }
}

/// Drop effect for the current modifier keys: Shift forces move, Control or
/// the default forces copy.
fn preferred_effect(keys: MODIFIERKEYS_FLAGS) -> DROPEFFECT {
    if keys.contains(MK_SHIFT) {
        DROPEFFECT_MOVE
    } else if keys.contains(MK_CONTROL) {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_MOVE
    }
}

fn has_files(data: &windows::core::Ref<'_, IDataObject>) -> bool {
    let Ok(data) = data.ok() else {
        return false;
    };
    let format = hdrop_format();
    // SAFETY: the data object is live for this call.
    let Ok(medium) = (unsafe { data.GetData(&format) }) else {
        return false;
    };
    // SAFETY: `medium` was produced by `GetData` and is released once.
    unsafe { ReleaseStgMedium(&medium as *const STGMEDIUM as *mut STGMEDIUM) };
    true
}

fn read_paths(data: &windows::core::Ref<'_, IDataObject>) -> Vec<String> {
    let Ok(data) = data.ok() else {
        return Vec::new();
    };
    let format = hdrop_format();
    // SAFETY: the data object is live and the format is HGLOBAL-backed.
    let Ok(medium) = (unsafe { data.GetData(&format) }) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    // SAFETY: the HGLOBAL belongs to `medium` until it is released below.
    unsafe {
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        for index in 0..count {
            let length = DragQueryFileW(drop, index, None) as usize;
            let mut buffer = vec![0u16; length + 1];
            let written = DragQueryFileW(drop, index, Some(&mut buffer));
            if written > 0 {
                paths.push(String::from_utf16_lossy(&buffer[..written as usize]));
            }
        }
        ReleaseStgMedium(&medium as *const STGMEDIUM as *mut STGMEDIUM);
    }
    paths
}

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

impl WindowsSurface {
    /// Re-reads the label appearance store and rebuilds the text format when
    /// the user changed it from the desktop menu.
    fn refresh_style(&mut self) {
        let style = td_core::DesktopStyle::load();
        if style == self.style {
            return;
        }
        if let Ok((format, ellipsis)) = create_item_format(&self._dwrite_factory, style) {
            self.item_text_format = format;
            self.item_ellipsis = ellipsis;
            self.style = style;
        }
    }
    fn attach_back_buffer(&mut self) -> Result<(), RenderError> {
        // SAFETY: the swap chain is live and has at least one buffer.
        let surface: IDXGISurface = unsafe { self.swap_chain.GetBuffer(0) }.map_err(platform)?;
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: self.dpi.x as f32,
            dpiY: self.dpi.y as f32,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: ManuallyDrop::new(None),
        };
        // SAFETY: the surface is a DXGI back buffer and the properties are valid.
        let bitmap = unsafe {
            self.d2d_context
                .CreateBitmapFromDxgiSurface(&surface, Some(&properties))
        }
        .map_err(platform)?;
        // SAFETY: the bitmap belongs to this device context.
        unsafe { self.d2d_context.SetTarget(&bitmap) };
        self._bitmap = Some(bitmap);
        Ok(())
    }

    fn build_icon_cache(&mut self) {
        let pending: Vec<(String, usize, Arc<IconImage>)> = self
            .items
            .iter()
            .filter_map(|item| {
                let icon = item.icon.clone()?;
                let pointer = Arc::as_ptr(&icon) as usize;
                if self
                    .icon_cache
                    .get(&item.id)
                    .is_some_and(|cached| cached.pointer == pointer)
                {
                    return None;
                }
                Some((item.id.clone(), pointer, icon))
            })
            .collect();

        for (id, pointer, icon) in pending {
            if let Some(bitmap) = self.create_icon_bitmap(&icon) {
                self.icon_cache.insert(id, CachedIcon { pointer, bitmap });
            }
        }
    }

    fn create_icon_bitmap(&self, icon: &IconImage) -> Option<ID2D1Bitmap1> {
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U {
            width: icon.width,
            height: icon.height,
        };
        let stride = icon.width.checked_mul(4)?;
        // SAFETY: `pixels` has `width * height * 4` bytes, as validated by
        // `IconImage::new`, and the device context is live on this thread.
        unsafe {
            self.d2d_context.CreateBitmap(
                size,
                Some(icon.pixels.as_ptr() as *const c_void),
                stride,
                &properties,
            )
        }
        .ok()
    }

    /// Creates a solid brush from a packed RGB color and opacity.
    fn color_brush(&self, color: u32, alpha: f32) -> Result<ID2D1SolidColorBrush, RenderError> {
        let value = D2D1_COLOR_F {
            r: ((color >> 16) & 0xFF) as f32 / 255.0,
            g: ((color >> 8) & 0xFF) as f32 / 255.0,
            b: (color & 0xFF) as f32 / 255.0,
            a: alpha.clamp(0.0, 1.0),
        };
        // SAFETY: the render target is live and used on the creating thread.
        unsafe {
            self.d2d_target
                .CreateSolidColorBrush(&value, None)
                .map_err(platform)
        }
    }

    /// Returns a cached text format for a widget drawing run.
    fn draw_text_format(
        &self,
        size: f32,
        bold: bool,
        wrap: bool,
    ) -> Result<IDWriteTextFormat, RenderError> {
        let size = size.clamp(6.0, 96.0).round() as u32;
        let key = (size, bold, wrap);
        if let Some(format) = self.draw_text_formats.borrow().get(&key) {
            return Ok(format.clone());
        }
        let format = unsafe {
            self._dwrite_factory.CreateTextFormat(
                windows::core::w!("Segoe UI"),
                None::<&windows::Win32::Graphics::DirectWrite::IDWriteFontCollection>,
                if bold {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size as f32,
                windows::core::w!("zh-CN"),
            )
        }
        .map_err(platform)?;
        // SAFETY: the format is new and only used on this thread.
        unsafe {
            format
                .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)
                .map_err(platform)?;
            format
                .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)
                .map_err(platform)?;
            format
                .SetWordWrapping(if wrap {
                    windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                })
                .map_err(platform)?;
        }
        self.draw_text_formats
            .borrow_mut()
            .insert(key, format.clone());
        Ok(format)
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let opaque = D2D1_COLOR_F {
            r: 0.04,
            g: 0.05,
            b: 0.07,
            a: 1.0,
        };
        // Legacy personalization defaults: widget background 0.08/0.10/0.13 at
        // 40% opacity with a 32% white border and a 12 DIP corner radius.
        let bar_color = D2D1_COLOR_F {
            r: 0.08,
            g: 0.10,
            b: 0.13,
            a: 0.4,
        };
        let edge_color = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.32,
        };
        let card_color = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.06,
        };
        let label_color = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.88,
        };
        let file_color = D2D1_COLOR_F {
            r: 0.80,
            g: 0.82,
            b: 0.86,
            a: 0.6,
        };
        let folder_color = D2D1_COLOR_F {
            r: 0.30,
            g: 0.62,
            b: 0.95,
            a: 0.80,
        };
        let shortcut_color = D2D1_COLOR_F {
            r: 0.0,
            g: 0.63,
            b: 0.84,
            a: 0.80,
        };
        let other_color = D2D1_COLOR_F {
            r: 0.65,
            g: 0.55,
            b: 0.90,
            a: 0.80,
        };
        let selected_card_color = D2D1_COLOR_F {
            r: 0.0,
            g: 0.63,
            b: 0.84,
            a: 0.20,
        };
        let selected_outline_color = D2D1_COLOR_F {
            r: 0.0,
            g: 0.63,
            b: 0.84,
            a: 0.90,
        };

        // Create brushes before BeginDraw so a failure cannot leave the target
        // inside a draw block.
        // SAFETY: the render target is live and used on the creating thread.
        let (
            bar,
            card,
            edge,
            label,
            file,
            folder,
            shortcut,
            other,
            selected_card,
            selected_outline,
        ) = unsafe {
            let bar = self
                .d2d_target
                .CreateSolidColorBrush(&bar_color, None)
                .map_err(platform)?;
            let edge = self
                .d2d_target
                .CreateSolidColorBrush(&edge_color, None)
                .map_err(platform)?;
            let card = self
                .d2d_target
                .CreateSolidColorBrush(&card_color, None)
                .map_err(platform)?;
            let label = self
                .d2d_target
                .CreateSolidColorBrush(&label_color, None)
                .map_err(platform)?;
            let file = self
                .d2d_target
                .CreateSolidColorBrush(&file_color, None)
                .map_err(platform)?;
            let folder = self
                .d2d_target
                .CreateSolidColorBrush(&folder_color, None)
                .map_err(platform)?;
            let shortcut = self
                .d2d_target
                .CreateSolidColorBrush(&shortcut_color, None)
                .map_err(platform)?;
            let other = self
                .d2d_target
                .CreateSolidColorBrush(&other_color, None)
                .map_err(platform)?;
            let selected_card = self
                .d2d_target
                .CreateSolidColorBrush(&selected_card_color, None)
                .map_err(platform)?;
            let selected_outline = self
                .d2d_target
                .CreateSolidColorBrush(&selected_outline_color, None)
                .map_err(platform)?;
            (
                bar,
                card,
                edge,
                label,
                file,
                folder,
                shortcut,
                other,
                selected_card,
                selected_outline,
            )
        };

        // SAFETY: all drawing happens on the creating thread and the target is
        // large enough for the monitor-sized surface.
        unsafe {
            self.d2d_target.BeginDraw();
            if self.transparent {
                self.d2d_target.Clear(Some(&transparent));
            } else {
                self.d2d_target.Clear(Some(&opaque));
            }

            let scale_x = 96.0 / self.dpi.x.max(1) as f32;
            let scale_y = 96.0 / self.dpi.y.max(1) as f32;
            for widget in &self.widgets {
                let left = (widget.bounds.left - self.bounds.left) as f32 * scale_x;
                let top = (widget.bounds.top - self.bounds.top) as f32 * scale_y;
                let right = (widget.bounds.right - self.bounds.left) as f32 * scale_x;
                let bottom = (widget.bounds.bottom - self.bounds.top) as f32 * scale_y;
                if right - left < 40.0 || bottom - top < 40.0 {
                    continue;
                }
                let shape = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: left + 2.0,
                        top: top + 2.0,
                        right: right - 2.0,
                        bottom: bottom - 2.0,
                    },
                    radiusX: 12.0,
                    radiusY: 12.0,
                };
                self.d2d_target.FillRoundedRectangle(&shape, &bar);
                self.d2d_target
                    .DrawRoundedRectangle(&shape, &edge, 1.0, None);

                if widget.lines.is_empty() {
                    let title: Vec<u16> = widget.title.encode_utf16().collect();
                    // The legacy widget chrome draws its title in the bottom
                    // bar, left aligned, so panels use the same anchor.
                    let title_rect = D2D_RECT_F {
                        left: left + 12.0,
                        top: bottom - 26.0,
                        right: right - 12.0,
                        bottom: bottom - 8.0,
                    };
                    self.d2d_target.DrawText(
                        &title,
                        &self.panel_title_format,
                        &title_rect,
                        &label,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                } else {
                    let title: Vec<u16> = widget.title.encode_utf16().collect();
                    let title_rect = D2D_RECT_F {
                        left: left + 12.0,
                        top: top + 8.0,
                        right: right - 12.0,
                        bottom: top + 30.0,
                    };
                    self.d2d_target.DrawText(
                        &title,
                        &self.text_format,
                        &title_rect,
                        &label,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                let mut line_top = top + 36.0;
                for line in &widget.lines {
                    if line_top + 20.0 > bottom - 4.0 {
                        break;
                    }
                    let line_rect = D2D_RECT_F {
                        left: left + 12.0,
                        top: line_top,
                        right: right - 12.0,
                        bottom: line_top + 22.0,
                    };
                    let text: Vec<u16> = line.encode_utf16().collect();
                    self.d2d_target.DrawText(
                        &text,
                        &self.widget_text_format,
                        &line_rect,
                        &label,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    line_top += 24.0;
                }

                if !widget.draws.is_empty() {
                    let base_x = (widget.bounds.left - self.bounds.left) as f32 * scale_x;
                    let base_y = (widget.bounds.top - self.bounds.top) as f32 * scale_y;
                    let clip = D2D_RECT_F {
                        left,
                        top,
                        right,
                        bottom,
                    };
                    self.d2d_context.PushAxisAlignedClip(
                        &clip,
                        windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                    for draw in &widget.draws {
                        match draw {
                            WidgetDraw::Rect {
                                x,
                                y,
                                width,
                                height,
                                radius,
                                color,
                                alpha,
                            } => {
                                let brush = self.color_brush(*color, *alpha)?;
                                let rect = D2D_RECT_F {
                                    left: base_x + x * scale_x,
                                    top: base_y + y * scale_y,
                                    right: base_x + (x + width) * scale_x,
                                    bottom: base_y + (y + height) * scale_y,
                                };
                                if *radius > 0.0 {
                                    let rounded = D2D1_ROUNDED_RECT {
                                        rect,
                                        radiusX: radius * scale_x,
                                        radiusY: radius * scale_y,
                                    };
                                    self.d2d_target.FillRoundedRectangle(&rounded, &brush);
                                } else {
                                    self.d2d_target.FillRectangle(&rect, &brush);
                                }
                            }
                            WidgetDraw::StrokeRect {
                                x,
                                y,
                                width,
                                height,
                                radius,
                                thickness,
                                color,
                                alpha,
                            } => {
                                let brush = self.color_brush(*color, *alpha)?;
                                let rect = D2D_RECT_F {
                                    left: base_x + x * scale_x,
                                    top: base_y + y * scale_y,
                                    right: base_x + (x + width) * scale_x,
                                    bottom: base_y + (y + height) * scale_y,
                                };
                                let stroke = (thickness * scale_x).max(1.0);
                                if *radius > 0.0 {
                                    let rounded = D2D1_ROUNDED_RECT {
                                        rect,
                                        radiusX: radius * scale_x,
                                        radiusY: radius * scale_y,
                                    };
                                    self.d2d_target
                                        .DrawRoundedRectangle(&rounded, &brush, stroke, None);
                                } else {
                                    self.d2d_target.DrawRectangle(&rect, &brush, stroke, None);
                                }
                            }
                            WidgetDraw::Circle {
                                x,
                                y,
                                radius,
                                color,
                                alpha,
                            } => {
                                let brush = self.color_brush(*color, *alpha)?;
                                let ellipse = D2D1_ELLIPSE {
                                    point: windows_numerics::Vector2 {
                                        X: base_x + x * scale_x,
                                        Y: base_y + y * scale_y,
                                    },
                                    radiusX: radius * scale_x,
                                    radiusY: radius * scale_y,
                                };
                                self.d2d_target.FillEllipse(&ellipse, &brush);
                            }
                            WidgetDraw::Line {
                                x1,
                                y1,
                                x2,
                                y2,
                                width,
                                color,
                                alpha,
                            } => {
                                let brush = self.color_brush(*color, *alpha)?;
                                self.d2d_target.DrawLine(
                                    windows_numerics::Vector2 {
                                        X: base_x + x1 * scale_x,
                                        Y: base_y + y1 * scale_y,
                                    },
                                    windows_numerics::Vector2 {
                                        X: base_x + x2 * scale_x,
                                        Y: base_y + y2 * scale_y,
                                    },
                                    &brush,
                                    (width * scale_x).max(1.0),
                                    None,
                                );
                            }
                            WidgetDraw::Text {
                                x,
                                y,
                                text,
                                size,
                                color,
                                bold,
                                alpha,
                                max_width,
                            } => {
                                let brush = self.color_brush(*color, *alpha)?;
                                let format = self.draw_text_format(
                                    *size * scale_x,
                                    *bold,
                                    *max_width > 0.0,
                                )?;
                                let text_rect = D2D_RECT_F {
                                    left: base_x + x * scale_x,
                                    top: base_y + y * scale_y,
                                    right: base_x
                                        + x * scale_x
                                        + if *max_width > 0.0 {
                                            max_width * scale_x
                                        } else {
                                            4096.0
                                        },
                                    bottom: base_y + y * scale_y + size * scale_y * 1.8,
                                };
                                let utf16: Vec<u16> = text.encode_utf16().collect();
                                self.d2d_target.DrawText(
                                    &utf16,
                                    &format,
                                    &text_rect,
                                    &brush,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                        }
                    }
                    self.d2d_context.PopAxisAlignedClip();
                }
            }

            for item in &self.items {
                let left = (item.bounds.left - self.bounds.left) as f32 * scale_x;
                let top = (item.bounds.top - self.bounds.top) as f32 * scale_y;
                let right = (item.bounds.right - self.bounds.left) as f32 * scale_x;
                let bottom = (item.bounds.bottom - self.bounds.top) as f32 * scale_y;
                let item_width = right - left;
                let item_height = bottom - top;
                if item_width < 24.0 || item_height < 24.0 {
                    continue;
                }

                let card_rect = D2D_RECT_F {
                    left: left + 2.0,
                    top: top + 2.0,
                    right: right - 2.0,
                    bottom: bottom - 2.0,
                };
                let card_shape = D2D1_ROUNDED_RECT {
                    rect: card_rect,
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                let card_brush = if item.selected { &selected_card } else { &card };
                self.d2d_target
                    .FillRoundedRectangle(&card_shape, card_brush);
                if item.selected {
                    self.d2d_target
                        .DrawRoundedRectangle(&card_shape, &selected_outline, 1.5, None);
                }

                let icon_size = if item.dock {
                    (item_width * 0.7).clamp(40.0, 64.0)
                } else {
                    (item_width * 0.42).clamp(20.0, 40.0)
                };
                let icon_left = left + (item_width - icon_size) / 2.0;
                let icon_top = top + 10.0;
                if let Some(cached) = self.icon_cache.get(&item.id) {
                    let icon_rect = D2D_RECT_F {
                        left: icon_left,
                        top: icon_top,
                        right: icon_left + icon_size,
                        bottom: icon_top + icon_size,
                    };
                    self.d2d_target.DrawBitmap(
                        &cached.bitmap,
                        Some(&icon_rect as *const D2D_RECT_F),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else {
                    let icon_shape = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: icon_left,
                            top: icon_top,
                            right: icon_left + icon_size,
                            bottom: icon_top + icon_size,
                        },
                        radiusX: icon_size * 0.25,
                        radiusY: icon_size * 0.25,
                    };
                    let kind_brush = match item.kind {
                        ItemKind::File => &file,
                        ItemKind::Folder => &folder,
                        ItemKind::Shortcut => &shortcut,
                        ItemKind::Other => &other,
                    };
                    self.d2d_target
                        .FillRoundedRectangle(&icon_shape, kind_brush);
                }

                if !item.label.is_empty() {
                    let label_rect = D2D_RECT_F {
                        left: left + 2.0,
                        top: icon_top + icon_size + 4.0,
                        right: right - 2.0,
                        bottom: bottom - 2.0,
                    };
                    let text: Vec<u16> = item.label.encode_utf16().collect();
                    self.d2d_target.DrawText(
                        &text,
                        &self.item_text_format,
                        &label_rect,
                        &label,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        match unsafe { self.d2d_target.EndDraw(None, None) } {
            Ok(()) => Ok(()),
            Err(error) if error.code() == D2DERR_RECREATE_TARGET => Err(RenderError::DeviceLost),
            Err(error) => Err(RenderError::Platform(error.to_string())),
        }
    }
}

/// Builds the item label format for the stored appearance settings.
fn create_item_format(
    factory: &IDWriteFactory,
    style: td_core::DesktopStyle,
) -> Result<(IDWriteTextFormat, IDWriteInlineObject), RenderError> {
    let weight = match style.font_weight {
        700 => DWRITE_FONT_WEIGHT_BOLD,
        400 => DWRITE_FONT_WEIGHT_NORMAL,
        _ => DWRITE_FONT_WEIGHT_SEMI_BOLD,
    };
    // SAFETY: the factory is alive and the returned objects are used on the
    // same thread that created them.
    unsafe {
        let format = factory
            .CreateTextFormat(
                windows::core::w!("Segoe UI"),
                None::<&windows::Win32::Graphics::DirectWrite::IDWriteFontCollection>,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.font_size,
                windows::core::w!("zh-CN"),
            )
            .map_err(platform)?;
        let ellipsis: IDWriteInlineObject = factory
            .CreateEllipsisTrimmingSign(&format)
            .map_err(platform)?;
        format
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)
            .map_err(platform)?;
        format
            .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)
            .map_err(platform)?;
        format
            .SetWordWrapping(windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING_WRAP)
            .map_err(platform)?;
        format
            .SetTrimming(
                &windows::Win32::Graphics::DirectWrite::DWRITE_TRIMMING {
                    granularity:
                        windows::Win32::Graphics::DirectWrite::DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                &ellipsis,
            )
            .map_err(platform)?;
        Ok((format, ellipsis))
    }
}

fn create_d3d_device() -> Result<ID3D11Device, RenderError> {
    let levels = [
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut device = None;
    // SAFETY: all output pointers are valid and the adapter is intentionally
    // left to the driver to select.
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }
    .map_err(platform)?;
    device.ok_or_else(|| RenderError::Platform("D3D11CreateDevice returned no device".into()))
}

fn ensure_window_class() -> Result<HINSTANCE, RenderError> {
    static CLASS: OnceLock<Result<(), String>> = OnceLock::new();

    let instance = module_instance()?;
    let class_instance = HINSTANCE(instance.0);
    let result = CLASS.get_or_init(|| {
        let class_name = wide(SURFACE_CLASS);
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(surface_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: class_instance,
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
        };
        // SAFETY: `class` points to a valid WNDCLASSW whose class name stays
        // alive for the duration of the call.
        let atom = unsafe { RegisterClassW(&class) };
        if atom == 0 {
            // SAFETY: GetLastError has no preconditions.
            let error = unsafe { GetLastError() };
            if error != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!("RegisterClassW failed: {error:?}"));
            }
        }
        Ok(())
    });

    match result {
        Ok(()) => Ok(instance),
        Err(message) => Err(RenderError::Platform(message.clone())),
    }
}

fn module_instance() -> Result<HINSTANCE, RenderError> {
    // SAFETY: a null module name asks for the current executable.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.map_err(platform)?;
    Ok(HINSTANCE(module.0))
}

fn create_child_window(
    host: HWND,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<HWND, RenderError> {
    let instance = ensure_window_class()?;
    let class_name = wide(SURFACE_CLASS);
    let ex_style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
    let style = WS_CHILD | WS_VISIBLE;

    // SAFETY: the class is registered and the parent is a live desktop host.
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            style,
            x,
            y,
            width,
            height,
            Some(host),
            None,
            Some(instance),
            None,
        )
    }
    .map_err(platform)?;

    // Raise the surface above the (usually hidden) Explorer icon view so mouse
    // input reaches NeatPane.
    // SAFETY: `hwnd` is a live child window.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    Ok(hwnd)
}

fn position_for(host: HWND, bounds: Rect) -> Result<(i32, i32), RenderError> {
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: `host` is a live window and `origin` is a valid POINT.
    let ok = unsafe { ClientToScreen(host, &mut origin) };
    if !ok.as_bool() {
        return Err(RenderError::Platform("ClientToScreen failed".into()));
    }
    Ok((bounds.left - origin.x, bounds.top - origin.y))
}

unsafe extern "system" fn surface_wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: forwarding to the default procedure is the documented
        // behavior for messages this window does not handle.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn platform(error: windows::core::Error) -> RenderError {
    RenderError::Platform(error.to_string())
}
