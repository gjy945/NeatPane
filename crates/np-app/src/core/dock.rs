//! Port of the legacy `src/core/dock.cpp` / `dock.h`.
//!
//! One `DockContainer` exists per visible dock surface; every instance shares
//! the app-owned `DockEntry` list and the running/frequent item projections.
//! The legacy `DesktopApp` calls are expressed through [`DockHost`] so the
//! container stays independent from the app translation unit.

use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use windows::core::w;
use windows::core::Interface;
use windows::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1DeviceContext, ID2D1Layer, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_LIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows_numerics::{Matrix3x2, Vector2};

use crate::constants::{
    DESKTOP_ICON_CLSID_RECYCLE_BIN, DOCK_HANDOFF_DWELL_DELAY_MS, GRID_MARGIN_X, GRID_MARGIN_Y,
    ICON_SIZE,
};
use crate::core::container::{Container, ContainerPtr, SlotCache};
use crate::core::item::{Item, ItemKind};
use crate::core::slot::{HitRegion, Slot};
use crate::dock_drop_rules::should_draw_sortable_insertion_indicator;
use crate::dock_folder_rules::{
    edge_attached_trailing_reserve, folder_axis_start_before_search, group_insert_range,
    scrollable_extent_for_layout, InsertRange,
};
use crate::dock_magnification::{
    anchor_tooltip_bounds, axis_shift_for_distance, expand_focus_retention_bounds,
    expand_interaction_bounds, expand_perpendicular_bounds, extend_panel_along_dock_axis,
    fit_overflow_viewport_to_fixed_visuals, growth_for_scale, has_crossed_focus_switch_boundary,
    magnify_rect, move_overflow_viewport_with_scrollable_visuals, resolve_focus_interaction_bounds,
    scale_for_axis_distance,
};
use crate::dock_settings::{clamp_dock_scale, DockPosition, DockSettings};
use crate::item_location::FolderTarget;
use crate::l10n;
use crate::personalization::PersonalizationSettings;
use crate::types::{DesktopWidgetType, DockEntry, DockEntryType, GridPage};
use crate::utils::{is_rect_empty_rect, make_rect, to_upper_invariant};
use crate::widget_spacing_rules::effective_component_edge_gap;

/// Non-owning pointer to a [`DockHost`].
pub type DockHostPtr = *mut (dyn DockHost + 'static);

/// One running application projected into the Dock.
#[derive(Debug, Default)]
pub struct DockRunningAppInfo {
    /// Stable identity key.
    pub identity_key: String,
    /// Window title.
    pub title: String,
    /// Executable path.
    pub executable_path: String,
    /// Application user model id.
    pub app_user_model_id: String,
    /// Representative window.
    pub window: HWND,
    /// Cached icon bitmap.
    pub icon_bitmap: Option<MutexBitmap>,
    /// Cached icon size.
    pub icon_bitmap_size: SIZE,
    /// Whether every window is minimized.
    pub minimized: bool,
    /// Whether the app owns the foreground window.
    pub foreground: bool,
    /// Selection flag (never set for running items).
    pub selected: bool,
}

/// Bitmap handle wrapper used by the running-app projection.
#[derive(Debug)]
pub struct MutexBitmap {
    /// GDI bitmap handle.
    pub handle: HBITMAP,
}

/// How a Dock entry's window is currently presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockWindowVisualState {
    /// Not running.
    #[default]
    Closed,
    /// Running in the background.
    Running,
    /// Running and foreground.
    Foreground,
    /// Running but every window is minimized.
    Minimized,
}

/// Application services used by [`DockContainer`].
///
/// Every method has a neutral default so unit tests can instantiate the
/// container without a `DesktopApp`; the app implementation overrides each
/// hook with the behaviour of the corresponding legacy member.
#[allow(clippy::too_many_arguments)]
pub trait DockHost {
    // ---- Dock model -----------------------------------------------------
    /// Current Dock settings.
    fn dock_settings(&self) -> &DockSettings {
        static DEFAULT: OnceLock<DockSettings> = OnceLock::new();
        DEFAULT.get_or_init(DockSettings::default)
    }
    /// Number of unpinned running applications.
    fn dock_running_app_count(&self) -> usize {
        0
    }
    /// Running application title.
    fn dock_running_app_title(&self, _index: usize) -> String {
        String::new()
    }
    /// Running application executable path.
    fn dock_running_app_path(&self, _index: usize) -> String {
        String::new()
    }
    /// Running application icon.
    fn dock_running_app_icon(&self, _index: usize) -> Option<HBITMAP> {
        None
    }
    /// Running application identity key.
    fn dock_running_app_identity_key(&self, _index: usize) -> String {
        String::new()
    }
    /// Legacy `DockRunningItem::SetSelected` clears the flag unconditionally.
    fn clear_dock_running_app_selection(&self, _index: usize) {}
    /// Draws one running application.
    fn draw_dock_running_app(
        &self,
        _context: &ID2D1DeviceContext,
        _index: usize,
        _rect: RECT,
        _state: i32,
    ) {
    }

    /// Number of shared Dock entries.
    fn dock_entry_count(&self) -> usize {
        0
    }
    /// Snapshot of one shared Dock entry.
    fn dock_entry_at(&self, _index: usize) -> Option<DockEntry> {
        None
    }
    /// Borrowed view of one shared Dock entry for hot draw paths.
    fn dock_entry_ref(&self, _index: usize) -> Option<&DockEntry> {
        None
    }
    /// Replaces the selection flag of one entry.
    fn set_dock_entry_selected(&self, _index: usize, _selected: bool) {}
    /// Number of main (sortable) entries.
    fn dock_main_entry_count(&self) -> usize {
        0
    }
    /// Number of folder entries.
    fn dock_folder_entry_count(&self) -> usize {
        0
    }
    /// Frequent item indices projected as extra Dock items.
    fn frequent_dock_item_indices(&self) -> Vec<usize> {
        Vec::new()
    }
    /// Whether the entry points at the recycle bin.
    fn is_recycle_bin_dock_entry(&self, _entry: &DockEntry) -> bool {
        false
    }
    /// Whether the entry points at a folder mapping or directory.
    fn is_folder_dock_entry(&self, _entry: &DockEntry) -> bool {
        false
    }
    /// Resolves a folder entry's target.
    fn resolve_dock_folder_target(&self, _entry: &DockEntry) -> FolderTarget {
        FolderTarget::default()
    }
    /// Draws one shared Dock entry.
    fn draw_dock_entry(
        &self,
        _context: &ID2D1DeviceContext,
        _entry: &DockEntry,
        _rect: RECT,
        _state: i32,
    ) {
    }

    // ---- Desktop items --------------------------------------------------
    /// Desktop item index for a layout key.
    fn find_item_index_by_key(&self, _key: &str) -> Option<usize> {
        None
    }
    /// Number of desktop items.
    fn desktop_item_count(&self) -> usize {
        0
    }
    /// Desktop item display name.
    fn desktop_item_name(&self, _index: usize) -> String {
        String::new()
    }
    /// Desktop item parsing name.
    fn desktop_item_path(&self, _index: usize) -> String {
        String::new()
    }
    /// Desktop item icon.
    fn desktop_item_icon(&self, _index: usize) -> Option<HBITMAP> {
        None
    }
    /// Desktop item layout key.
    fn desktop_item_layout_key(&self, _index: usize) -> String {
        String::new()
    }
    /// Desktop item selection flag.
    fn desktop_item_selected(&self, _index: usize) -> bool {
        false
    }
    /// Replaces the desktop item selection flag.
    fn set_desktop_item_selected(&self, _index: usize, _selected: bool) {}
    /// Visual state of the desktop item's window.
    fn dock_window_visual_state(&self, _item_index: usize) -> DockWindowVisualState {
        DockWindowVisualState::Closed
    }
    /// Creates a shell data object for one desktop item.
    fn desktop_icon_data_object(
        &self,
        _index: usize,
        _container: Option<ContainerPtr>,
    ) -> Option<IDataObject> {
        None
    }

    // ---- Widgets --------------------------------------------------------
    /// Title of the widget with the given id.
    fn widget_title(&self, _id: &str) -> Option<String> {
        None
    }
    /// Index of the widget with the given id.
    fn find_widget_index_by_id(&self, _id: &str) -> Option<usize> {
        None
    }
    /// Type of the widget at an index.
    fn widget_type(&self, _index: usize) -> Option<DesktopWidgetType> {
        None
    }

    // ---- Drag session ---------------------------------------------------
    /// Whether an internal drag session is active.
    fn drag_session_active(&self) -> bool {
        false
    }
    /// Items captured by the drag session.
    fn drag_session_items(&self) -> Vec<*mut dyn Item> {
        Vec::new()
    }
    /// Whether the drag session's source container is the dock.
    fn drag_session_source_is_dock(&self) -> bool {
        false
    }
    /// Whether the captured source list contains widgets.
    fn drag_session_source_list_has_widgets(&self) -> bool {
        false
    }
    /// Whether an external drag is active.
    fn external_drag_active(&self) -> bool {
        false
    }
    /// Whether the active external drag contains only folders.
    fn external_drag_folders_only(&self) -> bool {
        false
    }
    /// Whether the current widget gesture is a move.
    fn widget_action_is_move(&self) -> bool {
        false
    }
    /// Widget index captured on mouse down.
    fn mouse_down_widget_index(&self) -> Option<usize> {
        None
    }
    /// Runs the shared Dock drop pipeline.
    fn commit_dock_drop(
        &self,
        _source_items: &[*mut dyn Item],
        _origin: ContainerPtr,
        _target: ContainerPtr,
        _insert_index: usize,
        _mods: i32,
    ) {
    }

    // ---- Folder handoff dwell ------------------------------------------
    /// Open folder popup source id (uppercased entry reference).
    fn dock_folder_popup_source_id(&self) -> Option<String> {
        None
    }
    /// Starts a fresh hover dwell for the slot.
    fn begin_dock_handoff_dwell(&self, _slot_index: usize) {}
    /// Clears the hover dwell and kills its timer.
    fn reset_dock_handoff_dwell(&self) {}
    /// Slot index currently tracked by the dwell.
    fn dock_handoff_dwell_index(&self) -> usize {
        usize::MAX
    }
    /// Whether the dwell already fired.
    fn dock_handoff_dwell_ready(&self) -> bool {
        false
    }
    /// Milliseconds elapsed since the dwell started.
    fn dock_handoff_dwell_elapsed_ms(&self) -> u32 {
        0
    }
    /// Marks the dwell as fired.
    fn mark_dock_handoff_dwell_ready(&self) {}

    // ---- Grid services --------------------------------------------------
    /// Grid page under a point.
    fn grid_page_from_point(&self, _pt: POINT) -> Option<GridPage> {
        None
    }
    /// Item icon size of a grid page.
    fn grid_page_item_icon_size(&self, _page: &GridPage) -> i32 {
        ICON_SIZE
    }
    /// Dock item icon size for the grid page under `pt`, without cloning the page.
    fn dock_item_icon_size_at(&self, _pt: POINT) -> i32 {
        ICON_SIZE
    }
    /// Dock edge margin for the grid page under `pt`, without cloning the page.
    fn dock_edge_margin_at(&self, _pt: POINT, vertical: bool) -> i32 {
        effective_component_edge_gap(
            if vertical {
                GRID_MARGIN_X
            } else {
                GRID_MARGIN_Y
            },
            0,
            1.0,
            self.component_spacing_scale(),
        )
    }
    /// Bounds of the first grid page containing `pt`.
    fn dock_grid_page_bounds_containing(&self, pt: POINT) -> Option<RECT> {
        self.grid_pages()
            .into_iter()
            .find(|page| pt_in_rect(&page.bounds, pt))
            .map(|page| page.bounds)
    }
    /// Component edge margin of a grid page.
    fn component_edge_margin(&self, _page: &GridPage, vertical: bool) -> i32 {
        effective_component_edge_gap(
            if vertical {
                GRID_MARGIN_X
            } else {
                GRID_MARGIN_Y
            },
            0,
            1.0,
            self.component_spacing_scale(),
        )
    }
    /// Component spacing scale.
    fn component_spacing_scale(&self) -> f32 {
        1.0
    }
    /// Current grid pages.
    fn grid_pages(&self) -> Vec<GridPage> {
        Vec::new()
    }

