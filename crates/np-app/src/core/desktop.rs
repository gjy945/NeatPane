//! Port of the legacy `src/core/desktop.cpp`.
//!
//! `DesktopGrid` lays desktop icons out on `GridPage` cells, owns the desktop
//! hit-test/drop pipeline and draws the desktop drop previews.

use std::collections::HashSet;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

use crate::app::grid_geometry::{
    find_grid_page, get_grid_axis_offset, get_grid_rect, slot_from_cell,
};
use crate::constants::DOCK_PAGE_ID;
use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
use crate::core::drop_model::{
    drop_action_to_mods, DragSourceList, DropAction, DropPreviewList, DropSourceKind, MK_CONTROL,
    MK_SHIFT,
};
use crate::core::item::ItemPtr;
use crate::core::item::{Item, ItemKind};
use crate::core::slot::{HitRegion, Slot};
use crate::core::slot_contract::SlotSurfaceKind;
use crate::l10n;
use crate::types::{
    DesktopItem, DesktopWidget, DesktopWidgetType, DockEntryType, GridCell, GridPage, GridSpan,
};
use crate::utils::{make_rect, to_upper_invariant};

/// `MK_ALT` from `winuser.h` (not exported by every windows-rs feature set).
const MK_ALT: i32 = 0x0001;

/// Dock entry information needed by the desktop drop preview.
#[derive(Debug, Clone)]
pub struct DockEntryDragInfo {
    /// Entry kind.
    pub kind: DockEntryType,
    /// Entry order inside the dock.
    pub index: usize,
    /// Widget id or desktop layout key.
    pub reference: String,
}

