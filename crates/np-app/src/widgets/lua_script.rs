//! Port of the legacy `src/widgets/lua_script.cpp`.
//!
//! Lua scripts render themselves through the widget engine. The engine is
//! still being ported, so this file models its legacy surface with
//! [`LuaWidgetEngine`]; the concrete engine will implement the trait without
//! changing any of the draw flow below.
//!
//! The legacy `__try`/`__except` crash guards around engine calls cannot be
//! expressed in safe Rust; the calls below are direct and the engine is
//! responsible for not faulting.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1DeviceContext, ID2D1Factory1, ID2D1Geometry, ID2D1Layer, ID2D1RenderTarget,
    ID2D1RoundedRectangleGeometry, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_LAYER_OPTIONS1, D2D1_LAYER_PARAMETERS1,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::IDataObject;
use windows_numerics::{Matrix3x2, Vector2};

use crate::app::grid_geometry::{find_grid_page, get_grid_rect};
use crate::constants::ITEM_FONT_SIZE;
use crate::core::item::Item;
use crate::personalization::PersonalizationSettings;
use crate::types::DesktopWidget;
use crate::utils::{is_rect_empty_rect, make_rect};
use crate::widget_preview_scene::WidgetRenderOptions;

use super::widget_base::{draw_scrollbar_at, Widget, WidgetAppPtr};

/// One scroll control reported by a Lua widget.
#[derive(Debug, Clone, Default)]
pub struct LuaScrollControl {
    /// Control identity.
    pub id: String,
    /// Control rectangle relative to the widget frame.
    pub rect: RECT,
    /// Total content height.
    pub content_height: i32,
    /// Visible viewport height.
    pub viewport_height: i32,
}

/// Colours and blur flags declared by a Lua widget's custom style.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LuaCustomColors {
    /// Background red.
    pub bg_r: f32,
    /// Background green.
    pub bg_g: f32,
    /// Background blue.
    pub bg_b: f32,
    /// Background alpha.
    pub alpha: f32,
    /// Border red.
    pub border_r: f32,
    /// Border green.
    pub border_g: f32,
    /// Border blue.
    pub border_b: f32,
    /// Border alpha.
    pub border_alpha: f32,
    /// Gradient end alpha.
    pub gradient_end_a: f32,
    /// Whether glass is enabled.
    pub glass_enabled: bool,
    /// Whether acrylic is enabled.
    pub acrylic_enabled: bool,
}

/// Theme handed to the Lua renderer for the current frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LuaWidgetTheme {
    /// Packed 0xRRGGBB background.
    pub bg: u32,
    /// Packed 0xRRGGBB border.
    pub border: u32,
    /// Background alpha.
    pub alpha: f32,
    /// Border alpha.
    pub border_alpha: f32,
    /// Gradient end alpha.
    pub gradient_end_a: f32,
    /// Corner radius in cell units.
    pub corner_radius: f32,
    /// Content theme id.
    pub content_theme: i32,
}

