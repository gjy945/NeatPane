//! Port of the legacy `src/app/app_graphics_device.cpp`.
//!
//! Owns the D3D11 / Direct2D / DirectComposition / DirectWrite device
//! creation and the desktop composition surface lifecycle.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DeviceContext, ID2D1Factory1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionDesktopDevice, IDCompositionSurface,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::utils::{
    create_fa_text_format, create_fluent_text_format, load_fluent_system_icons_regular,
    load_font_awesome, write_diagnostic_log_entry, DiagnosticLogLevel,
};

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}

impl DesktopApp {
    /// Legacy `InitGraphics`.
    pub(crate) unsafe fn init_graphics(&mut self) -> bool {
        let mut feature_level = D3D_FEATURE_LEVEL::default();
        let mut device = None;
        let mut context = None;
        let mut result = D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut feature_level),
            Some(&mut context),
        );
        let mut using_warp = false;
        if result.is_err() {
            using_warp = true;
            result = D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_WARP,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut feature_level),
                Some(&mut context),
            );
        }
        write_diagnostic_log_entry(
            &format!(
                "D3D11 driver={} hr={result:?} feature=0x{:04X}",
                if using_warp { "WARP" } else { "HARDWARE" },
                feature_level.0
            ),
            DiagnosticLogLevel::Info,
        );
        let Some(device) = device else {
            return false;
        };
        self.scheduler.set_software_rendering(using_warp);
        self.d3d_device = Some(device);
        self.d3d_immediate_context = context;
        let Some(d3d_device) = self.d3d_device.as_ref() else {
            return false;
        };
        if self.d3d_immediate_context.is_none() {
            return false;
        }

        // SAFETY: the D2D factory is process-wide and single threaded here.
        let factory: windows::core::Result<ID2D1Factory1> = unsafe {
            D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS::default()),
            )
        };
        let Ok(factory) = factory else {
            return false;
        };
        self.d2d_factory = Some(factory);

        let Ok(dxgi_device) = d3d_device.cast::<IDXGIDevice>() else {
            return false;
        };
        if let Ok(adapter) = unsafe { dxgi_device.GetAdapter() } {
            if let Ok(desc) = unsafe { adapter.GetDesc() } {
                let end = desc
                    .Description
                    .iter()
                    .position(|value| *value == 0)
                    .unwrap_or(desc.Description.len());
                write_diagnostic_log_entry(
                    &format!(
                        "D3D adapter={} vendor=0x{:04X} device=0x{:04X}",
                        String::from_utf16_lossy(&desc.Description[..end]),
                        desc.VendorId,
                        desc.DeviceId
                    ),
                    DiagnosticLogLevel::Info,
                );
            }
        }

        let Some(factory) = self.d2d_factory.as_ref() else {
            return false;
        };
        let Ok(d2d_device) = (unsafe { factory.CreateDevice(&dxgi_device) }) else {
            return false;
        };
        let Ok(d2d_context) =
            (unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) })
        else {
            return false;
        };
        self.d2d_device = Some(d2d_device);
        self.d2d_context = Some(d2d_context);

        let Some(d2d_device) = self.d2d_device.as_ref() else {
            return false;
        };
        let Ok(dcomp_device) =
            (unsafe { DCompositionCreateDevice2::<_, IDCompositionDesktopDevice>(d2d_device) })
        else {
            return false;
        };
        self.dcomp_device = Some(dcomp_device);

        let Ok(dwrite_factory) = (unsafe {
            DWriteCreateFactory::<windows::Win32::Graphics::DirectWrite::IDWriteFactory>(
                DWRITE_FACTORY_TYPE_SHARED,
            )
        }) else {
            return false;
        };
        self.dwrite_factory = Some(dwrite_factory);
        self.recreate_item_text_format();

        self.list_item_text_format = self.create_segoe_text_format(
            13.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
        self.nav_tab_text_format = self.create_segoe_text_format(
            13.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
        self.file_category_tab_text_format = self.create_segoe_text_format(
            13.0,
            DWRITE_FONT_WEIGHT_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );

        if let Some(handle) = load_font_awesome() {
            self.fa_font_handle = handle;
            self.fa_text_format = create_fa_text_format(self.dwrite_factory.as_ref(), 14.0);
        }
        if let Some(handle) = load_fluent_system_icons_regular() {
            self.fluent_icon_font_handle = handle;
            self.fluent_icon_text_format =
                create_fluent_text_format(self.dwrite_factory.as_ref(), 14.0);
        }

        true
    }

    fn create_segoe_text_format(
        &self,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        alignment: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
        paragraph: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
        wrapping: windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING,
    ) -> Option<IDWriteTextFormat> {
        let factory = self.dwrite_factory.as_ref()?;
        let family = wide_z("Segoe UI");
        let locale = wide_z("");
        // SAFETY: NUL-terminated literals live for the duration of the call.
        let format = unsafe {
            factory.CreateTextFormat(
                pcwstr(&family),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                pcwstr(&locale),
            )
        }
        .ok()?;
        // SAFETY: `format` is a live COM interface.
        unsafe {
            let _ = format.SetTextAlignment(alignment);
            let _ = format.SetParagraphAlignment(paragraph);
            let _ = format.SetWordWrapping(wrapping);
        }
        Some(format)
    }

    /// Legacy `RecreateItemTextFormat`.
    pub(crate) fn recreate_item_text_format(&mut self) {
        let Some(factory) = self.dwrite_factory.as_ref() else {
            return;
        };
        let font_size = self.item_font_size;
        let line_height = font_size * 7.0 / 6.0;
        let baseline = font_size * 5.0 / 6.0;
        let family = wide_z("Segoe UI");
        let locale = wide_z("");
        // SAFETY: NUL-terminated literals live for the duration of the call.
        let format = unsafe {
            factory.CreateTextFormat(
                pcwstr(&family),
                None,
                DWRITE_FONT_WEIGHT(self.item_font_weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                pcwstr(&locale),
            )
        }
        .ok();
        if let Some(format) = format {
            // SAFETY: `format` is a live COM interface.
            unsafe {
                let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                let _ = format.SetLineSpacing(
                    DWRITE_LINE_SPACING_METHOD_UNIFORM,
                    line_height,
                    baseline,
                );
            }
            self.item_text_format = Some(format);
        }
    }

    /// Legacy `ResetCompositionRenderCaches`.
    pub(crate) fn reset_composition_render_caches(&mut self) {
        self.composition_render_recovery_pending = false;
        self.reset_lua_widget_panel_animation_cache();
    }

    /// Legacy `RecoverCompositionRenderFailure`.
    pub(crate) unsafe fn recover_composition_render_failure(
        &mut self,
        stage: &str,
        error: windows::core::Error,
    ) {
        write_diagnostic_log_entry(
            &format!(
                "{stage} FAILED hr=0x{:08X}; resetting composition surface",
                error.code().0
            ),
            DiagnosticLogLevel::Error,
        );

        self.reset_composition_render_caches();
        self.dcomp_surface = None;
        self.composition_width = 0;
        self.composition_height = 0;

        if !self.composition_render_recovery_pending
            && !self.hwnd.0.is_null()
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
        {
            self.composition_render_recovery_pending = true;
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `CreateOrResizeCompositionSurface`.
    pub(crate) unsafe fn create_or_resize_composition_surface(
        &mut self,
    ) -> windows::core::Result<()> {
        let mut client = RECT::default();
        unsafe { GetClientRect(self.hwnd, &mut client) }?;
        let width = (client.right - client.left).max(1) as u32;
        let height = (client.bottom - client.top).max(1) as u32;
        if self.dcomp_surface.is_some()
            && self.composition_width == width
            && self.composition_height == height
        {
            return Ok(());
        }

        let Some(device) = self.dcomp_device.as_ref() else {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        };
        let surface: IDCompositionSurface = unsafe {
            device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        }?;
        let Some(visual) = self.dcomp_visual.as_ref() else {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        };
        unsafe { visual.SetContent(&surface) }?;
        unsafe { device.Commit() }?;

        self.dcomp_surface = Some(surface);
        self.composition_width = width;
        self.composition_height = height;
        Ok(())
    }

    /// Legacy `OnPaint`: begins, renders, ends and commits one DComp frame.
    pub(crate) unsafe fn on_paint(&mut self, update_rect: Option<*const RECT>) {
        if self.composition_paint_in_progress {
            if !self.hwnd.0.is_null()
                && unsafe {
                    windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
                }
            {
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        update_rect,
                        false,
                    );
                }
            }
            return;
        }
        self.composition_paint_in_progress = true;
        let result = unsafe { self.paint_frame(update_rect) };
        self.composition_paint_in_progress = false;
        if let Err(error) = result {
            unsafe { self.recover_composition_render_failure("Paint", error) };
        }
    }

    unsafe fn paint_frame(
        &mut self,
        update_rect: Option<*const RECT>,
    ) -> windows::core::Result<()> {
        if let Err(error) = unsafe { self.create_or_resize_composition_surface() } {
            unsafe {
                self.recover_composition_render_failure("CreateOrResizeCompositionSurface", error);
            }
            return Ok(());
        }

        let mut client = RECT::default();
        unsafe { GetClientRect(self.hwnd, &mut client) }?;
        let clipped_update: RECT;
        let mut dcomp_update: Option<*const RECT> = None;
        if let Some(update_rect) = update_rect {
            if !update_rect.is_null() {
                // SAFETY: the caller passed a live rect for this message.
                let update = unsafe { &*update_rect };
                if update.left < client.right
                    && update.right > client.left
                    && update.top < client.bottom
                    && update.bottom > client.top
                {
                    clipped_update = RECT {
                        left: update.left.max(client.left),
                        top: update.top.max(client.top),
                        right: update.right.min(client.right),
                        bottom: update.bottom.min(client.bottom),
                    };
                    if clipped_update.left < clipped_update.right
                        && clipped_update.top < clipped_update.bottom
                    {
                        dcomp_update = Some(&clipped_update);
                    }
                }
            }
        }

        let Some(surface) = self.dcomp_surface.clone() else {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        };
        let mut update_offset = POINT::default();
        let context: ID2D1DeviceContext =
            unsafe { surface.BeginDraw(dcomp_update, &mut update_offset) }?;
        let context_result = {
            unsafe {
                context.SetDpi(96.0, 96.0);
                context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
                let update_left = dcomp_update.map_or(0, |rect| (*rect).left);
                let update_top = dcomp_update.map_or(0, |rect| (*rect).top);
                let transform = Matrix3x2::translation(
                    (update_offset.x - update_left) as f32,
                    (update_offset.y - update_top) as f32,
                );
                context.SetTransform(&transform);
                context.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                let widget_preview_active = self.widget_action == WidgetAction::Move
                    || self.widget_action == WidgetAction::Resize;
                let desktop_marquee_active = self.marquee_active
                    && !self.marquee_dock_folder_popup
                    && self.marquee_widget_index >= self.widgets.len();
                let force_complete_glass_collection =
                    self.desktop_backdrop_full_collection_pending;
                let complete_glass_collection =
                    crate::app::desktop_backdrop_update_rules::should_collect_all_panels(
                        force_complete_glass_collection,
                        self.drag_session.is_active(),
                        widget_preview_active,
                        desktop_marquee_active,
                        dcomp_update.map(|rect| &*rect),
                        &client,
                    );
                if widget_preview_active && self.mouse_down_widget_index < self.widgets.len() {
                    let frame = self
                        .get_standalone_widget_frame_rect(&self.widgets[self.mouse_down_widget_index]);
                    self.desktop_backdrop_compositor
                        .borrow_mut()
                        .remove_panel(frame);
                }
                self.desktop_backdrop_compositor
                    .borrow_mut()
                    .begin_frame(complete_glass_collection);
                if !self.desktop_icons_hidden || self.has_retained_elements() {
                    let frame_update = if force_complete_glass_collection {
                        None
                    } else {
                        dcomp_update
                    };
                    self.render_frame(&context, frame_update, self.desktop_icons_hidden);
                }
                if !crate::utils::is_rect_empty_rect(
                    &self.floating_dock_desktop_backdrop_handoff_rect,
                ) {
                    // The D2D ownership switch and the native backdrop switch use
                    // different composition APIs. Retain the source glass panel
                    // for this one desktop frame so the shared backdrop compositor
                    // can transfer its opacity atomically afterward.
                    let handoff_rect = self.floating_dock_desktop_backdrop_handoff_rect;
                    self.desktop_backdrop_compositor
                        .borrow_mut()
                        .keep_panel(handoff_rect);
                }
                self.desktop_backdrop_compositor
                    .borrow_mut()
                    .end_frame(true);
                if force_complete_glass_collection {
                    self.desktop_backdrop_full_collection_pending = false;
                }
                if !self.native_glass_panel_ready_logged
                    && self.desktop_backdrop_compositor.borrow().is_available()
                    && self.desktop_backdrop_compositor.borrow().panel_count() > 0
                {
                    let message = format!(
                        "Native desktop CompositionBackdropBrush active, panels={}",
                        self.desktop_backdrop_compositor.borrow().panel_count()
                    );
                    crate::utils::write_diagnostic_log_entry(
                        &message,
                        crate::utils::DiagnosticLogLevel::Info,
                    );
                    self.native_glass_panel_ready_logged = true;
                }
                let identity = Matrix3x2::identity();
                context.SetTransform(&identity);
            }
            windows::core::Result::<()>::Ok(())
        };
        drop(context);
        context_result?;

        unsafe { surface.EndDraw() }?;
        self.commit_composition_frame()?;
        self.composition_render_recovery_pending = false;
        Ok(())
    }

    /// Legacy `CommitCompositionAnimationFrame`.
    pub(crate) unsafe fn commit_composition_frame(&mut self) -> windows::core::Result<()> {
        if let Some(device) = self.dcomp_device.as_ref() {
            unsafe { device.Commit() }?;
        }
        Ok(())
    }

    /// Legacy `RenderFrame`.
    pub(crate) unsafe fn render_frame(
        &mut self,
        context: &ID2D1DeviceContext,
        update_rect: Option<*const RECT>,
        hidden_mode: bool,
    ) {
        let context_key = context.as_raw() as usize;
        if context_key != self.brush_cache_context.get()
            || self.brush_cache.borrow().len() >= 512
        {
            self.brush_cache.borrow_mut().clear();
            self.brush_cache_context.set(context_key);
        }
        unsafe { self.draw_static_background(context, update_rect, hidden_mode) };
        unsafe { self.draw_dynamic_preview_layers(context, hidden_mode) };
        if self.get_open_popup_widget().is_some()
            && (!hidden_mode || self.is_open_popup_retained())
        {
            let suppress_popup_hover = self.suppress_desktop_widget_drag_targets();
            let saved_mouse_point = self.last_mouse_point;
            if suppress_popup_hover {
                self.last_mouse_point = POINT {
                    x: i32::MIN,
                    y: i32::MIN,
                };
            }
            unsafe { self.draw_collection_popup(context, true) };
            if suppress_popup_hover {
                self.last_mouse_point = saved_mouse_point;
            }
        }
        // A target resolved inside the open popup stays visible above it while
        // every other target remains covered by the popup.
        unsafe { self.draw_popup_drop_preview_layer(context, hidden_mode) };
        if !self.rendering_floating_dock
            && !self.lua_widget_panel_request.widget_id.is_empty()
        {
            let mut render_lua_panel = !hidden_mode;
            if hidden_mode {
                render_lua_panel = self
                    .widgets
                    .iter()
                    .find(|widget| widget.id == self.lua_widget_panel_request.widget_id)
                    .is_some_and(|widget| widget.keep_when_desktop_hidden);
            }
            if render_lua_panel {
                self.draw_lua_widget_panel(context, true);
            }
        }
        unsafe { self.draw_dynamic_overlays(context, hidden_mode) };
        if hidden_mode && self.show_hidden_hint {
            unsafe { self.draw_hidden_hint_overlay(context) };
        }
        if self.show_widget_added_hint {
            unsafe { self.draw_widget_added_hint_overlay(context) };
        }
    }
}