/// Application services used by [`DesktopGrid`].
///
/// The legacy `DesktopGrid` reached into `DesktopApp` directly; the Rust port
/// keeps the same role behind this trait so the grid stays independent from
/// the app translation unit.
pub trait DesktopHost {
    /// Whether a desktop layout key is currently collected by a widget.
    fn collected_keys_contains(&self, key: &str) -> bool;
    /// Desktop item index under a point, if any.
    fn hit_test_item(&self, pt: POINT) -> Option<usize>;
    /// Grid cell that maps a drag point to a desktop slot.
    fn cell_from_point_for_drag(&self, pt: POINT) -> GridCell;
    /// Moves dock entries onto the desktop at `target`.
    fn move_dock_items_to_desktop(&self, items: &[*mut dyn Item], target: GridCell);
    /// Whether the container is the dock.
    fn is_dock_container(&self, container: ContainerPtr) -> bool;
    /// Whether the container is a file group.
    fn is_file_group_container(&self, container: ContainerPtr) -> bool;
    /// Whether the captured drag session started in the dock.
    fn drag_session_source_is_dock(&self) -> bool;
    /// Dock entry metadata for a dragged item.
    fn dock_entry_info(&self, item: *mut dyn Item) -> Option<DockEntryDragInfo>;
    /// Widget type by widget id.
    fn widget_type_by_id(&self, id: &str) -> Option<DesktopWidgetType>;
    /// Widget index by widget id.
    fn widget_index_by_id(&self, id: &str) -> Option<usize>;
    /// Grid span of a widget.
    fn widget_grid_span(&self, index: usize) -> Option<GridSpan>;
    /// Number of desktop widgets.
    fn widget_count(&self) -> usize;
    /// Desktop widget pointer at an index.
    fn widget_ptr(&self, index: usize) -> Option<*mut DesktopWidget>;
    /// Whether a widget belongs to a group.
    fn is_grouped_widget(&self, widget: &DesktopWidget) -> bool;
    /// Number of desktop items.
    fn item_count(&self) -> usize;
    /// Desktop item pointer at an index.
    fn item_ptr(&self, index: usize) -> Option<*mut DesktopItem>;
    /// Grid span of a desktop item.
    fn item_grid_span(&self, index: usize) -> Option<GridSpan>;
    /// Whether a desktop item is hosted by any widget.
    fn is_item_in_any_widget(&self, item: &DesktopItem) -> bool;
    /// Desktop item index for a layout key.
    fn find_item_index_by_key(&self, key: &str) -> Option<usize>;
    /// Releases a folder-mapping widget from a file group onto the desktop.
    fn release_widget_from_file_group(&self, id: &str, target: GridCell);
    /// Handoff: drops the selected items on the target item.
    fn drop_selected_items_on_target(&self, index: usize);
    /// Persists the current slot layout.
    fn save_layout_slots(&self);
    /// Clears the desktop selection.
    fn clear_selection(&self);
    /// Reloads the desktop shell items.
    fn reload_items(&self);
    /// Builds the drag source list for a drop.
    fn build_drag_source_list(&self, items: &[ItemPtr], origin: ContainerPtr) -> DragSourceList;
    /// Builds the drop preview for a target.
    #[allow(clippy::too_many_arguments)]
    fn build_drop_preview_list(
        &self,
        source: &DragSourceList,
        target: ContainerPtr,
        slot: Option<*mut Slot>,
        region: HitRegion,
        mods: i32,
        point: POINT,
    ) -> DropPreviewList;
    /// Runs the drop pipeline.
    fn execute_drop_pipeline(&self, source: DragSourceList, preview: DropPreviewList);
    /// Whether an internal drag session is active.
    fn drag_session_active(&self) -> bool;
    /// Current drag point.
    fn drag_session_current_point(&self) -> POINT;
    /// Items captured by the drag session.
    fn drag_session_items(&self) -> Vec<*mut dyn Item>;
    /// Source container of the drag session.
    fn drag_session_source(&self) -> Option<ContainerPtr>;
    /// Captured drag source list.
    fn drag_session_source_list(&self) -> DragSourceList;
    /// Current drag action.
    fn drag_session_action(&self) -> DropAction;
    /// Icon rectangle of an item.
    fn item_icon_rect(&self, bounds: RECT) -> RECT;
    /// Snaps a requested cell to the best free placement.
    fn find_best_drop_cell(&self, requested: GridCell) -> GridCell;
    /// Screen bounds of a widget grid area for drag previews (compact-aware).
    fn widget_grid_bounds(&self, pages: &[GridPage], cell: &GridCell, span: GridSpan) -> RECT {
        get_grid_rect(pages, cell, span)
    }
    /// Whether a grid area is occupied by unselected items.
    fn is_grid_area_occupied_by_unselected(&self, cell: GridCell, span: GridSpan) -> bool;
    /// Whether the current selection can be moved to `cell`.
    fn has_selected_move(&self, cell: GridCell) -> bool;
    /// Adjusted drag target point for non-group origins.
    fn drag_target_point(&self, pt: POINT) -> POINT;
    /// The desktop grid container pointer.
    fn desktop_grid_ptr(&self) -> ContainerPtr;
    /// Widget data of the container, when it is a widget.
    fn widget_data_for_container(&self, container: ContainerPtr) -> Option<*mut DesktopWidget>;
    /// Selected desktop icon items (`GetItemsOO` + selection filter).
    fn selected_desktop_icon_items(&self) -> Vec<*mut dyn Item>;
    /// Marks a grid area in the opaque occupancy set.
    fn mark_grid_area(&self, used: &mut HashSet<String>, cell: GridCell, span: GridSpan);
    /// Finds a free cell starting at a slot index.
    fn try_find_free_cell(
        &self,
        span: GridSpan,
        used: &HashSet<String>,
        landing: &mut GridCell,
        page_id: &str,
        start_slot: i32,
    ) -> bool;
    /// Finds a release landing for a folder mapping leaving a file group.
    fn find_file_group_release_landing(
        &self,
        widget_index: usize,
        requested: GridCell,
        used: &mut HashSet<String>,
    ) -> Option<(GridCell, GridSpan)>;
    /// Cached desktop drop preview (position/action/target reuse).
    #[allow(clippy::too_many_arguments)]
    fn cached_desktop_drop_preview(
        &self,
        has_item_drag: bool,
        source: &DragSourceList,
        target: ContainerPtr,
        slot: Option<*mut Slot>,
        region: HitRegion,
        mods: i32,
        point: POINT,
    ) -> DropPreviewList;
    /// Draws a desktop drop preview list.
    fn draw_desktop_drop_preview_list(&self, ctx: &ID2D1DeviceContext, preview: &DropPreviewList);
    /// Draws a rounded rectangle with an explicit stroke width.
    #[allow(clippy::too_many_arguments)]
    fn draw_d2d_rounded_rectangle_stroke(
        &self,
        ctx: &ID2D1DeviceContext,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
        width: f32,
    );
}

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