/// Runtime surface the script renderer exposes to [`LuaScript`].
pub trait LuaWidgetEngine {
    /// Ensures a widget script is loaded (preview or live).
    fn ensure_widget_loaded(&mut self, id: &str, script_path: &str, preview: bool) -> bool;
    /// Whether the script declares a custom style.
    fn has_custom_style(&mut self, id: &str) -> bool;
    /// Renders the scripted content into the device context.
    fn render_widget(
        &mut self,
        id: &str,
        script_path: &str,
        context: &ID2D1DeviceContext,
        frame: RECT,
        columns: i32,
        rows: i32,
    );
    /// Reads a boolean script flag.
    fn read_bool_flag(&self, script_path: &str, name: &str, default: bool) -> bool;
    /// Reads an instance storage value.
    fn runtime_get_storage_value(&self, id: &str, key: &str) -> String;
    /// Reads custom colours from the script style.
    fn read_custom_colors(&self, id: &str) -> Option<LuaCustomColors>;
    /// Publishes the current theme to the renderer.
    fn set_widget_theme(&mut self, id: &str, theme: LuaWidgetTheme);
    /// Sets the grid cell size for scripted layout.
    fn set_grid_cell_size(&mut self, width: i32, height: i32);
    /// Sets the grid cell gap.
    fn set_grid_cell_gap(&mut self, gap: i32);
    /// Sets the bottom-bar height.
    fn set_bar_height(&mut self, height: i32);
    /// Sets the item font weight.
    fn set_item_font_weight(&mut self, weight: i32);
    /// Sets the item font scale.
    fn set_item_font_size_scale(&mut self, scale: f32);
    /// Scroll controls declared by the script.
    fn get_scroll_controls(&self, id: &str) -> Vec<LuaScrollControl>;
    /// Current scroll offset for one control.
    fn runtime_get_scroll_offset(&self, id: &str, control_id: &str) -> i32;
    /// Publishes the desktop selection state of one widget (legacy
    /// `SetWidgetSelectedProvider`).
    fn set_widget_selected(&mut self, id: &str, selected: bool) {
        let _ = (id, selected);
    }
    /// Publishes the package id of the only selected Lua widget (legacy
    /// `SetSelectedWidgetPackageProvider`).
    fn set_selected_widget_package_id(&mut self, package_id: &str) {
        let _ = package_id;
    }
}

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn rect_f(rect: &RECT) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left as f32,
        top: rect.top as f32,
        right: rect.right as f32,
        bottom: rect.bottom as f32,
    }
}

fn rounded_rect(rect: &RECT, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect_f(rect),
        radiusX: radius,
    radiusY: radius,
    }
}

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

fn inflate(rect: &mut RECT, dx: i32, dy: i32) {
    rect.left -= dx;
    rect.top -= dy;
    rect.right += dx;
    rect.bottom += dy;
}

fn layer_parameters(bounds: &RECT, geometry: &ID2D1RoundedRectangleGeometry) -> D2D1_LAYER_PARAMETERS1 {
    D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect_f(bounds),
        geometricMask: ManuallyDrop::new(geometry.cast::<ID2D1Geometry>().ok()),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        layerOptions: D2D1_LAYER_OPTIONS1::default(),
        ..Default::default()
    }
}

fn color_to_rgb(color: &D2D1_COLOR_F) -> u32 {
    let to_byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    (to_byte(color.r) << 16) | (to_byte(color.g) << 8) | to_byte(color.b)
}

/// Result of loading a script for the current draw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct WidgetLoadResult {
    ok: bool,
    custom_style: bool,
}

/// Pure-render widget driven by a Lua script.
pub struct LuaScript {
    widget: Widget,
    clip_geometry: RefCell<Option<ID2D1RoundedRectangleGeometry>>,
    clip_frame: Cell<RECT>,
    clip_radius: Cell<f32>,
}

impl LuaScript {
    /// Creates a Lua-script widget over the legacy data and app pointers.
    #[must_use]
    pub fn new(data: Option<*mut DesktopWidget>, app: Option<WidgetAppPtr>) -> Self {
        Self {
            widget: Widget::new(data, app),
            clip_geometry: RefCell::new(None),
            clip_frame: Cell::new(make_rect(-1, -1, -1, -1)),
            clip_radius: Cell::new(0.0),
        }
    }

    /// Legacy base accessor used by concrete widget helpers.
    #[must_use]
    pub fn base(&self) -> &Widget {
        &self.widget
    }

    fn cached_clip_geometry(
        &self,
        factory: Option<&ID2D1Factory1>,
        frame: RECT,
        radius: f32,
    ) -> Option<ID2D1RoundedRectangleGeometry> {
        let factory = factory?;
        let cached = self.clip_geometry.borrow();
        if cached.is_some()
            && self.clip_frame.get() == frame
            && (self.clip_radius.get() - radius).abs() < f32::EPSILON
        {
            return cached.clone();
        }
        drop(cached);
        // SAFETY: plain D2D geometry creation.
        let geometry = unsafe {
            factory.CreateRoundedRectangleGeometry(&rounded_rect(&frame, radius))
        }
        .ok()?;
        self.clip_frame.set(frame);
        self.clip_radius.set(radius);
        *self.clip_geometry.borrow_mut() = Some(geometry.clone());
        Some(geometry)
    }

