//! Port of the legacy `src/widgets/widget_base.cpp` and the base widget
//! declarations from `src/core/widget.h`.
//!
//! The legacy hierarchy is expressed with composition:
//! - [`Widget`] is the pure item base (title, bounds, selection, text-format
//!   caches and preview options).
//! - [`WidgetContainer`] adds chrome geometry, hit testing, drag hints, the
//!   rounded clip cache and the shared scrollbar drawing.
//! - [`ScrollingItemWidget`] adds the list-mode search box state machine,
//!   list item drawing and the categorized tab helpers.
//!
//! Concrete widgets (Collection, FileCategories, FolderMapping, ...) embed
//! these structs and expose the same behaviour through the `Item` and
//! `Container` traits. The legacy `DesktopApp` dependency is modelled by
//! [`WidgetApp`], which extends [`ItemRenderHost`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::core::Interface;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1DeviceContext, ID2D1Factory1, ID2D1Geometry, ID2D1Layer, ID2D1RenderTarget,
    ID2D1RoundedRectangleGeometry, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_LAYER_OPTIONS1, D2D1_LAYER_PARAMETERS1,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_DELETE, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RIGHT,
    VK_SHIFT,
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
use crate::core::drop_model::{drop_action_from_mods, DropAction};
use crate::core::item::{Item, ItemPtr, ItemRenderHost};
use crate::core::slot::{HitRegion, Slot};
use crate::l10n;
use crate::personalization::PersonalizationSettings;
use crate::types::{DesktopWidget, DesktopWidgetType, GridPage};
use crate::utils::{
    create_fa_text_format, create_fluent_text_format, is_rect_empty_rect, make_rect,
    scale_widget_cu, scale_widget_font_cu,
};
use crate::widget_preview_scene::{WidgetPreviewScene, WidgetRenderOptions};
use crate::widget_spacing_rules::scaled_component_inset;
use crate::widgets::collection_group_rules::distribute_widths_to_fill;
use crate::widgets::widget_chrome_rules::bottom_bar_side_inset;
use crate::widgets::widget_drop_feedback::{WidgetDropVisual, ACCENT_DARK, ACCENT_LIGHT};

/// Fine-grained hit result for a widget's chrome areas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WidgetHit {
    /// Nothing hit.
    #[default]
    None,
    /// Member item area.
    Content,
    /// Bottom bar outside the resize corner.
    MoveHandle,
    /// Bottom-right resize corner.
    ResizeHandle,
    /// FolderMapping list/icon toggle.
    ListToggleBtn,
    /// FileCategories date-header toggle.
    DateHeaderToggleBtn,
    /// FolderMapping open-folder button.
    OpenFolderBtn,
    /// FileGroup source tab.
    SourceTab,
    /// FileCategories/FolderMapping category tab.
    CategoryTab,
    /// Search box.
    SearchBox,
    /// Collection compact body / "all" button.
    CollectionOpenBtn,
    /// Guide "add widget" button.
    GuideAddWidgetBtn,
    /// Guide details toggle.
    GuideDetailsBtn,
}

/// Application services used by the widget base classes.
///
/// Everything the legacy `Widget`/`WidgetContainer`/`ScrollingItemWidget`
/// code reached through `DesktopApp*` lives here. Concrete widgets hold a
/// raw pointer to an implementor so the app translation unit owns the
/// lifetime, exactly like the legacy non-owning `app_` field.
/// Compact icon-only row metrics `(cell_height, row_gap)` for a widget's own
/// item grid when that widget hides item names (「显示图标名称」 off).
///
/// Mirrors the original compact layout: square icon cells with a row gap
/// scaled by the widget's resolved 「隐藏名称时的行间距」. The widget frame
/// keeps its grid height; widgets with a fixed visible grid (collections)
/// derive how many rows fit from this pitch and fold the rest.
/// Returns `None` while the widget shows item names so the regular page cell
/// geometry applies.
pub(crate) fn widget_compact_grid_metrics(
    app: &dyn WidgetApp,
    data: &DesktopWidget,
) -> Option<(i32, i32)> {
    let personalization = app.widget_personalization(&data.id);
    if personalization.show_icon_titles {
        return None;
    }
    let page = app
        .desktop_grid_pages()
        .into_iter()
        .find(|page| page.id == data.grid_cell.page_id)?;
    let cell_height = page.cell_width.min(page.cell_height).max(1);
    let base_gap = page.gap_x.min(page.gap_y.max(0)).max(8);
    let gap = ((base_gap as f32) * personalization.compact_row_gap.clamp(0.0, 3.0)).round() as i32;
    let rows = data.grid_span.rows.max(1);
    let available = (page.work_area.bottom - page.work_area.top - page.margin_y * 2).max(rows);
    let max_pitch = available / rows;
    if cell_height + gap > max_pitch {
        // Keep at least one full square icon row inside the page pitch.
        return Some((cell_height, (max_pitch - cell_height).max(0)));
    }
    Some((cell_height, gap.max(0)))
}

pub trait WidgetApp: ItemRenderHost {
    /// DWrite factory used for text layouts.
    fn dwrite_factory(&self) -> Option<IDWriteFactory>;
    /// D2D factory used for the cached rounded clip geometry.
    fn d2d_factory(&self) -> Option<ID2D1Factory1>;
    /// Personalization of the settings window, when it exists.
    fn personalization(&self) -> Option<PersonalizationSettings>;
    /// Personalization resolved for one widget (global merged with its own style).
    fn widget_personalization(&self, widget_id: &str) -> PersonalizationSettings {
        let _ = widget_id;
        self.resolved_personalization()
    }
    /// Component spacing scale from personalization.
    fn component_spacing_scale(&self) -> f32;
    /// Font size used by categorized tabs.
    fn categorized_widget_tab_font_size(&self) -> f32;
    /// Whether the widget is hosted by a grouped widget.
    fn is_grouped_widget(&self, widget: &DesktopWidget) -> bool;
    /// Grid gap for a page id, `(gap_x, gap_y)`.
    fn widget_page_gap(&self, page_id: &str) -> Option<(i32, i32)>;
    /// Package id reported by the legacy selection provider.
    fn selected_lua_widget_package_id(&self) -> String {
        String::new()
    }
    /// Current desktop page list, used only by frame geometry.
    fn desktop_grid_pages(&self) -> Vec<GridPage>;
    /// Item font weight used by the bottom-bar title.
    fn item_font_weight(&self) -> i32;
    /// Item font size used by list item titles.
    fn item_font_size(&self) -> f32;
    /// Shared item text format.
    fn item_text_format(&self) -> Option<IDWriteTextFormat>;
    /// Cached item text layout keyed by the legacy layout key.
    fn cached_item_text_layout(&self, key: &str) -> Option<IDWriteTextLayout>;
    /// Stores an item text layout under the legacy layout key.
    fn store_item_text_layout(&self, key: String, layout: IDWriteTextLayout);
    /// Draws a cached item text layout with its per-key shadow.
    #[allow(clippy::too_many_arguments)]
    fn draw_styled_item_text_layout(
        &self,
        context: &ID2D1RenderTarget,
        layout: &IDWriteTextLayout,
        shadow_key: &str,
        origin: (f32, f32),
        size: (f32, f32),
        layout_scale: f32,
        opacity: f32,
        light_theme: bool,
    );
    /// Draws a text run with the requested word-wrapping mode.
    fn draw_d2d_text(
        &self,
        context: &ID2D1RenderTarget,
        text: &str,
        rect: RECT,
        format: Option<&IDWriteTextFormat>,
        color: D2D1_COLOR_F,
        wrapping: DWRITE_WORD_WRAPPING,
    );
    /// Saved page identities, used by the guide widget.
    fn saved_page_ids(&self) -> Vec<String>;
    /// Current grid page count, used by the guide widget.
    fn grid_page_count(&self) -> usize;
    /// Whether a guide button is currently pressed.
    fn mouse_down(&self) -> bool;
    /// Pending guide action reported by the app hit-test state.
    fn pending_guide_action(&self) -> WidgetHit;
    /// Standalone-widget frame rect (Lua scripts use their own frame rules).
    fn standalone_widget_frame_rect(&self, data: &DesktopWidget) -> RECT;
    /// Standalone-widget move-handle rect.
    fn standalone_widget_move_handle_rect(&self, data: &DesktopWidget) -> RECT;
    /// Standalone-widget resize-handle rect.
    fn standalone_widget_resize_handle_rect(&self, data: &DesktopWidget) -> RECT;
    /// Converts a Win32 rect to a D2D rect.
    fn to_d2d_rect(&self, rect: RECT) -> D2D_RECT_F;
    /// Lua widget engine, when it has been created.
    fn widget_engine(&self) -> Option<*mut dyn crate::widgets::lua_script::LuaWidgetEngine>;
    /// Item-render host view of this app, used by the `DesktopIcon` adapters.
    fn item_render_host_ptr(&self) -> *mut dyn ItemRenderHost;
    /// Desktop item index for a layout key.
    fn find_item_index_by_key(&self, key: &str) -> Option<usize>;
    /// Desktop item pointer at an index.
    fn desktop_item_ptr(&self, index: usize) -> Option<*mut crate::types::DesktopItem>;
    /// Number of desktop items in the shell model.
    fn desktop_item_count(&self) -> usize;
    /// Whether a desktop item is already hosted by another widget.
    fn is_item_in_any_widget(&self, index: usize) -> bool;
    /// Visible collection bounds for a desktop item index.
    fn visible_collection_item_bounds(&self, index: usize) -> RECT;
    /// Whether an internal drag session is active.
    fn drag_session_active(&self) -> bool;
    /// Runs the legacy drag source/preview/drop pipeline for a widget drop.
    fn execute_widget_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    );
    /// Fluent glyph text format used by widget buttons.
    fn fluent_icon_text_format(&self) -> Option<IDWriteTextFormat>;
    /// Category rules used by category-aware widgets.
    fn category_settings(&self) -> crate::category_settings::CategorySettings;
    /// Draws the shared widget panel background, border and backdrop.
    #[allow(clippy::too_many_arguments)]
    fn draw_widget_panel_background(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        selected: bool,
        stroke_width: f32,
        appearance_override: Option<&PersonalizationSettings>,
        register_backdrop: bool,
    );
    /// Draws the privacy-mode Font Awesome placeholder.
    fn draw_privacy_fa_icon(&self, context: &ID2D1RenderTarget, rect: RECT, is_directory: bool);
    /// Fallback format used when no Cu format could be created.
    fn fallback_list_item_text_format(&self) -> Option<IDWriteTextFormat>;
    /// Last known mouse position.
    fn last_mouse_point(&self) -> POINT;
    /// Whether the light content theme is active.
    fn is_light_content_theme(&self) -> bool;
    /// Drop-to-settle visual state for one widget chrome draw.
    fn widget_drop_visual(&self, _data: *mut DesktopWidget) -> WidgetDropVisual {
        WidgetDropVisual::default()
    }
    /// Cached solid brush for the exact colour.
    fn solid_brush(
        &self,
        context: &ID2D1RenderTarget,
        color: D2D1_COLOR_F,
    ) -> Option<ID2D1SolidColorBrush>;
    /// Whether an external drag is currently active.
    fn external_drag_active(&self) -> bool;
    /// Whether the active external drag contains a shortcut.
    fn external_drag_has_shortcut(&self) -> bool;
    /// Desktop widget pointer for a widget id.
    fn widget_ptr_by_id(&self, id: &str) -> Option<*mut DesktopWidget>;
    /// Desktop widget index for a widget id.
    fn widget_index_by_id(&self, id: &str) -> Option<usize>;
    /// Whether the captured drag source uses file-group source insertion.
    fn drag_session_source_uses_file_group_insertion(&self) -> bool;
    /// Whether the captured drag session started in this container.
    fn drag_session_origin_matches(&self, container: ContainerPtr) -> bool;
    /// Whether the captured drag action is a move.
    fn drag_session_action_is_move(&self) -> bool;
    /// Runs the file-group label drop pipeline, optionally appending all
    /// source labels to the end of `childWidgetIds`.
    #[allow(clippy::too_many_arguments)]
    fn execute_file_group_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
        force_append_labels: bool,
    );
    /// Runs the hosted file-group drop pipeline against the hosted child.
    #[allow(clippy::too_many_arguments)]
    fn execute_file_group_hosted_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        group: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
        search_active: bool,
    );
    /// Moves folder-mapping widgets into a file group at the given index.
    fn move_folder_mappings_to_file_group(
        &self,
        source_items: &[*mut dyn Item],
        group_index: usize,
        insert_index: usize,
    );
    /// Invalidates the whole window after tab scrolling changed.
    fn invalidate_window(&self);
    /// Whether the captured drag source contains collection-group labels.
    fn drag_session_source_has_collection_entries(&self) -> bool;
    /// Current point of the captured drag session.
    fn drag_session_current_point(&self) -> POINT;
    /// Runs the collection-group drop pipeline, optionally appending all
    /// collection entries to the end of `childWidgetIds`.
    #[allow(clippy::too_many_arguments)]
    fn execute_collection_group_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
        force_append: bool,
    );
    /// Draws a rounded rectangle with an explicit stroke width.
    #[allow(clippy::too_many_arguments)]
    fn draw_d2d_rounded_rectangle_stroke(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
        stroke_width: f32,
    );
}

/// Non-owning pointer to a [`WidgetApp`].
pub type WidgetAppPtr = *mut (dyn WidgetApp + 'static);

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

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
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

fn layer_parameters(
    bounds: &RECT,
    geometry: &ID2D1RoundedRectangleGeometry,
) -> D2D1_LAYER_PARAMETERS1 {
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

/// Copies `text` into the clipboard as `CF_UNICODETEXT`.
fn copy_text_to_clipboard(text: &str) -> bool {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes = utf16.len() * std::mem::size_of::<u16>();
    // SAFETY: plain Win32 clipboard calls; every allocation is released on failure.
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut copied = false;
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let destination = GlobalLock(memory);
            if destination.is_null() {
                let _ = GlobalFree(Some(memory));
            } else {
                std::ptr::copy_nonoverlapping(
                    utf16.as_ptr().cast::<u8>(),
                    destination.cast::<u8>(),
                    bytes,
                );
                let _ = GlobalUnlock(memory);
                if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0))).is_ok() {
                    copied = true;
                } else {
                    let _ = GlobalFree(Some(memory));
                }
            }
        }
        let _ = CloseClipboard();
        copied
    }
}

/// Reads `CF_UNICODETEXT` as a single line, folding newlines and tabs to spaces.
fn read_text_from_clipboard() -> String {
    let mut pasted = String::new();
    // SAFETY: plain Win32 clipboard calls; the handle is locked while reading.
    unsafe {
        if OpenClipboard(None).is_err() {
            return pasted;
        }
        if let Ok(data) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let memory = HGLOBAL(data.0);
            let source = GlobalLock(memory).cast::<u16>();
            if !source.is_null() {
                let mut length = 0usize;
                while *source.add(length) != 0 {
                    length += 1;
                }
                let slice = std::slice::from_raw_parts(source, length);
                for character in char::decode_utf16(slice.iter().copied()).flatten() {
                    match character {
                        '\r' => {}
                        '\n' | '\t' => pasted.push(' '),
                        other => pasted.push(other),
                    }
                }
                let _ = GlobalUnlock(memory);
            }
        }
        let _ = CloseClipboard();
    }
    pasted
}