/// Desktop icon grid container.
pub struct DesktopGrid {
    pages: Option<*mut Vec<GridPage>>,
    items: Option<*mut Vec<DesktopItem>>,
    app: Option<*mut dyn DesktopHost>,
    bounds: RECT,
    cache: SlotCache,
}

impl DesktopGrid {
    /// Creates the desktop grid over the app-owned page and item vectors.
    #[must_use]
    pub fn new(
        pages: Option<*mut Vec<GridPage>>,
        items: Option<*mut Vec<DesktopItem>>,
        app: Option<*mut dyn DesktopHost>,
    ) -> Self {
        let mut bounds = RECT::default();
        if let Some(pages) = pages {
            // SAFETY: the app owns the page vector for the session.
            let pages = unsafe { &*pages };
            if let Some(first) = pages.first() {
                bounds = first.bounds;
                for page in pages {
                    bounds.left = bounds.left.min(page.bounds.left);
                    bounds.top = bounds.top.min(page.bounds.top);
                    bounds.right = bounds.right.max(page.bounds.right);
                    bounds.bottom = bounds.bottom.max(page.bounds.bottom);
                }
            }
        }
        Self {
            pages,
            items,
            app,
            bounds,
            cache: SlotCache::new(),
        }
    }

    fn host(&self) -> Option<&dyn DesktopHost> {
        // SAFETY: the app outlives every desktop container it creates.
        self.app.map(|app| unsafe { &*app })
    }

    fn pages(&self) -> Option<&Vec<GridPage>> {
        // SAFETY: the app owns the page vector for the session.
        self.pages.map(|pages| unsafe { &*pages })
    }

    fn items(&self) -> Option<&Vec<DesktopItem>> {
        // SAFETY: the app owns the item vector for the session.
        self.items.map(|items| unsafe { &*items })
    }

    /// Page list reference.
    #[must_use]
    pub fn pages_ref(&self) -> &[GridPage] {
        self.pages().map_or(&[], Vec::as_slice)
    }

    /// Desktop item list reference.
    #[must_use]
    pub fn items_ref(&self) -> &[DesktopItem] {
        self.items().map_or(&[], Vec::as_slice)
    }

    /// Mutable desktop item vector.
    pub fn items_mut(&mut self) -> Option<&mut Vec<DesktopItem>> {
        // SAFETY: the app owns the item vector for the session.
        self.items.map(|items| unsafe { &mut *items })
    }

    fn self_ptr(&self) -> ContainerPtr {
        let this: *const DesktopGrid = self;
        this as *mut DesktopGrid as ContainerPtr
    }

    /// Legacy `BuildSlots`.
    pub fn build_grid_slots(&mut self) -> Vec<Slot> {
        let mut slots = Vec::new();
        let Some(pages) = self.pages() else {
            return slots;
        };
        for page in pages {
            for row in 0..page.rows {
                for column in 0..page.columns {
                    let x = get_grid_axis_offset(page, column, true);
                    let y = get_grid_axis_offset(page, row, false);
                    let cell = make_rect(
                        page.work_area.left + page.margin_x + x,
                        page.work_area.top + page.margin_y + y,
                        page.work_area.left + page.margin_x + x + page.cell_width,
                        page.work_area.top + page.margin_y + y + page.cell_height,
                    );
                    slots.push(Slot::new(Some(self.self_ptr()), cell, slots.len()));
                }
            }
        }
        slots
    }