    // ---- Drawing / theme ------------------------------------------------
    /// DWrite factory.
    fn dwrite_factory(&self) -> Option<IDWriteFactory> {
        None
    }
    /// Whether the light content theme is active.
    fn is_light_content_theme(&self) -> bool {
        false
    }
    /// Last known mouse position.
    fn last_mouse_point(&self) -> POINT {
        POINT { x: 0, y: 0 }
    }
    /// Personalization from the settings window, when it exists.
    fn settings_personalization(&self) -> Option<PersonalizationSettings> {
        None
    }
    /// Whether the dock being drawn is the floating surface.
    fn is_rendering_floating_dock(&self) -> bool {
        false
    }
    /// Personalization used while drawing a floating dock.
    fn floating_dock_personalization(&self) -> Option<PersonalizationSettings> {
        None
    }
    /// Personalization loaded from disk when no live source exists.
    fn default_personalization(&self) -> PersonalizationSettings {
        PersonalizationSettings::default()
    }
    /// Resolved personalization (settings window, floating dock, disk).
    fn resolved_personalization(&self) -> PersonalizationSettings {
        self.settings_personalization()
            .or_else(|| self.floating_dock_personalization())
            .unwrap_or_else(|| self.default_personalization())
    }
    /// Draws the shared widget panel background.
    fn draw_widget_panel_background(
        &self,
        _context: &ID2D1DeviceContext,
        _frame: RECT,
        _radius: f32,
        _fill: D2D1_COLOR_F,
        _border: D2D1_COLOR_F,
        _selected: bool,
        _stroke_width: f32,
        _appearance: Option<&PersonalizationSettings>,
        _register_backdrop: bool,
    ) {
    }
    /// Draws the glass border; returns whether it was drawn.
    fn draw_glass_border(
        &self,
        _context: &ID2D1DeviceContext,
        _frame: RECT,
        _radius: f32,
        _color: D2D1_COLOR_F,
        _width: f32,
    ) -> bool {
        false
    }
    /// Draws the circular Dock control background.
    fn draw_dock_control_background(
        &self,
        _context: &ID2D1DeviceContext,
        _rect: RECT,
        _state: i32,
        _force_white_style: bool,
    ) {
    }
    /// Draws a rounded rectangle.
    fn draw_d2d_rounded_rectangle(
        &self,
        _context: &ID2D1DeviceContext,
        _rect: RECT,
        _radius: f32,
        _fill: D2D1_COLOR_F,
        _stroke: D2D1_COLOR_F,
    ) {
    }
    /// Draws a rounded rectangle with an explicit stroke width.
    fn draw_d2d_rounded_rectangle_stroke(
        &self,
        _context: &ID2D1DeviceContext,
        _rect: RECT,
        _radius: f32,
        _fill: D2D1_COLOR_F,
        _stroke: D2D1_COLOR_F,
        _width: f32,
    ) {
    }
    /// Draws centered, single-line tooltip text.
    fn draw_d2d_text_ellipsis(
        &self,
        _context: &ID2D1DeviceContext,
        _text: &str,
        _rect: RECT,
        _format: Option<&IDWriteTextFormat>,
        _color: D2D1_COLOR_F,
        _text_alignment: DWRITE_TEXT_ALIGNMENT,
        _paragraph_alignment: DWRITE_PARAGRAPH_ALIGNMENT,
        _single_line: bool,
    ) {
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

fn rounded_rect(rect: RECT, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect_f(&rect),
        radiusX: radius,
        radiusY: radius,
    }
}

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

fn equal_rect(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn inflate_rect(rect: &mut RECT, dx: i32, dy: i32) {
    rect.left -= dx;
    rect.top -= dy;
    rect.right += dx;
    rect.bottom += dy;
}

fn intersects(a: &RECT, b: &RECT) -> bool {
    a.left.max(b.left) < a.right.min(b.right) && a.top.max(b.top) < a.bottom.min(b.bottom)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Legacy `DockRunningItem`.
pub struct DockRunningItem {
    host: Option<DockHostPtr>,
    container: Option<ContainerPtr>,
    running_index: usize,
    bounds: RECT,
}

impl DockRunningItem {
    /// Creates the adapter over one running application.
    #[must_use]
    pub fn new(
        host: Option<DockHostPtr>,
        container: Option<ContainerPtr>,
        running_index: usize,
    ) -> Self {
        Self {
            host,
            container,
            running_index,
            bounds: RECT::default(),
        }
    }

    /// Running application index.
    #[must_use]
    pub fn running_index(&self) -> usize {
        self.running_index
    }

    fn host_ref(&self) -> Option<&'static dyn DockHost> {
        // SAFETY: the app owns every dock container and outlives it.
        self.host.map(|host| unsafe { &*host })
    }
}

impl Item for DockRunningItem {
    fn kind(&self) -> ItemKind {
        ItemKind::DockRunning
    }

    fn title(&self) -> String {
        self.host_ref().map_or_else(String::new, |host| {
            host.dock_running_app_title(self.running_index)
        })
    }

    fn path(&self) -> String {
        self.host_ref().map_or_else(String::new, |host| {
            host.dock_running_app_path(self.running_index)
        })
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        self.host_ref()
            .and_then(|host| host.dock_running_app_icon(self.running_index))
    }

    fn bounds(&self) -> RECT {
        self.bounds
    }

    fn set_bounds(&mut self, bounds: RECT) {
        self.bounds = bounds;
    }

    fn is_selected(&self) -> bool {
        false
    }

    fn set_selected(&mut self, _selected: bool) {
        if let Some(host) = self.host_ref() {
            host.clear_dock_running_app_selection(self.running_index);
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        self.container
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        let Some(host) = self.host_ref() else {
            return;
        };
        let Ok(device) = context.cast::<ID2D1DeviceContext>() else {
            return;
        };
        host.draw_dock_running_app(&device, self.running_index, rect, state);
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

impl DockRunningItem {
    /// Legacy `GetIdentityKey`.
    #[must_use]
    pub fn identity_key(&self) -> String {
        self.host_ref().map_or_else(String::new, |host| {
            host.dock_running_app_identity_key(self.running_index)
        })
    }
}

/// Legacy `DockFrequentItem`.
pub struct DockFrequentItem {
    host: Option<DockHostPtr>,
    container: Option<ContainerPtr>,
    item_index: usize,
    bounds: RECT,
}

impl DockFrequentItem {
    /// Creates the adapter over one frequent desktop item.
    #[must_use]
    pub fn new(
        host: Option<DockHostPtr>,
        container: Option<ContainerPtr>,
        item_index: usize,
    ) -> Self {
        Self {
            host,
            container,
            item_index,
            bounds: RECT::default(),
        }
    }

    /// Desktop item index.
    #[must_use]
    pub fn item_index(&self) -> usize {
        self.item_index
    }

    fn host_ref(&self) -> Option<&'static dyn DockHost> {
        // SAFETY: the app owns every dock container and outlives it.
        self.host.map(|host| unsafe { &*host })
    }
}

impl Item for DockFrequentItem {
    fn kind(&self) -> ItemKind {
        ItemKind::DockFrequent
    }

    fn title(&self) -> String {
        self.host_ref()
            .map_or_else(String::new, |host| host.desktop_item_name(self.item_index))
    }

    fn path(&self) -> String {
        self.host_ref()
            .map_or_else(String::new, |host| host.desktop_item_path(self.item_index))
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        self.host_ref()
            .and_then(|host| host.desktop_item_icon(self.item_index))
    }

    fn bounds(&self) -> RECT {
        self.bounds
    }

    fn set_bounds(&mut self, bounds: RECT) {
        self.bounds = bounds;
    }

    fn is_selected(&self) -> bool {
        let Some(host) = self.host_ref() else {
            return false;
        };
        host.desktop_item_selected(self.item_index)
            && host.dock_window_visual_state(self.item_index) == DockWindowVisualState::Closed
    }

    fn set_selected(&mut self, selected: bool) {
        let Some(host) = self.host_ref() else {
            return;
        };
        host.set_desktop_item_selected(
            self.item_index,
            selected
                && host.dock_window_visual_state(self.item_index) == DockWindowVisualState::Closed,
        );
    }

    fn container(&self) -> Option<ContainerPtr> {
        self.container
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        let Some(host) = self.host_ref() else {
            return;
        };
        let Ok(device) = context.cast::<ID2D1DeviceContext>() else {
            return;
        };
        let entry = DockEntry {
            entry_type: DockEntryType::DesktopItem,
            reference: host.desktop_item_layout_key(self.item_index),
            keep_on_desktop: true,
            ..Default::default()
        };
        host.draw_dock_entry(&device, &entry, rect, state);
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        self.host_ref()
            .and_then(|host| host.desktop_icon_data_object(self.item_index, self.container))
    }
}

/// Legacy `DockEntryItem`.
pub struct DockEntryItem {
    host: Option<DockHostPtr>,
    container: Option<ContainerPtr>,
    entry_index: usize,
    bounds: RECT,
}

impl DockEntryItem {
    /// Creates the adapter over one shared Dock entry.
    #[must_use]
    pub fn new(
        host: Option<DockHostPtr>,
        container: Option<ContainerPtr>,
        entry_index: usize,
    ) -> Self {
        Self {
            host,
            container,
            entry_index,
            bounds: RECT::default(),
        }
    }

    /// Entry index.
    #[must_use]
    pub fn entry_index(&self) -> usize {
        self.entry_index
    }

    fn entry(&self) -> Option<&'static DockEntry> {
        self.host_ref()
            .and_then(|host| host.dock_entry_ref(self.entry_index))
    }

    fn host_ref(&self) -> Option<&'static dyn DockHost> {
        // SAFETY: the app owns every dock container and outlives it.
        self.host.map(|host| unsafe { &*host })
    }

    /// Legacy `GetEntryType`.
    #[must_use]
    pub fn entry_type(&self) -> DockEntryType {
        self.entry()
            .map_or(DockEntryType::DesktopItem, |entry| entry.entry_type)
    }

    /// Legacy `GetReference`.
    #[must_use]
    pub fn reference(&self) -> String {
        self.entry()
            .map_or_else(String::new, |entry| entry.reference.clone())
    }
}

impl Item for DockEntryItem {
    fn kind(&self) -> ItemKind {
        ItemKind::DockEntry
    }

    fn title(&self) -> String {
        let Some(host) = self.host_ref() else {
            return String::new();
        };
        let Some(entry) = self.entry() else {
            return String::new();
        };
        if entry.entry_type == DockEntryType::DesktopItem {
            let index = host.find_item_index_by_key(&entry.reference);
            return index.map_or_else(String::new, |index| host.desktop_item_name(index));
        }
        host.widget_title(&entry.reference)
            .unwrap_or_else(|| l10n::tr("widget.collection"))
    }

    fn path(&self) -> String {
        let Some(host) = self.host_ref() else {
            return String::new();
        };
        let Some(entry) = self.entry() else {
            return String::new();
        };
        if host.is_folder_dock_entry(entry) {
            let target = host.resolve_dock_folder_target(entry);
            return if target.available {
                target.path
            } else {
                String::new()
            };
        }
        if entry.entry_type != DockEntryType::DesktopItem {
            return String::new();
        }
        host.find_item_index_by_key(&entry.reference)
            .map_or_else(String::new, |index| host.desktop_item_path(index))
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        let host = self.host_ref()?;
        let entry = self.entry()?;
        if entry.entry_type != DockEntryType::DesktopItem {
            return None;
        }
        host.find_item_index_by_key(&entry.reference)
            .and_then(|index| host.desktop_item_icon(index))
    }

    fn bounds(&self) -> RECT {
        self.bounds
    }

    fn set_bounds(&mut self, bounds: RECT) {
        self.bounds = bounds;
    }

    fn is_selected(&self) -> bool {
        let Some(host) = self.host_ref() else {
            return false;
        };
        let Some(entry) = self.entry() else {
            return false;
        };
        if !entry.selected {
            return false;
        }
        if entry.entry_type == DockEntryType::DesktopItem {
            if let Some(index) = host.find_item_index_by_key(&entry.reference) {
                if host.dock_window_visual_state(index) != DockWindowVisualState::Closed {
                    return false;
                }
            }
        }
        true
    }

    fn set_selected(&mut self, selected: bool) {
        let Some(host) = self.host_ref() else {
            return;
        };
        if selected {
            if let Some(entry) = self.entry() {
                if entry.entry_type == DockEntryType::DesktopItem {
                    if let Some(index) = host.find_item_index_by_key(&entry.reference) {
                        if host.dock_window_visual_state(index) != DockWindowVisualState::Closed {
                            host.set_dock_entry_selected(self.entry_index, false);
                            return;
                        }
                    }
                }
            }
        }
        host.set_dock_entry_selected(self.entry_index, selected);
    }

    fn container(&self) -> Option<ContainerPtr> {
        self.container
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        let Some(host) = self.host_ref() else {
            return;
        };
        let Some(entry) = self.entry() else {
            return;
        };
        let Ok(device) = context.cast::<ID2D1DeviceContext>() else {
            return;
        };
        host.draw_dock_entry(&device, entry, rect, state);
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        let host = self.host_ref()?;
        let entry = self.entry()?;
        if entry.entry_type != DockEntryType::DesktopItem {
            return None;
        }
        let index = host.find_item_index_by_key(&entry.reference)?;
        host.desktop_icon_data_object(index, self.container)
    }
}
/// Legacy `DockContainer::MagnificationZone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum MagnificationZone {
    #[default]
    None,
    Leading,
    Trailing,
}

/// One monitor-edge Dock surface.
#[allow(clippy::vec_box)]
pub struct DockContainer {
    host: Option<DockHostPtr>,
    entries: Option<*mut Vec<DockEntry>>,
    area: RECT,
    cache: SlotCache,
    entry_items: Vec<Box<DockEntryItem>>,
    running_items: Vec<Box<DockRunningItem>>,
    frequent_items: Vec<Box<DockFrequentItem>>,
    entry_group_count_generation: Cell<u64>,
    main_entry_count: Cell<usize>,
    folder_entry_count: Cell<usize>,
    scroll_offset: i32,
    hovered_title_bounds_cache_text: String,
    hovered_title_bounds_cache_anchor: RECT,
    hovered_title_bounds_cache: RECT,
    hovered_title_bounds_cache_position: i32,
    hovered_title_bounds_cache_light_theme: bool,
    magnification_focus_rect: RECT,
    magnification_focus_cache: Option<MagnificationFocusCache>,
    tooltip_text_format_light: Option<IDWriteTextFormat>,
    tooltip_text_format_dark: Option<IDWriteTextFormat>,
}

/// Last resolved magnification focus keyed by the inputs that can change it.
#[derive(Debug, Clone, Copy)]
struct MagnificationFocusCache {
    pointer_x: i32,
    pointer_y: i32,
    slots_generation: u64,
    scroll_offset: i32,
    position: i32,
    edge_attached: bool,
    item_pitch: i32,
    item_icon_size: i32,
    focus: RECT,
}

impl DockContainer {
    /// Creates the container over the shared entry list and the monitor area.
    #[must_use]
    pub fn new(
        host: Option<DockHostPtr>,
        entries: Option<*mut Vec<DockEntry>>,
        area: RECT,
    ) -> Self {
        Self {
            host,
            entries,
            area,
            cache: SlotCache::new(),
            entry_items: Vec::new(),
            running_items: Vec::new(),
            frequent_items: Vec::new(),
            entry_group_count_generation: Cell::new(0),
            main_entry_count: Cell::new(0),
            folder_entry_count: Cell::new(0),
            scroll_offset: 0,
            hovered_title_bounds_cache_text: String::new(),
            hovered_title_bounds_cache_anchor: RECT::default(),
            hovered_title_bounds_cache: RECT::default(),
            hovered_title_bounds_cache_position: -1,
            hovered_title_bounds_cache_light_theme: false,
            magnification_focus_rect: RECT::default(),
            magnification_focus_cache: None,
            tooltip_text_format_light: None,
            tooltip_text_format_dark: None,
        }
    }

    fn host_ref(&self) -> Option<&'static dyn DockHost> {
        // SAFETY: the app owns every dock container and outlives it.
        self.host.map(|host| unsafe { &*host })
    }

    fn entries_ref(&self) -> &[DockEntry] {
        match self.entries {
            Some(entries) if !entries.is_null() => {
                // SAFETY: the app owns the shared entry list.
                unsafe { &*entries }
            }
            _ => &[],
        }
    }

    fn settings(&self) -> &crate::dock_settings::DockSettings {
        static DEFAULT: std::sync::OnceLock<crate::dock_settings::DockSettings> =
            std::sync::OnceLock::new();
        self.host_ref().map_or_else(
            || DEFAULT.get_or_init(crate::dock_settings::DockSettings::default),
            |host| host.dock_settings(),
        )
    }

    fn slot_len(&self) -> usize {
        self.cache.slots().len()
    }

    fn slot_bounds(&self, index: usize) -> Option<RECT> {
        self.cache.slots().get(index).map(Slot::bounds)
    }

    fn slot_item(&self, index: usize) -> Option<*mut dyn Item> {
        self.cache.slots().get(index).and_then(Slot::item)
    }

    fn slot_ptr(&self, index: usize) -> Option<*mut Slot> {
        self.cache
            .slots()
            .get(index)
            .map(|slot| slot as *const Slot as *mut Slot)
    }

    /// Legacy `GetDesktopItemVisualRect`.
    #[must_use]
    pub fn get_desktop_item_visual_rect(&mut self, item_index: usize, pointer: POINT) -> RECT {
        let _ = self.slots();
        let Some(host) = self.host_ref() else {
            return RECT::default();
        };
        for item in &self.entry_items {
            if item.entry_type() != crate::types::DockEntryType::DesktopItem {
                continue;
            }
            if host.find_item_index_by_key(&item.reference()) != Some(item_index) {
                continue;
            }
            let bounds = item.bounds();
            return self.get_element_visual_rect(bounds, pointer);
        }
        for item in &self.frequent_items {
            if item.item_index() == item_index {
                let bounds = item.bounds();
                return self.get_element_visual_rect(bounds, pointer);
            }
        }
        RECT::default()
    }

    fn is_vertical(&self) -> bool {
        matches!(
            self.settings().position,
            DockPosition::Left | DockPosition::Right
        )
    }

    fn is_edge_attached(&self) -> bool {
        self.settings().edge_attached
    }