// ── Widget base (Item only) ────────────────────────────────────────────────

/// Pure item widget base; it has no container capability.
pub struct Widget {
    data: Option<*mut DesktopWidget>,
    app: Option<WidgetAppPtr>,
    render_options: Option<*const WidgetRenderOptions>,
    cu_text_format_cache: RefCell<HashMap<i32, IDWriteTextFormat>>,
    cu_fa_text_format_cache: RefCell<HashMap<i32, IDWriteTextFormat>>,
    cu_fluent_text_format_cache: RefCell<HashMap<i32, IDWriteTextFormat>>,
}

impl Widget {
    /// Creates a widget base over the legacy data and app pointers.
    #[must_use]
    pub fn new(data: Option<*mut DesktopWidget>, app: Option<WidgetAppPtr>) -> Self {
        Self {
            data,
            app,
            render_options: None,
            cu_text_format_cache: RefCell::new(HashMap::new()),
            cu_fa_text_format_cache: RefCell::new(HashMap::new()),
            cu_fluent_text_format_cache: RefCell::new(HashMap::new()),
        }
    }

    /// Legacy `GetWidgetData`.
    #[must_use]
    pub fn data(&self) -> Option<*mut DesktopWidget> {
        self.data
    }

    /// Shared access to the widget data while drawing.
    #[must_use]
    pub fn data_ref(&self) -> Option<&DesktopWidget> {
        // SAFETY: the desktop model owns the data for the widget's lifetime.
        self.data.map(|data| unsafe { &*data })
    }

    /// Mutable access to the widget data.
    #[must_use]
    pub fn data_mut(&mut self) -> Option<&mut DesktopWidget> {
        // SAFETY: the desktop model owns the data for the widget's lifetime.
        self.data.map(|data| unsafe { &mut *data })
    }

    /// Legacy `GetApp`.
    #[must_use]
    pub fn app(&self) -> Option<WidgetAppPtr> {
        self.app
    }

    /// Resolved app reference for drawing.
    #[must_use]
    pub fn app_ref(&self) -> Option<&dyn WidgetApp> {
        // SAFETY: the app owns every widget it creates.
        self.app.map(|app| unsafe { &*app })
    }

    /// Legacy `SetRenderOptions`.
    pub fn set_render_options(&mut self, options: Option<*const WidgetRenderOptions>) {
        self.render_options = options;
    }

    /// Legacy `GetRenderOptions`.
    #[must_use]
    pub fn render_options(&self) -> Option<*const WidgetRenderOptions> {
        self.render_options
    }

    /// Legacy `GetCellScale`.
    #[must_use]
    pub fn cell_scale(&self) -> f32 {
        self.data_ref().map_or(1.0, |data| data.cell_scale)
    }

    /// Legacy `GetComponentSpacingScale`.
    #[must_use]
    pub fn component_spacing_scale(&self) -> f32 {
        self.app_ref()
            .map_or(1.0, WidgetApp::component_spacing_scale)
    }

    /// Legacy `Cu`.
    #[must_use]
    pub fn cu(&self, value: f32) -> i32 {
        scale_widget_cu(value, self.cell_scale())
    }

    /// Legacy `FontCu`.
    #[must_use]
    pub fn font_cu(&self, value: f32) -> f32 {
        scale_widget_font_cu(value, self.cell_scale())
    }

    /// Legacy `GetBarHeight`.
    #[must_use]
    pub fn bar_height(&self) -> f32 {
        self.app_ref()
            .and_then(WidgetApp::personalization)
            .map_or(24.0, |settings| settings.bar_height)
    }

    /// Legacy `GetBarScale`.
    #[must_use]
    pub fn bar_scale(&self) -> f32 {
        self.bar_height() / 24.0
    }