    /// Legacy `HitTestAtPoint`.
    pub fn hit_test_at_point(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        let Some(pages) = self.pages().cloned() else {
            return (std::ptr::null_mut(), HitRegion::None);
        };
        let Some(page) = pages.iter().find(|page| pt_in_rect(&page.bounds, pt)) else {
            return (std::ptr::null_mut(), HitRegion::None);
        };

        let axis_index = |pg: &GridPage, coord: i32, horizontal: bool| -> i32 {
            let count = if horizontal { pg.columns } else { pg.rows };
            let margin = if horizontal { pg.margin_x } else { pg.margin_y };
            let cell_size = if horizontal {
                pg.cell_width
            } else {
                pg.cell_height
            };
            let origin = if horizontal {
                pg.work_area.left
            } else {
                pg.work_area.top
            };
            let mut best_index = 0;
            let mut best_distance = i32::MAX;
            for index in 0..count {
                let center =
                    origin + margin + get_grid_axis_offset(pg, index, horizontal) + cell_size / 2;
                let distance = (coord - center).abs();
                if distance < best_distance {
                    best_distance = distance;
                    best_index = index;
                }
            }
            best_index
        };

        let column = axis_index(page, pt.x, true);
        let row = axis_index(page, pt.y, false);

        let mut index = 0usize;
        for candidate in &pages {
            if candidate.id == page.id {
                index += (column + row * candidate.columns) as usize;
                break;
            }
            index += (candidate.columns * candidate.rows) as usize;
        }

        let base_ptr = {
            let slots = self.slots();
            slots.as_ptr()
        };
        let len = self.slots().len();
        if index >= len {
            return (std::ptr::null_mut(), HitRegion::Empty);
        }
        // SAFETY: `index` is within the built slot list.
        let slot = unsafe { base_ptr.add(index) as *mut Slot };

        let collected = self.host();
        let mut occupied = false;
        if let Some(items) = self.items() {
            for item in items {
                if collected.is_some_and(|host| {
                    host.collected_keys_contains(&to_upper_invariant(&item.layout_key))
                }) {
                    continue;
                }
                if item.grid_cell.page_id == page.id
                    && item.grid_cell.column == column
                    && item.grid_cell.row == row
                    && item.bounds.left < item.bounds.right
                    && item.bounds.top < item.bounds.bottom
                {
                    occupied = true;
                    break;
                }
            }
        }

        (
            slot,
            if occupied {
                HitRegion::SortBefore
            } else {
                HitRegion::Empty
            },
        )
    }

    fn source_list_blocks_handoff(host: &dyn DesktopHost) -> bool {
        let source = host.drag_session_source_list();
        source.has_collection_group_entries
            || source.has_file_group_entries
            || source.uses_file_group_source_insertion()
    }

    /// Legacy `HitTestDrag`.
    pub fn hit_test_drag_at(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        let (slot, region) = self.hit_test_at_point(pt);
        let Some(host) = self.host() else {
            return (slot, region);
        };
        if host.drag_session_active() && Self::source_list_blocks_handoff(host) {
            return (
                std::ptr::null_mut(),
                if region == HitRegion::None {
                    HitRegion::None
                } else {
                    HitRegion::Empty
                },
            );
        }
        let mut region = region;
        if region == HitRegion::SortBefore {
            if let Some(index) = host.hit_test_item(pt) {
                if let Some(items) = self.items() {
                    if let Some(item) = items.get(index) {
                        if !item.selected {
                            let icon_rect = host.item_icon_rect(item.bounds);
                            let handoff = make_rect(
                                icon_rect.left - 4,
                                icon_rect.top - 2,
                                icon_rect.right + 4,
                                icon_rect.bottom + 4,
                            );
                            if pt_in_rect(&handoff, pt) {
                                region = HitRegion::Handoff;
                            }
                        }
                    }
                }
            }
        }
        (slot, region)
    }

    /// Legacy `GetSelectedItems`.
    #[must_use]
    pub fn selected_items(&self) -> Vec<*mut dyn Item> {
        self.host()
            .map_or_else(Vec::new, DesktopHost::selected_desktop_icon_items)
    }