    fn refresh_entry_group_counts(&self) {
        let generation = self.cache.generation();
        if self.entry_group_count_generation.get() == generation {
            return;
        }
        self.main_entry_count
            .set(self.host_ref().map_or(0, DockHost::dock_main_entry_count));
        self.folder_entry_count
            .set(self.host_ref().map_or(0, DockHost::dock_folder_entry_count));
        self.entry_group_count_generation.set(generation);
    }

    fn sortable_entry_count(&self) -> usize {
        self.refresh_entry_group_counts();
        self.main_entry_count.get()
    }

    fn folder_entry_count(&self) -> usize {
        self.refresh_entry_group_counts();
        self.folder_entry_count.get()
    }

    fn folder_entry_begin(&self) -> usize {
        self.sortable_entry_count()
    }

    fn has_only_recycle_bin_drag_source(&self) -> bool {
        let Some(host) = self.host_ref() else {
            return false;
        };
        let source_items = host.drag_session_items();
        if source_items.is_empty() {
            return false;
        }
        source_items.iter().all(|&source| {
            if source.is_null() {
                return false;
            }
            // SAFETY: item pointers are owned by the desktop model.
            let item = unsafe { &*source };
            if item.kind() == crate::core::item::ItemKind::DesktopIcon {
                let icon = source as *mut crate::core::item::DesktopIcon;
                // SAFETY: kind checked above.
                let desktop_item = unsafe { (*icon).desktop_item() };
                if desktop_item.is_null() {
                    return false;
                }
                // SAFETY: the desktop model owns the item.
                let clsid = unsafe { &(*desktop_item).desktop_icon_clsid };
                return clsid.eq_ignore_ascii_case(DESKTOP_ICON_CLSID_RECYCLE_BIN);
            }
            if item.kind() == crate::core::item::ItemKind::DockEntry {
                let entry_item = source as *mut DockEntryItem;
                // SAFETY: kind checked above.
                let index = unsafe { (*entry_item).entry_index() };
                return host
                    .dock_entry_at(index)
                    .is_some_and(|entry| host.is_recycle_bin_dock_entry(&entry));
            }
            false
        })
    }

    fn has_only_folder_drag_source(&self) -> bool {
        let Some(host) = self.host_ref() else {
            return false;
        };
        let source_items = host.drag_session_items();
        if source_items.is_empty() {
            if host.external_drag_folders_only() {
                return true;
            }
            return host.widget_action_is_move()
                && host.mouse_down_widget_index().is_some_and(|index| {
                    host.widget_type(index) == Some(crate::types::DesktopWidgetType::FolderMapping)
                });
        }
        source_items.iter().all(|&source| {
            if source.is_null() {
                return false;
            }
            // SAFETY: item pointers are owned by the desktop model.
            let item = unsafe { &*source };
            match item.kind() {
                crate::core::item::ItemKind::DockEntry => {
                    let entry_item = source as *mut DockEntryItem;
                    // SAFETY: kind checked above.
                    let index = unsafe { (*entry_item).entry_index() };
                    host.dock_entry_at(index)
                        .is_some_and(|entry| host.is_folder_dock_entry(&entry))
                }
                crate::core::item::ItemKind::Widget => item.widget_data().is_some_and(|data| {
                    // SAFETY: the desktop model owns the widget data.
                    unsafe { (*data).widget_type == crate::types::DesktopWidgetType::FolderMapping }
                }),
                crate::core::item::ItemKind::FileGroupEntry => {
                    let group_entry = source as *mut crate::widgets::file_group::FileGroupEntryItem;
                    // SAFETY: kind checked above.
                    let widget_id = unsafe { (*group_entry).child_widget_id() };
                    host.find_widget_index_by_id(&widget_id)
                        .is_some_and(|index| {
                            host.widget_type(index)
                                == Some(crate::types::DesktopWidgetType::FolderMapping)
                        })
                }
                crate::core::item::ItemKind::DesktopIcon => {
                    let icon = source as *mut crate::core::item::DesktopIcon;
                    // SAFETY: kind checked above.
                    let desktop_item = unsafe { (*icon).desktop_item() };
                    if desktop_item.is_null() {
                        return false;
                    }
                    // SAFETY: the desktop model owns the item.
                    let item = unsafe { &*desktop_item };
                    let reference = if item.layout_key.is_empty() {
                        item.parsing_name.clone()
                    } else {
                        item.layout_key.clone()
                    };
                    let probe = DockEntry {
                        entry_type: crate::types::DockEntryType::DesktopItem,
                        reference,
                        keep_on_desktop: true,
                        ..Default::default()
                    };
                    host.resolve_dock_folder_target(&probe).kind
                        != crate::item_location::FolderTargetKind::None
                }
                _ => false,
            }
        })
    }

    fn item_icon_size(&self) -> i32 {
        let Some(host) = self.host_ref() else {
            return crate::constants::ICON_SIZE;
        };
        let center = POINT {
            x: (self.area.left + self.area.right) / 2,
            y: (self.area.top + self.area.bottom) / 2,
        };
        let base_icon_size = host.dock_item_icon_size_at(center);
        (base_icon_size as f32 * clamp_dock_scale(self.settings().thickness_scale))
            .round()
            .max(1.0) as i32
    }

    fn item_pitch(&self) -> i32 {
        (self.item_icon_size() + self.scaled_spacing()).max(1)
    }

    fn scaled_spacing(&self) -> i32 {
        (crate::constants::DOCK_SPACING as f32 * clamp_dock_scale(self.settings().thickness_scale))
            .round()
            .max(1.0) as i32
    }

    fn scaled_separator_gap(&self) -> i32 {
        ((crate::constants::DOCK_SEPARATOR_GAP as f32)
            * clamp_dock_scale(self.settings().thickness_scale))
        .round()
        .max(1.0) as i32
    }

    fn edge_margin(&self) -> i32 {
        if let Some(host) = self.host_ref() {
            let center = POINT {
                x: (self.area.left + self.area.right) / 2,
                y: (self.area.top + self.area.bottom) / 2,
            };
            return host.dock_edge_margin_at(center, self.is_vertical());
        }
        crate::widget_spacing_rules::effective_component_edge_gap(
            if self.is_vertical() {
                crate::constants::GRID_MARGIN_X
            } else {
                crate::constants::GRID_MARGIN_Y
            },
            0,
            1.0,
            1.0,
        )
    }

    fn insertion_style(&self) -> crate::core::container::BarStyle {
        if self.is_vertical() {
            crate::core::container::BarStyle::HBar
        } else {
            crate::core::container::BarStyle::VBar
        }
    }

    /// Legacy `Capacity`; a Dock is unbounded.
    #[must_use]
    pub fn capacity(&self) -> usize {
        usize::MAX
    }

    /// Legacy `HasCapacity`.
    #[must_use]
    pub fn has_capacity(&self, additional: usize) -> bool {
        if self.entries.is_none() {
            return false;
        }
        additional <= self.capacity().saturating_sub(self.entries_ref().len())
    }

    /// Dock panel bounds for the shared entry list.
    #[must_use]
    pub fn get_bounds(&self) -> RECT {
        let count = self.entries_ref().len();
        let running_count = self.host_ref().map_or(0, DockHost::dock_running_app_count);
        let frequent_count = self
            .host_ref()
            .map_or(0, |host| host.frequent_dock_item_indices().len());
        let fixed_count = self.sortable_entry_count();
        let show_windows_button = self.settings().show_windows_button;
        let non_empty_group_count = i32::from(fixed_count > 0)
            + i32::from(running_count > 0)
            + i32::from(frequent_count > 0);
        let separator_count = non_empty_group_count + i32::from(show_windows_button);
        let vertical = self.is_vertical();
        let icon_size = self.item_icon_size();
        let slot_length = self.item_pitch();
        let spacing = self.scaled_spacing();
        let separator_gap = self.scaled_separator_gap();
        let desired_length =
            (count + running_count + frequent_count + usize::from(show_windows_button)) as i32
                * slot_length
                + spacing
                + separator_count * separator_gap;
        let area_width = (self.area.right - self.area.left).max(1);
        let area_height = (self.area.bottom - self.area.top).max(1);
        let max_length = (if vertical { area_height } else { area_width } - spacing * 2).max(1);
        let length = desired_length.min(max_length);
        let desired_thickness = icon_size + spacing * 2;
        let thickness = desired_thickness.min(if vertical { area_width } else { area_height });
        if self.is_edge_attached() {
            return match self.settings().position {
                DockPosition::Top => make_rect(
                    self.area.left,
                    self.area.top,
                    self.area.right,
                    self.area.top + thickness,
                ),
                DockPosition::Left => make_rect(
                    self.area.left,
                    self.area.top,
                    self.area.left + thickness,
                    self.area.bottom,
                ),
                DockPosition::Right => make_rect(
                    self.area.right - thickness,
                    self.area.top,
                    self.area.right,
                    self.area.bottom,
                ),
                DockPosition::Bottom => make_rect(
                    self.area.left,
                    self.area.bottom - thickness,
                    self.area.right,
                    self.area.bottom,
                ),
            };
        }
        let edge_distance = self.edge_margin();
        let inner_gap = 0;
        if vertical {
            let left = if self.settings().position == DockPosition::Left {
                self.area.left + edge_distance
            } else {
                self.area.left + inner_gap
            };
            let top = self.area.top + (area_height - length) / 2;
            return make_rect(left, top, left + thickness, top + length);
        }
        let left = self.area.left + (area_width - length) / 2;
        let top = if self.settings().position == DockPosition::Top {
            self.area.top + edge_distance
        } else {
            self.area.top + inner_gap
        };
        make_rect(left, top, left + length, top + thickness)
    }

    fn visit_leading_magnification_rects(&self, mut visit: impl FnMut(RECT)) {
        let windows_button = self.get_windows_button_rect();
        if !is_rect_empty_rect(&windows_button) {
            visit(windows_button);
        }
        let fixed_count = self.sortable_entry_count();
        for index in 0..fixed_count {
            if let Some(bounds) = self.slot_bounds(index) {
                if !is_rect_empty_rect(&bounds) {
                    visit(bounds);
                }
            }
        }
        for item in &self.running_items {
            let bounds = item.bounds();
            if !is_rect_empty_rect(&bounds) {
                visit(bounds);
            }
        }
        for item in &self.frequent_items {
            let bounds = item.bounds();
            if !is_rect_empty_rect(&bounds) {
                visit(bounds);
            }
        }
    }

    fn visit_trailing_magnification_rects(&self, mut visit: impl FnMut(RECT)) {
        let folder_begin = self.folder_entry_begin();
        let folder_end = folder_begin + self.folder_entry_count();
        for index in folder_begin..folder_end {
            if let Some(bounds) = self.slot_bounds(index) {
                if !is_rect_empty_rect(&bounds) {
                    visit(bounds);
                }
            }
        }
        let count = self.entries_ref().len();
        if count > 0
            && self.host_ref().is_some_and(|host| {
                self.entries_ref()
                    .last()
                    .is_some_and(|entry| host.is_recycle_bin_dock_entry(entry))
            })
        {
            if let Some(recycle_bin) = self.slot_bounds(count - 1) {
                if !is_rect_empty_rect(&recycle_bin) {
                    visit(recycle_bin);
                }
            }
        }
    }

    fn get_leading_magnification_rects(&self) -> Vec<RECT> {
        let mut candidates = Vec::new();
        self.visit_leading_magnification_rects(|bounds| candidates.push(bounds));
        candidates
    }

    fn get_trailing_magnification_rects(&self) -> Vec<RECT> {
        let mut candidates = Vec::new();
        self.visit_trailing_magnification_rects(|bounds| candidates.push(bounds));
        candidates
    }

    fn get_magnification_zone(&self, base_rect: &RECT) -> MagnificationZone {
        let mut found_leading = false;
        self.visit_leading_magnification_rects(|candidate| {
            if equal_rect(&candidate, base_rect) {
                found_leading = true;
            }
        });
        if found_leading {
            return MagnificationZone::Leading;
        }
        let mut found_trailing = false;
        self.visit_trailing_magnification_rects(|candidate| {
            if equal_rect(&candidate, base_rect) {
                found_trailing = true;
            }
        });
        if found_trailing {
            MagnificationZone::Trailing
        } else {
            MagnificationZone::None
        }
    }

    fn get_element_base_rects(&self) -> Vec<RECT> {
        let mut candidates = self.get_leading_magnification_rects();
        candidates.extend(self.get_trailing_magnification_rects());
        candidates
    }

    fn center_distance_squared(rect: &RECT, pt: POINT) -> i64 {
        let dx = i64::from(pt.x) - (i64::from(rect.left) + i64::from(rect.right)) / 2;
        let dy = i64::from(pt.y) - (i64::from(rect.top) + i64::from(rect.bottom)) / 2;
        dx * dx + dy * dy
    }