    fn create_cu_format(
        factory: &IDWriteFactory,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        centered: bool,
    ) -> Option<IDWriteTextFormat> {
        let wide_locale = [0u16];
        // SAFETY: plain DWrite resource creation.
        let format = unsafe {
            factory.CreateTextFormat(
                windows::core::w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                windows::core::PCWSTR(wide_locale.as_ptr()),
            )
        }
        .ok()?;
        // SAFETY: plain DWrite property setters.
        unsafe {
            let _ = format.SetTextAlignment(if centered {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        Some(format)
    }

    /// Legacy `GetCuTextFormat(float, bool, bool)`.
    #[must_use]
    pub fn cu_text_format(
        &self,
        value: f32,
        bold: bool,
        centered: bool,
    ) -> Option<IDWriteTextFormat> {
        let factory = self.app_ref()?.dwrite_factory()?;
        let size = self.font_cu(value);
        let key = (size * 100.0).round() as i32
            | if bold { 1 << 20 } else { 0 }
            | if centered { 1 << 21 } else { 0 };
        if let Some(format) = self.cu_text_format_cache.borrow().get(&key) {
            return Some(format.clone());
        }
        let format = Self::create_cu_format(
            &factory,
            size,
            if bold {
                DWRITE_FONT_WEIGHT_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            },
            centered,
        )?;
        self.cu_text_format_cache
            .borrow_mut()
            .insert(key, format.clone());
        Some(format)
    }

    /// Legacy `GetCuTextFormatWeight(float, DWRITE_FONT_WEIGHT, bool)`.
    #[must_use]
    pub fn cu_text_format_weight(
        &self,
        value: f32,
        weight: DWRITE_FONT_WEIGHT,
        centered: bool,
    ) -> Option<IDWriteTextFormat> {
        let factory = self.app_ref()?.dwrite_factory()?;
        let size = self.font_cu(value);
        let key =
            (size * 100.0).round() as i32 | ((weight.0) << 14) | if centered { 1 << 25 } else { 0 };
        if let Some(format) = self.cu_text_format_cache.borrow().get(&key) {
            return Some(format.clone());
        }
        let format = Self::create_cu_format(&factory, size, weight, centered)?;
        self.cu_text_format_cache
            .borrow_mut()
            .insert(key, format.clone());
        Some(format)
    }

    /// Legacy `GetCuFaTextFormat`.
    #[must_use]
    pub fn cu_fa_text_format(&self, value: f32) -> Option<IDWriteTextFormat> {
        let factory = self.app_ref()?.dwrite_factory()?;
        let size = self.font_cu(value);
        let key = (size * 100.0).round() as i32;
        if let Some(format) = self.cu_fa_text_format_cache.borrow().get(&key) {
            return Some(format.clone());
        }
        let format = create_fa_text_format(Some(&factory), size)?;
        // SAFETY: plain DWrite property setters.
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        self.cu_fa_text_format_cache
            .borrow_mut()
            .insert(key, format.clone());
        Some(format)
    }

    /// Legacy `GetCuFluentTextFormat`.
    #[must_use]
    pub fn cu_fluent_text_format(&self, value: f32) -> Option<IDWriteTextFormat> {
        let factory = self.app_ref()?.dwrite_factory()?;
        let size = self.font_cu(value);
        let key = (size * 100.0).round() as i32;
        if let Some(format) = self.cu_fluent_text_format_cache.borrow().get(&key) {
            return Some(format.clone());
        }
        let format = create_fluent_text_format(Some(&factory), size)?;
        // SAFETY: plain DWrite property setters.
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        self.cu_fluent_text_format_cache
            .borrow_mut()
            .insert(key, format.clone());
        Some(format)
    }

    /// Legacy `GetPreviewScene`.
    #[must_use]
    pub fn preview_scene(&self) -> Option<*mut WidgetPreviewScene> {
        // SAFETY: render options are borrowed for the duration of the draw call.
        self.render_options
            .and_then(|options| unsafe { (*options).preview_scene })
    }

    /// Legacy `IsPreviewRendering`.
    #[must_use]
    pub fn is_preview_rendering(&self) -> bool {
        if self.preview_scene().is_some() {
            return true;
        }
        // SAFETY: render options are borrowed for the duration of the draw call.
        self.render_options
            .is_some_and(|options| unsafe { !(*options).register_backdrop })
    }

    /// Legacy `IsPreviewInteractive`.
    #[must_use]
    pub fn is_preview_interactive(&self) -> bool {
        // SAFETY: render options are borrowed for the duration of the draw call.
        self.render_options
            .is_none_or(|options| unsafe { (*options).interactive })
    }

    /// Legacy `ShouldRegisterBackdrop`.
    #[must_use]
    pub fn should_register_backdrop(&self) -> bool {
        // SAFETY: render options are borrowed for the duration of the draw call.
        self.render_options
            .is_none_or(|options| unsafe { (*options).register_backdrop })
    }

    /// Legacy `GetRenderPointer`.
    #[must_use]
    pub fn render_pointer(&self) -> POINT {
        // SAFETY: render options are borrowed for the duration of the draw call.
        self.render_options
            .map_or(POINT::default(), |options| unsafe { (*options).pointer })
    }

    /// Legacy `Widget::DrawPreview`; concrete widgets override `draw`.
    pub fn draw_preview(
        &mut self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        options: &WidgetRenderOptions,
    ) {
        let previous = self.render_options;
        self.render_options = Some(options as *const WidgetRenderOptions);
        if let Ok(target) = context.cast::<ID2D1RenderTarget>() {
            Item::draw(self, &target, frame, 0);
        }
        self.render_options = previous;
    }
}

impl Item for Widget {
    fn kind(&self) -> crate::core::item::ItemKind {
        crate::core::item::ItemKind::Widget
    }

    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        self.data
    }

    fn title(&self) -> String {
        self.data_ref()
            .map_or_else(String::new, |data| data.title.clone())
    }

    fn path(&self) -> String {
        String::new()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        self.data_ref().map_or(RECT::default(), |data| data.bounds)
    }

    fn set_bounds(&mut self, bounds: RECT) {
        if let Some(data) = self.data_mut() {
            data.bounds = bounds;
        }
    }

    fn is_selected(&self) -> bool {
        self.data_ref().is_some_and(|data| data.selected)
    }

    fn set_selected(&mut self, selected: bool) {
        if let Some(data) = self.data_mut() {
            data.selected = selected;
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        None
    }

    fn draw(&mut self, _context: &ID2D1RenderTarget, _rect: RECT, _state: i32) {}

    fn create_data_object(&mut self) -> Option<windows::Win32::System::Com::IDataObject> {
        None
    }
}

// ── WidgetContainer geometry ───────────────────────────────────────────────

/// Chrome geometry, clip cache and shared drag behaviour for widget containers.
pub struct WidgetContainer {
    /// Base item state.
    pub widget: Widget,
    /// Lazily built slot list.
    pub cache: SlotCache,
    clip_geometry: RefCell<Option<ID2D1RoundedRectangleGeometry>>,
    clip_frame: Cell<RECT>,
    clip_radius: Cell<f32>,
    hosted_frame: Cell<Option<RECT>>,
}

impl WidgetContainer {
    /// Creates a container over the legacy data and app pointers.
    #[must_use]
    pub fn new(data: Option<*mut DesktopWidget>, app: Option<WidgetAppPtr>) -> Self {
        Self {
            widget: Widget::new(data, app),
            cache: SlotCache::new(),
            clip_geometry: RefCell::new(None),
            clip_frame: Cell::new(make_rect(-1, -1, -1, -1)),
            clip_radius: Cell::new(0.0),
            hosted_frame: Cell::new(None),
        }
    }

    /// Legacy `SetHostedFrame`; also invalidates the slot cache.
    pub fn set_hosted_frame(&mut self, frame: Option<RECT>) {
        self.hosted_frame.set(frame);
        self.invalidate_slots();
    }

    /// Legacy `IsHosted`.
    #[must_use]
    pub fn is_hosted(&self) -> bool {
        self.hosted_frame.get().is_some()
    }

    /// Legacy `SetHostedFrame` counterpart used by preview drawing.
    pub fn set_hosted_frame_hidden(&mut self) {
        self.set_hosted_frame(None);
    }

    /// Marks the slot cache stale and bumps the generation.
    pub fn invalidate_slots(&mut self) {
        self.cache.invalidate();
    }

    /// Built slot list, without building it.
    #[must_use]
    pub fn cached_slots(&self) -> &[Slot] {
        self.cache.slots()
    }

    /// Legacy `GetFrameRect`.
    #[must_use]
    pub fn frame_rect(&self) -> RECT {
        let Some(data) = self.widget.data_ref() else {
            return RECT::default();
        };
        if let Some(frame) = self.hosted_frame.get() {
            return frame;
        }
        if self
            .widget
            .app_ref()
            .is_some_and(|app| app.is_grouped_widget(data))
        {
            return RECT::default();
        }
        let mut rect = data.bounds;
        if let Some(app) = self.widget.app_ref() {
            let pages = app.desktop_grid_pages();
            for page in &pages {
                if page.id == data.grid_cell.page_id {
                    let half_gap_x = self.widget.cu(2.0).max(page.gap_x / 2);
                    let half_gap_y = self.widget.cu(2.0).max(page.gap_y / 2);
                    rect.left -= half_gap_x;
                    rect.top -= half_gap_y;
                    rect.right += half_gap_x;
                    rect.bottom += half_gap_y;
                    break;
                }
            }
        }
        let component_scale = self.widget.component_spacing_scale();
        let inset = scaled_component_inset(self.widget.cell_scale(), component_scale);
        if rect.right - rect.left > inset * 4 && rect.bottom - rect.top > inset * 4 {
            inflate(&mut rect, -inset, -inset);
        }
        rect
    }

    /// Legacy `GetBodyRect`.
    #[must_use]
    pub fn body_rect(&self) -> RECT {
        let mut frame = self.frame_rect();
        let bar_reserve = self.widget.cu(self.widget.bar_height() - 2.0);
        frame.bottom = (frame.top + bar_reserve).max(frame.bottom - bar_reserve);
        frame
    }

    /// Legacy `GetMoveHandleRect`.
    #[must_use]
    pub fn move_handle_rect(&self) -> RECT {
        let frame = self.frame_rect();
        let handle_height = self.widget.cu(self.widget.bar_height());
        let corner_radius = self
            .widget
            .app_ref()
            .and_then(WidgetApp::personalization)
            .map_or(12.0, |settings| settings.corner_radius);
        let side_inset = bottom_bar_side_inset(
            self.widget.cu(corner_radius),
            handle_height,
            self.widget.cu(4.0),
            self.widget.cu(2.0),
        );
        let max_side_inset = ((frame.right - frame.left - 1) / 2).max(0);
        let clamped_side_inset = side_inset.min(max_side_inset);
        make_rect(
            frame.left + clamped_side_inset,
            frame
                .top
                .max(frame.bottom - handle_height - self.widget.cu(2.0)),
            frame.right - clamped_side_inset,
            frame.bottom - self.widget.cu(2.0),
        )
    }

    /// Legacy `GetResizeHandleRect`.
    #[must_use]
    pub fn resize_handle_rect(&self) -> RECT {
        let handle = self.move_handle_rect();
        let handle_width = self.widget.cu(self.widget.bar_height());
        make_rect(
            handle.left.max(handle.right - handle_width),
            handle.top,
            handle.right,
            handle.bottom,
        )
    }

    /// Legacy `GetTitleRect`.
    #[must_use]
    pub fn title_rect(&self) -> RECT {
        let handle = self.move_handle_rect();
        let left = handle.left + self.widget.cu(4.0);
        let bar_height = self.widget.bar_height();
        let folder_mapping = self
            .widget
            .data_ref()
            .is_some_and(|data| data.widget_type == DesktopWidgetType::FolderMapping);
        let reserved = self.widget.cu(if folder_mapping {
            bar_height * 3.4
        } else {
            bar_height * 1.08
        });
        let right = (left + 1).max(handle.right - reserved);
        make_rect(
            left,
            handle.top + self.widget.cu(bar_height * 0.083),
            right,
            handle.bottom - self.widget.cu(bar_height * 0.083),
        )
    }

    /// Legacy `HitResizeHandle`.
    #[must_use]
    pub fn hit_resize_handle(&self, pt: POINT) -> bool {
        pt_in_rect(&self.resize_handle_rect(), pt)
    }

    /// Legacy `HitTestWidget`; subclasses refine the content area.
    #[must_use]
    pub fn hit_test_widget(&self, pt: POINT) -> WidgetHit {
        let frame = self.frame_rect();
        if !pt_in_rect(&frame, pt) {
            return WidgetHit::None;
        }
        if self.hit_resize_handle(pt) {
            return WidgetHit::ResizeHandle;
        }
        if pt_in_rect(&self.move_handle_rect(), pt) {
            return WidgetHit::MoveHandle;
        }
        WidgetHit::Content
    }

    /// Legacy `WidgetContainer::HitTestDrag`.
    ///
    /// Returns the hit slot index (if any) and the hit region.
    #[must_use]
    pub fn hit_test_drag(
        &self,
        slots: &[Slot],
        single_column: bool,
        pt: POINT,
    ) -> (Option<usize>, HitRegion) {
        let frame = self.frame_rect();
        if !pt_in_rect(&frame, pt) {
            return (None, HitRegion::None);
        }
        for (index, slot) in slots.iter().enumerate() {
            let mut region = slot.hit_test(pt);
            if region != HitRegion::None {
                if region == HitRegion::Handoff {
                    if let Some(item) = slot.item() {
                        // SAFETY: item pointers are owned by the desktop model.
                        let selected = unsafe { (*item).is_selected() };
                        if selected {
                            let bounds = slot.bounds();
                            region = if pt.y < bounds.top + (bounds.bottom - bounds.top) / 2 {
                                HitRegion::SortBefore
                            } else {
                                HitRegion::SortAfter
                            };
                        }
                    }
                }
                return (Some(index), region);
            }
        }
        if single_column && slots.len() >= 2 {
            let pad = self.widget.cu(2.0);
            for index in 0..slots.len() - 1 {
                let upper = slots[index].bounds();
                let lower = slots[index + 1].bounds();
                if pt.y > upper.bottom && pt.y < lower.top {
                    let middle = upper.bottom + pad;
                    if pt.y < middle {
                        return (Some(index), HitRegion::SortAfter);
                    }
                    return (Some(index + 1), HitRegion::SortBefore);
                }
            }
        }
        (None, HitRegion::SortAfter)
    }

    /// Legacy `WidgetContainer::GetDragHint`.
    #[must_use]
    pub fn drag_hint(
        &self,
        this: ContainerPtr,
        slot: Option<*mut Slot>,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        if matches!(region, HitRegion::None | HitRegion::Blocked) {
            return String::new();
        }
        let action = drop_action_from_mods(
            mods,
            if source_items.is_empty() {
                DropAction::Copy
            } else {
                DropAction::Move
            },
        );
        if let Some(data) = self.widget.data_ref() {
            if data.widget_type == DesktopWidgetType::FileCategories {
                let mut source_has_shortcut = source_items.is_empty()
                    && self.widget.app_ref().is_some_and(|app| {
                        app.external_drag_active() && app.external_drag_has_shortcut()
                    });
                for item in source_items {
                    let item_ptr = *item;
                    if item_ptr.is_null() {
                        continue;
                    }
                    // SAFETY: source item pointers are valid for this hint call.
                    let path = unsafe { (*item_ptr).path() };
                    if path.to_ascii_lowercase().ends_with(".lnk") {
                        source_has_shortcut = true;
                        break;
                    }
                }
                if source_has_shortcut {
                    return l10n::tr("widget.desktop.no_shortcut");
                }
                if action == DropAction::Link {
                    return l10n::tr("widget.desktop.no_create_shortcut");
                }
                if data.date_headers
                    && origin.is_some_and(|other| std::ptr::addr_eq(other, this))
                    && matches!(region, HitRegion::SortBefore | HitRegion::SortAfter)
                {
                    return l10n::tr("widget.desktop.sort_after_date");
                }
            }
        }

        let action_text = match action {
            DropAction::Copy => l10n::tr("widget.base.copy_label"),
            DropAction::Link => l10n::tr("widget.base.create_shortcut"),
            DropAction::Move => l10n::tr("widget.base.move"),
        };

        if matches!(region, HitRegion::SortBefore | HitRegion::SortAfter) {
            if origin.is_some_and(|other| std::ptr::addr_eq(other, this))
                && action == DropAction::Move
            {
                return l10n::tr("widget.base.release_reorder");
            }
            return l10n::tr_format("widget.base.release_insert", &[&action_text]);
        }
        if region == HitRegion::Empty {
            return l10n::tr_format("widget.base.release_move_here", &[&action_text]);
        }
        if let Some(slot) = slot {
            // SAFETY: the target slot outlives the hint call.
            return unsafe { (*slot).drop_hint(region, source_items) };
        }
        l10n::tr_format("widget.base.release_move_here", &[&action_text])
    }

    /// Legacy `WidgetContainer::DrawDropPreview`.
    pub fn draw_drop_preview(
        &self,
        context: &ID2D1DeviceContext,
        slot: Option<*mut Slot>,
        region: HitRegion,
        single_column: bool,
    ) {
        let Some(slot) = slot else {
            if matches!(
                region,
                HitRegion::None | HitRegion::Blocked | HitRegion::Handoff
            ) {
                return;
            }
            // Empty containers have no slot to draw an insertion line on.
            // Show a restrained receive placeholder inside the body instead.
            if region != HitRegion::Empty && !self.cached_slots().is_empty() {
                return;
            }
            let (Some(app), Ok(target)) =
                (self.widget.app_ref(), context.cast::<ID2D1RenderTarget>())
            else {
                return;
            };
            let mut placeholder = self.body_rect();
            let inset = self.widget.cu(7.0).max(2);
            inflate(&mut placeholder, -inset, -inset);
            if placeholder.right <= placeholder.left || placeholder.bottom <= placeholder.top {
                return;
            }
            let accent = if app.is_light_content_theme() {
                ACCENT_LIGHT
            } else {
                ACCENT_DARK
            };
            let radius = self.widget.cu(8.0).max(4) as f32;
            app.draw_d2d_rounded_rectangle_stroke(
                &target,
                placeholder,
                radius,
                color(accent[0], accent[1], accent[2], 0.055),
                color(accent[0], accent[1], accent[2], 0.42),
                1.5,
            );
            return;
        };
        let item_pad = if single_column {
            self.widget.cu(2.0) as f32
        } else {
            0.0
        };
        // SAFETY: the target slot outlives the preview call.
        unsafe { (*slot).draw_drop_indicator(context, region, item_pad) };
    }

    /// Legacy `WidgetContainer::GetDropInsertIndex`.
    #[must_use]
    pub fn drop_insert_index(
        slot_index: Option<usize>,
        region: HitRegion,
        slot_count: usize,
    ) -> usize {
        let mut insert_at = slot_index.unwrap_or(slot_count);
        if slot_index.is_some() && region == HitRegion::SortAfter {
            insert_at += 1;
        }
        insert_at.min(slot_count)
    }

    /// Legacy `GetCachedClipGeometry`.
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
        let geometry =
            unsafe { factory.CreateRoundedRectangleGeometry(&rounded_rect(&frame, radius)) }
                .ok()?;
        self.clip_frame.set(frame);
        self.clip_radius.set(radius);
        *self.clip_geometry.borrow_mut() = Some(geometry.clone());
        Some(geometry)
    }

    /// Legacy `WidgetContainer::DrawScrollbar`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_scrollbar(
        &self,
        context: &ID2D1DeviceContext,
        body: RECT,
        scroll_offset: i32,
        total_content_height: i32,
        visible_content_height: i32,
        hovered: bool,
        light_theme: bool,
    ) {
        draw_scrollbar_at(
            context,
            body,
            total_content_height,
            visible_content_height,
            scroll_offset,
            hovered,
            light_theme,
            self.widget.cell_scale(),
        );
    }

    /// Legacy `WidgetContainer::DrawChrome`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_chrome(
        &self,
        context: &ID2D1DeviceContext,
        mouse_pt: POINT,
        scroll: WidgetScrollMetrics,
        draw_content: &dyn Fn(&ID2D1DeviceContext, RECT),
        draw_buttons: &dyn Fn(&ID2D1DeviceContext, RECT, bool),
    ) {
        let Some(data) = self.widget.data_ref() else {
            return;
        };
        let Some(app) = self.widget.app_ref() else {
            return;
        };
        let frame = self.frame_rect();
        let body = self.body_rect();
        if frame.right <= frame.left || body.bottom <= body.top {
            return;
        }

        let selected = data.selected;
        let hovered = self.widget.is_preview_interactive() && pt_in_rect(&frame, mouse_pt);
        let personalization = app.resolved_personalization();
        let title_opacity = personalization.icon_opacity.clamp(0.0, 1.0)
            * personalization.title_opacity.clamp(0.0, 1.0);
        let fixed_guide_appearance = data.widget_type == DesktopWidgetType::Guide;
        let light_theme = if fixed_guide_appearance {
            true
        } else {
            app.is_light_content_theme()
        };

        let mut guide_appearance: Option<PersonalizationSettings> = None;
        let (fill_color, border_color, gradient_end_a, corner_radius_cu) = if fixed_guide_appearance
        {
            let guide = PersonalizationSettings::acrylic_light_preset();
            let colors = (
                color(
                    guide.widget_bg_r,
                    guide.widget_bg_g,
                    guide.widget_bg_b,
                    guide.widget_alpha,
                ),
                color(
                    guide.widget_border_r,
                    guide.widget_border_g,
                    guide.widget_border_b,
                    guide.widget_border_alpha,
                ),
                guide.gradient_end_a,
                guide.corner_radius,
            );
            guide_appearance = Some(guide);
            colors
        } else {
            (
                color(
                    personalization.widget_bg_r,
                    personalization.widget_bg_g,
                    personalization.widget_bg_b,
                    personalization.widget_alpha,
                ),
                color(
                    personalization.widget_border_r,
                    personalization.widget_border_g,
                    personalization.widget_border_b,
                    personalization.widget_border_alpha,
                ),
                personalization.gradient_end_a,
                personalization.corner_radius,
            )
        };

        let radius = self.widget.cu(corner_radius_cu) as f32;
        let stroke_width = if selected { 1.6 } else { 1.0 };
        let appearance_override = guide_appearance.as_ref();

        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };

        // 1. Background + border.
        app.draw_widget_panel_background(
            context,
            frame,
            radius,
            fill_color,
            border_color,
            selected,
            stroke_width,
            appearance_override,
            self.widget.should_register_backdrop(),
        );

        // 1b. Drag-target tint and compact receive-area reveal sit above the
        // panel background and below the content so icons keep full contrast.
        let drop_visual = self
            .widget
            .data()
            .map_or(WidgetDropVisual::default(), |data_ptr| {
                app.widget_drop_visual(data_ptr)
            });
        let drop_accent = if light_theme {
            ACCENT_LIGHT
        } else {
            ACCENT_DARK
        };
        if drop_visual.is_visible() {
            let tint_alpha = drop_visual.tint_alpha(light_theme);
            if tint_alpha > 0.001 {
                app.draw_d2d_rounded_rectangle_stroke(
                    &target,
                    frame,
                    radius,
                    color(drop_accent[0], drop_accent[1], drop_accent[2], tint_alpha),
                    color(0.0, 0.0, 0.0, 0.0),
                    0.0,
                );
            }
            let compact = data.grid_span.columns <= 1 && data.grid_span.rows <= 1;
            if compact && drop_visual.target > 0.001 {
                // Compact widgets cannot expand their layout without jitter;
                // reveal an inner receive mat that eases outward instead.
                let inset = self.widget.cu(1.0).max(0) as f32
                    + (1.0 - drop_visual.target) * self.widget.cu(4.0).max(0) as f32;
                let inset = inset.round() as i32;
                let mut inner = frame;
                inflate(&mut inner, -inset, -inset);
                if inner.right > inner.left && inner.bottom > inner.top {
                    app.draw_d2d_rounded_rectangle_stroke(
                        &target,
                        inner,
                        (radius - inset as f32).max(2.0),
                        color(
                            drop_accent[0],
                            drop_accent[1],
                            drop_accent[2],
                            0.035 * drop_visual.target,
                        ),
                        color(
                            drop_accent[0],
                            drop_accent[1],
                            drop_accent[2],
                            0.16 * drop_visual.target,
                        ),
                        1.0,
                    );
                }
            }
        }

        // 2. Content, clipped to the rounded frame through the cached geometry.
        let clip_geometry = self.cached_clip_geometry(app.d2d_factory().as_ref(), frame, radius);
        if let Some(geometry) = &clip_geometry {
            let parameters = layer_parameters(&frame, geometry);
            // SAFETY: the layer parameters reference `geometry`, alive for the call.
            unsafe { context.PushLayer(&parameters, None::<&ID2D1Layer>) };
        }
        draw_content(context, body);
        if clip_geometry.is_some() {
            // SAFETY: every successful PushLayer above is paired here.
            unsafe { context.PopLayer() };
        }

        let tiny_collection = data.widget_type == DesktopWidgetType::Collection
            && data.grid_span.columns <= 1
            && data.grid_span.rows <= 1;
        let persistent_bottom_bar = tiny_collection
            || data.widget_type == DesktopWidgetType::FileCategories
            || data.widget_type == DesktopWidgetType::FolderMapping
            || data.widget_type == DesktopWidgetType::CollectionGroup
            || data.widget_type == DesktopWidgetType::FileGroup
            || (data.widget_type == DesktopWidgetType::Collection && data.scroll_container_mode);