    /// Legacy `GetDragHint`.
    #[must_use]
    pub fn desktop_drag_hint(
        &self,
        _slot: Option<*mut Slot>,
        region: HitRegion,
        _source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        let Some(host) = self.host() else {
            return String::new();
        };
        let ctrl_down = mods & MK_CONTROL != 0;
        let alt_down = mods & MK_ALT != 0;
        let shift_down = mods & MK_SHIFT != 0;
        let drag_point = host.drag_session_current_point();
        let items = self.items();

        if region == HitRegion::Handoff {
            if let Some(hit) = host.hit_test_item(drag_point) {
                if let Some(item) = items.and_then(|items| items.get(hit)) {
                    if !item.selected {
                        return if origin.is_some() {
                            l10n::tr_format("core.drag.release_handle", &[&item.name])
                        } else {
                            l10n::tr_format("core.drag.release_drop_into", &[&item.name])
                        };
                    }
                }
            }
        }

        if origin.is_none() {
            if alt_down {
                return l10n::tr("core.drag.release_create_shortcut");
            }
            if shift_down {
                return l10n::tr("core.drag.release_move_desktop");
            }
            if ctrl_down {
                return l10n::tr("core.drag.release_copy_desktop");
            }
            return l10n::tr("core.drag.release_place_desktop");
        }

        let source_list = host.drag_session_source_list();
        if source_list.has_collection_group_entries || source_list.has_file_group_entries {
            let preview = host.build_drop_preview_list(
                &source_list,
                self.self_ptr(),
                None,
                HitRegion::Empty,
                0,
                drag_point,
            );
            return if preview.landings.len() == source_list.entries.len() {
                l10n::tr("core.drag.release_move_here")
            } else {
                l10n::tr("core.drag.release_occupied")
            };
        }

        if origin.is_some_and(|origin| host.is_file_group_container(origin))
            && source_list.uses_file_group_source_insertion()
        {
            let mut used_slots: HashSet<String> = HashSet::new();
            let requested = host.cell_from_point_for_drag(drag_point);
            let mut placed = !source_list.entries.is_empty();
            for entry in &source_list.entries {
                if entry.kind != DropSourceKind::Widget || entry.widget_id.is_empty() {
                    placed = false;
                    break;
                }
                let Some(widget_index) = host.widget_index_by_id(&entry.widget_id) else {
                    placed = false;
                    break;
                };
                if host.widget_type_by_id(&entry.widget_id)
                    != Some(DesktopWidgetType::FolderMapping)
                {
                    placed = false;
                    break;
                }
                if host
                    .find_file_group_release_landing(
                        widget_index,
                        requested.clone(),
                        &mut used_slots,
                    )
                    .is_none()
                {
                    placed = false;
                    break;
                }
            }
            return if placed {
                l10n::tr("core.drag.release_move_here")
            } else {
                l10n::tr("core.drag.release_occupied")
            };
        }

        if !ctrl_down && !alt_down {
            let origin_data = origin.and_then(|origin| host.widget_data_for_container(origin));
            if let Some(origin_data) = origin_data {
                // SAFETY: the desktop model owns the widget data.
                let data = unsafe { &*origin_data };
                if data.widget_type == DesktopWidgetType::FileCategories && data.auto_collect {
                    return l10n::tr("core.drag.auto_collect_off_first");
                }
            }
        }

        if alt_down {
            return l10n::tr("core.drag.release_shortcut_here");
        }
        if ctrl_down {
            return l10n::tr("core.drag.release_copy_here");
        }

        let origin_data = origin.and_then(|origin| host.widget_data_for_container(origin));
        let target_point = match origin_data {
            Some(data) if (unsafe { &*data }).widget_type == DesktopWidgetType::CollectionGroup => {
                drag_point
            }
            _ => host.drag_target_point(drag_point),
        };
        let best_cell = host.find_best_drop_cell(host.cell_from_point_for_drag(target_point));

        if origin != Some(host.desktop_grid_ptr()) {
            if host.is_grid_area_occupied_by_unselected(
                best_cell,
                GridSpan {
                    columns: 1,
                    rows: 1,
                },
            ) {
                return l10n::tr("core.drag.release_occupied");
            }
            return l10n::tr("core.drag.release_move_here");
        }

        if !host.has_selected_move(best_cell) {
            return l10n::tr("core.drag.release_occupied");
        }
        l10n::tr("core.drag.release_move_here")
    }

    /// Legacy `OnItemsDropped`.
    pub fn handle_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        let Some(host) = self.host() else {
            return;
        };

        if host.is_dock_container(origin) {
            let target = host.cell_from_point_for_drag(host.drag_session_current_point());
            host.move_dock_items_to_desktop(source_items, target);
            return;
        }