    fn safe_load_widget(
        engine: Option<&mut dyn LuaWidgetEngine>,
        id: &str,
        script_path: &str,
        preview: bool,
    ) -> WidgetLoadResult {
        let Some(engine) = engine else {
            return WidgetLoadResult::default();
        };
        let ok = engine.ensure_widget_loaded(id, script_path, preview);
        WidgetLoadResult {
            ok,
            custom_style: ok && engine.has_custom_style(id),
        }
    }

    fn safe_render_widget(
        engine: Option<&mut dyn LuaWidgetEngine>,
        id: &str,
        script_path: &str,
        context: &ID2D1DeviceContext,
        frame: RECT,
        columns: i32,
        rows: i32,
    ) {
        if let Some(engine) = engine {
            engine.render_widget(id, script_path, context, frame, columns, rows);
        }
    }

    fn safe_read_flags(
        engine: Option<&dyn LuaWidgetEngine>,
        script_path: &str,
    ) -> (bool, bool) {
        let Some(engine) = engine else {
            return (false, true);
        };
        (
            engine.read_bool_flag(script_path, "showTitle", false),
            engine.read_bool_flag(script_path, "bottomBarHover", true),
        )
    }

    /// Legacy `LuaScript::Draw`.
    pub fn draw_script(
        &mut self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        state: i32,
    ) {
        let engine = self
            .widget
            .app_ref()
            .and_then(|app| app.widget_engine());
        self.draw_internal(context, rect, state, engine, false);
    }

    /// Legacy `LuaScript::DrawPreview`.
    pub fn draw_script_preview(
        &mut self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        options: &WidgetRenderOptions,
    ) {
        let previous = self.widget.render_options();
        self.widget
            .set_render_options(Some(options as *const WidgetRenderOptions));
        // The preview options may carry another engine; the app engine remains
        // the live fallback.
        let engine = options
            .lua_engine
            .or_else(|| self.widget.app_ref().and_then(|app| app.widget_engine()));
        self.draw_internal(context, frame, 0, engine, true);
        self.widget.set_render_options(previous);
    }

