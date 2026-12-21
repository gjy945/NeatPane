//! Port of the legacy `src/app/desktop_backdrop_compositor.{h,cpp}`.
//!
//! The graphics-effect wrapper contains modified portions derived from
//! TranslucentTB's ExplorerTAP effects (GPL-3.0-only).
//!
//! Every compositor is created and used on the desktop UI thread. Sharing one
//! compositor lets desktop and popup targets change panel opacity in the same
//! transactional visual update.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

use windows::core::{implement, Interface, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffectSource};
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, E_BOUNDS, E_INVALIDARG, HINSTANCE, HWND, LPARAM,
    LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::D2D1_BORDER_MODE_HARD;
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED,
    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, EqualRgn, GetWindowRgn,
    MapWindowPoints, SetWindowRgn, HBRUSH, RGN_OR,
};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
    GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassInfoExW, GetParent, GetWindowLongPtrW,
    GetWindowRect, LoadCursorW, RegisterClassExW, SetParent, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, WM_ERASEBKGND,
    WM_NCHITTEST, WNDCLASSEXW, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectBrush, CompositionEffectFactory,
    CompositionEffectSourceParameter, CompositionGeometricClip,
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual, Visual,
    VisualCollection,
};
use windows_future::AsyncActionCompletedHandler;
use windows_numerics::{Vector2, Vector3};

const BACKDROP_WINDOW_CLASS_NAME: &str = "NeatPaneBackdropWindow";

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn format_hresult(stage: &str, hr: i32) -> String {
    format!("{stage}（0x{:08X}）", hr as u32)
}

fn window_valid(window: HWND) -> bool {
    !window.0.is_null()
        && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(window)) }.as_bool()
}

unsafe extern "system" fn backdrop_window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    if message == WM_ERASEBKGND {
        return LRESULT(1);
    }
    // SAFETY: forwards every other message to the default handler.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn register_backdrop_window_class() -> bool {
    // SAFETY: plain module/class registration calls.
    unsafe {
        let instance = HINSTANCE(
            windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                .unwrap_or_default()
                .0,
        );
        let name = wide_z(BACKDROP_WINDOW_CLASS_NAME);
        let mut existing = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            ..Default::default()
        };
        if GetClassInfoExW(Some(instance), PCWSTR(name.as_ptr()), &mut existing).is_ok() {
            return true;
        }
        let window_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(backdrop_window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH::default(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&window_class) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS
    }
}

/// Minimal D2D Gaussian-blur description consumable by
/// `CompositionEffectFactory`.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct GaussianBlurEffect {
    effect_source: Mutex<Option<IGraphicsEffectSource>>,
    blur_amount: f32,
    effect_name: Mutex<HSTRING>,
}

impl windows::Graphics::Effects::IGraphicsEffectSource_Impl for GaussianBlurEffect_Impl {}