        if host.is_file_group_container(origin) {
            let mut mapping_ids = Vec::new();
            let mut folder_mappings_only = !source_items.is_empty();
            for source in source_items {
                // SAFETY: the item comes from the drag pipeline.
                let id = if (unsafe { (*(*source)).kind() }) == ItemKind::FileGroupEntry {
                    let entry = *source as *mut crate::widgets::file_group::FileGroupEntryItem;
                    // SAFETY: kind checked above.
                    unsafe { (*entry).child_widget_id() }
                } else {
                    String::new()
                };
                if id.is_empty()
                    || host.widget_type_by_id(&id) != Some(DesktopWidgetType::FolderMapping)
                {
                    folder_mappings_only = false;
                    break;
                }
                mapping_ids.push(id);
            }
            if folder_mappings_only {
                let target = host.cell_from_point_for_drag(host.drag_session_current_point());
                for id in &mapping_ids {
                    host.release_widget_from_file_group(id, target.clone());
                }
                return;
            }
        }

        if region == HitRegion::Handoff {
            if let Some(hit) = host.hit_test_item(host.drag_session_current_point()) {
                let unselected = self
                    .items()
                    .and_then(|items| items.get(hit))
                    .is_some_and(|item| !item.selected);
                if unselected {
                    host.drop_selected_items_on_target(hit);
                }
            }
            host.save_layout_slots();
            host.clear_selection();
            host.reload_items();
            return;
        }