    /// Legacy `LuaScript::DrawInternal`.
    fn draw_internal(
        &mut self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        state: i32,
        engine: Option<*mut dyn LuaWidgetEngine>,
        preview: bool,
    ) {
        let Some(data_ptr) = self.widget.data() else {
            return;
        };
        let Some(app_ptr) = self.widget.app() else {
            return;
        };
        // SAFETY: the app and desktop model own both pointers.
        let app = unsafe { &*app_ptr };
        // SAFETY: the desktop model owns the widget data.
        let data = unsafe { &mut *data_ptr };

        let frame = if preview {
            rect
        } else {
            app.standalone_widget_frame_rect(data)
        };
        if is_rect_empty_rect(&frame) {
            return;
        }

        let selected = data.selected || state == 2;
        let render_pointer = if preview {
            self.widget.render_pointer()
        } else {
            app.last_mouse_point()
        };
        let hovered = pt_in_rect(&frame, render_pointer);
        let light_theme = app.is_light_content_theme();
        let global_content_theme = app
            .personalization()
            .map_or(0, |settings| settings.content_theme);

        let mut fill_color = color(0.08, 0.10, 0.13, 0.36);
        let mut border_color = color(1.0, 1.0, 1.0, 0.40);
        let mut gradient_end_a = 0.65f32;
        let mut corner_radius_cu = 12.0f32;
        let mut effect_settings = PersonalizationSettings::dark_preset();
        if let Some(personalization) = app.personalization() {
            effect_settings = personalization;
            fill_color = color(
                effect_settings.widget_bg_r,
                effect_settings.widget_bg_g,
                effect_settings.widget_bg_b,
                effect_settings.widget_alpha,
            );
            border_color = color(
                effect_settings.widget_border_r,
                effect_settings.widget_border_g,
                effect_settings.widget_border_b,
                effect_settings.widget_border_alpha,
            );
            gradient_end_a = effect_settings.gradient_end_a;
            corner_radius_cu = effect_settings.corner_radius;
        }

        let mut custom_style = false;
        let mut widget_ok = false;
        // SAFETY: engine pointers are owned by the app for the whole draw.
        let mut engine_ref = engine.map(|ptr| unsafe { &mut *ptr });
        if let Some(engine) = engine_ref.as_mut() {
            let load_result =
                Self::safe_load_widget(Some(&mut **engine), &data.id, &data.package_id, preview);
            widget_ok = load_result.ok;
            custom_style = load_result.custom_style;

            if custom_style && widget_ok {
                let follow = engine.runtime_get_storage_value(&data.id, "followPersonalization");
                if follow == "1" || follow == "true" {
                    custom_style = false;
                }
            }

            if custom_style && widget_ok {
                effect_settings = PersonalizationSettings::dark_preset();
                if let Some(custom) = engine.read_custom_colors(&data.id) {
                    fill_color = color(custom.bg_r, custom.bg_g, custom.bg_b, custom.alpha);
                    border_color = color(
                        custom.border_r,
                        custom.border_g,
                        custom.border_b,
                        custom.border_alpha,
                    );
                    gradient_end_a = custom.gradient_end_a;
                    effect_settings = PersonalizationSettings::dark_preset();
                    effect_settings.glass_enabled = custom.glass_enabled;
                    effect_settings.acrylic_enabled = custom.glass_enabled && custom.acrylic_enabled;
                }
            }

            // Every panel shares the native blur radius; Lua only keeps an
            // instance-level glass switch. Custom styles keep the text colour
            // setting: instance storage first, then the global value.
            if custom_style && app.personalization().is_some() {
                let mut content_theme = global_content_theme;
                let stored = engine.runtime_get_storage_value(&data.id, "__contentTheme");
                if !stored.is_empty() {
                    if let Ok(value) = stored.parse::<i32>() {
                        content_theme = value.clamp(0, 1);
                    }
                }
                effect_settings.content_theme = content_theme;
            }
            if let Some(global) = app.personalization() {
                // The redacted legacy member is the shared native blur radius.
                effect_settings.glass_blur_radius = global.glass_blur_radius;
            }

            if widget_ok {
                let theme = LuaWidgetTheme {
                    bg: color_to_rgb(&fill_color),
                    border: color_to_rgb(&border_color),
                    alpha: fill_color.a,
                    border_alpha: border_color.a,
                    gradient_end_a,
                    corner_radius: corner_radius_cu,
                    content_theme: effect_settings.content_theme,
                };
                engine.set_widget_theme(&data.id, theme);
            }
        }

        app.draw_widget_panel_background(
            context,
            frame,
            self.widget.cu(corner_radius_cu) as f32,
            fill_color,
            border_color,
            selected,
            if selected { 1.6 } else { 1.0 },
            if custom_style {
                Some(&effect_settings)
            } else {
                None
            },
            !preview,
        );

        // SAFETY: paired with PopAxisAlignedClip below.
        let clip = app.to_d2d_rect(frame);
        unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        if let Some(engine) = engine_ref.as_mut() {
            if widget_ok {
                let center = POINT {
                    x: (frame.left + frame.right) / 2,
                    y: (frame.top + frame.bottom) / 2,
                };
                let pages = app.desktop_grid_pages();
                if preview {
                    let real_page = find_grid_page(&pages, &data.grid_cell.page_id).cloned();
                    if let Some(page) = &real_page {
                        engine.set_grid_cell_size(page.cell_width, page.cell_height);
                        engine.set_grid_cell_gap(page.gap_y);
                    } else {
                        engine.set_grid_cell_size(
                            ((frame.right - frame.left)
                                / data.grid_span.columns.max(1))
                            .max(1),
                            ((frame.bottom - frame.top)
                                / data.grid_span.rows.max(1))
                            .max(1),
                        );
                        engine.set_grid_cell_gap(self.widget.cu(8.0));
                    }
                    engine.set_bar_height(self.widget.bar_height() as i32);
                    engine.set_item_font_weight(app.item_font_weight());
                    engine.set_item_font_size_scale(app.item_font_size() / ITEM_FONT_SIZE);
                } else {
                    let mut real_page = pages
                        .iter()
                        .find(|page| pt_in_rect(&page.bounds, center))
                        .cloned();
                    if real_page.is_none() {
                        real_page = find_grid_page(&pages, &data.grid_cell.page_id).cloned();
                    }
                    if let Some(page) = &real_page {
                        engine.set_grid_cell_size(page.cell_width, page.cell_height);
                        engine.set_grid_cell_gap(page.gap_y);
                        engine.set_bar_height(self.widget.bar_height() as i32);
                        engine.set_item_font_weight(app.item_font_weight());
                        engine.set_item_font_size_scale(app.item_font_size() / ITEM_FONT_SIZE);
                        if data.grid_cell.page_id != page.id {
                            data.grid_cell.page_id = page.id.clone();
                            let correct_bounds = get_grid_rect(&pages, &data.grid_cell, data.grid_span);
                            let half_gap_x = self.widget.cu(2.0).max(page.gap_x / 2);
                            let half_gap_y = self.widget.cu(2.0).max(page.gap_y / 2);
                            let mut frame = correct_bounds;
                            frame.left -= half_gap_x;
                            frame.top -= half_gap_y;
                            frame.right += half_gap_x;
                            frame.bottom += half_gap_y;
                            let inset = self.widget.cu(4.0);
                            if frame.right - frame.left > inset * 4
                                && frame.bottom - frame.top > inset * 4
                            {
                                inflate(&mut frame, -inset, -inset);
                            }
                        }
                    }
                }
                if !preview {
                    engine.set_widget_selected(&data.id, data.selected);
                    engine
                        .set_selected_widget_package_id(&app.selected_lua_widget_package_id());
                }
                Self::safe_render_widget(
                    Some(&mut **engine),
                    &data.id,
                    &data.package_id,
                    context,
                    frame,
                    data.grid_span.columns,
                    data.grid_span.rows,
                );
            }
        }
        // SAFETY: paired with PushAxisAlignedClip above.
        unsafe { context.PopAxisAlignedClip() };

        if let Some(engine) = engine_ref.as_ref() {
            if widget_ok {
                let (show_title, bottom_bar_hover) =
                    Self::safe_read_flags(Some(&**engine), &data.package_id);
                data.show_title = show_title;
                data.bottom_bar_hover = bottom_bar_hover;
            }
        }

        if let Some(engine) = engine_ref.as_ref() {
            if widget_ok {
                let scroll_controls = engine.get_scroll_controls(&data.id);
                for control in &scroll_controls {
                    if control.content_height <= control.viewport_height {
                        continue;
                    }
                    let bar_width = self.widget.cu(6.0);
                    let scrollbar_rect = make_rect(
                        frame.right - bar_width - self.widget.cu(2.0),
                        frame.top + control.rect.top,
                        frame.right - self.widget.cu(2.0),
                        frame.top + control.rect.bottom,
                    );
                    let offset = engine.runtime_get_scroll_offset(&data.id, &control.id);
                    let show_scrollbar = hovered || !data.bottom_bar_hover;
                    draw_scrollbar_at(
                        context,
                        scrollbar_rect,
                        control.content_height,
                        control.viewport_height,
                        offset,
                        show_scrollbar,
                        light_theme,
                        self.widget.cell_scale(),
                    );
                }
            }
        }

        let show_handle = if data.bottom_bar_hover {
            hovered
        } else {
            true
        };
        if !show_handle {
            return;
        }

        let handle = app.standalone_widget_move_handle_rect(data);
        let gradient_rect = make_rect(
            frame.left,
            frame.top.max(frame.bottom - self.widget.cu(36.0)),
            frame.right,
            frame.bottom,
        );
        if !custom_style && gradient_rect.bottom > gradient_rect.top {
            let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
                return;
            };
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: color(fill_color.r, fill_color.g, fill_color.b, 0.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: color(fill_color.r, fill_color.g, fill_color.b, gradient_end_a),
                },
            ];
            // SAFETY: plain D2D gradient resource creation.
            if let Ok(stop_collection) = unsafe {
                target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            } {
                let properties = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 {
                        X: 0.0,
                        Y: gradient_rect.top as f32,
                    },
                    endPoint: Vector2 {
                        X: 0.0,
                        Y: gradient_rect.bottom as f32,
                    },
                };
                // SAFETY: plain D2D gradient brush creation.
                if let Ok(brush) = unsafe {
                    target.CreateLinearGradientBrush(&properties, None, &stop_collection)
                } {
                    let radius = self.widget.cu(12.0) as f32;
                    let clip = self.cached_clip_geometry(app.d2d_factory().as_ref(), frame, radius);
                    let mut pushed = false;
                    if let Some(geometry) = &clip {
                        let parameters = layer_parameters(&frame, geometry);
                        // SAFETY: the parameters reference `geometry`.
                        unsafe { context.PushLayer(&parameters, None::<&ID2D1Layer>) };
                        pushed = true;
                    }
                    // SAFETY: plain D2D fill call.
                    if let Ok(generic) = brush.cast::<ID2D1Brush>() {
                        unsafe {
                            target.FillRectangle(&rect_f(&gradient_rect), &generic)
                        };
                    }
                    if pushed {
                        // SAFETY: paired with the successful PushLayer above.
                        unsafe { context.PopLayer() };
                    }
                }
            }
        }

        if data.show_title && !data.title.is_empty() {
            let bar_height = self.widget.bar_height();
            let title_rect = make_rect(
                handle.left + self.widget.cu(4.0),
                handle.top + self.widget.cu(bar_height * 0.083),
                (handle.left + self.widget.cu(5.0))
                    .max(handle.right - self.widget.cu(bar_height * 1.17)),
                handle.bottom - self.widget.cu(bar_height * 0.083),
            );
            let weight_value =
                (app.item_font_weight() - if light_theme { 200 } else { 0 }).max(100);
            let title_format = self.widget.cu_text_format_weight(
                bar_height * 0.542,
                DWRITE_FONT_WEIGHT(weight_value),
                false,
            );
            let fallback_format = app.fallback_list_item_text_format();
            let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
                return;
            };
            app.draw_d2d_text(
                &target,
                &data.title,
                title_rect,
                title_format.as_ref().or(fallback_format.as_ref()),
                if light_theme {
                    color(0.11, 0.13, 0.17, 0.96)
                } else {
                    color(1.0, 1.0, 1.0, 0.96)
                },
                DWRITE_WORD_WRAPPING_NO_WRAP,
            );
        }

        let resize = app.standalone_widget_resize_handle_rect(data);
        let dot = self.widget.cu(self.widget.bar_height() * 0.333);
        let cx = resize.left + (resize.right - resize.left) / 2;
        let cy = resize.top + (resize.bottom - resize.top) / 2;
        let dot_rect = make_rect(cx - dot / 2, cy - dot / 2, cx + dot / 2, cy + dot / 2);
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        app.draw_d2d_rounded_rectangle(
            &target,
            dot_rect,
            self.widget.cu(4.0 * self.widget.bar_scale()) as f32,
            if selected {
                color(0.39, 0.66, 1.0, 0.62)
            } else if light_theme {
                color(0.06, 0.08, 0.12, 0.34)
            } else {
                color(1.0, 1.0, 1.0, 0.34)
            },
            if light_theme {
                color(0.06, 0.08, 0.12, 0.50)
            } else {
                color(1.0, 1.0, 1.0, 0.50)
            },
        );
    }
}

impl Item for LuaScript {
    fn kind(&self) -> crate::core::item::ItemKind {
        crate::core::item::ItemKind::Widget
    }

    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        self.widget.data()
    }

    fn title(&self) -> String {
        Item::title(&self.widget)
    }

    fn path(&self) -> String {
        String::new()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        Item::bounds(&self.widget)
    }

    fn set_bounds(&mut self, bounds: RECT) {
        Item::set_bounds(&mut self.widget, bounds);
    }

    fn is_selected(&self) -> bool {
        Item::is_selected(&self.widget)
    }

    fn set_selected(&mut self, selected: bool) {
        Item::set_selected(&mut self.widget, selected);
    }

    fn container(&self) -> Option<crate::core::container::ContainerPtr> {
        None
    }

    fn draw(&mut self, _context: &ID2D1RenderTarget, _rect: RECT, _state: i32) {
        // Legacy `LuaScript::Draw` receives the device context; the trait
        // surface only carries the render target, so the script draw is
        // entered through `draw_script` by the app render path.
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}