    fn resolve_magnification_focus_rect(&mut self, pointer: POINT) -> RECT {
        let Some(host) = self.host_ref() else {
            return RECT::default();
        };
        if host.drag_session_active() {
            self.magnification_focus_rect = RECT::default();
            self.magnification_focus_cache = None;
            return RECT::default();
        }
        let position = self.settings().position as i32;
        let edge_attached = self.is_edge_attached();
        let item_pitch = self.item_pitch();
        let item_icon_size = self.item_icon_size();
        let slots_generation = self.cache.generation();
        let scroll_offset = self.scroll_offset;
        if let Some(cached) = self.magnification_focus_cache {
            if cached.pointer_x == pointer.x
                && cached.pointer_y == pointer.y
                && cached.slots_generation == slots_generation
                && cached.scroll_offset == scroll_offset
                && cached.position == position
                && cached.edge_attached == edge_attached
                && cached.item_pitch == item_pitch
                && cached.item_icon_size == item_icon_size
            {
                self.magnification_focus_rect = cached.focus;
                return cached.focus;
            }
        }

        let candidates = self.get_element_base_rects();
        let previous = candidates
            .iter()
            .position(|candidate| equal_rect(candidate, &self.magnification_focus_rect));
        let magnification_active = previous.is_some();

        let resolve_raw_focus = |this: &mut Self| -> RECT {
            let mut best = RECT::default();
            let mut best_distance = i64::MAX;
            for candidate in &candidates {
                if !pt_in_rect(candidate, pointer) {
                    continue;
                }
                let distance = Self::center_distance_squared(candidate, pointer);
                if distance < best_distance {
                    best = *candidate;
                    best_distance = distance;
                }
            }
            if !is_rect_empty_rect(&best) {
                return best;
            }

            let separator_hover_bounds = resolve_focus_interaction_bounds(
                this.get_bounds(),
                this.settings().position,
                this.item_icon_size(),
                magnification_active,
            );
            if pt_in_rect(&separator_hover_bounds, pointer) {
                let mut nearest = RECT::default();
                let mut nearest_distance = i64::MAX;
                let mut nearest_axis_distance = i32::MAX;
                for candidate in &candidates {
                    let candidate_axis_center = if this.is_vertical() {
                        (candidate.top + candidate.bottom) / 2
                    } else {
                        (candidate.left + candidate.right) / 2
                    };
                    let axis_distance = candidate_axis_center
                        .saturating_sub(if this.is_vertical() {
                            pointer.y
                        } else {
                            pointer.x
                        })
                        .saturating_abs();
                    let distance = Self::center_distance_squared(candidate, pointer);
                    if distance < nearest_distance {
                        nearest = *candidate;
                        nearest_distance = distance;
                        nearest_axis_distance = axis_distance;
                    }
                }
                let separator_reach = this.item_pitch() / 2 + this.scaled_separator_gap();
                if !is_rect_empty_rect(&nearest)
                    && (!this.is_edge_attached() || nearest_axis_distance <= separator_reach)
                {
                    return nearest;
                }
            }

            // The expanded visual bounds are a retention area, not an
            // acquisition area. Entering from the desktop must first reach
            // the base Dock; otherwise icons magnify at a distance.
            if !magnification_active {
                return RECT::default();
            }

            let interactive = expand_interaction_bounds(
                this.get_bounds(),
                this.settings().position,
                this.item_icon_size(),
            );
            if !pt_in_rect(&interactive, pointer) {
                return RECT::default();
            }

            for candidate in &candidates {
                let magnified = magnify_rect(
                    *candidate,
                    this.settings().position,
                    this.get_magnification_scale(*candidate, *candidate, pointer),
                    this.item_icon_size(),
                    this.get_magnification_axis_shift(*candidate, *candidate, pointer),
                );
                if !pt_in_rect(&magnified, pointer) {
                    continue;
                }
                let distance = Self::center_distance_squared(candidate, pointer);
                if distance < best_distance {
                    best = *candidate;
                    best_distance = distance;
                }
            }
            best
        };

        let mut next_focus = resolve_raw_focus(self);
        if let Some(previous_index) = previous {
            let previous_rect = candidates[previous_index];
            if !equal_rect(&next_focus, &previous_rect) {
                if is_rect_empty_rect(&next_focus) {
                    let previous_visual = magnify_rect(
                        previous_rect,
                        self.settings().position,
                        self.get_magnification_scale(previous_rect, previous_rect, pointer),
                        self.item_icon_size(),
                        self.get_magnification_axis_shift(previous_rect, previous_rect, pointer),
                    );
                    let retention = expand_focus_retention_bounds(previous_visual);
                    if pt_in_rect(&retention, pointer) {
                        next_focus = previous_rect;
                    }
                } else {
                    let vertical = self.is_vertical();
                    let previous_center = if vertical {
                        (previous_rect.top + previous_rect.bottom) / 2
                    } else {
                        (previous_rect.left + previous_rect.right) / 2
                    };
                    let next_center = if vertical {
                        (next_focus.top + next_focus.bottom) / 2
                    } else {
                        (next_focus.left + next_focus.right) / 2
                    };
                    let pointer_axis = if vertical { pointer.y } else { pointer.x };
                    if !has_crossed_focus_switch_boundary(
                        previous_center,
                        next_center,
                        pointer_axis,
                        self.item_pitch(),
                    ) {
                        next_focus = previous_rect;
                    }
                }
            }
        }

        self.magnification_focus_rect = next_focus;
        self.magnification_focus_cache = Some(MagnificationFocusCache {
            pointer_x: pointer.x,
            pointer_y: pointer.y,
            slots_generation,
            scroll_offset,
            position,
            edge_attached,
            item_pitch,
            item_icon_size,
            focus: next_focus,
        });
        next_focus
    }

    fn get_magnification_scale(&self, base_rect: RECT, focus_rect: RECT, pointer: POINT) -> f32 {
        if self.host_ref().is_none() || is_rect_empty_rect(&focus_rect) {
            return 1.0;
        }
        if self.is_edge_attached() {
            let base_zone = self.get_magnification_zone(&base_rect);
            let focus_zone = self.get_magnification_zone(&focus_rect);
            if base_zone == MagnificationZone::None || base_zone != focus_zone {
                return 1.0;
            }
        }
        let base_center = if self.is_vertical() {
            (base_rect.top + base_rect.bottom) / 2
        } else {
            (base_rect.left + base_rect.right) / 2
        };
        scale_for_axis_distance(
            base_center.saturating_sub(if self.is_vertical() {
                pointer.y
            } else {
                pointer.x
            }) as f32,
            self.item_pitch(),
        )
    }

    fn get_magnification_axis_shift(
        &self,
        base_rect: RECT,
        focus_rect: RECT,
        pointer: POINT,
    ) -> i32 {
        if self.host_ref().is_none() || is_rect_empty_rect(&focus_rect) {
            return 0;
        }
        if self.is_edge_attached() {
            let base_zone = self.get_magnification_zone(&base_rect);
            let focus_zone = self.get_magnification_zone(&focus_rect);
            if base_zone == MagnificationZone::None || base_zone != focus_zone {
                return 0;
            }
            let pointer_axis = if self.is_vertical() {
                pointer.y
            } else {
                pointer.x
            };
            let pitch = self.item_pitch();
            let base_icon_size = self.item_icon_size();
            let vertical = self.is_vertical();
            let mut base_index: Option<usize> = None;
            let mut growth_before = 0i32;
            let mut growth_after = 0i32;
            let mut current_growth = 0i32;
            let mut candidate_index = 0usize;
            let mut visit = |candidate: RECT| {
                let candidate_center = if vertical {
                    (candidate.top + candidate.bottom) / 2
                } else {
                    (candidate.left + candidate.right) / 2
                };
                let growth = growth_for_scale(
                    scale_for_axis_distance(
                        candidate_center.saturating_sub(pointer_axis) as f32,
                        pitch,
                    ),
                    base_icon_size,
                );
                if base_index.is_none() && equal_rect(&candidate, &base_rect) {
                    base_index = Some(candidate_index);
                    current_growth = growth;
                } else if base_index.is_none() {
                    growth_before += growth;
                } else {
                    growth_after += growth;
                }
                candidate_index += 1;
            };
            if base_zone == MagnificationZone::Leading {
                self.visit_leading_magnification_rects(&mut visit);
            } else {
                self.visit_trailing_magnification_rects(&mut visit);
            }
            if base_index.is_none() {
                return 0;
            }
            return if base_zone == MagnificationZone::Leading {
                growth_before + current_growth / 2
            } else {
                -(growth_after + (current_growth - current_growth / 2))
            };
        }
        let base_center = if self.is_vertical() {
            (base_rect.top + base_rect.bottom) / 2
        } else {
            (base_rect.left + base_rect.right) / 2
        };
        axis_shift_for_distance(
            base_center.saturating_sub(if self.is_vertical() {
                pointer.y
            } else {
                pointer.x
            }),
            self.item_pitch(),
            self.item_icon_size(),
        )
    }

    /// Legacy `GetElementVisualRect`.
    #[must_use]
    pub fn get_element_visual_rect(&mut self, base_rect: RECT, pointer: POINT) -> RECT {
        let Some(host) = self.host_ref() else {
            return base_rect;
        };
        let focus = self.resolve_magnification_focus_rect(pointer);
        magnify_rect(
            base_rect,
            host.dock_settings().position,
            self.get_magnification_scale(base_rect, focus, pointer),
            self.item_icon_size(),
            self.get_magnification_axis_shift(base_rect, focus, pointer),
        )
    }

    /// Legacy `GetVisualPanelBounds`.
    #[must_use]
    pub fn get_visual_panel_bounds(&mut self, pointer: POINT) -> RECT {
        let mut panel = self.get_bounds();
        let Some(host) = self.host_ref() else {
            return panel;
        };
        if host.drag_session_active() {
            return panel;
        }
        let focus = self.resolve_magnification_focus_rect(pointer);
        if is_rect_empty_rect(&focus) {
            return panel;
        }
        for candidate in self.get_element_base_rects() {
            let visual = magnify_rect(
                candidate,
                host.dock_settings().position,
                self.get_magnification_scale(candidate, focus, pointer),
                self.item_icon_size(),
                self.get_magnification_axis_shift(candidate, focus, pointer),
            );
            panel = extend_panel_along_dock_axis(
                panel,
                &visual,
                host.dock_settings().position,
                self.scaled_spacing() / 2,
            );
        }
        panel
    }

    fn tooltip_text_format(
        &mut self,
        factory: &IDWriteFactory,
        light_theme: bool,
    ) -> Option<IDWriteTextFormat> {
        let slot = if light_theme {
            &mut self.tooltip_text_format_light
        } else {
            &mut self.tooltip_text_format_dark
        };
        if slot.is_none() {
            let weight = if light_theme {
                DWRITE_FONT_WEIGHT_LIGHT
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            };
            // SAFETY: plain DWrite format creation.
            let format = unsafe {
                factory.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    13.0,
                    w!("zh-CN"),
                )
            }
            .ok()?;
            // SAFETY: plain DWrite alignment setters.
            unsafe {
                let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
            *slot = Some(format);
        }
        slot.clone()
    }

    fn calculate_title_tooltip_bounds(
        &mut self,
        title: &str,
        hovered_bounds: RECT,
        measurement_format: Option<&IDWriteTextFormat>,
    ) -> RECT {
        let Some(host) = self.host_ref() else {
            return RECT::default();
        };
        if title.is_empty() {
            return RECT::default();
        }
        let Some(factory) = host.dwrite_factory() else {
            return RECT::default();
        };
        let fallback_format;
        let format = if let Some(format) = measurement_format {
            format
        } else {
            fallback_format =
                match self.tooltip_text_format(&factory, host.is_light_content_theme()) {
                    Some(format) => format,
                    None => return RECT::default(),
                };
            &fallback_format
        };
        let title_wide = wide(title);
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: plain DWrite layout creation and metrics.
        if let Ok(layout) = unsafe { factory.CreateTextLayout(&title_wide, format, 240.0, 28.0) } {
            unsafe { layout.GetMetrics(&mut metrics) }.ok();
        }
        let tooltip_width =
            ((metrics.widthIncludingTrailingWhitespace.ceil() as i32) + 20).clamp(48, 260);
        const TOOLTIP_HEIGHT: i32 = 30;
        self.position_title_tooltip_bounds(hovered_bounds, tooltip_width, TOOLTIP_HEIGHT)
    }

    fn position_title_tooltip_bounds(
        &self,
        hovered_bounds: RECT,
        tooltip_width: i32,
        tooltip_height: i32,
    ) -> RECT {
        if self.host_ref().is_none()
            || is_rect_empty_rect(&hovered_bounds)
            || tooltip_width <= 0
            || tooltip_height <= 0
        {
            return RECT::default();
        }
        const TOOLTIP_GAP: i32 = 8;
        let mut tooltip = anchor_tooltip_bounds(
            &hovered_bounds,
            self.settings().position,
            tooltip_width,
            tooltip_height,
            TOOLTIP_GAP,
        );
        let dock_center = POINT {
            x: (hovered_bounds.left + hovered_bounds.right) / 2,
            y: (hovered_bounds.top + hovered_bounds.bottom) / 2,
        };
        let Some(host) = self.host_ref() else {
            return tooltip;
        };
        if let Some(page_bounds) = host.dock_grid_page_bounds_containing(dock_center) {
            let min_left = page_bounds.left + 6;
            let max_left = (page_bounds.right - tooltip_width - 6).max(page_bounds.left + 6);
            let min_top = page_bounds.top + 6;
            let max_top = (page_bounds.bottom - tooltip_height - 6).max(page_bounds.top + 6);
            tooltip.left = tooltip.left.clamp(min_left, max_left);
            tooltip.top = tooltip.top.clamp(min_top, max_top);
            tooltip.right = tooltip.left + tooltip_width;
            tooltip.bottom = tooltip.top + tooltip_height;
        }
        tooltip
    }

    /// Legacy `GetHoveredTitleBounds`.
    #[must_use]
    pub fn get_hovered_title_bounds(&mut self, pointer: POINT) -> RECT {
        let Some(host) = self.host_ref() else {
            return RECT::default();
        };
        if host.drag_session_active() {
            return RECT::default();
        }
        let mut title = String::new();
        let mut base_bounds = RECT::default();
        if let Some(entry) = self.entry_at_point(pointer) {
            // SAFETY: the pointer refers to a Box owned by this container.
            title = unsafe { (&*entry).title() };
            base_bounds = unsafe { (&*entry).bounds() };
        } else if let Some(running) = self.running_item_at_point(pointer) {
            // SAFETY: the pointer refers to a Box owned by this container.
            title = unsafe { (&*running).title() };
            base_bounds = unsafe { (&*running).bounds() };
        } else if let Some(frequent) = self.frequent_item_at_point(pointer) {
            // SAFETY: the pointer refers to a Box owned by this container.
            title = unsafe { (&*frequent).title() };
            base_bounds = unsafe { (&*frequent).bounds() };
        } else if self.is_windows_button_point(pointer) {
            title = l10n::tr("app.dock.start_menu");
            base_bounds = self.get_windows_button_rect();
        }
        if title.is_empty() || is_rect_empty_rect(&base_bounds) {
            return RECT::default();
        }

        let visual_bounds = self.get_element_visual_rect(base_bounds, pointer);
        let position = self.settings().position as i32;
        let light_theme = host.is_light_content_theme();
        let cached_measurement = title == self.hovered_title_bounds_cache_text
            && position == self.hovered_title_bounds_cache_position
            && light_theme == self.hovered_title_bounds_cache_light_theme
            && !is_rect_empty_rect(&self.hovered_title_bounds_cache);
        if cached_measurement {
            if equal_rect(&visual_bounds, &self.hovered_title_bounds_cache_anchor) {
                return self.hovered_title_bounds_cache;
            }
            let tooltip_width =
                self.hovered_title_bounds_cache.right - self.hovered_title_bounds_cache.left;
            let tooltip_height =
                self.hovered_title_bounds_cache.bottom - self.hovered_title_bounds_cache.top;
            self.hovered_title_bounds_cache_anchor = visual_bounds;
            self.hovered_title_bounds_cache =
                self.position_title_tooltip_bounds(visual_bounds, tooltip_width, tooltip_height);
            return self.hovered_title_bounds_cache;
        }

        self.hovered_title_bounds_cache_text = title.clone();
        self.hovered_title_bounds_cache_anchor = visual_bounds;
        self.hovered_title_bounds_cache_position = position;
        self.hovered_title_bounds_cache_light_theme = light_theme;
        self.hovered_title_bounds_cache =
            self.calculate_title_tooltip_bounds(&title, visual_bounds, None);
        self.hovered_title_bounds_cache
    }

    fn is_focused_element_rect(&mut self, base_rect: &RECT, pointer: POINT) -> bool {
        let focus = self.resolve_magnification_focus_rect(pointer);
        if is_rect_empty_rect(&focus) {
            return pt_in_rect(base_rect, pointer);
        }
        if !equal_rect(base_rect, &focus) {
            return false;
        }
        let visual_rect = self.get_element_visual_rect(*base_rect, pointer);
        pt_in_rect(&visual_rect, pointer)
    }

    /// Legacy `ContainsInteractivePoint`.
    #[must_use]
    pub fn contains_interactive_point(&self, pt: POINT) -> bool {
        let bounds = self.get_interactive_bounds();
        pt_in_rect(&bounds, pt)
    }

    /// Legacy `GetInteractiveBounds`.
    #[must_use]
    pub fn get_interactive_bounds(&self) -> RECT {
        let bounds = self.get_bounds();
        let Some(host) = self.host_ref() else {
            return bounds;
        };
        if host.drag_session_active() {
            return bounds;
        }
        expand_interaction_bounds(bounds, host.dock_settings().position, self.item_icon_size())
    }