        let source_items_static: Vec<ItemPtr> = source_items
            .iter()
            .map(|item| unsafe { std::mem::transmute::<*mut dyn Item, ItemPtr>(*item) })
            .collect();
        let source_list = host.build_drag_source_list(&source_items_static, origin);
        let preview = host.build_drop_preview_list(
            &source_list,
            self.self_ptr(),
            if target_slot.is_null() {
                None
            } else {
                Some(target_slot)
            },
            region,
            mods,
            host.drag_session_current_point(),
        );
        host.execute_drop_pipeline(source_list, preview);
    }

    fn draw_dock_preview(&self, context: &ID2D1DeviceContext, drag_point: POINT) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        let items = host.drag_session_items();
        let has_widget_entry = items.iter().any(|item| {
            host.dock_entry_info(*item).is_some_and(|info| {
                info.kind == DockEntryType::Collection || info.kind == DockEntryType::FolderMapping
            })
        });
        if !has_widget_entry {
            return false;
        }
        let requested = host.cell_from_point_for_drag(drag_point);
        let pages = self.pages();
        let Some(pages) = pages else {
            return false;
        };
        if find_grid_page(pages, &requested.page_id).is_none() {
            return false;
        }

        let mut used_slots: HashSet<String> = HashSet::new();
        for index in 0..host.widget_count() {
            let Some(widget_ptr) = host.widget_ptr(index) else {
                continue;
            };
            // SAFETY: the app owns the widget data.
            let widget = unsafe { &*widget_ptr };
            if !host.is_grouped_widget(widget) && widget.grid_cell.page_id != DOCK_PAGE_ID {
                host.mark_grid_area(&mut used_slots, widget.grid_cell.clone(), widget.grid_span);
            }
        }
        if let Some(items) = self.items() {
            for item in items {
                if !item.name.is_empty()
                    && item.grid_cell.page_id != DOCK_PAGE_ID
                    && !host.is_item_in_any_widget(item)
                {
                    host.mark_grid_area(&mut used_slots, item.grid_cell.clone(), item.grid_span);
                }
            }
        }

        let mut dock_items: Vec<(usize, DockEntryDragInfo)> = items
            .iter()
            .filter_map(|item| host.dock_entry_info(*item))
            .map(|info| (info.index, info))
            .collect();
        dock_items.sort_by_key(|(index, _)| *index);

        let mut start_slot = slot_from_cell(pages, &requested);
        for (_, info) in dock_items {
            let mut span = GridSpan {
                columns: 1,
                rows: 1,
            };
            if info.kind == DockEntryType::Collection || info.kind == DockEntryType::FolderMapping {
                if let Some(widget_index) = host.widget_index_by_id(&info.reference) {
                    if let Some(value) = host.widget_grid_span(widget_index) {
                        span = value;
                    }
                }
            } else if let Some(item_index) = host.find_item_index_by_key(&info.reference) {
                if let Some(value) = host.item_grid_span(item_index) {
                    span = value;
                }
            }
            span.columns = span.columns.max(1);
            span.rows = span.rows.max(1);

            let mut landing = GridCell::default();
            if !host.try_find_free_cell(
                span,
                &used_slots,
                &mut landing,
                &requested.page_id,
                start_slot,
            ) {
                continue;
            }
            let bounds = host.widget_grid_bounds(pages, &landing, span);
            host.draw_d2d_rounded_rectangle_stroke(
                context,
                bounds,
                8.0,
                color(0.39, 0.66, 1.0, 0.15),
                color(0.39, 0.66, 1.0, 0.78),
                2.0,
            );
            host.mark_grid_area(&mut used_slots, landing, span);
            start_slot += 1;
        }
        true
    }

    fn draw_file_group_label_preview(
        &self,
        context: &ID2D1DeviceContext,
        drag_point: POINT,
    ) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        let source_list = host.drag_session_source_list();
        let all_folder_mapping_labels = !source_list.entries.is_empty()
            && source_list.entries.iter().all(|entry| {
                entry.kind == DropSourceKind::Widget
                    && !entry.widget_id.is_empty()
                    && host.widget_type_by_id(&entry.widget_id)
                        == Some(DesktopWidgetType::FolderMapping)
            });
        if !all_folder_mapping_labels {
            return false;
        }
        let Some(pages) = self.pages() else {
            return false;
        };
        let requested = host.cell_from_point_for_drag(drag_point);
        let mut used_slots: HashSet<String> = HashSet::new();
        let mut any_failed = false;
        for entry in &source_list.entries {
            let Some(widget_index) = host.widget_index_by_id(&entry.widget_id) else {
                any_failed = true;
                continue;
            };
            let Some((landing, span)) = host.find_file_group_release_landing(
                widget_index,
                requested.clone(),
                &mut used_slots,
            ) else {
                any_failed = true;
                continue;
            };
            let bounds = host.widget_grid_bounds(pages, &landing, span);
            host.draw_d2d_rounded_rectangle_stroke(
                context,
                bounds,
                8.0,
                color(0.39, 0.66, 1.0, 0.15),
                color(0.39, 0.66, 1.0, 0.78),
                2.0,
            );
        }
        if any_failed {
            if let Some(first) = source_list.entries.first() {
                let mut span = GridSpan::default();
                if let Some(widget_index) = host.widget_index_by_id(&first.widget_id) {
                    let mut probe: HashSet<String> = HashSet::new();
                    let _ = host.find_file_group_release_landing(
                        widget_index,
                        requested.clone(),
                        &mut probe,
                    );
                }
                let mut cell = requested.clone();
                if let Some(page) = find_grid_page(pages, &cell.page_id) {
                    span.columns = span.columns.max(1);
                    span.rows = span.rows.max(1);
                    span.columns = span.columns.min(page.columns);
                    span.rows = span.rows.min(page.rows);
                    cell.column = cell.column.clamp(0, page.columns - span.columns);
                    cell.row = cell.row.clamp(0, page.rows - span.rows);
                    let bounds = host.widget_grid_bounds(pages, &cell, span);
                    host.draw_d2d_rounded_rectangle_stroke(
                        context,
                        bounds,
                        8.0,
                        color(1.0, 0.30, 0.30, 0.18),
                        color(1.0, 0.25, 0.25, 0.85),
                        2.0,
                    );
                }
            }
        }
        true
    }

    fn draw_occupied_preview(
        &self,
        context: &ID2D1DeviceContext,
        entries: &[crate::core::drop_model::DragSourceEntry],
    ) {
        let Some(host) = self.host() else {
            return;
        };
        let Some(first) = entries.first() else {
            return;
        };
        let Some(pages) = self.pages() else {
            return;
        };
        let mut span = GridSpan {
            columns: first.original_span.columns.max(1),
            rows: first.original_span.rows.max(1),
        };
        let mut cell = host.cell_from_point_for_drag(host.drag_session_current_point());
        if let Some(page) = find_grid_page(pages, &cell.page_id) {
            span.columns = span.columns.min(page.columns);
            span.rows = span.rows.min(page.rows);
            cell.column = cell.column.clamp(0, page.columns - span.columns);
            cell.row = cell.row.clamp(0, page.rows - span.rows);
            let bounds = host.widget_grid_bounds(pages, &cell, span);
            host.draw_d2d_rounded_rectangle_stroke(
                context,
                bounds,
                8.0,
                color(1.0, 0.30, 0.30, 0.18),
                color(1.0, 0.25, 0.25, 0.85),
                2.0,
            );
        }
    }

    /// Legacy `DrawDropPreview`.
    pub fn draw_desktop_drop_preview(
        &self,
        context: &ID2D1DeviceContext,
        slot: *mut Slot,
        region: HitRegion,
    ) {
        let Some(host) = self.host() else {
            return;
        };
        if region == HitRegion::Handoff {
            return;
        }
        let has_item_drag = host.drag_session_active() && !host.drag_session_items().is_empty();
        let drag_point = host.drag_session_current_point();

        if has_item_drag
            && host.drag_session_source_is_dock()
            && self.draw_dock_preview(context, drag_point)
        {
            return;
        }

        if has_item_drag
            && host
                .drag_session_source()
                .is_some_and(|source| host.is_file_group_container(source))
            && host
                .drag_session_source_list()
                .uses_file_group_source_insertion()
            && self.draw_file_group_label_preview(context, drag_point)
        {
            return;
        }

        let mut mods = 0;
        if has_item_drag {
            mods = drop_action_to_mods(host.drag_session_action());
        }
        let preview = host.cached_desktop_drop_preview(
            has_item_drag,
            &host.drag_session_source_list(),
            self.self_ptr(),
            if slot.is_null() { None } else { Some(slot) },
            region,
            mods,
            drag_point,
        );
        host.draw_desktop_drop_preview_list(context, &preview);
        let source_list = host.drag_session_source_list();
        if has_item_drag
            && (source_list.has_collection_group_entries || source_list.has_file_group_entries)
            && preview.landings.is_empty()
            && !source_list.entries.is_empty()
        {
            self.draw_occupied_preview(context, &source_list.entries);
        }
    }
}