impl windows::Graphics::Effects::IGraphicsEffect_Impl for GaussianBlurEffect_Impl {
    fn Name(&self) -> windows::core::Result<HSTRING> {
        Ok(self
            .effect_name
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn SetName(&self, value: &HSTRING) -> windows::core::Result<()> {
        *self
            .effect_name
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = value.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for GaussianBlurEffect_Impl {
    fn GetEffectId(&self) -> windows::core::Result<windows::core::GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows::core::Result<()> {
        if name.is_null() || index.is_null() || mapping.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: the caller passes a null-terminated effect property name.
        let property = unsafe { name.to_string() }.unwrap_or_default();
        let property_index = match property.as_str() {
            "BlurAmount" => D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
            "Optimization" => D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
            "BorderMode" => D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
            _ => return Err(E_INVALIDARG.into()),
        };
        // SAFETY: the out pointers were validated above.
        unsafe {
            *index = property_index;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> windows::core::Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> windows::core::Result<IPropertyValue> {
        match index {
            x if x == D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32 => {
                PropertyValue::CreateSingle(self.blur_amount)?.cast()
            }
            x if x == D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32 => {
                PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?
                    .cast()
            }
            x if x == D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32 => {
                PropertyValue::CreateUInt32(D2D1_BORDER_MODE_HARD.0 as u32)?.cast()
            }
            _ => Err(E_BOUNDS.into()),
        }
    }

    fn GetSource(&self, index: u32) -> windows::core::Result<IGraphicsEffectSource> {
        if index != 0 {
            return Err(E_BOUNDS.into());
        }
        self.effect_source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or_else(|| E_BOUNDS.into())
    }

    fn GetSourceCount(&self) -> windows::core::Result<u32> {
        Ok(1)
    }
}

#[derive(Default)]
struct SharedBackdropCompositionContext {
    dispatcher_controller: Option<DispatcherQueueController>,
    compositor: Option<Compositor>,
}

thread_local! {
    static SHARED_BACKDROP_CONTEXT: RefCell<SharedBackdropCompositionContext> =
        RefCell::new(SharedBackdropCompositionContext::default());
}

/// Chooses how `add_panel_inner` should resolve a panel slot: an exact-frame
/// match (unchanged geometry), an in-place reuse of a retiring single panel
/// during animation, or a fresh SpriteVisual. Returns `(index, reused)`.
fn select_panel_slot(
    frames: &[RECT],
    frame: RECT,
    reuse_index: Option<usize>,
) -> (Option<usize>, bool) {
    if let Some(index) = frames.iter().position(|existing| *existing == frame) {
        return (Some(index), false);
    }
    if let Some(index) = reuse_index {
        if index < frames.len() {
            return (Some(index), true);
        }
    }
    (None, false)
}

struct PanelVisual {
    frame: RECT,
    corner_radius: i32,
    blur_radius: i32,
    visual: SpriteVisual,
    geometry: CompositionRoundedRectangleGeometry,
    clip: CompositionGeometricClip,
    seen: bool,
}

/// Native backdrop glass compositor for the desktop and popup surfaces.
pub(crate) struct DesktopBackdropCompositor {
    content_window: HWND,
    backdrop_window: HWND,
    dispatcher_controller: Option<DispatcherQueueController>,
    compositor: Option<Compositor>,
    target: Option<windows::UI::Composition::Desktop::DesktopWindowTarget>,
    root: Option<ContainerVisual>,
    blur_factories: HashMap<i32, CompositionEffectFactory>,
    panels: Vec<PanelVisual>,
    last_error: String,
    complete_collection: bool,
    available: bool,
    popup_mode: bool,
    popup_topmost: bool,
    visible: bool,
    animation_path_region_expanded: bool,
    /// Cached last helper-window placement (origin, size, visible) so the
    /// per-frame backdrop sync skips redundant SetWindowPos calls.
    cached_placement: Option<(i32, i32, i32, i32, bool)>,
    /// Lightweight diagnostics counters (read by island frame metrics).
    pub(crate) placement_syncs: u64,
    pub(crate) panel_reuses: u64,
}

impl Default for DesktopBackdropCompositor {
    fn default() -> Self {
        Self {
            content_window: HWND::default(),
            backdrop_window: HWND::default(),
            dispatcher_controller: None,
            compositor: None,
            target: None,
            root: None,
            blur_factories: HashMap::new(),
            panels: Vec::new(),
            last_error: String::new(),
            complete_collection: true,
            available: false,
            popup_mode: false,
            popup_topmost: false,
            visible: true,
            animation_path_region_expanded: false,
            cached_placement: None,
            placement_syncs: 0,
            panel_reuses: 0,
        }
    }
}

impl Drop for DesktopBackdropCompositor {
    fn drop(&mut self) {
        self.reset();
    }
}

impl DesktopBackdropCompositor {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn set_error(&mut self, stage_key: &str, hr: i32) {
        self.last_error = format_hresult(&crate::l10n::tr(stage_key), hr);
        self.available = false;
    }

    fn ensure_dispatcher_queue(&mut self) -> bool {
        let result = SHARED_BACKDROP_CONTEXT.with(|shared| {
            let mut shared = shared.borrow_mut();
            if DispatcherQueue::GetForCurrentThread().is_err() {
                let options = DispatcherQueueOptions {
                    dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_STA,
                };
                // SAFETY: the options structure is correctly sized.
                match unsafe { CreateDispatcherQueueController(options) } {
                    Ok(controller) => shared.dispatcher_controller = Some(controller),
                    Err(error) => return Err(("backdrop.create_dispatch", error.code().0)),
                }
            }
            if shared.compositor.is_none() {
                match Compositor::new() {
                    Ok(compositor) => shared.compositor = Some(compositor),
                    Err(error) => return Err(("backdrop.activate_compositor", error.code().0)),
                }
            }
            Ok((
                shared.compositor.clone(),
                shared.dispatcher_controller.clone(),
            ))
        });
        match result {
            Ok((compositor, controller)) => {
                self.compositor = compositor;
                self.dispatcher_controller = controller;
                true
            }
            Err((stage, hr)) => {
                self.set_error(stage, hr);
                false
            }
        }
    }

    fn query_content_placement(&self, parent: HWND) -> Option<(POINT, SIZE)> {
        if !window_valid(self.content_window) {
            return None;
        }
        let mut rect = RECT::default();
        // SAFETY: the rectangle output is writable.
        if unsafe { GetWindowRect(self.content_window, &mut rect) }.is_err() {
            return None;
        }
        if self.popup_mode {
            return Some((
                POINT {
                    x: rect.left,
                    y: rect.top,
                },
                SIZE {
                    cx: (rect.right - rect.left).max(1),
                    cy: (rect.bottom - rect.top).max(1),
                },
            ));
        }
        if !window_valid(parent) {
            return None;
        }
        let mut points = [
            POINT {
                x: rect.left,
                y: rect.top,
            },
            POINT {
                x: rect.right,
                y: rect.bottom,
            },
        ];
        // SAFETY: the point array has exactly two entries.
        unsafe { MapWindowPoints(None, Some(parent), &mut points) };
        Some((
            points[0],
            SIZE {
                cx: (points[1].x - points[0].x).max(1),
                cy: (points[1].y - points[0].y).max(1),
            },
        ))
    }

    fn sync_window_placement(&mut self) -> bool {
        if !self.available
            || !window_valid(self.backdrop_window)
            || !window_valid(self.content_window)
        {
            return false;
        }
        let mut parent = HWND::default();
        if !self.popup_mode {
            // SAFETY: plain parent lookup.
            parent = unsafe { GetParent(self.content_window) }.unwrap_or_default();
            if !window_valid(parent) {
                return false;
            }
            // SAFETY: plain parent lookup.
            if unsafe { GetParent(self.backdrop_window) }.unwrap_or_default() != parent {
                // SAFETY: reparents the helper window under the desktop host.
                let _ = unsafe { SetParent(self.backdrop_window, Some(parent)) };
            }
        }

        let Some((origin, size)) = self.query_content_placement(parent) else {
            return false;
        };
        let placement = (origin.x, origin.y, size.cx, size.cy, self.visible);
        if self.cached_placement == Some(placement) {
            return true;
        }
        let flags = SWP_NOACTIVATE
            | if self.visible {
                SWP_SHOWWINDOW
            } else {
                SWP_HIDEWINDOW
            };
        // SAFETY: plain window placement.
        let _ = unsafe {
            SetWindowPos(
                self.backdrop_window,
                Some(self.content_window),
                origin.x,
                origin.y,
                size.cx,
                size.cy,
                flags,
            )
        };
        self.cached_placement = Some(placement);
        self.placement_syncs = self.placement_syncs.saturating_add(1);
        true
    }

    fn sync_panel_window_region(&mut self) -> bool {
        if !self.available || !window_valid(self.backdrop_window) {
            return false;
        }

        // SAFETY: the region is deleted on every failure path below.
        let panel_region = unsafe { CreateRectRgn(0, 0, 0, 0) };
        if panel_region.0.is_null() {
            return false;
        }
        for panel in &self.panels {
            let corner_diameter = ((panel.corner_radius as f32 * 2.0).round() as i32).max(2);
            // SAFETY: creates the rounded frame region.
            let frame_region = unsafe {
                CreateRoundRectRgn(
                    panel.frame.left,
                    panel.frame.top,
                    panel.frame.right,
                    panel.frame.bottom,
                    corner_diameter,
                    corner_diameter,
                )
            };
            if frame_region.0.is_null() {
                // SAFETY: the region was created above.
                unsafe {
                    let _ = DeleteObject(panel_region.into());
                }
                return false;
            }
            // SAFETY: both regions are live.
            let combine_result = unsafe {
                CombineRgn(
                    Some(panel_region),
                    Some(panel_region),
                    Some(frame_region),
                    RGN_OR,
                )
            };
            // SAFETY: the frame region is no longer needed.
            unsafe {
                let _ = DeleteObject(frame_region.into());
            }
            if combine_result.0 == 0 {
                // SAFETY: the region was created above.
                unsafe {
                    let _ = DeleteObject(panel_region.into());
                }
                return false;
            }
        }

        // SAFETY: the region is deleted on every path below.
        let current_region = unsafe { CreateRectRgn(0, 0, 0, 0) };
        let current_region_type = if current_region.0.is_null() {
            0
        } else {
            // SAFETY: the region output is valid.
            unsafe { GetWindowRgn(self.backdrop_window, current_region) }.0
        };
        // SAFETY: both regions are live.
        let unchanged =
            current_region_type != 0 && unsafe { EqualRgn(panel_region, current_region) }.as_bool();
        if !current_region.0.is_null() {
            // SAFETY: the region was created above.
            unsafe {
                let _ = DeleteObject(current_region.into());
            }
        }
        if unchanged {
            // SAFETY: the region was created above.
            unsafe {
                let _ = DeleteObject(panel_region.into());
            }
            self.animation_path_region_expanded = false;
            return true;
        }

        // The helper HWND is a synchronous visibility fence for the separate
        // Windows Composition tree. Its region always matches the current
        // panel collection, so a retired SpriteVisual can never remain visible
        // after the application has removed that panel from the scene.
        // SAFETY: on success the system owns the region.
        if unsafe { SetWindowRgn(self.backdrop_window, Some(panel_region), false) } == 0 {
            // SAFETY: the region was created above.
            unsafe {
                let _ = DeleteObject(panel_region.into());
            }
            return false;
        }
        self.animation_path_region_expanded = false;
        true
    }

    fn set_animation_path_region_expanded(&mut self, expanded: bool) {
        if !self.available
            || !window_valid(self.backdrop_window)
            || self.animation_path_region_expanded == expanded
        {
            return;
        }
        if expanded {
            // SAFETY: clears the window region while the transform animates.
            if unsafe { SetWindowRgn(self.backdrop_window, None, false) } != 0 {
                self.animation_path_region_expanded = true;
            }
            return;
        }
        self.sync_panel_window_region();
    }

    fn request_commit(&self) {
        if !self.available {
            return;
        }
        if let Some(compositor) = self.compositor.as_ref() {
            // Do not await this action on the UI thread. Requesting a cycle is
            // enough to submit the transactional visual changes; the helper
            // HWND region provides the synchronous visibility boundary.
            let _ = compositor.RequestCommitAsync();
        }
    }

    fn request_commit_and_notify(&self, notify_window: HWND, message: u32, token: WPARAM) -> bool {
        let Some(compositor) = self.compositor.as_ref() else {
            return false;
        };
        if !self.available || !window_valid(notify_window) {
            return false;
        }
        let Ok(pending_commit) = compositor.RequestCommitAsync() else {
            return false;
        };
        let notify_raw = notify_window.0 as isize;
        let handler = AsyncActionCompletedHandler::new(move |_sender, status| {
            let notify_window = HWND(notify_raw as *mut core::ffi::c_void);
            // SAFETY: plain window query and notification post.
            unsafe {
                if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(notify_window)).as_bool()
                {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(notify_window),
                        message,
                        token,
                        LPARAM(status.0 as isize),
                    );
                }
            }
            Ok(())
        });
        pending_commit.SetCompleted(&handler).is_ok()
    }

    fn get_blur_factory(
        &mut self,
        blur_radius: i32,
    ) -> windows::core::Result<CompositionEffectFactory> {
        if let Some(found) = self.blur_factories.get(&blur_radius) {
            return Ok(found.clone());
        }

        let Some(compositor) = self.compositor.as_ref() else {
            return Err(E_BOUNDS.into());
        };
        let effect_source = CompositionEffectSourceParameter::Create(&HSTRING::from("backdrop"))?;
        let effect = GaussianBlurEffect {
            effect_source: Mutex::new(Some(effect_source.cast::<IGraphicsEffectSource>()?)),
            blur_amount: blur_radius as f32,
            effect_name: Mutex::new(HSTRING::from("NeatPaneBackdropBlur")),
        };
        let effect: IGraphicsEffect = effect.into();
        let factory = compositor.CreateEffectFactory(&effect)?;
        self.blur_factories.insert(blur_radius, factory.clone());
        Ok(factory)
    }

    fn create_blur_brush(
        &mut self,
        blur_radius: i32,
    ) -> windows::core::Result<CompositionEffectBrush> {
        // A backdrop effect brush is sized for the SpriteVisual that consumes
        // it. Sharing one brush between differently-sized panels can retain
        // the shorter effect surface and stretch its final row over a taller
        // panel. Factories are safe to cache, but every panel needs its own
        // effect brush and backdrop source.
        let factory = self.get_blur_factory(blur_radius)?;
        let brush = factory.CreateBrush()?;
        let compositor = self.compositor.as_ref().ok_or(E_BOUNDS)?;
        let backdrop = compositor.CreateBackdropBrush()?;
        brush.SetSourceParameter(
            &HSTRING::from("backdrop"),
            &backdrop.cast::<CompositionBrush>()?,
        )?;
        Ok(brush)
    }

    fn add_panel_inner(
        &mut self,
        frame: RECT,
        corner_key: i32,
        blur_key: i32,
        reuse_index: Option<usize>,
    ) -> windows::core::Result<()> {
        let compositor = self.compositor.as_ref().ok_or(E_BOUNDS)?;
        let frames: Vec<RECT> = self.panels.iter().map(|panel| panel.frame).collect();
        let (mut existing_index, reused_slot) = select_panel_slot(&frames, frame, reuse_index);
        if reused_slot {
            self.panel_reuses = self.panel_reuses.saturating_add(1);
        }
        if existing_index.is_none() {
            let visual = compositor.CreateSpriteVisual()?;
            let geometry = compositor.CreateRoundedRectangleGeometry()?;
            let clip = compositor.CreateGeometricClipWithGeometry(&geometry)?;
            visual.SetClip(&clip)?;
            let root = self.root.as_ref().ok_or(E_BOUNDS)?;
            root.Children()?.InsertAtTop(&visual)?;
            self.panels.push(PanelVisual {
                frame,
                corner_radius: corner_key,
                blur_radius: blur_key,
                visual,
                geometry,
                clip,
                seen: false,
            });
            existing_index = Some(self.panels.len() - 1);
        }

        let index = existing_index.unwrap_or(0);
        let needs_brush = self.panels[index].blur_radius != blur_key
            || self.panels[index].visual.Brush().is_err();
        if needs_brush {
            self.panels[index].blur_radius = blur_key;
            let brush = self.create_blur_brush(blur_key)?;
            self.panels[index].visual.SetBrush(&brush)?;
        }
        let panel = &mut self.panels[index];
        panel.frame = frame;
        panel.corner_radius = corner_key;
        panel.visual.SetOffset(Vector3 {
            X: frame.left as f32,
            Y: frame.top as f32,
            Z: 0.0,
        })?;
        let panel_size = Vector2 {
            X: (frame.right - frame.left) as f32,
            Y: (frame.bottom - frame.top) as f32,
        };
        panel.visual.SetSize(panel_size)?;
        panel.geometry.SetSize(panel_size)?;
        panel.geometry.SetCornerRadius(Vector2 {
            X: corner_key as f32,
            Y: corner_key as f32,
        })?;
        // AddPanel represents an ordinarily rendered, visible panel. A
        // floating-Dock hand-off can temporarily set an existing panel to
        // zero opacity; reusing that same rectangle on the next desktop paint
        // must retire the staging state even when hover geometry did not
        // change. Handoff callers that need an invisible target explicitly
        // call SetPanelOpacity(0) before EndFrame, so no intermediate visible
        // commit is introduced here.
        panel.visual.SetOpacity(1.0)?;
        panel.seen = true;
        Ok(())
    }

    fn remove_panel_inner(&mut self, frame: RECT) -> windows::core::Result<bool> {
        let Some(index) = self.panels.iter().position(|panel| panel.frame == frame) else {
            return Ok(false);
        };
        let root = self.root.as_ref().ok_or(E_BOUNDS)?;
        root.Children()?.Remove(&self.panels[index].visual)?;
        self.panels.remove(index);
        self.sync_panel_window_region();
        self.request_commit();
        Ok(true)
    }

    fn end_frame_inner(&mut self) -> windows::core::Result<()> {
        if self.complete_collection {
            let children: VisualCollection = self.root.as_ref().ok_or(E_BOUNDS)?.Children()?;
            let mut index = 0;
            while index < self.panels.len() {
                if self.panels[index].seen {
                    index += 1;
                    continue;
                }
                children.Remove(&self.panels[index].visual)?;
                self.panels.remove(index);
            }
        }
        self.sync_panel_window_region();
        Ok(())
    }

    fn reset_inner(&mut self) {
        self.available = false;
        self.cached_placement = None;
        self.panels.clear();
        self.blur_factories.clear();
        if let Some(target) = self.target.as_ref() {
            let _ = target.SetRoot(None::<&Visual>);
        }
        self.root = None;
        self.target = None;
        // The compositor and dispatcher queue are shared by every backdrop
        // target on this UI thread. Releasing one target must not invalidate
        // the desktop/floating counterpart during a hand-off.
        self.compositor = None;
        self.dispatcher_controller = None;
        if window_valid(self.backdrop_window) {
            // SAFETY: destroys the helper window owned by this target.
            unsafe {
                let _ = DestroyWindow(self.backdrop_window);
            }
        }
        self.backdrop_window = HWND::default();
        self.content_window = HWND::default();
        self.popup_mode = false;
        self.popup_topmost = false;
        self.visible = true;
        self.animation_path_region_expanded = false;
    }

    fn initialize_internal(
        &mut self,
        content_window: HWND,
        popup_mode: bool,
        popup_topmost: bool,
        initially_visible: bool,
    ) -> bool {
        self.reset_inner();
        self.last_error.clear();
        if !window_valid(content_window) {
            self.last_error = crate::l10n::tr("backdrop.content_invalid");
            return false;
        }
        // SAFETY: plain parent lookup.
        let parent = if popup_mode {
            HWND::default()
        } else {
            unsafe { GetParent(content_window) }.unwrap_or_default()
        };
        if !popup_mode && !window_valid(parent) {
            self.last_error = crate::l10n::tr("backdrop.host_invalid");
            return false;
        }
        if !self.ensure_dispatcher_queue() || !register_backdrop_window_class() {
            if self.last_error.is_empty() {
                // SAFETY: reads the last Win32 error.
                self.last_error = format_hresult(&crate::l10n::tr("backdrop.register_class"), {
                    let error = unsafe { GetLastError() };
                    windows::core::HRESULT::from_win32(error.0).0
                });
            }
            return false;
        }

        self.content_window = content_window;
        self.popup_mode = popup_mode;
        self.popup_topmost = popup_mode && popup_topmost;
        self.visible = initially_visible;
        let Some((origin, size)) = self.query_content_placement(parent) else {
            self.last_error = crate::l10n::tr("backdrop.read_position");
            self.content_window = HWND::default();
            return false;
        };

        let extended_style = WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_TRANSPARENT
            | if self.popup_topmost {
                WS_EX_TOPMOST
            } else {
                Default::default()
            };
        let window_style = if popup_mode {
            WS_POPUP
                | if initially_visible {
                    WS_VISIBLE
                } else {
                    Default::default()
                }
        } else {
            WS_CHILD | WS_VISIBLE
        };
        let class_name = wide_z(BACKDROP_WINDOW_CLASS_NAME);
        let window_name = wide_z("NeatPaneBackdrop");
        // SAFETY: creates the helper window owned by this target.
        self.backdrop_window = unsafe {
            CreateWindowExW(
                extended_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(window_name.as_ptr()),
                window_style,
                origin.x,
                origin.y,
                size.cx,
                size.cy,
                if popup_mode { None } else { Some(parent) },
                None,
                Some(HINSTANCE(
                    windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                        .unwrap_or_default()
                        .0,
                )),
                None,
            )
        }
        .unwrap_or_default();
        if !window_valid(self.backdrop_window) {
            self.last_error = format_hresult(&crate::l10n::tr("backdrop.create_window"), {
                // SAFETY: reads the last Win32 error.
                let error = unsafe { GetLastError() };
                windows::core::HRESULT::from_win32(error.0).0
            });
            self.content_window = HWND::default();
            return false;
        }

        let interop: ICompositorDesktopInterop = match self
            .compositor
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(E_BOUNDS))
            .and_then(|compositor| compositor.cast())
        {
            Ok(interop) => interop,
            Err(error) => {
                self.set_error("backdrop.get_interop", error.code().0);
                self.reset_inner();
                return false;
            }
        };
        // SAFETY: creates the desktop window target for the helper window.
        match unsafe { interop.CreateDesktopWindowTarget(self.backdrop_window, false) } {
            Ok(target) => self.target = Some(target),
            Err(error) => {
                self.set_error("backdrop.create_target", error.code().0);
                self.reset_inner();
                return false;
            }
        }

        let result = (|| -> windows::core::Result<()> {
            let compositor = self.compositor.as_ref().ok_or(E_BOUNDS)?;
            let root = compositor.CreateContainerVisual()?;
            self.target.as_ref().ok_or(E_BOUNDS)?.SetRoot(&root)?;
            self.root = Some(root);
            self.available = true;
            self.sync_window_placement();
            self.sync_panel_window_region();
            self.request_commit();
            Ok(())
        })();
        match result {
            Ok(()) => {
                if initially_visible {
                    // SAFETY: shows the helper window without activation.
                    unsafe {
                        let _ = ShowWindow(self.backdrop_window, SW_SHOWNOACTIVATE);
                    }
                }
                self.last_error.clear();
                true
            }
            Err(error) => {
                self.set_error("backdrop.set_root", error.code().0);
                self.reset_inner();
                false
            }
        }
    }
}

impl DesktopBackdropCompositor {
    /// Creates the native backdrop compositor for a content window.
    pub(crate) fn initialize(&mut self, content_window: HWND) -> bool {
        self.initialize_internal(content_window, false, false, true)
    }

    /// Creates the native backdrop compositor for a top-level popup window.
    pub(crate) fn initialize_popup(
        &mut self,
        content_window: HWND,
        topmost: bool,
        initially_visible: bool,
    ) -> bool {
        self.initialize_internal(content_window, true, topmost, initially_visible)
    }

    /// Temporarily switches the popup backdrop's Z-order band.
    pub(crate) fn set_popup_topmost(&mut self, topmost: bool) {
        if !self.popup_mode {
            return;
        }
        if !self.available || !window_valid(self.backdrop_window) {
            self.popup_topmost = topmost;
            return;
        }

        // SAFETY: plain extended-style query.
        let is_topmost = (unsafe { GetWindowLongPtrW(self.backdrop_window, GWL_EXSTYLE) }
            & WS_EX_TOPMOST.0 as isize)
            != 0;
        if self.popup_topmost == topmost && is_topmost == topmost {
            return;
        }

        self.popup_topmost = topmost;
        self.cached_placement = None;
        // SAFETY: plain Z-order update.
        let _ = unsafe {
            SetWindowPos(
                self.backdrop_window,
                Some(if topmost {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        self.sync_window_placement();
    }

    /// Synchronizes the backdrop window's parent and Z-order after a host
    /// change.
    pub(crate) fn reattach(&mut self, content_window: HWND) {
        if !self.available || !window_valid(content_window) {
            return;
        }
        self.content_window = content_window;
        self.cached_placement = None;
        self.sync_window_placement();
    }

    /// Shows or hides the independent backdrop helper window.
    pub(crate) fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.cached_placement = None;
        if !self.available || !window_valid(self.backdrop_window) {
            return;
        }
        if visible {
            self.sync_window_placement();
        } else {
            // SAFETY: hides the helper window.
            unsafe {
                let _ = ShowWindow(self.backdrop_window, SW_HIDE);
            }
        }
    }

    /// Synchronizes the root visual's scale and opacity around a content
    /// anchor.
    pub(crate) fn set_visual_transform(
        &mut self,
        scale: f32,
        opacity: f32,
        anchor_x: f32,
        anchor_y: f32,
    ) {
        if !self.available || self.root.is_none() || !window_valid(self.content_window) {
            return;
        }

        let clamped_scale = scale.clamp(0.01, 1.0);
        let clamped_opacity = opacity.clamp(0.0, 1.0);
        let result = (|| -> windows::core::Result<()> {
            let root = self.root.as_ref().ok_or(E_BOUNDS)?;
            root.SetCenterPoint(Vector3 {
                X: anchor_x,
                Y: anchor_y,
                Z: 0.0,
            })?;
            root.SetScale(Vector3 {
                X: clamped_scale,
                Y: clamped_scale,
                Z: 1.0,
            })?;
            root.SetOpacity(clamped_opacity)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                // Keep the whole animation path available without rebuilding a
                // native HWND region every frame. The transition happens only
                // when entering or leaving the transformed state.
                self.set_animation_path_region_expanded(clamped_scale < 0.9995);
            }
            Err(error) => self.set_error("backdrop.update_panel", error.code().0),
        }
    }

    /// Starts collecting the glass regions for one frame.
    pub(crate) fn begin_frame(&mut self, complete_collection: bool) {
        if !self.available {
            return;
        }
        self.complete_collection = complete_collection;
        if complete_collection {
            for panel in &mut self.panels {
                panel.seen = false;
            }
        }
        self.sync_window_placement();
    }

    /// Updates the single panel owned by a dedicated popup compositor in
    /// place (reusing its SpriteVisual/clip/brush) and commits once. Used by
    /// the island so spring morphing never allocates a new composition tree
    /// per frame and blur never lags the shell by a frame.
    pub(crate) fn sync_single_panel(
        &mut self,
        frame: RECT,
        corner_radius: f32,
        blur_radius: f32,
    ) -> bool {
        if !self.available || frame.right <= frame.left || frame.bottom <= frame.top {
            return false;
        }
        let corner_key = corner_radius.round().max(0.0) as i32;
        let blur_key = (blur_radius.round() as i32).clamp(0, 48);
        self.complete_collection = true;
        for panel in &mut self.panels {
            panel.seen = false;
        }
        self.sync_window_placement();
        let reuse = if self.panels.len() == 1 {
            Some(0)
        } else {
            None
        };
        let result = match self.add_panel_inner(frame, corner_key, blur_key, reuse) {
            Ok(()) => self.end_frame_inner(),
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                self.request_commit();
                true
            }
            Err(error) => {
                self.set_error("backdrop.update_panel", error.code().0);
                false
            }
        }
    }

    /// Registers or updates one rounded glass panel.
    pub(crate) fn add_panel(&mut self, frame: RECT, corner_radius: f32, blur_radius: f32) -> bool {
        if !self.available || frame.right <= frame.left || frame.bottom <= frame.top {
            return false;
        }
        let corner_key = corner_radius.round().max(0.0) as i32;
        let blur_key = (blur_radius.round() as i32).clamp(0, 48);
        match self.add_panel_inner(frame, corner_key, blur_key, None) {
            Ok(()) => true,
            Err(error) => {
                self.set_error("backdrop.update_panel", error.code().0);
                false
            }
        }
    }

    /// Removes the panel matching the rectangle and syncs the helper region.
    pub(crate) fn remove_panel(&mut self, frame: RECT) -> bool {
        if !self.available || self.root.is_none() {
            return false;
        }
        match self.remove_panel_inner(frame) {
            Ok(removed) => removed,
            Err(error) => {
                self.set_error("backdrop.remove_panel", error.code().0);
                false
            }
        }
    }

    /// Keeps a panel owned by a hand-off transaction during a complete frame.
    pub(crate) fn keep_panel(&mut self, frame: RECT) -> bool {
        if !self.available {
            return false;
        }
        let Some(panel) = self.panels.iter_mut().find(|panel| panel.frame == frame) else {
            return false;
        };
        panel.seen = true;
        true
    }

    /// Changes one panel's opacity; committed by `commit_visual_changes`.
    pub(crate) fn set_panel_opacity(&mut self, frame: RECT, opacity: f32) -> bool {
        if !self.available {
            return false;
        }
        let Some(panel) = self.panels.iter().find(|panel| panel.frame == frame) else {
            return false;
        };
        match panel.visual.SetOpacity(opacity.clamp(0.0, 1.0)) {
            Ok(()) => true,
            Err(error) => {
                self.set_error("backdrop.update_panel", error.code().0);
                false
            }
        }
    }

    /// Changes the root visual opacity; committed by `commit_visual_changes`.
    pub(crate) fn set_visual_opacity(&mut self, opacity: f32) -> bool {
        if !self.available {
            return false;
        }
        let Some(root) = self.root.as_ref() else {
            return false;
        };
        match root.SetOpacity(opacity.clamp(0.0, 1.0)) {
            Ok(()) => true,
            Err(error) => {
                self.set_error("backdrop.update_panel", error.code().0);
                false
            }
        }
    }

    /// Commits the shared visual transaction for all backdrop targets.
    pub(crate) fn commit_visual_changes(&self) {
        self.request_commit();
    }

    /// Commits and posts a window message once the batch has completed.
    pub(crate) fn commit_visual_changes_and_notify(
        &self,
        notify_window: HWND,
        message: u32,
        token: WPARAM,
    ) -> bool {
        self.request_commit_and_notify(notify_window, message, token)
    }

    /// Ends the frame's panel collection and syncs the helper window region.
    pub(crate) fn end_frame(&mut self, request_commit: bool) {
        if !self.available {
            return;
        }
        match self.end_frame_inner() {
            Ok(()) => {
                if request_commit {
                    self.request_commit();
                }
            }
            Err(error) => self.set_error("backdrop.remove_panel", error.code().0),
        }
    }

    /// Destroys the composition target and the helper window.
    pub(crate) fn reset(&mut self) {
        self.reset_inner();
    }

    pub(crate) fn is_available(&self) -> bool {
        self.available
    }

    /// Whether the window was created as this target's helper window.
    pub(crate) fn is_backdrop_window(&self, window: HWND) -> bool {
        !window.0.is_null() && self.backdrop_window == window
    }

    pub(crate) fn panel_count(&self) -> usize {
        self.panels.len()
    }

    pub(crate) fn last_error(&self) -> &str {
        &self.last_error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_slot_selection_prefers_exact_frame_then_in_place_reuse() {
        let a = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 30,
        };
        let b = RECT {
            left: 0,
            top: 0,
            right: 140,
            bottom: 30,
        };
        // Exact geometry match: no recreate, no reuse count.
        assert_eq!(select_panel_slot(&[a], a, None), (Some(0), false));
        // Animation moved the frame: reuse the single retiring panel in place.
        assert_eq!(select_panel_slot(&[a], b, Some(0)), (Some(0), true));
        // No panels yet: allocate a new SpriteVisual.
        assert_eq!(select_panel_slot(&[], b, None), (None, false));
        // Stale reuse index falls back to a fresh panel.
        assert_eq!(select_panel_slot(&[a], b, Some(3)), (None, false));
    }
}