    fn get_scroll_viewport(&self, bounds: RECT) -> RECT {
        let mut viewport = bounds;
        let half_gap = self.scaled_spacing() / 2;
        let leading_length = if self.settings().show_windows_button {
            self.item_pitch() + self.scaled_separator_gap()
        } else {
            0
        };
        let count = self.entries_ref().len();
        let has_recycle_bin = count > 0
            && self.host_ref().is_some_and(|host| {
                self.entries_ref()
                    .last()
                    .is_some_and(|entry| host.is_recycle_bin_dock_entry(entry))
            });
        let running_count = self.host_ref().map_or(0, DockHost::dock_running_app_count);
        let frequent_count = self
            .host_ref()
            .map_or(0, |host| host.frequent_dock_item_indices().len());
        let has_main_items =
            self.sortable_entry_count() > 0 || running_count > 0 || frequent_count > 0;
        let has_folders = self.folder_entry_count() > 0;
        let trailing_controls = usize::from(has_recycle_bin);
        let trailing_length = if self.is_edge_attached() {
            if !has_folders && trailing_controls == 0 {
                0
            } else {
                i32::try_from(edge_attached_trailing_reserve(
                    self.folder_entry_count(),
                    trailing_controls,
                    has_main_items,
                    self.item_pitch(),
                    self.scaled_separator_gap(),
                ))
                .unwrap_or(i32::MAX)
            }
        } else {
            trailing_controls as i32 * self.item_pitch()
                + if trailing_controls > 0 && has_main_items && !has_folders {
                    self.scaled_separator_gap()
                } else {
                    0
                }
        };
        if self.is_vertical() {
            viewport.top += half_gap + leading_length;
            viewport.bottom -= half_gap + trailing_length;
            viewport.bottom = viewport.top.max(viewport.bottom);
        } else {
            viewport.left += half_gap + leading_length;
            viewport.right -= half_gap + trailing_length;
            viewport.right = viewport.left.max(viewport.right);
        }
        viewport
    }

    fn get_max_scroll_offset(&self, bounds: RECT) -> i32 {
        let fixed_count = self.sortable_entry_count();
        let folder_count = self.folder_entry_count();
        let running_count = self.host_ref().map_or(0, DockHost::dock_running_app_count);
        let frequent_count = self
            .host_ref()
            .map_or(0, |host| host.frequent_dock_item_indices().len());
        let content_extent = scrollable_extent_for_layout(
            self.is_edge_attached(),
            fixed_count,
            running_count,
            frequent_count,
            folder_count,
            self.item_pitch(),
            self.scaled_separator_gap(),
        );
        let viewport = self.get_scroll_viewport(bounds);
        let viewport_extent = if self.is_vertical() {
            (viewport.bottom - viewport.top).max(0)
        } else {
            (viewport.right - viewport.left).max(0)
        };
        i32::try_from((content_extent - i64::from(viewport_extent)).clamp(0, i64::from(i32::MAX)))
            .unwrap_or(i32::MAX)
    }

    fn is_point_in_scroll_viewport(&self, point: POINT) -> bool {
        let mut viewport = self.get_scroll_viewport(self.get_bounds());
        if let Some(host) = self.host_ref() {
            if !host.drag_session_active() {
                viewport = expand_perpendicular_bounds(
                    viewport,
                    host.dock_settings().position,
                    self.item_icon_size(),
                );
            }
        }
        pt_in_rect(&viewport, point)
    }

    /// Legacy `ScrollByWheelDelta`.
    pub fn scroll_by_wheel_delta(&mut self, pointer: POINT, wheel_delta: i32) -> bool {
        let bounds = self.get_bounds();
        if !self.is_point_in_scroll_viewport(pointer) {
            return false;
        }
        let max_offset = self.get_max_scroll_offset(bounds);
        if max_offset <= 0 {
            if self.scroll_offset != 0 {
                self.scroll_offset = 0;
                self.invalidate_slots();
            }
            return false;
        }
        let previous_offset = self.scroll_offset;
        self.scroll_offset = (self.scroll_offset - wheel_delta / 2).clamp(0, max_offset);
        if self.scroll_offset != previous_offset {
            self.invalidate_slots();
        }
        true
    }
}

impl Container for DockContainer {
    fn title(&self) -> String {
        "Dock".to_owned()
    }

    fn slot_surface_kind(&self) -> crate::core::slot_contract::SlotSurfaceKind {
        crate::core::slot_contract::SlotSurfaceKind::Dock
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        self.build_dock_slots()
    }

    fn on_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        self.handle_items_dropped(source_items, origin, target_slot, region, mods);
    }

    fn draw_chrome(
        &mut self,
        context: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
        mouse_pt: POINT,
    ) {
        // Legacy `GetSlots()` rebuilt the slot cache lazily on every read; the
        // renderer reads `slot_bounds`/`slot_item` directly, so rebuild here
        // after running apps or entries invalidated the cache.
        let _ = self.slots();
        self.draw_dock_chrome(context, mouse_pt);
    }

    fn draw_contents(&mut self, context: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext) {
        let _ = self.slots();
        self.draw_dock_contents(context);
    }

    fn bounds(&self) -> RECT {
        self.get_bounds()
    }

    fn insertion_style(&self) -> crate::core::container::BarStyle {
        self.insertion_style()
    }

    fn selected_items(&self) -> Vec<*mut dyn Item> {
        self.get_selected_items()
    }

    fn hit_test_drag(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        self.hit_test_drag_at(pt)
    }

    fn drag_hint(
        &self,
        slot: *mut Slot,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        self.get_drag_hint(slot, region, source_items, origin, mods)
    }

    fn draw_drop_preview(
        &self,
        context: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
        slot: *mut Slot,
        region: HitRegion,
    ) {
        self.draw_drop_preview_at(context, slot, region);
    }
}
fn make_cell(
    vertical: bool,
    bounds: RECT,
    visual_index: usize,
    axis_offset: i32,
    slot_length: i32,
    half_gap: i32,
    scroll_offset: i32,
) -> RECT {
    let offset = i32::try_from(visual_index).unwrap_or(i32::MAX);
    if vertical {
        let top = bounds.top + half_gap + offset.saturating_mul(slot_length) + axis_offset
            - scroll_offset;
        make_rect(bounds.left, top, bounds.right, top + slot_length)
    } else {
        let left = bounds.left + half_gap + offset.saturating_mul(slot_length) + axis_offset
            - scroll_offset;
        make_rect(left, bounds.top, left + slot_length, bounds.bottom)
    }
}

fn make_trailing_cell(
    vertical: bool,
    bounds: RECT,
    trailing_index: usize,
    trailing_control_slots: usize,
    slot_length: i32,
    half_gap: i32,
) -> RECT {
    let remaining =
        i32::try_from(trailing_control_slots.saturating_sub(trailing_index)).unwrap_or(i32::MAX);
    if vertical {
        let top = bounds.bottom - half_gap - remaining.saturating_mul(slot_length);
        make_rect(bounds.left, top, bounds.right, top + slot_length)
    } else {
        let left = bounds.right - half_gap - remaining.saturating_mul(slot_length);
        make_rect(left, bounds.top, left + slot_length, bounds.bottom)
    }
}

impl DockContainer {
    fn build_dock_slots(&mut self) -> Vec<Slot> {
        let mut slots = Vec::new();
        self.entry_items.clear();
        self.running_items.clear();
        self.frequent_items.clear();
        let bounds = self.get_bounds();
        let max_scroll = self.get_max_scroll_offset(bounds);
        self.scroll_offset = self.scroll_offset.clamp(0, max_scroll);
        let count = self.entries_ref().len();
        let fixed_count = self.sortable_entry_count();
        let folder_count = self.folder_entry_count();
        let folder_begin = self.folder_entry_begin();
        let has_recycle_bin = count > 0
            && self.host_ref().is_some_and(|host| {
                self.entries_ref()
                    .last()
                    .is_some_and(|entry| host.is_recycle_bin_dock_entry(entry))
            });
        let running_count = self.host_ref().map_or(0, DockHost::dock_running_app_count);
        let frequent_indices = self
            .host_ref()
            .map_or_else(Vec::new, DockHost::frequent_dock_item_indices);
        let frequent_count = frequent_indices.len();
        let slot_length = self.item_pitch();
        let half_gap = self.scaled_spacing() / 2;
        let separator_gap = self.scaled_separator_gap();
        let show_windows_button = self.settings().show_windows_button;
        let leading_control_slots = usize::from(show_windows_button);
        let leading_control_offset = if show_windows_button {
            separator_gap
        } else {
            0
        };
        let vertical = self.is_vertical();
        let edge_attached = self.is_edge_attached();
        let scroll_offset = self.scroll_offset;

        let mut group_offset = 0;
        if running_count > 0 && fixed_count > 0 {
            group_offset += separator_gap;
        }
        let running_offset = group_offset;
        if frequent_count > 0 && (fixed_count > 0 || running_count > 0) {
            group_offset += separator_gap;
        }
        let frequent_offset = group_offset;
        let has_pre_folder_items = fixed_count > 0 || running_count > 0 || frequent_count > 0;
        let folder_offset = group_offset
            + if folder_count > 0 && has_pre_folder_items {
                separator_gap
            } else {
                0
            };
        let trailing_control_slots = usize::from(has_recycle_bin);

        let cell_for = |visual_index: usize, axis_offset: i32| {
            make_cell(
                vertical,
                bounds,
                visual_index,
                axis_offset,
                slot_length,
                half_gap,
                scroll_offset,
            )
        };
        let trailing_for = |index: usize| {
            make_trailing_cell(
                vertical,
                bounds,
                index,
                trailing_control_slots,
                slot_length,
                half_gap,
            )
        };
        let trailing_anchor_start = if has_recycle_bin {
            let anchor = trailing_for(0);
            if vertical {
                anchor.top
            } else {
                anchor.left
            }
        } else if vertical {
            bounds.bottom - half_gap
        } else {
            bounds.right - half_gap
        };
        let folder_cell = |folder_index: usize| -> RECT {
            if edge_attached {
                let mut cell = bounds;
                if vertical {
                    let top = i32::try_from(folder_axis_start_before_search(
                        i64::from(trailing_anchor_start),
                        folder_count,
                        folder_index,
                        slot_length,
                    ))
                    .unwrap_or(i32::MAX);
                    cell.top = top;
                    cell.bottom = top + slot_length;
                } else {
                    let left = i32::try_from(folder_axis_start_before_search(
                        i64::from(trailing_anchor_start),
                        folder_count,
                        folder_index,
                        slot_length,
                    ))
                    .unwrap_or(i32::MAX);
                    cell.left = left;
                    cell.right = left + slot_length;
                }
                return cell;
            }
            cell_for(
                fixed_count + running_count + frequent_count + folder_index + leading_control_slots,
                folder_offset + leading_control_offset,
            )
        };

        let parent: ContainerPtr = self as *mut DockContainer as ContainerPtr;
        slots.reserve(count + running_count + frequent_count);
        for index in 0..count {
            let cell = if has_recycle_bin && index + 1 == count {
                trailing_for(0)
            } else if index >= folder_begin && index < folder_begin + folder_count {
                folder_cell(index - folder_begin)
            } else {
                cell_for(index + leading_control_slots, leading_control_offset)
            };
            let mut slot = Slot::new(Some(parent), cell, index);
            let mut item = Box::new(DockEntryItem::new(self.host, Some(parent), index));
            item.set_bounds(cell);
            let item_ptr = item.as_mut() as *mut DockEntryItem as *mut dyn Item;
            slot.set_item(Some(item_ptr));
            self.entry_items.push(item);
            slots.push(slot);
        }

        for index in 0..running_count {
            let cell = cell_for(
                fixed_count + index + leading_control_slots,
                running_offset + leading_control_offset,
            );
            let mut slot = Slot::new(Some(parent), cell, count + index);
            let mut item = Box::new(DockRunningItem::new(self.host, Some(parent), index));
            item.set_bounds(cell);
            let item_ptr = item.as_mut() as *mut DockRunningItem as *mut dyn Item;
            slot.set_item(Some(item_ptr));
            self.running_items.push(item);
            slots.push(slot);
        }

        for (index, &item_index) in frequent_indices.iter().enumerate() {
            let cell = cell_for(
                fixed_count + running_count + index + leading_control_slots,
                frequent_offset + leading_control_offset,
            );
            let mut slot = Slot::new(Some(parent), cell, count + running_count + index);
            let mut item = Box::new(DockFrequentItem::new(self.host, Some(parent), item_index));
            item.set_bounds(cell);
            let item_ptr = item.as_mut() as *mut DockFrequentItem as *mut dyn Item;
            slot.set_item(Some(item_ptr));
            self.frequent_items.push(item);
            slots.push(slot);
        }

        slots
    }

    fn insert_index_for(&self, slot: *mut Slot, region: HitRegion) -> usize {
        let folder_source = self.has_only_folder_drag_source();
        let range = group_insert_range(
            folder_source,
            self.sortable_entry_count(),
            self.folder_entry_count(),
        );
        let InsertRange { begin, end } = range;
        if slot.is_null() {
            return end;
        }
        // SAFETY: the caller passes a slot owned by this container.
        let mut index = unsafe { (*slot).index() }.clamp(begin, end);
        if region == HitRegion::SortAfter {
            index += 1;
        }
        index.clamp(begin, end)
    }

    /// Legacy `GetDropInsertIndex`.
    #[must_use]
    pub fn get_drop_insert_index(&self, slot: *mut Slot, region: HitRegion) -> usize {
        self.insert_index_for(slot, region)
    }

    /// Legacy `GetInsertIndexAtPoint`.
    #[must_use]
    pub fn get_insert_index_at_point(&self, pt: POINT) -> usize {
        let folder_source = self.has_only_folder_drag_source();
        let range = group_insert_range(
            folder_source,
            self.sortable_entry_count(),
            self.folder_entry_count(),
        );
        let InsertRange { begin, end } = range;
        if !self.is_point_in_scroll_viewport(pt) && !(folder_source && self.is_edge_attached()) {
            return end;
        }
        for index in begin..end {
            let Some(bounds) = self.slot_bounds(index) else {
                continue;
            };
            if pt_in_rect(&bounds, pt) {
                return if self.is_vertical() {
                    if pt.y < (bounds.top + bounds.bottom) / 2 {
                        index
                    } else {
                        index + 1
                    }
                } else if pt.x < (bounds.left + bounds.right) / 2 {
                    index
                } else {
                    index + 1
                };
            }
        }
        end
    }