        // 3. Gradient bottom bar.
        let show_gradient = persistent_bottom_bar || !data.bottom_bar_hover || hovered;
        if show_gradient {
            let grad_rect = make_rect(
                frame.left,
                body.top
                    .max(frame.bottom - self.widget.cu(self.widget.bar_height() * 1.5)),
                frame.right,
                frame.bottom,
            );
            if grad_rect.bottom > grad_rect.top && !is_rect_empty_rect(&grad_rect) {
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
                    target.CreateGradientStopCollection(
                        &stops,
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    )
                } {
                    let properties = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2 {
                            X: 0.0,
                            Y: grad_rect.top as f32,
                        },
                        endPoint: Vector2 {
                            X: 0.0,
                            Y: grad_rect.bottom as f32,
                        },
                    };
                    // SAFETY: plain D2D gradient brush creation.
                    if let Ok(brush) = unsafe {
                        target.CreateLinearGradientBrush(&properties, None, &stop_collection)
                    } {
                        let clip =
                            self.cached_clip_geometry(app.d2d_factory().as_ref(), frame, radius);
                        let mut pushed = false;
                        if let Some(geometry) = &clip {
                            let parameters = layer_parameters(&frame, geometry);
                            // SAFETY: the layer parameters reference `geometry`.
                            unsafe { context.PushLayer(&parameters, None::<&ID2D1Layer>) };
                            pushed = true;
                        }
                        // SAFETY: plain D2D fill call.
                        if let Ok(generic) = brush.cast::<ID2D1Brush>() {
                            unsafe { target.FillRectangle(&rect_f(&grad_rect), &generic) };
                        }
                        if pushed {
                            // SAFETY: paired with the successful PushLayer above.
                            unsafe { context.PopLayer() };
                        }
                    }
                }
            }
        }

        // 4. Bottom-bar items.
        let show_handle =
            persistent_bottom_bar || if data.bottom_bar_hover { hovered } else { true };
        if show_handle {
            if !data.title.is_empty() && data.show_title {
                let title_rect = self.title_rect();
                let title_width = title_rect.right - title_rect.left;
                let title_height = title_rect.bottom - title_rect.top;
                if title_width > 0 && title_height > 0 {
                    if let Some(factory) = app.dwrite_factory() {
                        let weight_value =
                            (app.item_font_weight() - if light_theme { 200 } else { 0 }).max(100);
                        let format = self.widget.cu_text_format_weight(
                            self.widget.bar_height() * 0.542,
                            DWRITE_FONT_WEIGHT(weight_value),
                            false,
                        );
                        if let Some(format) = format {
                            let title_wide = wide(&data.title);
                            // SAFETY: plain DWrite layout creation.
                            let layout = unsafe {
                                factory.CreateTextLayout(
                                    &title_wide,
                                    &format,
                                    title_width as f32,
                                    title_height as f32,
                                )
                            };
                            if let Ok(layout) = layout {
                                if !light_theme && title_opacity > 0.001 {
                                    if let Some(brush) = app.solid_brush(
                                        &target,
                                        color(0.0, 0.0, 0.0, 0.72 * title_opacity),
                                    ) {
                                        // SAFETY: plain D2D text drawing.
                                        unsafe {
                                            target.DrawTextLayout(
                                                Vector2 {
                                                    X: title_rect.left as f32
                                                        + self.widget.cu(1.0) as f32,
                                                    Y: title_rect.top as f32
                                                        + self.widget.cu(1.0) as f32,
                                                },
                                                &layout,
                                                &brush,
                                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                            )
                                        };
                                    }
                                }
                                let text_color = if light_theme {
                                    color(0.11, 0.13, 0.17, 0.82 * title_opacity)
                                } else {
                                    color(1.0, 1.0, 1.0, 0.96 * title_opacity)
                                };
                                if title_opacity > 0.001 {
                                    if let Some(brush) = app.solid_brush(&target, text_color) {
                                        // SAFETY: plain D2D text drawing.
                                        unsafe {
                                            target.DrawTextLayout(
                                                Vector2 {
                                                    X: title_rect.left as f32,
                                                    Y: title_rect.top as f32,
                                                },
                                                &layout,
                                                &brush,
                                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                            )
                                        };
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Resize handle dot.
            {
                let handle = self.resize_handle_rect();
                let dot = self.widget.cu(self.widget.bar_height() * 0.333);
                let cx = handle.left + (handle.right - handle.left) / 2;
                let cy = handle.top + (handle.bottom - handle.top) / 2;
                let pill = rounded_rect(
                    &make_rect(cx - dot / 2, cy - dot / 2, cx + dot / 2, cy + dot / 2),
                    self.widget.cu(4.0 * self.widget.bar_scale()) as f32,
                );
                let dot_fill = if selected {
                    color(0.39, 0.66, 1.0, 0.62)
                } else if light_theme {
                    color(0.06, 0.08, 0.12, 0.34)
                } else {
                    color(1.0, 1.0, 1.0, 0.34)
                };
                let dot_stroke = if light_theme {
                    color(0.06, 0.08, 0.12, 0.50)
                } else {
                    color(1.0, 1.0, 1.0, 0.50)
                };
                if let Some(brush) = app.solid_brush(&target, dot_fill) {
                    // SAFETY: plain D2D fill call.
                    unsafe { target.FillRoundedRectangle(&pill, &brush) };
                }
                if let Some(brush) = app.solid_brush(&target, dot_stroke) {
                    // SAFETY: plain D2D stroke call.
                    unsafe {
                        target.DrawRoundedRectangle(&pill, &brush, 1.0, None::<&ID2D1StrokeStyle>)
                    };
                }
            }

            // Subclass buttons.
            draw_buttons(context, self.move_handle_rect(), hovered);
        }

        // Scrollbar on top, only while hovered.
        self.draw_scrollbar(
            context,
            body,
            scroll.scroll_offset,
            scroll.total_content_height,
            scroll.visible_content_height,
            hovered,
            app.is_light_content_theme(),
        );

        // 5. Drop feedback border and confirmation glow, painted last so the
        // inset stroke stays crisp over content and the bottom bar.
        if drop_visual.is_visible() {
            let border_alpha = drop_visual.border_alpha();
            if border_alpha > 0.001 {
                app.draw_d2d_rounded_rectangle_stroke(
                    &target,
                    frame,
                    radius,
                    color(0.0, 0.0, 0.0, 0.0),
                    color(drop_accent[0], drop_accent[1], drop_accent[2], border_alpha),
                    drop_visual.border_width(),
                );
            }
            let settle = drop_visual.settle_glow.clamp(0.0, 1.0);
            if settle > 0.001 {
                // The inner ring starts slightly inset and collapses inward as
                // the confirmation glow fades.
                let inset = (self.widget.cu(3.0).max(0) as f32 * settle).round() as i32;
                let mut inner = frame;
                inflate(&mut inner, -inset, -inset);
                if inner.right > inner.left && inner.bottom > inner.top {
                    app.draw_d2d_rounded_rectangle_stroke(
                        &target,
                        inner,
                        (radius - inset as f32).max(2.0),
                        color(0.0, 0.0, 0.0, 0.0),
                        color(
                            drop_accent[0],
                            drop_accent[1],
                            drop_accent[2],
                            0.32 * settle,
                        ),
                        1.0,
                    );
                }
            }
        }
    }

    /// Legacy `WidgetContainer::DrawPreview`.
    pub fn draw_preview(
        &mut self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        options: &WidgetRenderOptions,
        scroll: WidgetScrollMetrics,
        draw_content: &dyn Fn(&ID2D1DeviceContext, RECT),
        draw_buttons: &dyn Fn(&ID2D1DeviceContext, RECT, bool),
    ) {
        let previous = self.widget.render_options();
        self.widget
            .set_render_options(Some(options as *const WidgetRenderOptions));
        self.set_hosted_frame(Some(frame));
        self.draw_chrome(context, options.pointer, scroll, draw_content, draw_buttons);
        self.set_hosted_frame(None);
        self.widget.set_render_options(previous);
    }
}

impl Item for WidgetContainer {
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

    fn container(&self) -> Option<ContainerPtr> {
        None
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        Item::draw(&mut self.widget, context, rect, state);
    }

    fn create_data_object(&mut self) -> Option<windows::Win32::System::Com::IDataObject> {
        None
    }
}

/// Scroll metrics passed to [`WidgetContainer::draw_chrome`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WidgetScrollMetrics {
    /// Current scroll offset.
    pub scroll_offset: i32,
    /// Total content height.
    pub total_content_height: i32,
    /// Visible content height.
    pub visible_content_height: i32,
}

/// Legacy `WidgetContainer::BuildSlots` (the grid used by every widget
/// container). Concrete widgets pass their own slot count and item getter.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_widget_slots(
    parent: ContainerPtr,
    body: RECT,
    count: usize,
    item_width: i32,
    item_height: i32,
    single_column: bool,
    include_trailing_empty_slot: bool,
    slot_item: &dyn Fn(usize) -> Option<ItemPtr>,
) -> Vec<Slot> {
    let mut slots = Vec::new();
    if count == 0 && !include_trailing_empty_slot {
        return slots;
    }
    let body_width = (body.right - body.left).max(1);
    let columns = if single_column {
        1
    } else {
        (body_width / item_width.max(1)).max(1)
    };
    let total = if include_trailing_empty_slot {
        count + 1
    } else {
        count
    };
    for index in 0..total {
        let column = (index % columns as usize) as i32;
        let row = (index / columns as usize) as i32;
        let cell = make_rect(
            body.left + column * item_width,
            body.top + row * item_height,
            body.left + (column * item_width + item_width).min(body.right),
            body.top + row * item_height + item_height,
        );
        let mut slot = Slot::new(Some(parent), cell, index);
        let item = slot_item(index);
        if let Some(item) = item {
            // SAFETY: slot items are non-owning and owned by the widget model.
            unsafe { (*item).set_bounds(cell) };
        }
        slot.set_item(item);
        slots.push(slot);
    }
    slots
}

/// Legacy shared `DrawScrollbarAt` helper.
#[allow(clippy::too_many_arguments)]
pub fn draw_scrollbar_at(
    context: &ID2D1DeviceContext,
    body: RECT,
    content_height: i32,
    visible_height: i32,
    scroll_offset: i32,
    hovered: bool,
    light_theme: bool,
    cell_scale: f32,
) {
    if content_height <= visible_height || visible_height <= 0 || !hovered {
        return;
    }
    let max_scroll = (content_height - visible_height).max(0);
    if max_scroll <= 0 {
        return;
    }
    let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
        return;
    };

    let track_width = ((5.0 * cell_scale).round() as i32).max(2);
    let track_margin = ((2.0 * cell_scale).round() as i32).max(1);
    let track_left = body.right - track_width - track_margin;
    let track_top = body.top + ((4.0 * cell_scale).round() as i32).max(1);
    let track_bottom = body.bottom - ((4.0 * cell_scale).round() as i32).max(1);
    let track_height = (track_bottom - track_top).max(1);

    let track_rect = make_rect(
        track_left,
        track_top,
        track_left + track_width,
        track_bottom,
    );
    let track_color = if light_theme {
        color(0.0, 0.0, 0.0, 0.08)
    } else {
        color(1.0, 1.0, 1.0, 0.10)
    };
    // SAFETY: plain D2D brush and fill calls.
    if let Ok(brush) = unsafe { target.CreateSolidColorBrush(&track_color, None) } {
        let rounded = rounded_rect(&track_rect, track_width as f32 / 2.0);
        unsafe { target.FillRoundedRectangle(&rounded, &brush) };
    }

    let ratio = (visible_height as f32 / content_height as f32).clamp(0.08, 1.0);
    let scroll_ratio = (scroll_offset as f32 / max_scroll as f32).clamp(0.0, 1.0);
    let thumb_height =
        ((track_height as f32 * ratio) as i32).max(((20.0 * cell_scale).round() as i32).max(8));
    let travel = track_height - thumb_height;
    let thumb_top = track_top + (travel as f32 * scroll_ratio) as i32;
    let thumb_rect = make_rect(
        track_left,
        thumb_top,
        track_left + track_width,
        thumb_top + thumb_height,
    );
    let thumb_color = if light_theme {
        color(0.0, 0.0, 0.0, 0.28)
    } else {
        color(1.0, 1.0, 1.0, 0.35)
    };
    if let Ok(brush) = unsafe { target.CreateSolidColorBrush(&thumb_color, None) } {
        let rounded = rounded_rect(&thumb_rect, track_width as f32 / 2.0);
        unsafe { target.FillRoundedRectangle(&rounded, &brush) };
    }
}

// ── ScrollingItemWidget ────────────────────────────────────────────────────

/// Scrollable list/icon widget base with the search box state machine.
pub struct ScrollingItemWidget {
    /// Shared widget container state.
    pub container: WidgetContainer,
    // Legacy `std::wstring` semantics: cursor positions count UTF-16 code units.
    search_text: Vec<u16>,
    search_cursor_pos: usize,
    search_selection_anchor: usize,
    search_composition_text: Vec<u16>,
    search_composition_cursor: usize,
    search_focused: bool,
    search_pointer_selecting: bool,
    categorized_tab_row_offset: i32,
    categorized_search_visibility_override_active: bool,
    categorized_search_visible: bool,
    categorized_tabs_visibility_override_active: bool,
    categorized_tabs_visible: bool,
    categorized_search_all_categories: bool,
}

impl ScrollingItemWidget {
    /// Creates a scrolling widget over the legacy data and app pointers.
    #[must_use]
    pub fn new(data: Option<*mut DesktopWidget>, app: Option<WidgetAppPtr>) -> Self {
        Self {
            container: WidgetContainer::new(data, app),
            search_text: Vec::new(),
            search_cursor_pos: 0,
            search_selection_anchor: 0,
            search_composition_text: Vec::new(),
            search_composition_cursor: 0,
            search_focused: false,
            search_pointer_selecting: false,
            categorized_tab_row_offset: 0,
            categorized_search_visibility_override_active: false,
            categorized_search_visible: false,
            categorized_tabs_visibility_override_active: false,
            categorized_tabs_visible: false,
            categorized_search_all_categories: false,
        }
    }

    /// Legacy `SingleColumn`.
    #[must_use]
    pub fn single_column(&self) -> bool {
        self.container
            .widget
            .data_ref()
            .is_some_and(|data| data.list_mode)
    }

    /// Legacy `GetScrollOffset`, clamped to the subclass maximum.
    #[must_use]
    pub fn scroll_offset(&self, max_scroll_offset: i32) -> i32 {
        self.container
            .widget
            .data_ref()
            .map_or(0, |data| data.scroll_offset.clamp(0, max_scroll_offset))
    }

    /// Legacy `GetInsertionStyle`.
    #[must_use]
    pub fn insertion_style(&self) -> BarStyle {
        if self.single_column() {
            BarStyle::HBar
        } else {
            BarStyle::VBar
        }
    }

    /// Legacy `GetCategorizedSearchBoxRect`.
    #[must_use]
    pub fn categorized_search_box_rect(&self, visible: bool) -> RECT {
        let visible = if self.categorized_search_visibility_override_active {
            self.categorized_search_visible
        } else {
            visible
        };
        if !visible {
            return RECT::default();
        }
        let mut body = self.container.body_rect();
        inflate(
            &mut body,
            -self.container.widget.cu(10.0),
            -self.container.widget.cu(12.0),
        );
        if is_rect_empty_rect(&body) {
            return RECT::default();
        }
        inflate(&mut body, -self.container.widget.cu(2.0), 0);
        if is_rect_empty_rect(&body) {
            return RECT::default();
        }
        let bottom = body.bottom.min(body.top + self.container.widget.cu(30.0));
        if bottom > body.top {
            make_rect(body.left, body.top, body.right, bottom)
        } else {
            RECT::default()
        }
    }

    /// Legacy `GetCategorizedTabsRect`.
    ///
    /// `search_box` is the result of the subclass' `GetSearchBoxRect`.
    #[must_use]
    pub fn categorized_tabs_rect(&self, visible: bool, search_box: RECT) -> RECT {
        let visible = if self.categorized_tabs_visibility_override_active {
            self.categorized_tabs_visible
        } else {
            visible
        };
        if !visible {
            return RECT::default();
        }
        let mut body = self.container.body_rect();
        inflate(
            &mut body,
            -self.container.widget.cu(10.0),
            -self.container.widget.cu(8.0),
        );
        if is_rect_empty_rect(&body) {
            return RECT::default();
        }
        let mut top = if is_rect_empty_rect(&search_box) {
            body.top
        } else {
            search_box.bottom + self.container.widget.cu(5.0)
        };
        top += self.categorized_tab_row_offset * self.container.widget.cu(38.0);
        let bottom = body.bottom.min(top + self.container.widget.cu(34.0));
        if bottom > top {
            make_rect(body.left, top, body.right, bottom)
        } else {
            RECT::default()
        }
    }

    /// Legacy `SetCategorizedHostOptions`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_categorized_host_options(
        &mut self,
        tab_row_offset: i32,
        search_visibility_override_active: bool,
        search_visible: bool,
        tabs_visibility_override_active: bool,
        tabs_visible: bool,
        search_all_categories: bool,
    ) {
        self.categorized_tab_row_offset = tab_row_offset.max(0);
        self.categorized_search_visibility_override_active = search_visibility_override_active;
        self.categorized_search_visible = search_visible;
        self.categorized_tabs_visibility_override_active = tabs_visibility_override_active;
        self.categorized_tabs_visible = tabs_visible;
        self.categorized_search_all_categories = search_all_categories;
        self.container.invalidate_slots();
    }

    /// Legacy `ClearCategorizedHostOptions`.
    pub fn clear_categorized_host_options(&mut self) {
        self.categorized_tab_row_offset = 0;
        self.categorized_search_visibility_override_active = false;
        self.categorized_search_visible = false;
        self.categorized_tabs_visibility_override_active = false;
        self.categorized_tabs_visible = false;
        self.categorized_search_all_categories = false;
        self.container.invalidate_slots();
    }

    /// Legacy `GetCategorizedTabFontSize`.
    #[must_use]
    pub fn categorized_tab_font_size(&self) -> f32 {
        self.container
            .widget
            .app_ref()
            .map_or(15.0, WidgetApp::categorized_widget_tab_font_size)
    }

    /// Legacy `BuildCategorizedTabWidths`.
    #[must_use]
    pub fn build_categorized_tab_widths(
        &self,
        labels: &[String],
        available_width: i32,
    ) -> Vec<i32> {
        let mut widths = Vec::with_capacity(labels.len());
        let format =
            self.container
                .widget
                .cu_text_format(self.categorized_tab_font_size(), true, true);
        let dwrite = self
            .container
            .widget
            .app_ref()
            .and_then(|app| app.dwrite_factory());
        let font_height = self.container.widget.font_cu(24.0);
        for label in labels {
            let mut measured = 0;
            if let (Some(dwrite), Some(format)) = (&dwrite, &format) {
                if !label.is_empty() {
                    let label_wide = wide(label);
                    // SAFETY: plain DWrite layout measurement.
                    if let Ok(layout) =
                        unsafe { dwrite.CreateTextLayout(&label_wide, format, 4096.0, font_height) }
                    {
                        let mut metrics = DWRITE_TEXT_METRICS::default();
                        // SAFETY: plain DWrite metric query.
                        if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
                            measured = metrics
                                .width
                                .max(metrics.widthIncludingTrailingWhitespace)
                                .max(0.0) as i32
                                + 1;
                        }
                    }
                }
            }
            if measured <= 0 {
                measured = label.encode_utf16().count() as i32 * self.container.widget.cu(8.0);
            }
            let width = self
                .container
                .widget
                .cu(76.0)
                .max(measured + self.container.widget.cu(24.0));
            widths.push(width);
        }
        distribute_widths_to_fill(widths, available_width)
    }

    /// Legacy `DrawCategorizedTab`.
    pub fn draw_categorized_tab(
        &self,
        context: &ID2D1DeviceContext,
        tab_rect: RECT,
        label: &str,
        active: bool,
        hovered: bool,
    ) {
        let Some(app) = self.container.widget.app_ref() else {
            return;
        };
        if is_rect_empty_rect(&tab_rect) {
            return;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let light = app.is_light_content_theme();
        let fill = if active {
            if light {
                color(0.0, 0.0, 0.0, 0.12)
            } else {
                color(1.0, 1.0, 1.0, 0.22)
            }
        } else if hovered {
            if light {
                color(0.0, 0.0, 0.0, 0.08)
            } else {
                color(1.0, 1.0, 1.0, 0.13)
            }
        } else if light {
            color(0.0, 0.0, 0.0, 0.04)
        } else {
            color(1.0, 1.0, 1.0, 0.06)
        };
        let stroke = if active {
            if light {
                color(0.0, 0.0, 0.0, 0.52)
            } else {
                color(1.0, 1.0, 1.0, 0.62)
            }
        } else if light {
            color(0.0, 0.0, 0.0, 0.14)
        } else {
            color(1.0, 1.0, 1.0, 0.20)
        };
        app.draw_d2d_rounded_rectangle(
            &target,
            tab_rect,
            self.container.widget.cu(8.0) as f32,
            fill,
            stroke,
        );

        let mut text_rect = tab_rect;
        inflate(&mut text_rect, -self.container.widget.cu(7.0), 0);
        let tab_format = self
            .container
            .widget
            .cu_text_format(self.categorized_tab_font_size(), true, true)
            .or_else(|| app.fallback_list_item_text_format());
        let text_color = if light {
            color(0.0, 0.0, 0.0, if active { 0.88 } else { 0.74 })
        } else {
            color(1.0, 1.0, 1.0, if active { 0.98 } else { 0.78 })
        };
        app.draw_d2d_text(
            &target,
            label,
            text_rect,
            tab_format.as_ref(),
            text_color,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
    }

    // ── Search editing state ──────────────────────────────────────────────

    /// Legacy `GetSearchText`.
    #[must_use]
    pub fn search_text(&self) -> String {
        String::from_utf16_lossy(&self.search_text)
    }

    /// Legacy `SetSearchText`.
    pub fn set_search_text(&mut self, text: &str) {
        self.search_text = text.encode_utf16().collect();
        self.search_cursor_pos = self.search_text.len();
        self.search_selection_anchor = self.search_cursor_pos;
        self.search_composition_text.clear();
        self.search_composition_cursor = 0;
        self.container.invalidate_slots();
    }

    /// Legacy `AppendSearchChar`.
    pub fn append_search_char(&mut self, character: char) {
        self.search_composition_text.clear();
        self.search_composition_cursor = 0;
        let units: Vec<u16> = character.to_string().encode_utf16().collect();
        self.replace_search_selection(&units);
    }

    /// Legacy `BackspaceSearchText`.
    pub fn backspace_search_text(&mut self) {
        self.search_composition_text.clear();
        self.search_composition_cursor = 0;
        if !self.erase_search_selection() && self.search_cursor_pos > 0 {
            self.search_text.remove(self.search_cursor_pos - 1);
            self.search_cursor_pos -= 1;
            self.search_selection_anchor = self.search_cursor_pos;
        }
        self.container.invalidate_slots();
    }

    /// Legacy `DeleteSearchText`.
    pub fn delete_search_text(&mut self) {
        self.search_composition_text.clear();
        self.search_composition_cursor = 0;
        if !self.erase_search_selection() && self.search_cursor_pos < self.search_text.len() {
            self.search_text.remove(self.search_cursor_pos);
            self.search_selection_anchor = self.search_cursor_pos;
        }
        self.container.invalidate_slots();
    }

    /// Legacy `ClearSearchText`.
    pub fn clear_search_text(&mut self) {
        self.search_text.clear();
        self.search_cursor_pos = 0;
        self.search_selection_anchor = 0;
        self.search_composition_text.clear();
        self.search_composition_cursor = 0;
        self.search_focused = false;
        self.search_pointer_selecting = false;
        self.container.invalidate_slots();
    }

    /// Legacy `IsSearchFocused`.
    #[must_use]
    pub fn is_search_focused(&self) -> bool {
        self.search_focused
    }

    /// Legacy `SetSearchFocused`.
    pub fn set_search_focused(&mut self, focused: bool) {
        if focused && !self.search_focused {
            self.search_cursor_pos = self.search_text.len();
            self.search_selection_anchor = self.search_cursor_pos;
        }
        self.search_focused = focused;
        if !focused {
            self.search_selection_anchor = self.search_cursor_pos;
            self.search_composition_text.clear();
            self.search_composition_cursor = 0;
            self.search_pointer_selecting = false;
        }
    }

    /// Legacy `GetSearchCursorPosition`.
    #[must_use]
    pub fn search_cursor_position(&self) -> usize {
        self.search_cursor_pos
    }

    /// Legacy `GetSearchSelectionAnchor`.
    #[must_use]
    pub fn search_selection_anchor(&self) -> usize {
        self.search_selection_anchor
    }

    /// Legacy `GetSearchCompositionText`.
    #[must_use]
    pub fn search_composition_text(&self) -> String {
        String::from_utf16_lossy(&self.search_composition_text)
    }

    /// Legacy `GetSearchCompositionCursor`.
    #[must_use]
    pub fn search_composition_cursor(&self) -> usize {
        self.search_composition_cursor
    }

    /// Legacy `SetSearchCursorPosition`.
    pub fn set_search_cursor_position(&mut self, position: usize) {
        self.search_cursor_pos = position.min(self.search_text.len());
        self.search_selection_anchor = self.search_cursor_pos;
    }

    /// Legacy `SetSearchEditingState`.
    pub fn set_search_editing_state(
        &mut self,
        cursor: usize,
        selection_anchor: usize,
        composition_text: &str,
        composition_cursor: usize,
    ) {
        self.search_cursor_pos = cursor.min(self.search_text.len());
        self.search_selection_anchor = selection_anchor.min(self.search_text.len());
        self.search_composition_text = composition_text.encode_utf16().collect();
        self.search_composition_cursor = composition_cursor.min(self.search_composition_text.len());
    }

    /// Legacy `MoveCursorLeft`.
    pub fn move_cursor_left(&mut self, extend_selection: bool) {
        if !extend_selection && self.has_search_selection() {
            self.search_cursor_pos = self.search_selection_start();
        } else if self.search_cursor_pos > 0 {
            self.search_cursor_pos -= 1;
        }
        if !extend_selection {
            self.search_selection_anchor = self.search_cursor_pos;
        }
        self.clear_search_composition();
    }

    /// Legacy `MoveCursorRight`.
    pub fn move_cursor_right(&mut self, extend_selection: bool) {
        if !extend_selection && self.has_search_selection() {
            self.search_cursor_pos = self.search_selection_end();
        } else if self.search_cursor_pos < self.search_text.len() {
            self.search_cursor_pos += 1;
        }
        if !extend_selection {
            self.search_selection_anchor = self.search_cursor_pos;
        }
        self.clear_search_composition();
    }

    /// Legacy `MoveCursorHome`.
    pub fn move_cursor_home(&mut self, extend_selection: bool) {
        self.search_cursor_pos = 0;
        if !extend_selection {
            self.search_selection_anchor = self.search_cursor_pos;
        }
        self.clear_search_composition();
    }

    /// Legacy `MoveCursorEnd`.
    pub fn move_cursor_end(&mut self, extend_selection: bool) {
        self.search_cursor_pos = self.search_text.len();
        if !extend_selection {
            self.search_selection_anchor = self.search_cursor_pos;
        }
        self.clear_search_composition();
    }

    /// Legacy `HandleSearchKey`.
    pub fn handle_search_key(&mut self, key: usize) -> bool {
        if !self.search_focused {
            return false;
        }
        // SAFETY: `GetKeyState` only reads the current asynchronous key state.
        let (control, shift) = unsafe {
            (
                (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0,
                (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0,
            )
        };
        self.search_cursor_pos = self.search_cursor_pos.min(self.search_text.len());
        self.search_selection_anchor = self.search_selection_anchor.min(self.search_text.len());
        self.search_pointer_selecting = false;

        if key == VK_ESCAPE.0 as usize {
            self.clear_search_text();
            return true;
        }
        if control && key == 'A' as usize {
            self.search_selection_anchor = 0;
            self.search_cursor_pos = self.search_text.len();
            self.clear_search_composition();
            return true;
        }
        if control && (key == 'C' as usize || key == 'X' as usize) {
            let mut copied = false;
            if self.has_search_selection() {
                let selected = String::from_utf16_lossy(
                    &self.search_text[self.search_selection_start()..self.search_selection_end()],
                );
                copied = copy_text_to_clipboard(&selected);
            }
            if key == 'X' as usize && copied {
                self.erase_search_selection();
                self.container.invalidate_slots();
            }
            self.clear_search_composition();
            return true;
        }
        if control && key == 'V' as usize {
            let pasted = read_text_from_clipboard();
            if !pasted.is_empty() {
                let units: Vec<u16> = pasted.encode_utf16().collect();
                self.replace_search_selection(&units);
            }
            self.clear_search_composition();
            return true;
        }
        if key == VK_BACK.0 as usize {
            self.backspace_search_text();
            return true;
        }
        if key == VK_DELETE.0 as usize {
            self.delete_search_text();
            return true;
        }
        if key == VK_LEFT.0 as usize {
            self.move_cursor_left(shift);
            return true;
        }
        if key == VK_RIGHT.0 as usize {
            self.move_cursor_right(shift);
            return true;
        }
        if key == VK_HOME.0 as usize {
            self.move_cursor_home(shift);
            return true;
        }
        if key == VK_END.0 as usize {
            self.move_cursor_end(shift);
            return true;
        }
        false
    }

    /// Legacy `BeginSearchPointerSelection`.
    pub fn begin_search_pointer_selection(
        &mut self,
        point: POINT,
        extend_selection: bool,
        search_rect: RECT,
    ) {
        self.set_search_focused(true);
        self.clear_search_composition();
        let position = self.hit_test_search_text_position(point, search_rect);
        if !extend_selection {
            self.search_selection_anchor = position;
        }
        self.search_cursor_pos = position;
        self.search_pointer_selecting = true;
    }

    /// Legacy `UpdateSearchPointerSelection`.
    pub fn update_search_pointer_selection(&mut self, point: POINT, search_rect: RECT) {
        if !self.search_pointer_selecting {
            return;
        }
        self.search_cursor_pos = self.hit_test_search_text_position(point, search_rect);
    }

    /// Legacy `EndSearchPointerSelection`.
    pub fn end_search_pointer_selection(&mut self) {
        self.search_pointer_selecting = false;
    }

    /// Legacy `IsSearchPointerSelecting`.
    #[must_use]
    pub fn is_search_pointer_selecting(&self) -> bool {
        self.search_pointer_selecting
    }

    /// Legacy `SetSearchComposition`.
    pub fn set_search_composition(&mut self, text: &str, cursor: usize) {
        if !self.search_focused {
            return;
        }
        self.search_composition_text = text.encode_utf16().collect();
        self.search_composition_cursor = cursor.min(self.search_composition_text.len());
    }

    /// Legacy `CommitSearchComposition`.
    pub fn commit_search_composition(&mut self, text: &str) {
        if !self.search_focused {
            return;
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        self.replace_search_selection(&units);
        self.search_composition_text.clear();
        self.search_composition_cursor = 0;
    }

    /// Legacy `ClearSearchComposition`.
    pub fn clear_search_composition(&mut self) {
        self.search_composition_text.clear();
        self.search_composition_cursor = 0;
    }

    /// Legacy `IsSearchActive`.
    #[must_use]
    pub fn is_search_active(&self) -> bool {
        !self.search_text.is_empty()
    }

    /// Legacy `SearchAllCategories`.
    #[must_use]
    pub fn search_all_categories(&self) -> bool {
        self.categorized_search_all_categories
    }

    /// Legacy `GetCategorizedTabRowOffset`.
    #[must_use]
    pub fn categorized_tab_row_offset(&self) -> i32 {
        self.categorized_tab_row_offset
    }

    fn search_selection_start(&self) -> usize {
        self.search_selection_anchor
            .min(self.search_text.len())
            .min(self.search_cursor_pos.min(self.search_text.len()))
    }

    fn search_selection_end(&self) -> usize {
        self.search_selection_anchor
            .min(self.search_text.len())
            .max(self.search_cursor_pos.min(self.search_text.len()))
    }

    fn has_search_selection(&self) -> bool {
        self.search_selection_start() != self.search_selection_end()
    }

    fn erase_search_selection(&mut self) -> bool {
        if !self.has_search_selection() {
            return false;
        }
        let start = self.search_selection_start();
        let end = self.search_selection_end();
        self.search_text.drain(start..end);
        self.search_cursor_pos = start;
        self.search_selection_anchor = start;
        true
    }

    fn replace_search_selection(&mut self, text: &[u16]) {
        self.erase_search_selection();
        self.search_cursor_pos = self.search_cursor_pos.min(self.search_text.len());
        self.search_text.splice(
            self.search_cursor_pos..self.search_cursor_pos,
            text.iter().copied(),
        );
        self.search_cursor_pos += text.len();
        self.search_selection_anchor = self.search_cursor_pos;
        self.container.invalidate_slots();
    }

    /// Legacy `BuildSearchDisplayText`, returned as UTF-16 code units.
    #[must_use]
    fn search_display_units(&self) -> (Vec<u16>, usize, usize, usize) {
        let cursor = self.search_cursor_pos.min(self.search_text.len());
        if self.search_composition_text.is_empty() {
            return (self.search_text.clone(), cursor, 0, 0);
        }
        let start = self.search_selection_start();
        let end = self.search_selection_end();
        let mut display: Vec<u16> = self.search_text[..start].to_vec();
        display.extend_from_slice(&self.search_composition_text);
        display.extend_from_slice(&self.search_text[end..]);
        let display_cursor = start
            + self
                .search_composition_cursor
                .min(self.search_composition_text.len());
        (
            display,
            display_cursor,
            start,
            self.search_composition_text.len(),
        )
    }

    /// Legacy `BuildSearchDisplayText` string view.
    #[must_use]
    pub fn search_display_text(&self) -> (String, usize, usize, usize) {
        let (units, cursor, start, length) = self.search_display_units();
        (String::from_utf16_lossy(&units), cursor, start, length)
    }

    /// Legacy `HitTestSearchTextPosition`.
    #[must_use]
    pub fn hit_test_search_text_position(&self, point: POINT, search_rect: RECT) -> usize {
        let Some(app) = self.container.widget.app_ref() else {
            return 0;
        };
        if is_rect_empty_rect(&search_rect) {
            return 0;
        }
        let text_rect = make_rect(
            search_rect.left + self.container.widget.cu(10.0),
            search_rect.top,
            search_rect.right - self.container.widget.cu(10.0),
            search_rect.bottom,
        );
        let dwrite = app.dwrite_factory();
        let format = self.container.widget.cu_text_format(15.0, false, false);
        let (Some(dwrite), Some(format)) = (dwrite, format) else {
            return if point.x <= text_rect.left {
                0
            } else {
                self.search_text.len()
            };
        };
        let width = (text_rect.right - text_rect.left).max(1) as f32;
        let height = (text_rect.bottom - text_rect.top).max(1) as f32;
        // SAFETY: plain DWrite layout and hit test.
        let layout = unsafe { dwrite.CreateTextLayout(&self.search_text, &format, width, height) };
        let Ok(layout) = layout else {
            return self.search_text.len();
        };
        let mut trailing = windows::core::BOOL(0);
        let mut inside = windows::core::BOOL(0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: plain DWrite hit test.
        if unsafe {
            layout.HitTestPoint(
                (point.x - text_rect.left) as f32,
                (point.y - text_rect.top) as f32,
                &mut trailing,
                &mut inside,
                &mut metrics,
            )
        }
        .is_err()
        {
            return self.search_text.len();
        }
        let mut position = metrics.textPosition as usize;
        if trailing.as_bool() {
            position += (metrics.length.max(1)) as usize;
        }
        position.min(self.search_text.len())
    }

    /// Legacy `GetSearchCaretRect`.
    #[must_use]
    pub fn search_caret_rect(&self, search_rect: RECT) -> Option<RECT> {
        if !self.search_focused {
            return None;
        }
        let app = self.container.widget.app_ref()?;
        if is_rect_empty_rect(&search_rect) {
            return None;
        }
        let text_rect = make_rect(
            search_rect.left + self.container.widget.cu(10.0),
            search_rect.top,
            search_rect.right - self.container.widget.cu(10.0),
            search_rect.bottom,
        );
        let dwrite = app.dwrite_factory()?;
        let format = self.container.widget.cu_text_format(15.0, false, false)?;
        let (display, display_cursor, _, _) = self.search_display_units();
        let width = (text_rect.right - text_rect.left).max(1) as f32;
        let height = (text_rect.bottom - text_rect.top).max(1) as f32;
        // SAFETY: plain DWrite layout.
        let layout = unsafe { dwrite.CreateTextLayout(&display, &format, width, height) }.ok()?;
        let safe_cursor = display_cursor.min(display.len());
        let mut hit_position = 0u32;
        let mut trailing = false;
        if !display.is_empty() {
            if safe_cursor >= display.len() {
                hit_position = (display.len() - 1) as u32;
                trailing = true;
            } else {
                hit_position = safe_cursor as u32;
            }
        }
        let mut caret_x = 0.0f32;
        let mut caret_y = 0.0f32;
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: plain DWrite hit test.
        if unsafe {
            layout.HitTestTextPosition(
                hit_position,
                trailing,
                &mut caret_x,
                &mut caret_y,
                &mut metrics,
            )
        }
        .is_err()
        {
            return None;
        }
        let left = text_rect.left + caret_x.round() as i32;
        let top = text_rect.top + caret_y.round() as i32;
        Some(make_rect(
            left,
            top,
            left + 1,
            top + (metrics.height.max(self.container.widget.font_cu(15.0)))
                .round()
                .max(1.0) as i32,
        ))
    }

    /// Legacy `DrawSearchBox`.
    pub fn draw_search_box(&self, context: &ID2D1DeviceContext, search_rect: RECT) {
        let Some(app) = self.container.widget.app_ref() else {
            return;
        };
        if is_rect_empty_rect(&search_rect) {
            return;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let light = app.is_light_content_theme();
        let hovered = pt_in_rect(&search_rect, app.last_mouse_point());
        let foreground = if light {
            color(0.0, 0.0, 0.0, 0.90)
        } else {
            color(1.0, 1.0, 1.0, 0.97)
        };
        let placeholder = if light {
            color(0.0, 0.0, 0.0, 0.52)
        } else {
            color(1.0, 1.0, 1.0, 0.64)
        };
        let state_color = if light {
            color(0.0, 0.0, 0.0, 1.0)
        } else {
            color(1.0, 1.0, 1.0, 1.0)
        };
        let fill_alpha = if self.search_focused {
            if light {
                0.10
            } else {
                0.12
            }
        } else if hovered {
            if light {
                0.06
            } else {
                0.08
            }
        } else if light {
            0.035
        } else {
            0.05
        };
        let stroke_alpha = if self.search_focused {
            if light {
                0.52
            } else {
                0.62
            }
        } else if light {
            0.14
        } else {
            0.20
        };
        app.draw_d2d_rounded_rectangle(
            &target,
            search_rect,
            self.container.widget.cu(8.0) as f32,
            color(state_color.r, state_color.g, state_color.b, fill_alpha),
            color(state_color.r, state_color.g, state_color.b, stroke_alpha),
        );

        let format = self.container.widget.cu_text_format(15.0, false, false);
        let dwrite = app.dwrite_factory();
        let (Some(format), Some(dwrite)) = (format, dwrite) else {
            return;
        };
        let text_rect = make_rect(
            search_rect.left + self.container.widget.cu(10.0),
            search_rect.top,
            search_rect.right - self.container.widget.cu(10.0),
            search_rect.bottom,
        );
        let showing_placeholder = self.search_text.is_empty() && !self.search_focused;
        let (display, display_cursor, composition_start, composition_length) =
            if showing_placeholder {
                (
                    l10n::tr("widget.categories.search_hint")
                        .encode_utf16()
                        .collect::<Vec<u16>>(),
                    0,
                    0,
                    0,
                )
            } else {
                self.search_display_units()
            };
        let width = (text_rect.right - text_rect.left).max(1) as f32;
        let height = (text_rect.bottom - text_rect.top).max(1) as f32;
        // SAFETY: plain DWrite layout.
        let layout = unsafe { dwrite.CreateTextLayout(&display, &format, width, height) };
        let Ok(layout) = layout else {
            return;
        };

        let clip = rect_f(&text_rect);
        // SAFETY: paired with PopAxisAlignedClip below.
        unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };

        if self.search_focused
            && self.search_composition_text.is_empty()
            && self.has_search_selection()
        {
            let start = self.search_selection_start() as u32;
            let length = (self.search_selection_end() - self.search_selection_start()) as u32;
            let mut count = 0u32;
            // SAFETY: first pass only requests the metric count.
            let _ = unsafe { layout.HitTestTextRange(start, length, 0.0, 0.0, None, &mut count) };
            if count > 0 {
                let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
                // SAFETY: the buffer has room for `count` metrics.
                if unsafe {
                    layout.HitTestTextRange(start, length, 0.0, 0.0, Some(&mut metrics), &mut count)
                }
                .is_ok()
                {
                    let selection_color = color(
                        state_color.r,
                        state_color.g,
                        state_color.b,
                        if light { 0.18 } else { 0.24 },
                    );
                    if let Some(brush) = app.solid_brush(&target, selection_color) {
                        for hit in metrics.iter().take(count as usize) {
                            let rect = make_rect(
                                text_rect.left + hit.left as i32,
                                text_rect.top + hit.top as i32,
                                text_rect.left + (hit.left + hit.width) as i32,
                                text_rect.top + (hit.top + hit.height) as i32,
                            );
                            // SAFETY: plain D2D fill call.
                            unsafe { target.FillRectangle(&rect_f(&rect), &brush) };
                        }
                    }
                }
            }
        }

        let text_color = if showing_placeholder {
            placeholder
        } else {
            foreground
        };
        if let Some(brush) = app.solid_brush(&target, text_color) {
            // SAFETY: plain D2D text drawing.
            unsafe {
                target.DrawTextLayout(
                    Vector2 {
                        X: text_rect.left as f32,
                        Y: text_rect.top as f32,
                    },
                    &layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                )
            };
        }

        if self.search_focused && composition_length > 0 {
            let mut count = 0u32;
            // SAFETY: first pass only requests the metric count.
            let _ = unsafe {
                layout.HitTestTextRange(
                    composition_start as u32,
                    composition_length as u32,
                    0.0,
                    0.0,
                    None,
                    &mut count,
                )
            };
            if count > 0 {
                let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
                // SAFETY: the buffer has room for `count` metrics.
                if unsafe {
                    layout.HitTestTextRange(
                        composition_start as u32,
                        composition_length as u32,
                        0.0,
                        0.0,
                        Some(&mut metrics),
                        &mut count,
                    )
                }
                .is_ok()
                {
                    if let Some(brush) = app.solid_brush(&target, foreground) {
                        for hit in metrics.iter().take(count as usize) {
                            let y = text_rect.top as f32 + hit.top + (hit.height - 1.5).max(1.0);
                            let rect = make_rect(
                                text_rect.left + hit.left as i32,
                                y as i32,
                                (text_rect.left as f32 + hit.left + hit.width.max(1.5)) as i32,
                                (y + 1.5) as i32,
                            );
                            // SAFETY: plain D2D fill call.
                            unsafe { target.FillRectangle(&rect_f(&rect), &brush) };
                        }
                    }
                }
            }
        }

        if self.search_focused {
            let safe_cursor = display_cursor.min(display.len());
            let mut hit_position = 0u32;
            let mut trailing = false;
            if !display.is_empty() {
                if safe_cursor >= display.len() {
                    hit_position = (display.len() - 1) as u32;
                    trailing = true;
                } else {
                    hit_position = safe_cursor as u32;
                }
            }
            let mut caret_x = 0.0f32;
            let mut caret_y = 0.0f32;
            let mut metrics = DWRITE_HIT_TEST_METRICS::default();
            // SAFETY: plain DWrite hit test.
            if unsafe {
                layout.HitTestTextPosition(
                    hit_position,
                    trailing,
                    &mut caret_x,
                    &mut caret_y,
                    &mut metrics,
                )
            }
            .is_ok()
            {
                if let Some(brush) = app.solid_brush(&target, foreground) {
                    let rect = make_rect(
                        (text_rect.left as f32 + caret_x) as i32,
                        (text_rect.top as f32 + caret_y) as i32,
                        (text_rect.left as f32
                            + caret_x
                            + (self.container.widget.cu(1.5) as f32).max(1.0))
                            as i32,
                        (text_rect.top as f32
                            + caret_y
                            + metrics.height.max(self.container.widget.font_cu(15.0)))
                            as i32,
                    );
                    // SAFETY: plain D2D fill call.
                    unsafe { target.FillRectangle(&rect_f(&rect), &brush) };
                }
            }
        }

        // SAFETY: paired with PushAxisAlignedClip above.
        unsafe { context.PopAxisAlignedClip() };
    }

    /// Legacy `DrawListItemTitle`.
    fn draw_list_item_title(
        &self,
        context: &ID2D1DeviceContext,
        cell: RECT,
        icon_rect: RECT,
        title: &str,
    ) {
        let Some(app) = self.container.widget.app_ref() else {
            return;
        };
        if title.is_empty() {
            return;
        }
        if !app.resolved_personalization().show_icon_titles {
            return;
        }
        let text_rect = make_rect(
            icon_rect.right + self.container.widget.cu(6.0),
            cell.top + self.container.widget.cu(2.0),
            cell.right - self.container.widget.cu(6.0),
            cell.bottom - self.container.widget.cu(2.0),
        );
        if text_rect.right <= text_rect.left {
            return;
        }
        let width = (text_rect.right - text_rect.left).max(1) as f32;
        let height = (text_rect.bottom - text_rect.top).max(1) as f32;
        let layout_scale = app.item_layout_scale(cell);
        let scale_key = (layout_scale * 1000.0).round() as i32;
        let layout_key = format!(
            "list\x1f{}\x1f{}x{}@{}",
            title,
            text_rect.right - text_rect.left,
            text_rect.bottom - text_rect.top,
            scale_key
        );
        let layout = app.cached_item_text_layout(&layout_key).or_else(|| {
            let dwrite = app.dwrite_factory()?;
            let format = app.item_text_format()?;
            let title_wide = wide(title);
            // SAFETY: plain DWrite layout creation.
            let layout =
                unsafe { dwrite.CreateTextLayout(&title_wide, &format, width, height) }.ok()?;
            let full_range = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: title.len() as u32,
            };
            // SAFETY: plain DWrite layout property setters.
            unsafe {
                let font_size = app.item_font_size() * layout_scale;
                let _ = layout.SetFontSize(font_size, full_range);
                let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = layout.SetLineSpacing(
                    DWRITE_LINE_SPACING_METHOD_UNIFORM,
                    app.item_font_size() * 7.0 / 6.0 * layout_scale,
                    app.item_font_size() * 5.0 / 6.0 * layout_scale,
                );
            }
            app.store_item_text_layout(layout_key.clone(), layout.clone());
            Some(layout)
        });
        if let Some(layout) = layout {
            let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
                return;
            };
            let personalization = app.resolved_personalization();
            let title_opacity = personalization.icon_opacity.clamp(0.0, 1.0)
                * personalization.title_opacity.clamp(0.0, 1.0);
            app.draw_styled_item_text_layout(
                &target,
                &layout,
                &layout_key,
                (text_rect.left as f32, text_rect.top as f32),
                (width, height),
                layout_scale,
                title_opacity,
                app.is_light_content_theme(),
            );
        }
    }

    /// Legacy `DrawListItem`.
    pub fn draw_list_item(
        &self,
        context: &ID2D1DeviceContext,
        cell: RECT,
        icon_bitmap: HBITMAP,
        sys_icon_index: i32,
        name: &str,
        selected: bool,
    ) {
        let Some(app) = self.container.widget.app_ref() else {
            return;
        };
        if is_rect_empty_rect(&cell) {
            return;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let hovered = pt_in_rect(&cell, app.last_mouse_point());
        if hovered && !selected {
            let light = app.is_light_content_theme();
            app.draw_d2d_rounded_rectangle(
                &target,
                cell,
                self.container.widget.cu(6.0) as f32,
                if light {
                    color(0.0, 0.0, 0.0, 0.06)
                } else {
                    color(1.0, 1.0, 1.0, 0.08)
                },
                if light {
                    color(0.0, 0.0, 0.0, 0.12)
                } else {
                    color(1.0, 1.0, 1.0, 0.20)
                },
            );
        }
        if selected {
            app.draw_d2d_rounded_rectangle(
                &target,
                cell,
                self.container.widget.cu(6.0) as f32,
                color(0.55, 0.55, 0.55, 0.30),
                color(0.78, 0.78, 0.78, 0.48),
            );
        }
        let item_height = (cell.bottom - cell.top).max(1);
        let icon_size = self
            .container
            .widget
            .cu(32.0)
            .min(item_height - self.container.widget.cu(4.0))
            .max(1);
        let icon_rect = make_rect(
            cell.left + self.container.widget.cu(4.0),
            cell.top + (item_height - icon_size) / 2,
            cell.left + self.container.widget.cu(4.0) + icon_size,
            cell.top + (item_height + icon_size) / 2,
        );
        let icon_alpha = app.resolved_personalization().icon_opacity.clamp(0.0, 1.0);
        if let Some(bitmap) = app.get_or_create_d2d_bitmap(&target, icon_bitmap) {
            // SAFETY: plain D2D bitmap draw.
            unsafe {
                target.DrawBitmap(
                    &bitmap,
                    Some(&rect_f(&icon_rect)),
                    icon_alpha,
                    windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                )
            };
        } else {
            app.draw_placeholder_icon(&target, sys_icon_index, icon_rect, icon_alpha);
        }
        self.draw_list_item_title(context, cell, icon_rect, name);
    }

    /// Legacy `DrawPrivacyPlaceholder`.
    pub fn draw_privacy_placeholder(
        &self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        name: &str,
        is_directory: bool,
        show_label: bool,
    ) {
        let Some(app) = self.container.widget.app_ref() else {
            return;
        };
        if is_rect_empty_rect(&rect) {
            return;
        }
        let _ = name;
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let label = l10n::tr(if is_directory {
            "widget.base.folder_type"
        } else {
            "widget.base.file_type"
        });
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;

        if width > height * 2 {
            let icon_size = self
                .container
                .widget
                .cu(32.0)
                .min((height - self.container.widget.cu(4.0)).max(1))
                .max(1);
            let icon_rect = make_rect(
                rect.left + self.container.widget.cu(4.0),
                rect.top + (height - icon_size) / 2,
                rect.left + self.container.widget.cu(4.0) + icon_size,
                rect.top + (height + icon_size) / 2,
            );
            app.draw_privacy_fa_icon(&target, icon_rect, is_directory);
            if show_label {
                self.draw_list_item_title(context, rect, icon_rect, &label);
            }
            return;
        }

        let layout_scale = app.item_layout_scale(rect);
        let regular_layout_threshold = (50.0 * layout_scale).round() as i32;
        if height >= regular_layout_threshold {
            let icon_rect = app.item_icon_rect(rect);
            app.draw_privacy_fa_icon(&target, icon_rect, is_directory);
            if show_label {
                app.draw_item_text(
                    &target,
                    rect,
                    &label,
                    false,
                    1.0,
                    app.is_light_content_theme(),
                );
            }
            return;
        }

        if !show_label {
            let icon_size = (width - self.container.widget.cu(4.0))
                .min(height - self.container.widget.cu(4.0))
                .max(1);
            let icon_rect = make_rect(
                rect.left + (width - icon_size) / 2,
                rect.top + (height - icon_size) / 2,
                rect.left + (width + icon_size) / 2,
                rect.top + (height + icon_size) / 2,
            );
            app.draw_privacy_fa_icon(&target, icon_rect, is_directory);
            return;
        }

        let title_height = self.container.widget.cu(14.0).min(height / 3).max(1);
        let icon_size = (width - self.container.widget.cu(4.0))
            .max(1)
            .min((height - title_height - self.container.widget.cu(2.0)).max(1));
        let icon_top = rect.top
            + (height - title_height - icon_size - self.container.widget.cu(2.0)).max(0) / 2;
        let icon_rect = make_rect(
            rect.left + (width - icon_size) / 2,
            icon_top,
            rect.left + (width + icon_size) / 2,
            icon_top + icon_size,
        );
        app.draw_privacy_fa_icon(&target, icon_rect, is_directory);

        let title_rect = make_rect(
            rect.left + self.container.widget.cu(1.0),
            icon_rect.bottom + self.container.widget.cu(2.0),
            rect.right - self.container.widget.cu(1.0),
            rect.bottom,
        );
        let light = app.is_light_content_theme();
        let title_format = if light {
            self.container.widget.cu_text_format_weight(
                12.0,
                windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_LIGHT,
                true,
            )
        } else {
            self.container.widget.cu_text_format(12.0, false, true)
        }
        .or_else(|| app.fallback_list_item_text_format());
        app.draw_d2d_text(
            &target,
            &label,
            title_rect,
            title_format.as_ref(),
            if light {
                color(0.0, 0.0, 0.0, 0.88)
            } else {
                color(1.0, 1.0, 1.0, 0.88)
            },
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
    }
}

impl Item for ScrollingItemWidget {
    fn kind(&self) -> crate::core::item::ItemKind {
        crate::core::item::ItemKind::Widget
    }

    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        self.container.widget.data()
    }

    fn title(&self) -> String {
        Item::title(&self.container.widget)
    }

    fn path(&self) -> String {
        String::new()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        Item::bounds(&self.container.widget)
    }

    fn set_bounds(&mut self, bounds: RECT) {
        Item::set_bounds(&mut self.container.widget, bounds);
    }

    fn is_selected(&self) -> bool {
        Item::is_selected(&self.container.widget)
    }

    fn set_selected(&mut self, selected: bool) {
        Item::set_selected(&mut self.container.widget, selected);
    }

    fn container(&self) -> Option<ContainerPtr> {
        None
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        Item::draw(&mut self.container.widget, context, rect, state);
    }

    fn create_data_object(&mut self) -> Option<windows::Win32::System::Com::IDataObject> {
        None
    }
}

/// One concrete widget instance produced by [`create_widget`].
///
/// The legacy factory returned `std::unique_ptr<Widget>`; the Rust port keeps
/// the same polymorphic role with an enum so `LuaScript` (which is not a
/// container) can live alongside the list containers.
pub enum WidgetInstance {
    /// Collection widget.
    Collection(crate::widgets::collection::Collection),
    /// Collection group widget.
    CollectionGroup(crate::widgets::collection_group::CollectionGroup),
    /// File group widget.
    FileGroup(crate::widgets::file_group::FileGroup),
    /// File categories widget.
    FileCategories(crate::widgets::file_categories::FileCategories),
    /// Folder mapping widget.
    FolderMapping(crate::widgets::folder_mapping::FolderMapping),
    /// Lua script widget.
    LuaScript(crate::widgets::lua_script::LuaScript),
    /// Page guide widget.
    Guide(crate::widgets::guide_widget::GuideWidget),
}

impl WidgetInstance {
    /// Item view of this widget, at a stable address.
    pub fn item_ptr(&mut self) -> *mut dyn Item {
        match self {
            Self::Collection(widget) => widget as *mut _ as *mut dyn Item,
            Self::CollectionGroup(widget) => widget as *mut _ as *mut dyn Item,
            Self::FileGroup(widget) => widget as *mut _ as *mut dyn Item,
            Self::FileCategories(widget) => widget as *mut _ as *mut dyn Item,
            Self::FolderMapping(widget) => widget as *mut _ as *mut dyn Item,
            Self::LuaScript(widget) => widget as *mut _ as *mut dyn Item,
            Self::Guide(widget) => widget as *mut _ as *mut dyn Item,
        }
    }

    /// Shared widget-container view, or `None` for `LuaScript`.
    #[must_use]
    pub fn widget_container_ref(&self) -> Option<&WidgetContainer> {
        match self {
            Self::Collection(widget) => Some(&widget.scrolling.container),
            Self::CollectionGroup(widget) => Some(&widget.scrolling.container),
            Self::FileGroup(widget) => Some(&widget.scrolling.container),
            Self::FileCategories(widget) => Some(&widget.scrolling.container),
            Self::FolderMapping(widget) => Some(&widget.scrolling.container),
            Self::Guide(widget) => Some(&widget.container),
            Self::LuaScript(_) => None,
        }
    }

    /// Mutable widget-container view, or `None` for `LuaScript`.
    pub fn widget_container_mut(&mut self) -> Option<&mut WidgetContainer> {
        match self {
            Self::Collection(widget) => Some(&mut widget.scrolling.container),
            Self::CollectionGroup(widget) => Some(&mut widget.scrolling.container),
            Self::FileGroup(widget) => Some(&mut widget.scrolling.container),
            Self::FileCategories(widget) => Some(&mut widget.scrolling.container),
            Self::FolderMapping(widget) => Some(&mut widget.scrolling.container),
            Self::Guide(widget) => Some(&mut widget.container),
            Self::LuaScript(_) => None,
        }
    }

    /// Container view, or `None` for widgets that are not list containers.
    pub fn container_ptr(&mut self) -> Option<ContainerPtr> {
        match self {
            Self::Collection(widget) => {
                let container: &mut dyn Container = widget;
                Some(container as *mut dyn Container)
            }
            Self::CollectionGroup(widget) => {
                let container: &mut dyn Container = widget;
                Some(container as *mut dyn Container)
            }
            Self::FileGroup(widget) => {
                let container: &mut dyn Container = widget;
                Some(container as *mut dyn Container)
            }
            Self::FileCategories(widget) => {
                let container: &mut dyn Container = widget;
                Some(container as *mut dyn Container)
            }
            Self::FolderMapping(widget) => {
                let container: &mut dyn Container = widget;
                Some(container as *mut dyn Container)
            }
            Self::Guide(widget) => {
                let container: &mut dyn Container = widget;
                Some(container as *mut dyn Container)
            }
            Self::LuaScript(_) => None,
        }
    }

    /// Legacy `Widget::DrawPreview` / `WidgetContainer::DrawPreview`.
    pub fn draw_preview(
        &mut self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        options: &WidgetRenderOptions,
    ) {
        if let Self::LuaScript(widget) = self {
            widget.draw_script_preview(context, frame, options);
            return;
        }
        if let Some(container) = self.widget_container_mut() {
            container
                .widget
                .set_render_options(Some(options as *const WidgetRenderOptions));
            container.set_hosted_frame(Some(frame));
        }
        if let Some(container) = self.container_ptr() {
            // SAFETY: the container belongs to this instance and stays alive
            // for the duration of the call.
            unsafe { (&mut *container).draw_chrome(context, options.pointer) };
        }
        if let Some(container) = self.widget_container_mut() {
            container.set_hosted_frame(None);
            container.widget.set_render_options(None);
        }
    }
}

impl Item for WidgetInstance {
    fn kind(&self) -> crate::core::item::ItemKind {
        match self {
            Self::Collection(widget) => Item::kind(widget),
            Self::CollectionGroup(widget) => Item::kind(widget),
            Self::FileGroup(widget) => Item::kind(widget),
            Self::FileCategories(widget) => Item::kind(widget),
            Self::FolderMapping(widget) => Item::kind(widget),
            Self::LuaScript(widget) => Item::kind(widget),
            Self::Guide(widget) => Item::kind(widget),
        }
    }

    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        match self {
            Self::Collection(widget) => Item::widget_data(widget),
            Self::CollectionGroup(widget) => Item::widget_data(widget),
            Self::FileGroup(widget) => Item::widget_data(widget),
            Self::FileCategories(widget) => Item::widget_data(widget),
            Self::FolderMapping(widget) => Item::widget_data(widget),
            Self::LuaScript(widget) => Item::widget_data(widget),
            Self::Guide(widget) => Item::widget_data(widget),
        }
    }

    fn title(&self) -> String {
        match self {
            Self::Collection(widget) => Item::title(widget),
            Self::CollectionGroup(widget) => Item::title(widget),
            Self::FileGroup(widget) => Item::title(widget),
            Self::FileCategories(widget) => Item::title(widget),
            Self::FolderMapping(widget) => Item::title(widget),
            Self::LuaScript(widget) => Item::title(widget),
            Self::Guide(widget) => Item::title(widget),
        }
    }

    fn path(&self) -> String {
        match self {
            Self::Collection(widget) => Item::path(widget),
            Self::CollectionGroup(widget) => Item::path(widget),
            Self::FileGroup(widget) => Item::path(widget),
            Self::FileCategories(widget) => Item::path(widget),
            Self::FolderMapping(widget) => Item::path(widget),
            Self::LuaScript(widget) => Item::path(widget),
            Self::Guide(widget) => Item::path(widget),
        }
    }

    fn icon_bitmap(&self) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
        match self {
            Self::Collection(widget) => Item::icon_bitmap(widget),
            Self::CollectionGroup(widget) => Item::icon_bitmap(widget),
            Self::FileGroup(widget) => Item::icon_bitmap(widget),
            Self::FileCategories(widget) => Item::icon_bitmap(widget),
            Self::FolderMapping(widget) => Item::icon_bitmap(widget),
            Self::LuaScript(widget) => Item::icon_bitmap(widget),
            Self::Guide(widget) => Item::icon_bitmap(widget),
        }
    }

    fn bounds(&self) -> RECT {
        match self {
            Self::Collection(widget) => Item::bounds(widget),
            Self::CollectionGroup(widget) => Item::bounds(widget),
            Self::FileGroup(widget) => Item::bounds(widget),
            Self::FileCategories(widget) => Item::bounds(widget),
            Self::FolderMapping(widget) => Item::bounds(widget),
            Self::LuaScript(widget) => Item::bounds(widget),
            Self::Guide(widget) => Item::bounds(widget),
        }
    }

    fn set_bounds(&mut self, bounds: RECT) {
        match self {
            Self::Collection(widget) => Item::set_bounds(widget, bounds),
            Self::CollectionGroup(widget) => Item::set_bounds(widget, bounds),
            Self::FileGroup(widget) => Item::set_bounds(widget, bounds),
            Self::FileCategories(widget) => Item::set_bounds(widget, bounds),
            Self::FolderMapping(widget) => Item::set_bounds(widget, bounds),
            Self::LuaScript(widget) => Item::set_bounds(widget, bounds),
            Self::Guide(widget) => Item::set_bounds(widget, bounds),
        }
    }

    fn is_selected(&self) -> bool {
        match self {
            Self::Collection(widget) => Item::is_selected(widget),
            Self::CollectionGroup(widget) => Item::is_selected(widget),
            Self::FileGroup(widget) => Item::is_selected(widget),
            Self::FileCategories(widget) => Item::is_selected(widget),
            Self::FolderMapping(widget) => Item::is_selected(widget),
            Self::LuaScript(widget) => Item::is_selected(widget),
            Self::Guide(widget) => Item::is_selected(widget),
        }
    }

    fn set_selected(&mut self, selected: bool) {
        match self {
            Self::Collection(widget) => Item::set_selected(widget, selected),
            Self::CollectionGroup(widget) => Item::set_selected(widget, selected),
            Self::FileGroup(widget) => Item::set_selected(widget, selected),
            Self::FileCategories(widget) => Item::set_selected(widget, selected),
            Self::FolderMapping(widget) => Item::set_selected(widget, selected),
            Self::LuaScript(widget) => Item::set_selected(widget, selected),
            Self::Guide(widget) => Item::set_selected(widget, selected),
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        match self {
            Self::Collection(widget) => Item::container(widget),
            Self::CollectionGroup(widget) => Item::container(widget),
            Self::FileGroup(widget) => Item::container(widget),
            Self::FileCategories(widget) => Item::container(widget),
            Self::FolderMapping(widget) => Item::container(widget),
            Self::LuaScript(widget) => Item::container(widget),
            Self::Guide(widget) => Item::container(widget),
        }
    }

    fn draw(
        &mut self,
        context: &windows::Win32::Graphics::Direct2D::ID2D1RenderTarget,
        rect: RECT,
        state: i32,
    ) {
        match self {
            Self::Collection(widget) => Item::draw(widget, context, rect, state),
            Self::CollectionGroup(widget) => Item::draw(widget, context, rect, state),
            Self::FileGroup(widget) => Item::draw(widget, context, rect, state),
            Self::FileCategories(widget) => Item::draw(widget, context, rect, state),
            Self::FolderMapping(widget) => Item::draw(widget, context, rect, state),
            Self::LuaScript(widget) => Item::draw(widget, context, rect, state),
            Self::Guide(widget) => Item::draw(widget, context, rect, state),
        }
    }

    fn create_data_object(&mut self) -> Option<windows::Win32::System::Com::IDataObject> {
        match self {
            Self::Collection(widget) => Item::create_data_object(widget),
            Self::CollectionGroup(widget) => Item::create_data_object(widget),
            Self::FileGroup(widget) => Item::create_data_object(widget),
            Self::FileCategories(widget) => Item::create_data_object(widget),
            Self::FolderMapping(widget) => Item::create_data_object(widget),
            Self::LuaScript(widget) => Item::create_data_object(widget),
            Self::Guide(widget) => Item::create_data_object(widget),
        }
    }
}

/// Legacy `CreateWidget` factory.
#[must_use]
pub fn create_widget(
    data: Option<*mut DesktopWidget>,
    app: Option<WidgetAppPtr>,
) -> Option<Box<WidgetInstance>> {
    let data = data?;
    // SAFETY: the desktop model owns the widget data.
    let widget_type = unsafe { (*data).widget_type };
    let instance = match widget_type {
        DesktopWidgetType::Collection => {
            WidgetInstance::Collection(crate::widgets::collection::Collection::new(Some(data), app))
        }
        DesktopWidgetType::CollectionGroup => WidgetInstance::CollectionGroup(
            crate::widgets::collection_group::CollectionGroup::new(Some(data), app),
        ),
        DesktopWidgetType::FileGroup => {
            WidgetInstance::FileGroup(crate::widgets::file_group::FileGroup::new(Some(data), app))
        }
        DesktopWidgetType::FileCategories => WidgetInstance::FileCategories(
            crate::widgets::file_categories::FileCategories::new(Some(data), app),
        ),
        DesktopWidgetType::FolderMapping => WidgetInstance::FolderMapping(
            crate::widgets::folder_mapping::FolderMapping::new(Some(data), app),
        ),
        DesktopWidgetType::LuaScript => {
            WidgetInstance::LuaScript(crate::widgets::lua_script::LuaScript::new(Some(data), app))
        }
        DesktopWidgetType::Guide => WidgetInstance::Guide(
            crate::widgets::guide_widget::GuideWidget::new(Some(data), app),
        ),
        DesktopWidgetType::Count => return None,
    };
    Some(Box::new(instance))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::container::Container;
    use crate::core::slot_contract::SlotSurfaceKind;
    use crate::types::DesktopWidget;

    fn test_widget() -> DesktopWidget {
        let mut data = DesktopWidget::new();
        data.bounds = make_rect(100, 100, 300, 240);
        data
    }

    fn data_ptr(data: &mut DesktopWidget) -> Option<*mut DesktopWidget> {
        Some(&mut *data as *mut DesktopWidget)
    }

    struct TestParent {
        cache: SlotCache,
    }

    impl Container for TestParent {
        fn title(&self) -> String {
            "test".to_owned()
        }
        fn slot_surface_kind(&self) -> SlotSurfaceKind {
            SlotSurfaceKind::Collection
        }
        fn slot_cache(&mut self) -> &mut SlotCache {
            &mut self.cache
        }
        fn slot_cache_ref(&self) -> &SlotCache {
            &self.cache
        }
        fn build_slots(&mut self) -> Vec<Slot> {
            Vec::new()
        }
        fn on_items_dropped(
            &mut self,
            _: &[*mut dyn Item],
            _: ContainerPtr,
            _: *mut Slot,
            _: HitRegion,
            _: i32,
        ) {
        }
        fn bounds(&self) -> RECT {
            RECT::default()
        }
    }

    fn test_parent() -> TestParent {
        TestParent {
            cache: SlotCache::new(),
        }
    }

    #[test]
    fn frame_and_chrome_geometry_without_app() {
        let mut data = test_widget();
        let container = WidgetContainer::new(data_ptr(&mut data), None);
        let frame = container.frame_rect();
        assert_eq!(frame, make_rect(104, 104, 296, 236));
        let body = container.body_rect();
        assert_eq!(body, make_rect(104, 104, 296, 214));
        let handle = container.move_handle_rect();
        assert_eq!(handle, make_rect(108, 210, 292, 234));
        let resize = container.resize_handle_rect();
        assert_eq!(resize, make_rect(268, 210, 292, 234));
        let title = container.title_rect();
        assert_eq!(title, make_rect(112, 212, 266, 232));
    }

    #[test]
    fn hit_test_distinguishes_handle_content_and_outside() {
        let mut data = test_widget();
        let container = WidgetContainer::new(data_ptr(&mut data), None);
        assert_eq!(
            container.hit_test_widget(POINT { x: 280, y: 220 }),
            WidgetHit::ResizeHandle
        );
        assert_eq!(
            container.hit_test_widget(POINT { x: 140, y: 220 }),
            WidgetHit::MoveHandle
        );
        assert_eq!(
            container.hit_test_widget(POINT { x: 140, y: 140 }),
            WidgetHit::Content
        );
        assert_eq!(
            container.hit_test_widget(POINT { x: 50, y: 50 }),
            WidgetHit::None
        );
    }

    #[test]
    fn widget_slots_are_row_major_and_clipped() {
        let mut parent = test_parent();
        let parent_ptr: ContainerPtr = &mut parent;
        let body = make_rect(0, 0, 300, 100);
        let slots = build_widget_slots(parent_ptr, body, 4, 100, 50, false, false, &|_| None);
        assert_eq!(slots.len(), 4);
        assert_eq!(slots[0].bounds(), make_rect(0, 0, 100, 50));
        assert_eq!(slots[1].bounds(), make_rect(100, 0, 200, 50));
        assert_eq!(slots[2].bounds(), make_rect(200, 0, 300, 50));
        assert_eq!(slots[3].bounds(), make_rect(0, 50, 100, 100));
    }

    #[test]
    fn trailing_empty_slot_is_appended() {
        let mut parent = test_parent();
        let parent_ptr: ContainerPtr = &mut parent;
        let slots = build_widget_slots(
            parent_ptr,
            make_rect(0, 0, 100, 200),
            1,
            100,
            50,
            true,
            true,
            &|_| None,
        );
        assert_eq!(slots.len(), 2);
        assert!(slots[1].is_empty());
        assert_eq!(slots[1].index(), 1);
    }

    #[test]
    fn drop_insert_index_respects_sort_after() {
        assert_eq!(
            WidgetContainer::drop_insert_index(Some(1), HitRegion::SortAfter, 4),
            2
        );
        assert_eq!(
            WidgetContainer::drop_insert_index(Some(1), HitRegion::SortBefore, 4),
            1
        );
        assert_eq!(
            WidgetContainer::drop_insert_index(None, HitRegion::None, 4),
            4
        );
    }

    #[test]
    fn create_widget_maps_every_widget_type() {
        use crate::types::DesktopWidgetType;
        assert!(create_widget(None, None).is_none());
        let mut data = test_widget();
        data.widget_type = DesktopWidgetType::Count;
        assert!(create_widget(data_ptr(&mut data), None).is_none());

        let mut container_types = [
            DesktopWidgetType::Collection,
            DesktopWidgetType::CollectionGroup,
            DesktopWidgetType::FileGroup,
            DesktopWidgetType::FileCategories,
            DesktopWidgetType::FolderMapping,
            DesktopWidgetType::Guide,
        ];
        let mut data = test_widget();
        for widget_type in &mut container_types {
            data.widget_type = *widget_type;
            let mut widget = create_widget(data_ptr(&mut data), None).expect("created");
            assert!(widget.container_ptr().is_some());
            assert_eq!(Item::title(&*widget), data.title);
        }

        let mut data = test_widget();
        data.widget_type = DesktopWidgetType::LuaScript;
        let mut widget = create_widget(data_ptr(&mut data), None).expect("created");
        assert!(widget.container_ptr().is_none());
    }

    #[test]
    fn search_text_editing_matches_legacy_offsets() {
        let mut widget = ScrollingItemWidget::new(None, None);
        widget.set_search_text("abcd");
        assert_eq!(widget.search_cursor_position(), 4);
        widget.set_search_cursor_position(2);
        widget.backspace_search_text();
        assert_eq!(widget.search_text(), "acd");
        assert_eq!(widget.search_cursor_position(), 1);
        widget.set_search_cursor_position(1);
        widget.delete_search_text();
        assert_eq!(widget.search_text(), "ad");
        assert_eq!(widget.search_cursor_position(), 1);
        widget.move_cursor_end(false);
        assert_eq!(widget.search_cursor_position(), 2);
        widget.move_cursor_home(true);
        assert_eq!(widget.search_cursor_position(), 0);
        assert_eq!(widget.search_selection_anchor(), 2);
    }

    #[test]
    fn selection_and_composition_build_the_display_text() {
        let mut widget = ScrollingItemWidget::new(None, None);
        widget.set_search_text("ab");
        widget.set_search_focused(true);
        widget.set_search_editing_state(2, 1, "X", 1);
        let (display, cursor, start, length) = widget.search_display_text();
        assert_eq!(display, "aX");
        assert_eq!(cursor, 2);
        assert_eq!(start, 1);
        assert_eq!(length, 1);
        widget.commit_search_composition("YZ");
        assert_eq!(widget.search_text(), "aYZ");
        assert_eq!(widget.search_cursor_position(), 3);
    }

    #[test]
    fn appending_char_replaces_the_selection() {
        let mut widget = ScrollingItemWidget::new(None, None);
        widget.set_search_text("abcd");
        widget.set_search_editing_state(3, 1, "", 0);
        widget.append_search_char('Z');
        assert_eq!(widget.search_text(), "aZd");
        assert_eq!(widget.search_cursor_position(), 2);
    }
}