impl Container for DesktopGrid {
    fn title(&self) -> String {
        "Desktop".to_owned()
    }

    fn slot_surface_kind(&self) -> SlotSurfaceKind {
        SlotSurfaceKind::Desktop
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        self.build_grid_slots()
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

    fn draw_chrome(&mut self, _context: &ID2D1DeviceContext, _mouse_pt: POINT) {}

    fn bounds(&self) -> RECT {
        self.bounds
    }

    fn insertion_style(&self) -> BarStyle {
        BarStyle::VBar
    }

    fn selected_items(&self) -> Vec<*mut dyn Item> {
        self.selected_items()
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
        self.desktop_drag_hint(
            if slot.is_null() { None } else { Some(slot) },
            region,
            source_items,
            origin,
            mods,
        )
    }

    fn draw_drop_preview(&self, context: &ID2D1DeviceContext, slot: *mut Slot, region: HitRegion) {
        self.draw_desktop_drop_preview(context, slot, region);
    }

    fn needs_shell_reload_after_drop(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, left: i32, top: i32) -> GridPage {
        GridPage {
            id: id.to_owned(),
            bounds: make_rect(left, top, left + 400, top + 300),
            work_area: make_rect(left, top, left + 400, top + 300),
            columns: 2,
            rows: 2,
            cell_width: 100,
            cell_height: 80,
            margin_x: 10,
            margin_y: 10,
            ..GridPage::new()
        }
    }

    fn grid(pages: &mut Vec<GridPage>) -> DesktopGrid {
        DesktopGrid::new(Some(pages as *mut Vec<GridPage>), None, None)
    }

    #[test]
    fn bounds_cover_every_page() {
        let mut pages = vec![page("a", 0, 0), page("b", 800, 100)];
        let grid = grid(&mut pages);
        assert_eq!(grid.bounds(), make_rect(0, 0, 1200, 400));
    }

    #[test]
    fn slots_are_built_row_major_across_pages() {
        let mut pages = vec![page("a", 0, 0), page("b", 800, 100)];
        let mut grid = grid(&mut pages);
        let slots = grid.build_slots();
        assert_eq!(slots.len(), 8);
        assert_eq!(slots[0].bounds(), make_rect(10, 10, 110, 90));
        assert_eq!(slots[1].bounds(), make_rect(290, 10, 390, 90));
        assert_eq!(slots[2].bounds(), make_rect(10, 210, 110, 290));
        assert_eq!(slots[4].bounds(), make_rect(810, 110, 910, 190));
        assert_eq!(slots[7].index(), 7);
    }
}