    /// Legacy `DrawInsertionPreview`.
    pub fn draw_insertion_preview(&self, context: &ID2D1DeviceContext, insert_index: usize) {
        let folder_source = self.has_only_folder_drag_source();
        let range = group_insert_range(
            folder_source,
            self.sortable_entry_count(),
            self.folder_entry_count(),
        );
        let InsertRange { begin, end } = range;
        let insert_index = insert_index.clamp(begin, end);
        let bounds = self.get_bounds();
        // SAFETY: plain D2D brush creation.
        let brush: Option<ID2D1SolidColorBrush> = unsafe {
            context
                .CreateSolidColorBrush(&color(0.39, 0.66, 1.0, 0.95), None)
                .ok()
        };
        let Some(brush) = brush else {
            return;
        };
        let viewport = self.get_scroll_viewport(bounds);
        if folder_source {
            let entry_count = self.entries_ref().len();
            let has_recycle_bin = entry_count > 0
                && self.host_ref().is_some_and(|host| {
                    self.entries_ref()
                        .last()
                        .is_some_and(|entry| host.is_recycle_bin_dock_entry(entry))
                });
            let mut boundary = if has_recycle_bin && entry_count > 0 {
                self.slot_bounds(entry_count - 1).unwrap_or_default()
            } else {
                let half_gap = self.scaled_spacing() / 2;
                if self.is_vertical() {
                    make_rect(
                        bounds.left,
                        bounds.bottom - half_gap,
                        bounds.right,
                        bounds.bottom - half_gap,
                    )
                } else {
                    make_rect(
                        bounds.right - half_gap,
                        bounds.top,
                        bounds.right - half_gap,
                        bounds.bottom,
                    )
                }
            };
            if insert_index < end {
                if let Some(bounds) = self.slot_bounds(insert_index) {
                    boundary = bounds;
                }
            } else if end > begin {
                if let Some(bounds) = self.slot_bounds(end - 1) {
                    boundary = bounds;
                    if self.is_vertical() {
                        boundary.top = boundary.bottom;
                    } else {
                        boundary.left = boundary.right;
                    }
                }
            }
            let axis = if self.is_vertical() {
                boundary.top as f32
            } else {
                boundary.left as f32
            };
            if !self.is_edge_attached()
                && if self.is_vertical() {
                    axis < viewport.top as f32 || axis > viewport.bottom as f32
                } else {
                    axis < viewport.left as f32 || axis > viewport.right as f32
                }
            {
                return;
            }
            let bar = if self.is_vertical() {
                make_rect(bounds.left + 10, 0, bounds.right - 10, 0)
            } else {
                make_rect(0, bounds.top + 10, 0, bounds.bottom - 10)
            };
            let bar = if self.is_vertical() {
                make_rect(
                    bar.left,
                    (axis - 2.0) as i32,
                    bar.right,
                    (axis + 2.0) as i32,
                )
            } else {
                make_rect(
                    (axis - 2.0) as i32,
                    bar.top,
                    (axis + 2.0) as i32,
                    bar.bottom,
                )
            };
            // SAFETY: plain D2D fill call.
            unsafe { context.FillRoundedRectangle(&rounded_rect(bar, 2.0), &brush) };
            return;
        }
        let leading_offset = if self.settings().show_windows_button {
            self.item_pitch() + self.scaled_separator_gap()
        } else {
            0
        };
        if self.is_vertical() {
            let y = bounds.top
                + self.scaled_spacing() / 2
                + leading_offset
                + i32::try_from(insert_index).unwrap_or(i32::MAX) * self.item_pitch()
                - self.scroll_offset;
            if y < viewport.top || y > viewport.bottom {
                return;
            }
            let bar = make_rect(bounds.left + 10, y - 2, bounds.right - 10, y + 2);
            // SAFETY: plain D2D fill call.
            unsafe { context.FillRoundedRectangle(&rounded_rect(bar, 2.0), &brush) };
            return;
        }
        let x = bounds.left
            + self.scaled_spacing() / 2
            + leading_offset
            + i32::try_from(insert_index).unwrap_or(i32::MAX) * self.item_pitch()
            - self.scroll_offset;
        if x < viewport.left || x > viewport.right {
            return;
        }
        let bar = make_rect(x - 2, bounds.top + 10, x + 2, bounds.bottom - 10);
        // SAFETY: plain D2D fill call.
        unsafe { context.FillRoundedRectangle(&rounded_rect(bar, 2.0), &brush) };
    }

    fn handle_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        let Some(host) = self.host_ref() else {
            return;
        };
        if region == HitRegion::Blocked {
            return;
        }
        let target: ContainerPtr = self as *mut DockContainer as ContainerPtr;
        host.commit_dock_drop(
            source_items,
            origin,
            target,
            self.insert_index_for(target_slot, region),
            mods,
        );
    }

    fn element_visual_rect(&self, base_rect: RECT, focus: RECT, pointer: POINT) -> RECT {
        let Some(host) = self.host_ref() else {
            return base_rect;
        };
        magnify_rect(
            base_rect,
            host.dock_settings().position,
            self.get_magnification_scale(base_rect, focus, pointer),
            self.item_icon_size(),
            self.get_magnification_axis_shift(base_rect, focus, pointer),
        )
    }

    fn draw_dock_chrome(&mut self, context: &ID2D1DeviceContext, mouse_pt: POINT) {
        let bounds = self.get_visual_panel_bounds(mouse_pt);
        let Some(host) = self.host_ref() else {
            return;
        };
        let p = host
            .settings_personalization()
            .or_else(|| {
                if host.is_rendering_floating_dock() {
                    host.floating_dock_personalization()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| host.default_personalization());
        let panel_radius = if self.is_edge_attached() {
            0.0
        } else {
            p.corner_radius
        };
        let fill = color(p.widget_bg_r, p.widget_bg_g, p.widget_bg_b, p.widget_alpha);
        let border = color(
            p.widget_border_r,
            p.widget_border_g,
            p.widget_border_b,
            p.widget_border_alpha,
        );
        host.draw_widget_panel_background(
            context,
            bounds,
            panel_radius,
            fill,
            color(0.0, 0.0, 0.0, 0.0),
            false,
            1.0,
            Some(&p),
            false,
        );

        if border.a > 0.0 {
            // SAFETY: plain D2D brush creation.
            let Ok(border_brush) = (unsafe { context.CreateSolidColorBrush(&border, None) }) else {
                return;
            };
            if self.is_edge_attached() {
                let (start, end) = match host.dock_settings().position {
                    DockPosition::Top => (
                        Vector2 {
                            X: bounds.left as f32,
                            Y: bounds.bottom as f32 - 0.5,
                        },
                        Vector2 {
                            X: bounds.right as f32,
                            Y: bounds.bottom as f32 - 0.5,
                        },
                    ),
                    DockPosition::Left => (
                        Vector2 {
                            X: bounds.right as f32 - 0.5,
                            Y: bounds.top as f32,
                        },
                        Vector2 {
                            X: bounds.right as f32 - 0.5,
                            Y: bounds.bottom as f32,
                        },
                    ),
                    DockPosition::Right => (
                        Vector2 {
                            X: bounds.left as f32 + 0.5,
                            Y: bounds.top as f32,
                        },
                        Vector2 {
                            X: bounds.left as f32 + 0.5,
                            Y: bounds.bottom as f32,
                        },
                    ),
                    DockPosition::Bottom => (
                        Vector2 {
                            X: bounds.left as f32,
                            Y: bounds.top as f32 + 0.5,
                        },
                        Vector2 {
                            X: bounds.right as f32,
                            Y: bounds.top as f32 + 0.5,
                        },
                    ),
                };
                // SAFETY: plain D2D line call.
                unsafe {
                    context.DrawLine(start, end, &border_brush, 1.0, None::<&ID2D1StrokeStyle>);
                }
            } else {
                let rounded = rounded_rect(bounds, panel_radius);
                if !p.glass_enabled
                    || !host.draw_glass_border(context, bounds, panel_radius, border, 1.0)
                {
                    // SAFETY: plain D2D draw call.
                    unsafe {
                        context.DrawRoundedRectangle(
                            &rounded,
                            &border_brush,
                            1.0,
                            None::<&ID2D1StrokeStyle>,
                        );
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_scrollable_item(
        &self,
        context: &ID2D1DeviceContext,
        item: *mut dyn Item,
        item_bounds: RECT,
        focused_pass: bool,
        viewport: RECT,
        focus: RECT,
        pointer: POINT,
        drag_active: bool,
    ) -> Option<String> {
        if item.is_null() || !intersects(&item_bounds, &viewport) {
            return None;
        }
        let focused = !is_rect_empty_rect(&focus) && equal_rect(&item_bounds, &focus);
        if focused != focused_pass {
            return None;
        }
        let visual_bounds = self.element_visual_rect(item_bounds, focus, pointer);
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return None;
        };
        // SAFETY: item pointers are owned by the desktop model.
        let selected = unsafe { (&*item).is_selected() };
        // SAFETY: item pointers are owned by the desktop model.
        unsafe { (*item).draw(&target, visual_bounds, if selected { 2 } else { 0 }) };
        if focused && !drag_active {
            // SAFETY: item pointers are owned by the desktop model.
            return Some(unsafe { (&*item).title() });
        }
        None
    }

    fn draw_separator_between(
        &self,
        context: &ID2D1DeviceContext,
        light_theme: bool,
        focus: RECT,
        pointer: POINT,
        preceding_bounds: RECT,
        following_bounds: RECT,
    ) {
        if is_rect_empty_rect(&preceding_bounds) || is_rect_empty_rect(&following_bounds) {
            return;
        }
        let preceding_visual = self.element_visual_rect(preceding_bounds, focus, pointer);
        let following_visual = self.element_visual_rect(following_bounds, focus, pointer);
        let separator_color = if light_theme {
            color(0.0, 0.0, 0.0, 0.18)
        } else {
            color(1.0, 1.0, 1.0, 0.28)
        };
        // SAFETY: plain D2D brush creation.
        let Ok(brush) = (unsafe { context.CreateSolidColorBrush(&separator_color, None) }) else {
            return;
        };
        if self.is_vertical() {
            let y = (preceding_visual.bottom as f32 + following_visual.top as f32) * 0.5;
            let center_x = (following_bounds.left + following_bounds.right) as f32 / 2.0;
            // SAFETY: plain D2D line call.
            unsafe {
                context.DrawLine(
                    Vector2 {
                        X: center_x - 14.0,
                        Y: y,
                    },
                    Vector2 {
                        X: center_x + 14.0,
                        Y: y,
                    },
                    &brush,
                    1.0,
                    None::<&ID2D1StrokeStyle>,
                );
            }
        } else {
            let x = (preceding_visual.right as f32 + following_visual.left as f32) * 0.5;
            let center_y = (following_bounds.top + following_bounds.bottom) as f32 / 2.0;
            // SAFETY: plain D2D line call.
            unsafe {
                context.DrawLine(
                    Vector2 {
                        X: x,
                        Y: center_y - 14.0,
                    },
                    Vector2 {
                        X: x,
                        Y: center_y + 14.0,
                    },
                    &brush,
                    1.0,
                    None::<&ID2D1StrokeStyle>,
                );
            }
        }
    }
}
impl DockContainer {
    fn running_item_ptr(&self, index: usize) -> Option<*mut DockRunningItem> {
        self.running_items
            .get(index)
            .map(|item| item.as_ref() as *const DockRunningItem as *mut DockRunningItem)
    }

    fn frequent_item_ptr(&self, index: usize) -> Option<*mut DockFrequentItem> {
        self.frequent_items
            .get(index)
            .map(|item| item.as_ref() as *const DockFrequentItem as *mut DockFrequentItem)
    }

    fn draw_dock_contents(&mut self, context: &ID2D1DeviceContext) {
        let Some(host) = self.host_ref() else {
            return;
        };
        let pointer = host.last_mouse_point();
        let light_theme = host.is_light_content_theme();
        let drag_active = host.drag_session_active();
        let count = self.entries_ref().len();
        let fixed_count = self.sortable_entry_count();
        let folder_begin = self.folder_entry_begin();
        let folder_count = self.folder_entry_count();
        let folder_end = folder_begin + folder_count;
        let has_recycle_bin = count > 0
            && self
                .entries_ref()
                .last()
                .is_some_and(|entry| host.is_recycle_bin_dock_entry(entry));
        let magnification_focus = self.resolve_magnification_focus_rect(pointer);
        let mut hovered_title = String::new();
        let is_focused = |rect: &RECT| {
            !is_rect_empty_rect(&magnification_focus) && equal_rect(rect, &magnification_focus)
        };
        let visual_rect_for =
            |this: &Self, rect: RECT| this.element_visual_rect(rect, magnification_focus, pointer);

        let windows_button = self.get_windows_button_rect();
        if !is_rect_empty_rect(&windows_button) {
            let hovered = is_focused(&windows_button);
            let windows_visual = visual_rect_for(self, windows_button);
            let background_size = ((self.item_icon_size() as f32)
                * self.get_magnification_scale(windows_button, magnification_focus, pointer))
            .round()
            .max(1.0) as i32;
            let background = make_rect(
                windows_visual.left
                    + (windows_visual.right - windows_visual.left - background_size) / 2,
                windows_visual.top
                    + (windows_visual.bottom - windows_visual.top - background_size) / 2,
                windows_visual.left
                    + (windows_visual.right - windows_visual.left + background_size) / 2,
                windows_visual.top
                    + (windows_visual.bottom - windows_visual.top + background_size) / 2,
            );
            host.draw_dock_control_background(context, background, 0, !light_theme);

            let logo_size = (background_size as f32 * 0.58).max(20.0);
            let pane_gap = (logo_size * 0.09).max(1.5);
            let pane_size = (logo_size - pane_gap) * 0.5;
            let logo_left = (background.left + background.right) as f32 * 0.5 - logo_size * 0.5;
            let logo_top = (background.top + background.bottom) as f32 * 0.5 - logo_size * 0.5;
            // SAFETY: plain D2D brush creation.
            if let Ok(windows_brush) =
                unsafe { context.CreateSolidColorBrush(&color(0.0, 0.47, 0.84, 0.94), None) }
            {
                // SAFETY: plain D2D fill calls.
                unsafe {
                    context.FillRectangle(
                        &rect_f(&make_rect(
                            (logo_left) as i32,
                            (logo_top) as i32,
                            (logo_left + pane_size) as i32,
                            (logo_top + pane_size) as i32,
                        )),
                        &windows_brush,
                    );
                    context.FillRectangle(
                        &rect_f(&make_rect(
                            (logo_left + pane_size + pane_gap) as i32,
                            (logo_top) as i32,
                            (logo_left + logo_size) as i32,
                            (logo_top + pane_size) as i32,
                        )),
                        &windows_brush,
                    );
                    context.FillRectangle(
                        &rect_f(&make_rect(
                            (logo_left) as i32,
                            (logo_top + pane_size + pane_gap) as i32,
                            (logo_left + pane_size) as i32,
                            (logo_top + logo_size) as i32,
                        )),
                        &windows_brush,
                    );
                    context.FillRectangle(
                        &rect_f(&make_rect(
                            (logo_left + pane_size + pane_gap) as i32,
                            (logo_top + pane_size + pane_gap) as i32,
                            (logo_left + logo_size) as i32,
                            (logo_top + logo_size) as i32,
                        )),
                        &windows_brush,
                    );
                }
            }
            if hovered && !drag_active {
                hovered_title = l10n::tr("app.dock.start_menu");
            }
        }

        let max_scroll_offset = self.get_max_scroll_offset(self.get_bounds());
        let has_overflow = max_scroll_offset > 0;
        let mut scroll_viewport = self.get_scroll_viewport(self.get_bounds());
        if has_overflow {
            let mut first_scrollable = RECT::default();
            let mut last_scrollable = RECT::default();
            let mut include_scrollable = |bounds: RECT| {
                if is_rect_empty_rect(&bounds) {
                    return;
                }
                if is_rect_empty_rect(&first_scrollable) {
                    first_scrollable = bounds;
                }
                last_scrollable = bounds;
            };
            for index in 0..fixed_count {
                if let Some(bounds) = self.slot_bounds(index) {
                    include_scrollable(bounds);
                }
            }
            for item in &self.running_items {
                include_scrollable(item.bounds());
            }
            for item in &self.frequent_items {
                include_scrollable(item.bounds());
            }
            if !self.is_edge_attached() {
                for index in folder_begin..folder_end {
                    if let Some(bounds) = self.slot_bounds(index) {
                        include_scrollable(bounds);
                    }
                }
            }

            let focus_zone = self.get_magnification_zone(&magnification_focus);
            let scroll_wave_controls_viewport =
                !self.is_edge_attached() || focus_zone == MagnificationZone::Leading;
            if scroll_wave_controls_viewport
                && !is_rect_empty_rect(&first_scrollable)
                && !is_rect_empty_rect(&last_scrollable)
            {
                scroll_viewport = move_overflow_viewport_with_scrollable_visuals(
                    scroll_viewport,
                    self.settings().position,
                    &first_scrollable,
                    &visual_rect_for(self, first_scrollable),
                    &last_scrollable,
                    &visual_rect_for(self, last_scrollable),
                );
            } else {
                let leading_visual = if is_rect_empty_rect(&windows_button) {
                    RECT::default()
                } else {
                    visual_rect_for(self, windows_button)
                };
                let mut trailing_fixed = RECT::default();
                if has_recycle_bin && count > 0 {
                    if let Some(bounds) = self.slot_bounds(count - 1) {
                        trailing_fixed = bounds;
                    }
                } else if self.is_edge_attached() && folder_count > 0 {
                    if let Some(bounds) = self.slot_bounds(folder_begin) {
                        trailing_fixed = bounds;
                    }
                }
                let trailing_visual = visual_rect_for(self, trailing_fixed);
                scroll_viewport = fit_overflow_viewport_to_fixed_visuals(
                    scroll_viewport,
                    self.settings().position,
                    &leading_visual,
                    &trailing_visual,
                    self.scaled_separator_gap(),
                );
            }
        }
        let scroll_visual_viewport = expand_perpendicular_bounds(
            scroll_viewport,
            self.settings().position,
            self.item_icon_size(),
        );
        let mut scroll_clip_pushed = false;
        if has_overflow {
            // SAFETY: paired with PopAxisAlignedClip below.
            unsafe {
                context.PushAxisAlignedClip(
                    &rect_f(&scroll_visual_viewport),
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }
            scroll_clip_pushed = true;
        }

        let has_leading_overflow = has_overflow && self.scroll_offset > 0;
        let has_trailing_overflow = has_overflow && self.scroll_offset < max_scroll_offset;
        let mut overflow_mask_pushed = false;
        if has_leading_overflow || has_trailing_overflow {
            let viewport_extent = if self.is_vertical() {
                (scroll_viewport.bottom - scroll_viewport.top).max(0)
            } else {
                (scroll_viewport.right - scroll_viewport.left).max(0)
            };
            let fade_length = (self.item_icon_size() / 3)
                .clamp(12, 28)
                .min(viewport_extent / 2);
            if fade_length > 0 && viewport_extent > 0 {
                let fade_fraction = fade_length as f32 / viewport_extent as f32;
                let mut stops = [D2D1_GRADIENT_STOP::default(); 4];
                let mut stop_count = 0usize;
                stops[stop_count] = D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: color(1.0, 1.0, 1.0, if has_leading_overflow { 0.0 } else { 1.0 }),
                };
                stop_count += 1;
                if has_leading_overflow {
                    stops[stop_count] = D2D1_GRADIENT_STOP {
                        position: fade_fraction,
                        color: color(1.0, 1.0, 1.0, 1.0),
                    };
                    stop_count += 1;
                }
                if has_trailing_overflow {
                    stops[stop_count] = D2D1_GRADIENT_STOP {
                        position: 1.0 - fade_fraction,
                        color: color(1.0, 1.0, 1.0, 1.0),
                    };
                    stop_count += 1;
                }
                stops[stop_count] = D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: color(1.0, 1.0, 1.0, if has_trailing_overflow { 0.0 } else { 1.0 }),
                };
                stop_count += 1;

                // SAFETY: plain D2D gradient resource creation.
                let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
                    return;
                };
                if let Ok(stop_collection) = unsafe {
                    target.CreateGradientStopCollection(
                        &stops[..stop_count],
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    )
                } {
                    let start = Vector2 {
                        X: scroll_viewport.left as f32,
                        Y: scroll_viewport.top as f32,
                    };
                    let end = if self.is_vertical() {
                        Vector2 {
                            X: scroll_viewport.left as f32,
                            Y: scroll_viewport.bottom as f32,
                        }
                    } else {
                        Vector2 {
                            X: scroll_viewport.right as f32,
                            Y: scroll_viewport.top as f32,
                        }
                    };
                    let properties = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: start,
                        endPoint: end,
                    };
                    // SAFETY: plain D2D gradient brush creation.
                    if let Ok(overflow_mask) = unsafe {
                        target.CreateLinearGradientBrush(&properties, None, &stop_collection)
                    } {
                        if let Ok(brush) = overflow_mask.cast::<ID2D1Brush>() {
                            let mut parameters = D2D1_LAYER_PARAMETERS1 {
                                contentBounds: rect_f(&scroll_visual_viewport),
                                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                                maskTransform: Matrix3x2::identity(),
                                opacity: 1.0,
                                ..Default::default()
                            };
                            parameters.opacityBrush = ManuallyDrop::new(Some(brush));
                            // SAFETY: parameters reference the brush alive in this scope.
                            unsafe { context.PushLayer(&parameters, None::<&ID2D1Layer>) };
                            overflow_mask_pushed = true;
                        }
                    }
                }
            }
        }

        for focused_pass in [false, true] {
            for index in 0..fixed_count {
                if let (Some(item), Some(bounds)) = (self.slot_item(index), self.slot_bounds(index))
                {
                    if let Some(title) = self.draw_scrollable_item(
                        context,
                        item,
                        bounds,
                        focused_pass,
                        scroll_viewport,
                        magnification_focus,
                        pointer,
                        drag_active,
                    ) {
                        hovered_title = title;
                    }
                }
            }
            for index in 0..self.running_items.len() {
                if let Some(item) = self.running_item_ptr(index) {
                    let bounds = self.running_items[index].bounds();
                    if let Some(title) = self.draw_scrollable_item(
                        context,
                        item,
                        bounds,
                        focused_pass,
                        scroll_viewport,
                        magnification_focus,
                        pointer,
                        drag_active,
                    ) {
                        hovered_title = title;
                    }
                }
            }
            for index in 0..self.frequent_items.len() {
                if let Some(item) = self.frequent_item_ptr(index) {
                    let bounds = self.frequent_items[index].bounds();
                    if let Some(title) = self.draw_scrollable_item(
                        context,
                        item,
                        bounds,
                        focused_pass,
                        scroll_viewport,
                        magnification_focus,
                        pointer,
                        drag_active,
                    ) {
                        hovered_title = title;
                    }
                }
            }
            if !self.is_edge_attached() {
                for index in folder_begin..folder_end {
                    if let (Some(item), Some(bounds)) =
                        (self.slot_item(index), self.slot_bounds(index))
                    {
                        if let Some(title) = self.draw_scrollable_item(
                            context,
                            item,
                            bounds,
                            focused_pass,
                            scroll_viewport,
                            magnification_focus,
                            pointer,
                            drag_active,
                        ) {
                            hovered_title = title;
                        }
                    }
                }
            }
        }

        let has_scrollable_items =
            fixed_count > 0 || !self.running_items.is_empty() || !self.frequent_items.is_empty();
        if fixed_count > 0 && !self.running_items.is_empty() {
            if let (Some(preceding), Some(following)) = (
                self.slot_bounds(fixed_count - 1),
                self.running_items.first(),
            ) {
                self.draw_separator_between(
                    context,
                    light_theme,
                    magnification_focus,
                    pointer,
                    preceding,
                    following.bounds(),
                );
            }
        }
        if (fixed_count > 0 || !self.running_items.is_empty()) && !self.frequent_items.is_empty() {
            let preceding = if let Some(running) = self.running_items.last() {
                Some(running.bounds())
            } else if fixed_count > 0 {
                self.slot_bounds(fixed_count - 1)
            } else {
                None
            };
            if let (Some(preceding), Some(following)) = (preceding, self.frequent_items.first()) {
                self.draw_separator_between(
                    context,
                    light_theme,
                    magnification_focus,
                    pointer,
                    preceding,
                    following.bounds(),
                );
            }
        }
        if !self.is_edge_attached() && has_scrollable_items && folder_count > 0 {
            if let Some(folder_bounds) = self.slot_bounds(folder_begin) {
                let preceding = if let Some(frequent) = self.frequent_items.last() {
                    Some(frequent.bounds())
                } else if let Some(running) = self.running_items.last() {
                    Some(running.bounds())
                } else if fixed_count > 0 {
                    self.slot_bounds(fixed_count - 1)
                } else {
                    None
                };
                if let Some(preceding) = preceding {
                    self.draw_separator_between(
                        context,
                        light_theme,
                        magnification_focus,
                        pointer,
                        preceding,
                        folder_bounds,
                    );
                }
            }
        }
        if overflow_mask_pushed {
            // SAFETY: paired with the successful PushLayer above.
            unsafe { context.PopLayer() };
        }
        if scroll_clip_pushed {
            // SAFETY: paired with PushAxisAlignedClip above.
            unsafe { context.PopAxisAlignedClip() };
        }

        if self.is_edge_attached() {
            for focused_pass in [false, true] {
                for index in folder_begin..folder_end {
                    if let (Some(item), Some(bounds)) =
                        (self.slot_item(index), self.slot_bounds(index))
                    {
                        let focused = !is_rect_empty_rect(&magnification_focus)
                            && equal_rect(&bounds, &magnification_focus);
                        if focused != focused_pass {
                            continue;
                        }
                        let visual = visual_rect_for(self, bounds);
                        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
                            continue;
                        };
                        // SAFETY: item pointers are owned by the desktop model.
                        let selected = unsafe { (&*item).is_selected() };
                        // SAFETY: item pointers are owned by the desktop model.
                        unsafe {
                            (*item).draw(&target, visual, if selected { 2 } else { 0 });
                        }
                        if focused && !drag_active {
                            // SAFETY: item pointers are owned by the desktop model.
                            hovered_title = unsafe { (&*item).title() };
                        }
                    }
                }
            }
        }

        if !is_rect_empty_rect(&windows_button) {
            let mut following = RECT::default();
            if fixed_count > 0 {
                if let Some(bounds) = self.slot_bounds(0) {
                    following = bounds;
                }
            } else if let Some(running) = self.running_items.first() {
                following = running.bounds();
            } else if let Some(frequent) = self.frequent_items.first() {
                following = frequent.bounds();
            } else if !self.is_edge_attached() && folder_count > 0 {
                if let Some(bounds) = self.slot_bounds(folder_begin) {
                    following = bounds;
                }
            }
            if !is_rect_empty_rect(&following) {
                self.draw_separator_between(
                    context,
                    light_theme,
                    magnification_focus,
                    pointer,
                    windows_button,
                    following,
                );
            }
        }
        let trailing_separator_following = if has_recycle_bin && count > 0 {
            self.slot_bounds(count - 1)
        } else if self.is_edge_attached() && folder_count > 0 {
            self.slot_bounds(folder_begin)
        } else {
            None
        };
        if has_scrollable_items
            && (folder_count == 0 || self.is_edge_attached())
            && trailing_separator_following.is_some()
        {
            let following = trailing_separator_following.unwrap_or_default();
            let following_visual = visual_rect_for(self, following);
            let separator_color = if light_theme {
                color(0.0, 0.0, 0.0, 0.18)
            } else {
                color(1.0, 1.0, 1.0, 0.28)
            };
            // SAFETY: plain D2D brush creation.
            if let Ok(separator_brush) =
                unsafe { context.CreateSolidColorBrush(&separator_color, None) }
            {
                let half_separator_gap = self.scaled_separator_gap() as f32 * 0.5;
                // SAFETY: plain D2D line calls.
                unsafe {
                    if self.is_vertical() {
                        let y = following_visual.top as f32 - half_separator_gap;
                        let center_x = (following.left + following.right) as f32 / 2.0;
                        context.DrawLine(
                            Vector2 {
                                X: center_x - 14.0,
                                Y: y,
                            },
                            Vector2 {
                                X: center_x + 14.0,
                                Y: y,
                            },
                            &separator_brush,
                            1.0,
                            None::<&ID2D1StrokeStyle>,
                        );
                    } else {
                        let x = following_visual.left as f32 - half_separator_gap;
                        let center_y = (following.top + following.bottom) as f32 / 2.0;
                        context.DrawLine(
                            Vector2 {
                                X: x,
                                Y: center_y - 14.0,
                            },
                            Vector2 {
                                X: x,
                                Y: center_y + 14.0,
                            },
                            &separator_brush,
                            1.0,
                            None::<&ID2D1StrokeStyle>,
                        );
                    }
                }
            }
        }

        if has_recycle_bin {
            if let (Some(item), Some(bounds)) =
                (self.slot_item(count - 1), self.slot_bounds(count - 1))
            {
                let hovered = is_focused(&bounds);
                let recycle_visual = visual_rect_for(self, bounds);
                let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
                    return;
                };
                // SAFETY: item pointers are owned by the desktop model.
                let selected = unsafe { (&*item).is_selected() };
                // SAFETY: item pointers are owned by the desktop model.
                unsafe { (*item).draw(&target, recycle_visual, if selected { 2 } else { 0 }) };
                if hovered && !drag_active {
                    // SAFETY: item pointers are owned by the desktop model.
                    hovered_title = unsafe { (&*item).title() };
                }
            }
        }

        if !hovered_title.is_empty() {
            if let Some(factory) = host.dwrite_factory() {
                let Some(tooltip_format) = self.tooltip_text_format(&factory, light_theme) else {
                    return;
                };
                let tooltip = self.get_hovered_title_bounds(pointer);
                if is_rect_empty_rect(&tooltip) {
                    return;
                }
                let title_alpha = host
                    .resolved_personalization()
                    .dock_title_opacity
                    .clamp(0.0, 1.0);
                host.draw_d2d_rounded_rectangle(
                    context,
                    tooltip,
                    7.0,
                    if light_theme {
                        color(0.94, 0.95, 0.97, 0.94 * title_alpha)
                    } else {
                        color(0.06, 0.07, 0.09, 0.94 * title_alpha)
                    },
                    if light_theme {
                        color(0.0, 0.0, 0.0, 0.14 * title_alpha)
                    } else {
                        color(1.0, 1.0, 1.0, 0.20 * title_alpha)
                    },
                );
                host.draw_d2d_text_ellipsis(
                    context,
                    &hovered_title,
                    tooltip,
                    Some(&tooltip_format),
                    if light_theme {
                        color(0.0, 0.0, 0.0, 0.88 * title_alpha)
                    } else {
                        color(1.0, 1.0, 1.0, 0.96 * title_alpha)
                    },
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
        }
    }

    /// Legacy `GetSelectedItems`.
    #[must_use]
    pub fn get_selected_items(&self) -> Vec<*mut dyn Item> {
        let mut selected = Vec::new();
        for item in &self.entry_items {
            if item.is_selected() {
                selected
                    .push(item.as_ref() as *const DockEntryItem as *mut DockEntryItem
                        as *mut dyn Item);
            }
        }
        selected
    }

    /// Legacy `GetWindowsButtonRect`.
    #[must_use]
    pub fn get_windows_button_rect(&self) -> RECT {
        if !self.settings().show_windows_button {
            return RECT::default();
        }
        let bounds = self.get_bounds();
        let half_gap = self.scaled_spacing() / 2;
        let slot_length = self.item_pitch();
        if self.is_vertical() {
            return make_rect(
                bounds.left,
                bounds.top + half_gap,
                bounds.right,
                bounds.top + half_gap + slot_length,
            );
        }
        make_rect(
            bounds.left + half_gap,
            bounds.top,
            bounds.left + half_gap + slot_length,
            bounds.bottom,
        )
    }

    /// Legacy `IsWindowsButtonPoint`.
    #[must_use]
    pub fn is_windows_button_point(&mut self, pt: POINT) -> bool {
        let rect = self.get_windows_button_rect();
        !is_rect_empty_rect(&rect) && self.is_focused_element_rect(&rect, pt)
    }

    /// Legacy `EntryAtPoint`.
    #[must_use]
    pub fn entry_at_point(&mut self, pt: POINT) -> Option<*mut DockEntryItem> {
        let _ = self.slots();
        let count = self.entries_ref().len();
        let fixed_count = self.sortable_entry_count();
        let in_scroll_viewport = self.is_point_in_scroll_viewport(pt);
        if in_scroll_viewport {
            for index in 0..fixed_count {
                if let Some(bounds) = self.slot_bounds(index) {
                    if self.is_focused_element_rect(&bounds, pt) {
                        return self
                            .slot_item(index)
                            .filter(|item| {
                                // SAFETY: kind probes are legal for every item.
                                unsafe {
                                    (*(*item)).kind() == crate::core::item::ItemKind::DockEntry
                                }
                            })
                            .map(|item| item as *mut DockEntryItem);
                    }
                }
            }
        }
        if in_scroll_viewport || self.is_edge_attached() {
            let end = self.folder_entry_begin() + self.folder_entry_count();
            for index in self.folder_entry_begin()..end {
                if let Some(bounds) = self.slot_bounds(index) {
                    if self.is_focused_element_rect(&bounds, pt) {
                        return self
                            .slot_item(index)
                            .filter(|item| {
                                // SAFETY: kind probes are legal for every item.
                                unsafe {
                                    (*(*item)).kind() == crate::core::item::ItemKind::DockEntry
                                }
                            })
                            .map(|item| item as *mut DockEntryItem);
                    }
                }
            }
        }
        if count > 0
            && self.host_ref().is_some_and(|host| {
                self.entries_ref()
                    .last()
                    .is_some_and(|entry| host.is_recycle_bin_dock_entry(entry))
            })
        {
            if let Some(bounds) = self.slot_bounds(count - 1) {
                if self.is_focused_element_rect(&bounds, pt) {
                    return self
                        .slot_item(count - 1)
                        .filter(|item| {
                            // SAFETY: kind probes are legal for every item.
                            unsafe { (*(*item)).kind() == crate::core::item::ItemKind::DockEntry }
                        })
                        .map(|item| item as *mut DockEntryItem);
                }
            }
        }
        None
    }

    /// Legacy `RunningItemAtPoint`.
    #[must_use]
    pub fn running_item_at_point(&mut self, pt: POINT) -> Option<*mut DockRunningItem> {
        let _ = self.slots();
        if !self.is_point_in_scroll_viewport(pt) {
            return None;
        }
        for index in 0..self.running_items.len() {
            let bounds = self.running_items[index].bounds();
            if self.is_focused_element_rect(&bounds, pt) {
                return self.running_item_ptr(index);
            }
        }
        None
    }

    /// Legacy `FrequentItemAtPoint`.
    #[must_use]
    pub fn frequent_item_at_point(&mut self, pt: POINT) -> Option<*mut DockFrequentItem> {
        let _ = self.slots();
        if !self.is_point_in_scroll_viewport(pt) {
            return None;
        }
        for index in 0..self.frequent_items.len() {
            let bounds = self.frequent_items[index].bounds();
            if self.is_focused_element_rect(&bounds, pt) {
                return self.frequent_item_ptr(index);
            }
        }
        None
    }

    fn hit_test_drag_at(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        let _ = self.slots();
        let host_ptr = self.host;
        let reset_dwell = || {
            if let Some(host) = host_ptr.map(|host| unsafe { &*host }) {
                host.reset_dock_handoff_dwell();
            }
        };
        let dock_bounds = self.get_bounds();
        if !pt_in_rect(&dock_bounds, pt) {
            reset_dwell();
            return (std::ptr::null_mut(), HitRegion::None);
        }
        if self.is_windows_button_point(pt) {
            reset_dwell();
            return (std::ptr::null_mut(), HitRegion::Blocked);
        }
        let point_in_scroll_viewport = self.is_point_in_scroll_viewport(pt);
        let slots_len = self.slots().len();
        for index in 0..slots_len {
            let Some(bounds) = self.slot_bounds(index) else {
                continue;
            };
            if !pt_in_rect(&bounds, pt) {
                continue;
            }
            let Some(target_item) = self.slot_item(index) else {
                continue;
            };
            let dock_entry = Some(target_item).filter(|item| {
                // SAFETY: kind probes are legal for every item.
                unsafe { (*(*item)).kind() == crate::core::item::ItemKind::DockEntry }
            });
            let recycle_bin_slot = dock_entry.is_some_and(|item| {
                let item = item as *mut DockEntryItem;
                // SAFETY: kind checked above.
                let entry_index = unsafe { (*item).entry_index() };
                host_ptr.map(|host| unsafe { &*host }).is_some_and(|host| {
                    host.dock_entry_at(entry_index)
                        .is_some_and(|entry| host.is_recycle_bin_dock_entry(&entry))
                })
            });
            let folder_slot = dock_entry.is_some_and(|item| {
                let item = item as *mut DockEntryItem;
                // SAFETY: kind checked above.
                let entry_index = unsafe { (*item).entry_index() };
                host_ptr.map(|host| unsafe { &*host }).is_some_and(|host| {
                    host.dock_entry_at(entry_index)
                        .is_some_and(|entry| host.is_folder_dock_entry(&entry))
                })
            });
            let fixed_trailing_slot = recycle_bin_slot || (folder_slot && self.is_edge_attached());
            if !point_in_scroll_viewport && !fixed_trailing_slot {
                continue;
            }
            let out_slot = self.slot_ptr(index).unwrap_or(std::ptr::null_mut());
            // SAFETY: kind probes are legal for every item.
            let kind = unsafe { (&*target_item).kind() };
            if kind == crate::core::item::ItemKind::DockFrequent
                || kind == crate::core::item::ItemKind::DockRunning
            {
                // Generated frequent and running items are not members of the
                // sortable Dock list. Block without passing through to the grid.
                reset_dwell();
                return (out_slot, HitRegion::Blocked);
            }

            let mut handoff_rect = bounds;
            inflate_rect(&mut handoff_rect, -16, -10);
            if recycle_bin_slot {
                reset_dwell();
                let is_drag_source = self.host_ref().is_some_and(|host| {
                    host.drag_session_items()
                        .iter()
                        .any(|&item| std::ptr::eq(item, target_item))
                });
                return (
                    out_slot,
                    if is_drag_source {
                        HitRegion::None
                    } else {
                        HitRegion::Handoff
                    },
                );
            }
            let dock_metadata_reorder = self
                .host_ref()
                .is_some_and(DockHost::drag_session_source_is_dock);
            let folder_target = folder_slot;
            // SAFETY: item pointers are owned by the desktop model.
            let target_selected = unsafe { (&*target_item).is_selected() };
            let source_has_widgets = self
                .host_ref()
                .is_some_and(DockHost::drag_session_source_list_has_widgets);
            let can_handoff = !dock_metadata_reorder
                && !target_selected
                && !(folder_target && source_has_widgets)
                && pt_in_rect(&handoff_rect, pt);
            if can_handoff {
                if let Some(host) = host_ptr.map(|host| unsafe { &*host }) {
                    let slot_index = index;
                    if folder_target {
                        let entry_index = dock_entry
                            .map(|item| {
                                let item = item as *mut DockEntryItem;
                                // SAFETY: kind checked above.
                                unsafe { (*item).entry_index() }
                            })
                            .unwrap_or(0);
                        let entry = host.dock_entry_at(entry_index);
                        if let Some(entry) = entry {
                            let source_id = format!(
                                "{}:{}",
                                entry.entry_type as i32,
                                to_upper_invariant(&entry.reference)
                            );
                            if host.dock_folder_popup_source_id().as_deref() == Some(&source_id) {
                                reset_dwell();
                                return (out_slot, HitRegion::Handoff);
                            }
                        }
                        host.begin_dock_handoff_dwell(slot_index);
                        return (out_slot, HitRegion::Handoff);
                    }
                    let _now = unsafe { GetTickCount() };
                    if host.dock_handoff_dwell_index() != slot_index {
                        host.begin_dock_handoff_dwell(slot_index);
                    }
                    if host.dock_handoff_dwell_ready()
                        || host.dock_handoff_dwell_elapsed_ms() >= DOCK_HANDOFF_DWELL_DELAY_MS
                    {
                        host.mark_dock_handoff_dwell_ready();
                        return (out_slot, HitRegion::Handoff);
                    }
                }
            } else {
                reset_dwell();
            }
            return (
                out_slot,
                if self.is_vertical() {
                    if pt.y < (bounds.top + bounds.bottom) / 2 {
                        HitRegion::SortBefore
                    } else {
                        HitRegion::SortAfter
                    }
                } else if pt.x < (bounds.left + bounds.right) / 2 {
                    HitRegion::SortBefore
                } else {
                    HitRegion::SortAfter
                },
            );
        }
        reset_dwell();
        (std::ptr::null_mut(), HitRegion::Empty)
    }

    fn get_drag_hint(
        &self,
        slot: *mut Slot,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        if region == HitRegion::Blocked {
            return String::new();
        }
        if region == HitRegion::Handoff && !slot.is_null() {
            // SAFETY: the caller passes a slot owned by a container.
            if let Some(item) = unsafe { (*slot).item() } {
                // SAFETY: item pointers are owned by the desktop model.
                let title = unsafe { (&*item).title() };
                return l10n::tr_format("core.drag.release_handle", &[&title]);
            }
        }
        let this: ContainerPtr = self as *const DockContainer as *mut DockContainer as ContainerPtr;
        if origin != Some(this)
            && !self.has_capacity(if source_items.is_empty() {
                1
            } else {
                source_items.len()
            })
        {
            return l10n::tr("core.drag.dock_full");
        }
        if origin == Some(this) {
            return l10n::tr("core.drag.release_adjust_order");
        }
        if self.host_ref().is_some_and(DockHost::external_drag_active) {
            return l10n::tr("core.dock.release_dock_map_full");
        }
        if mods & crate::core::drop_model::MK_CONTROL != 0 {
            l10n::tr("core.dock.release_dock_map_full")
        } else {
            l10n::tr("core.dock.release_move_dock_ctrl")
        }
    }

    fn draw_drop_preview_at(
        &self,
        context: &ID2D1DeviceContext,
        slot: *mut Slot,
        region: HitRegion,
    ) {
        if slot.is_null() || region == HitRegion::Blocked {
            return;
        }
        if region != HitRegion::Handoff
            && !should_draw_sortable_insertion_indicator(self.has_only_recycle_bin_drag_source())
        {
            return;
        }
        if region == HitRegion::Handoff {
            // SAFETY: the caller passes a slot owned by a container.
            let bounds = unsafe { (*slot).bounds() };
            let Some(host) = self.host_ref() else {
                return;
            };
            host.draw_d2d_rounded_rectangle_stroke(
                context,
                bounds,
                12.0,
                color(0.28, 0.80, 0.48, 0.18),
                color(0.28, 0.90, 0.52, 0.88),
                2.0,
            );
            return;
        }
        self.draw_insertion_preview(context, self.insert_index_for(slot, region));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock_settings::{DockPosition, DockSettings};
    use crate::types::DockEntry;

    struct TestHost {
        settings: DockSettings,
    }

    impl DockHost for TestHost {
        fn dock_settings(&self) -> &DockSettings {
            &self.settings
        }
    }

    fn entries(count: usize) -> Vec<DockEntry> {
        vec![DockEntry::default(); count]
    }

    #[test]
    fn floating_bottom_dock_layout_matches_legacy() {
        let mut list = entries(5);
        let mut dock = DockContainer::new(None, Some(&mut list), make_rect(0, 0, 1000, 100));
        assert_eq!(dock.get_bounds(), make_rect(258, 0, 742, 88));
        let slots = Container::slots(&mut dock);
        assert_eq!(slots.len(), 5);
        assert!(slots.iter().all(|slot| slot.item().is_some()));
        assert_eq!(slots[0].bounds(), make_rect(356, 0, 432, 88));
        assert_eq!(slots[4].bounds(), make_rect(660, 0, 736, 88));
        assert_eq!(dock.get_windows_button_rect().left, 264);
    }

    #[test]
    fn edge_attached_dock_uses_full_edge_thickness() {
        let host = TestHost {
            settings: DockSettings {
                edge_attached: true,
                position: DockPosition::Bottom,
                ..Default::default()
            },
        };
        let mut list = entries(5);
        let mut dock = DockContainer::new(
            Some(&host as *const TestHost as *mut TestHost as DockHostPtr),
            Some(&mut list),
            make_rect(0, 0, 1000, 800),
        );
        assert_eq!(dock.get_bounds(), make_rect(0, 712, 1000, 800));
        let slots = Container::slots(&mut dock);
        assert_eq!(slots.len(), 5);
        assert_eq!(slots[0].bounds(), make_rect(98, 712, 174, 800));
        assert_eq!(slots[4].bounds(), make_rect(402, 712, 478, 800));
    }

    #[test]
    fn wheel_scroll_is_inert_without_overflow() {
        let mut list = entries(5);
        let mut dock = DockContainer::new(None, Some(&mut list), make_rect(0, 0, 1000, 100));
        Container::slots(&mut dock);
        assert_eq!(dock.get_max_scroll_offset(dock.get_bounds()), 0);
        assert!(!dock.scroll_by_wheel_delta(POINT { x: 400, y: 40 }, 120));
        assert_eq!(
            dock.get_scroll_viewport(dock.get_bounds()),
            make_rect(356, 0, 736, 88)
        );
    }

    #[test]
    fn insertion_range_is_empty_without_main_entries() {
        let mut list = entries(5);
        let dock = DockContainer::new(None, Some(&mut list), make_rect(0, 0, 1000, 100));
        assert_eq!(dock.get_insert_index_at_point(POINT { x: 400, y: 40 }), 0);
        assert_eq!(
            dock.get_drop_insert_index(std::ptr::null_mut(), HitRegion::SortAfter),
            0
        );
    }

    #[test]
    fn capacity_is_unbounded_and_requires_entries() {
        let mut list = entries(5);
        let dock = DockContainer::new(None, Some(&mut list), make_rect(0, 0, 1000, 100));
        assert_eq!(dock.capacity(), usize::MAX);
        assert!(dock.has_capacity(10));
        let dock = DockContainer::new(None, None, make_rect(0, 0, 1000, 100));
        assert!(!dock.has_capacity(0));
    }
}
