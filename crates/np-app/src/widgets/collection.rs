//! Port of the legacy `src/widgets/collection.cpp`.

use std::cell::RefCell;

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING_NO_WRAP;
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::IDataObject;

use crate::constants::{GAP_PERCENT_Y, MIN_CELL_HEIGHT};
use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
use crate::core::item::{DesktopIcon, Item, ItemPtr};
use crate::core::slot::{HitRegion, Slot};
use crate::core::slot_contract::{self, SlotSurfaceKind};
use crate::types::{
    DesktopItem, DesktopWidget, DesktopWidgetType, GridPage, IconState, OwnedBitmap,
};
use crate::utils::{is_rect_empty_rect, make_rect, rects_intersect};
use crate::widget_spacing_rules::collection_row_offset_for_component_spacing;

use super::widget_base::{ScrollingItemWidget, WidgetApp, WidgetHit, WidgetScrollMetrics};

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

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

fn inflate(rect: &mut RECT, dx: i32, dy: i32) {
    rect.left -= dx;
    rect.top -= dy;
    rect.right += dx;
    rect.bottom += dy;
}

fn bitmap_handle(bitmap: &Option<OwnedBitmap>) -> HBITMAP {
    bitmap
        .as_ref()
        .map(OwnedBitmap::handle)
        .unwrap_or(HBITMAP(std::ptr::null_mut()))
}

/// Fixed-size thumbnail-grid collection widget.
pub struct Collection {
    /// Shared scrolling widget state.
    pub scrolling: ScrollingItemWidget,
    #[allow(clippy::vec_box)]
    slot_item_cache: RefCell<Vec<Box<DesktopIcon>>>,
    #[allow(clippy::vec_box)]
    drag_source_cache: RefCell<Vec<Box<DesktopIcon>>>,
}

impl Collection {
    /// Creates a collection over the legacy data and app pointers.
    #[must_use]
    pub fn new(
        data: Option<*mut DesktopWidget>,
        app: Option<super::widget_base::WidgetAppPtr>,
    ) -> Self {
        Self {
            scrolling: ScrollingItemWidget::new(data, app),
            slot_item_cache: RefCell::new(Vec::new()),
            drag_source_cache: RefCell::new(Vec::new()),
        }
    }

    fn widget(&self) -> &super::widget_base::Widget {
        &self.scrolling.container.widget
    }

    fn data(&self) -> Option<&DesktopWidget> {
        self.widget().data_ref()
    }

    fn app(&self) -> Option<&dyn WidgetApp> {
        self.widget().app_ref()
    }

    fn self_ptr(&self) -> ContainerPtr {
        let this: *const Collection = self;
        this as *mut Collection as ContainerPtr
    }

    fn pages(&self) -> Vec<GridPage> {
        self.app()
            .map_or_else(Vec::new, WidgetApp::desktop_grid_pages)
    }

    fn scroll_content_rect(&self) -> RECT {
        let mut body = self.scrolling.container.body_rect();
        inflate(&mut body, -self.widget().cu(4.0), -self.widget().cu(8.0));
        body
    }

    fn compact_grid_metrics(&self) -> Option<(i32, i32)> {
        let data = self.data()?;
        let app = self.app()?;
        super::widget_base::widget_compact_grid_metrics(app, data)
    }

    fn cell_height(&self) -> i32 {
        if let Some((height, _)) = self.compact_grid_metrics() {
            return height;
        }
        let Some(data) = self.data() else {
            return MIN_CELL_HEIGHT;
        };
        for page in self.pages() {
            if page.id == data.grid_cell.page_id {
                return page.cell_height;
            }
        }
        MIN_CELL_HEIGHT
    }

    /// Vertical gap between item rows: the compact 「隐藏名称时的行间距」 when
    /// the widget hides item names, otherwise the adaptive gap.
    fn row_gap_y(&self) -> i32 {
        if let Some((_, gap)) = self.compact_grid_metrics() {
            return gap;
        }
        self.adaptive_gap_y()
    }

    fn adaptive_gap_y(&self) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
        if data.list_mode {
            return 0;
        }
        let content = self.scroll_content_rect();
        let visible_height = content.bottom - content.top;
        if visible_height <= 0 {
            return 0;
        }
        let cell_height = self.cell_height();
        if cell_height <= 0 || visible_height <= cell_height {
            return 0;
        }
        let visible_rows = visible_height / cell_height;
        if visible_rows <= 1 {
            return 0;
        }
        let extra_space = visible_height - visible_rows * cell_height;
        let gap_y = extra_space / (visible_rows - 1);
        if gap_y < 0 {
            return 0;
        }
        let max_gap = 1.max((cell_height as f32 * GAP_PERCENT_Y) as i32);
        if gap_y > max_gap {
            return 0;
        }
        gap_y
    }

    fn scroll_content_height(&self, item_count: usize) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
        if !data.scroll_container_mode {
            return 0;
        }
        if data.list_mode {
            return item_count as i32 * self.widget().cu(38.0);
        }
        let columns = data.grid_span.columns.max(1);
        let rows = ((item_count as i32 + columns - 1) / columns).max(0);
        if rows <= 0 {
            return 0;
        }
        let cell_height = self.cell_height();
        let gap_y = self.row_gap_y();
        rows * cell_height + (rows - 1) * gap_y
    }

    /// Legacy `GetMaxScrollOffset`.
    #[must_use]
    pub fn scroll_max_offset(&self) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
        if !data.scroll_container_mode {
            return 0;
        }
        let content = self.scroll_content_rect();
        let visible_height = (content.bottom - content.top).max(1);
        (self.scroll_content_height(data.item_keys.len()) - visible_height
            + self.widget().cu(MIN_CELL_HEIGHT as f32 / 2.0))
        .max(0)
    }

    fn item_rect(&self, linear_index: usize) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        if !data.scroll_container_mode {
            return RECT::default();
        }
        let content = self.scroll_content_rect();
        let scroll = data.scroll_offset.clamp(0, self.scroll_max_offset());
        if data.list_mode {
            let item_height = self.widget().cu(38.0);
            let mut rect = make_rect(
                content.left,
                content.top + linear_index as i32 * item_height - scroll,
                content.right,
                content.top + (linear_index as i32 + 1) * item_height - scroll,
            );
            inflate(&mut rect, -self.widget().cu(4.0), -self.widget().cu(2.0));
            return rect;
        }
        let columns = data.grid_span.columns.max(1);
        let column = (linear_index as i32) % columns;
        let row = (linear_index as i32) / columns;
        let item_width = ((content.right - content.left) / columns).max(1);
        let cell_height = self.cell_height();
        let gap_y = self.row_gap_y();
        let row_step = cell_height + gap_y;
        make_rect(
            content.left + column * item_width,
            content.top + row * row_step - scroll,
            if column + 1 == columns {
                content.right
            } else {
                content.left + (column + 1) * item_width
            },
            content.top + row * row_step + cell_height - scroll,
        )
    }

    fn visible_index_range(&self, item_count: usize) -> (usize, usize) {
        let Some(data) = self.data() else {
            return (0, 0);
        };
        if !data.scroll_container_mode || item_count == 0 {
            return (0, 0);
        }
        let content = self.scroll_content_rect();
        let visible_height = (content.bottom - content.top).max(1);
        let scroll = data.scroll_offset.clamp(0, self.scroll_max_offset());

        if data.list_mode {
            let item_height = self.widget().cu(38.0).max(1);
            let first_row = (scroll / item_height - 1).max(0);
            let last_row = (scroll + visible_height + item_height - 1) / item_height + 1;
            return (
                item_count.min(first_row as usize),
                item_count.min(first_row.max(last_row) as usize),
            );
        }

        let columns = data.grid_span.columns.max(1);
        let row_step = (self.cell_height() + self.row_gap_y()).max(1);
        let first_row = (scroll / row_step - 1).max(0);
        let last_row = (scroll + visible_height + row_step - 1) / row_step + 1;
        (
            item_count.min(first_row as usize * columns as usize),
            item_count.min(first_row.max(last_row) as usize * columns as usize),
        )
    }

    fn inline_capacity(data: &DesktopWidget) -> usize {
        if data.grid_span.columns <= 1 && data.grid_span.rows <= 1 {
            return 4;
        }
        (data.grid_span.columns.max(1) * data.grid_span.rows.max(1) - 1) as usize
    }

    fn all_button_slot(data: &DesktopWidget) -> Option<usize> {
        if data.grid_span.columns <= 1 && data.grid_span.rows <= 1 {
            return None;
        }
        Some((data.grid_span.columns.max(1) * data.grid_span.rows.max(1) - 1) as usize)
    }

    /// Rows that fit into the collection body with the compact pitch. The
    /// collection height stays fixed; changing 「隐藏名称时的行间距」 changes
    /// how many rows (and therefore how many icons) are shown before the
    /// remaining ones fold into the overflow tile.
    fn compact_visible_rows(&self, body: RECT) -> i32 {
        let Some((cell_height, gap)) = self.compact_grid_metrics() else {
            return 0;
        };
        let mut inner = body;
        inflate(&mut inner, -self.widget().cu(4.0), -self.widget().cu(4.0));
        let start_y = inner.top + gap / 2 - self.widget().cu(8.0);
        let usable = inner.bottom - start_y;
        if usable < cell_height {
            return 1;
        }
        let pitch = (cell_height + gap).max(1);
        ((usable - cell_height) / pitch) + 1
    }

    fn inline_capacity_for(&self, data: &DesktopWidget) -> usize {
        if data.grid_span.columns <= 1 && data.grid_span.rows <= 1 {
            return 4;
        }
        if data.scroll_container_mode {
            return Self::inline_capacity(data);
        }
        if self.compact_grid_metrics().is_some() {
            let columns = i64::from(data.grid_span.columns.max(1));
            let rows = i64::from(
                self.compact_visible_rows(self.scrolling.container.body_rect())
                    .max(1),
            );
            return usize::try_from((columns * rows - 1).max(1)).unwrap_or(1);
        }
        Self::inline_capacity(data)
    }

    fn all_button_slot_for(&self, data: &DesktopWidget) -> Option<usize> {
        if data.grid_span.columns <= 1 && data.grid_span.rows <= 1 {
            return None;
        }
        if !data.scroll_container_mode && self.compact_grid_metrics().is_some() {
            return Some(self.inline_capacity_for(data));
        }
        Self::all_button_slot(data)
    }

    fn compact_slot_rect(&self, slot: usize, body: RECT, padding: i32) -> RECT {
        if is_rect_empty_rect(&body) || slot >= 4 {
            return RECT::default();
        }
        const COLUMNS: i32 = 2;
        let padding = padding.max(0);
        let mut body = body;
        inflate(&mut body, -padding, -padding);
        let body_w = (body.right - body.left).max(1);
        let body_h = (body.bottom - body.top).max(1);
        let item_size = (body_w.min(body_h) / COLUMNS).max(1);
        let extra_x = (body_w - item_size * COLUMNS).max(0);
        let extra_y = (body_h - item_size * COLUMNS).max(0);
        let gap_x = if extra_x >= 3 {
            extra_x / 3
        } else if extra_x > 0 {
            1
        } else {
            0
        };
        let gap_y = if extra_y >= 3 {
            extra_y / 3
        } else if extra_y > 0 {
            1
        } else {
            0
        };
        let grid_w = item_size * COLUMNS + gap_x;
        let grid_h = item_size * COLUMNS + gap_y;
        let grid_left = body.left + (body_w - grid_w) / 2;
        let grid_top = body.top + (body_h - grid_h) / 2;
        let column = slot as i32 % COLUMNS;
        let row = slot as i32 / COLUMNS;
        make_rect(
            grid_left + column * (item_size + gap_x),
            grid_top + row * (item_size + gap_y),
            if column + 1 == COLUMNS {
                grid_left + grid_w
            } else {
                grid_left + (column + 1) * item_size + column * gap_x
            },
            if row + 1 == COLUMNS {
                grid_top + grid_h
            } else {
                grid_top + (row + 1) * item_size + row * gap_y
            },
        )
    }

    fn slot_rect(&self, slot: usize, body: RECT) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        if is_rect_empty_rect(&body) || self.app().is_none() {
            return RECT::default();
        }
        let compact = data.grid_span.columns <= 1 && data.grid_span.rows <= 1;
        if compact {
            return self.compact_slot_rect(slot, body, self.widget().cu(6.0));
        }

        let mut body = body;
        inflate(&mut body, -self.widget().cu(4.0), -self.widget().cu(4.0));
        let page = self
            .pages()
            .into_iter()
            .find(|page| page.id == data.grid_cell.page_id);
        let compact_metrics = self.compact_grid_metrics();
        let (cell_height, gap_y) = compact_metrics
            .or_else(|| page.as_ref().map(|page| (page.cell_height, page.gap_y)))
            .unwrap_or((96, 0));
        let columns = data.grid_span.columns.max(1);
        let start_y = body.top + gap_y / 2 - self.widget().cu(8.0);
        let rows = if compact_metrics.is_some() {
            let usable = body.bottom - start_y;
            if usable < cell_height {
                1
            } else {
                ((usable - cell_height) / (cell_height + gap_y).max(1)) + 1
            }
        } else {
            data.grid_span.rows.max(1)
        };
        let column = (slot as i32) % columns;
        let row_index = (slot as i32) / columns;
        if row_index >= rows {
            return RECT::default();
        }
        let width = ((body.right - body.left) / columns).max(1);
        let row_step = cell_height + gap_y;
        let row_offset = collection_row_offset_for_component_spacing(
            row_index,
            rows,
            gap_y,
            self.widget().cell_scale(),
            self.widget().component_spacing_scale(),
        );
        let row_top = start_y + row_index * row_step + row_offset;
        make_rect(
            body.left + column * width,
            row_top,
            if column + 1 == columns {
                body.right
            } else {
                body.left + (column + 1) * width
            },
            row_top + cell_height,
        )
    }

    fn resolve_item(&self, key: &str) -> Option<*mut DesktopItem> {
        if let Some(scene) = self.widget().preview_scene() {
            // SAFETY: the preview scene outlives the draw call.
            return unsafe { (*scene).find_desktop_item(key) }.map(|item| item as *mut DesktopItem);
        }
        let app = self.app()?;
        let index = app.find_item_index_by_key(key)?;
        app.desktop_item_ptr(index)
    }

    #[allow(clippy::vec_box)]
    fn create_icon(
        &self,
        item: *mut DesktopItem,
        cache: &RefCell<Vec<Box<DesktopIcon>>>,
    ) -> ItemPtr {
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        let icon = Box::new(DesktopIcon::new(item, Some(self.self_ptr()), app_host));
        let mut cache = cache.borrow_mut();
        cache.push(icon);
        let icon = cache.last_mut().expect("just pushed");
        &mut **icon as *mut DesktopIcon as *mut dyn Item
    }

    fn draw_thumbnail(
        &self,
        context: &ID2D1DeviceContext,
        item: &DesktopItem,
        rect: RECT,
        selected: bool,
        alpha: f32,
    ) {
        let Some(app) = self.app() else {
            return;
        };
        if is_rect_empty_rect(&rect) {
            return;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        if selected {
            app.draw_d2d_rounded_rectangle(
                &target,
                rect,
                self.widget().cu(7.0) as f32,
                color(0.39, 0.66, 1.0, 0.24 * alpha),
                color(0.39, 0.66, 1.0, 0.78 * alpha),
            );
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let available = 1.max((width - self.widget().cu(6.0)).min(height - self.widget().cu(4.0)));
        let icon_size = self
            .widget()
            .cu(16.0)
            .max(available)
            .min(width.min(height).max(1));
        let icon_x = rect.left + (width - icon_size) / 2;
        let icon_y = rect.top + (height - icon_size) / 2;
        let icon_rect = make_rect(icon_x, icon_y, icon_x + icon_size, icon_y + icon_size);

        if item.icon_state == IconState::Loading {
            app.draw_placeholder_icon(&target, item.sys_icon_index, icon_rect, alpha);
        } else if let Some(bitmap) =
            app.get_or_create_d2d_bitmap(&target, bitmap_handle(&item.icon_bitmap))
        {
            // SAFETY: plain D2D bitmap draw.
            unsafe {
                target.DrawBitmap(
                    &bitmap,
                    Some(&rect_f(&icon_rect)),
                    alpha,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                )
            };
        } else {
            app.draw_placeholder_icon(&target, item.sys_icon_index, icon_rect, alpha);
        }

        if app.should_draw_shortcut_arrow(item.is_shortcut, item.is_application_shortcut)
            && item.icon_state != IconState::Loading
        {
            app.draw_shortcut_arrow_overlay(&target, icon_rect, alpha);
        }
    }

    /// Legacy `Collection::DrawContent`.
    pub fn draw_content(&self, context: &ID2D1DeviceContext, body: RECT) {
        let Some(data) = self.data() else {
            return;
        };
        let Some(app) = self.app() else {
            return;
        };
        if data.item_keys.is_empty() {
            return;
        }
        let preview = self.widget().is_preview_rendering();
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let light = app.is_light_content_theme();
        let personalization = app.resolved_personalization();
        let icon_alpha = personalization.icon_opacity.clamp(0.0, 1.0);

        let privacy_active = data.privacy_mode
            && !app.drag_session_active()
            && !app.external_drag_active()
            && !pt_in_rect(&data.bounds, app.last_mouse_point());

        if data.scroll_container_mode {
            let content = self.content_viewport_rect();
            let clip = app.to_d2d_rect(content);
            // SAFETY: paired with PopAxisAlignedClip below.
            unsafe {
                context.PushAxisAlignedClip(
                    &clip,
                    windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                )
            };
            for slot in self.scrolling.container.cached_slots() {
                let item_key_index = slot.index();
                if item_key_index >= data.item_keys.len() {
                    continue;
                }
                let cell = slot.bounds();
                if cell.bottom <= content.top || cell.top >= content.bottom {
                    continue;
                }
                let Some(icon) = slot.item().map(|item| item as *mut DesktopIcon) else {
                    continue;
                };
                let item_ptr = unsafe { (*icon).desktop_item() };
                if item_ptr.is_null() {
                    continue;
                }
                let item = unsafe { &*item_ptr };
                if !data.list_mode {
                    if privacy_active {
                        self.scrolling
                            .draw_privacy_placeholder(context, cell, &item.name, false, true);
                    } else {
                        let hovered = !preview
                            && !item.selected
                            && pt_in_rect(&cell, app.last_mouse_point())
                            && pt_in_rect(&content, app.last_mouse_point());
                        unsafe {
                            (*icon).draw_with_options(
                                &target,
                                cell,
                                if item.selected {
                                    2
                                } else if hovered {
                                    1
                                } else {
                                    0
                                },
                                light,
                                true,
                            )
                        };
                    }
                } else if privacy_active {
                    self.scrolling
                        .draw_privacy_placeholder(context, cell, &item.name, false, true);
                } else {
                    self.scrolling.draw_list_item(
                        context,
                        cell,
                        bitmap_handle(&item.icon_bitmap),
                        item.sys_icon_index,
                        &item.name,
                        item.selected,
                    );
                }
            }
            // SAFETY: paired with PushAxisAlignedClip above.
            unsafe { context.PopAxisAlignedClip() };
            return;
        }

        let compact = data.grid_span.columns <= 1 && data.grid_span.rows <= 1;
        let inline_capacity = self.inline_capacity_for(data);
        let visible_count = inline_capacity.min(data.item_keys.len());
        let body_rect = self.scrolling.container.body_rect();
        for index in 0..visible_count {
            let Some(slot) = self.scrolling.container.cached_slots().get(index) else {
                continue;
            };
            let Some(icon) = slot.item().map(|item| item as *mut DesktopIcon) else {
                continue;
            };
            let item_ptr = unsafe { (*icon).desktop_item() };
            if item_ptr.is_null() {
                continue;
            }
            let item = unsafe { &*item_ptr };
            let slot_rect = slot.bounds();
            if is_rect_empty_rect(&slot_rect) {
                continue;
            }
            if compact {
                if privacy_active {
                    self.scrolling
                        .draw_privacy_placeholder(context, slot_rect, &item.name, false, false);
                } else {
                    self.draw_thumbnail(context, item, slot_rect, item.selected, icon_alpha);
                }
            } else if privacy_active {
                self.scrolling
                    .draw_privacy_placeholder(context, slot_rect, &item.name, false, true);
            } else {
                let hovered = !preview
                    && pt_in_rect(&slot_rect, app.last_mouse_point())
                    && !item.selected
                    && pt_in_rect(&body_rect, app.last_mouse_point());
                unsafe {
                    (*icon).draw_with_options(
                        &target,
                        slot_rect,
                        if item.selected {
                            2
                        } else if hovered {
                            1
                        } else {
                            0
                        },
                        light,
                        true,
                    )
                };
            }
        }

        let Some(all_slot) = self.all_button_slot_for(data) else {
            return;
        };
        if compact {
            return;
        }
        let all_rect = self.slot_rect(all_slot, body);
        if is_rect_empty_rect(&all_rect) {
            return;
        }
        let mut has_remaining_icon = false;
        for offset in 0..4 {
            let key_index = inline_capacity + offset;
            if key_index < data.item_keys.len()
                && self.resolve_item(&data.item_keys[key_index]).is_some()
            {
                has_remaining_icon = true;
                break;
            }
        }
        if !has_remaining_icon && !pt_in_rect(&all_rect, app.last_mouse_point()) {
            return;
        }

        // The "all" tile is icon-only: a centred 2×2 mosaic of the remaining
        // items filling the slot, without the collection title underneath.
        let mut mosaic_rect = all_rect;
        let mosaic_inset = self.widget().cu(3.0).max(0);
        inflate(&mut mosaic_rect, -mosaic_inset, -mosaic_inset);
        for offset in 0..4 {
            let mut tile = self.compact_slot_rect(offset, mosaic_rect, 0);
            let key_index = inline_capacity + offset;
            if key_index < data.item_keys.len() {
                if let Some(item_ptr) = self.resolve_item(&data.item_keys[key_index]) {
                    let item = unsafe { &*item_ptr };
                    if privacy_active {
                        self.scrolling
                            .draw_privacy_placeholder(context, tile, &item.name, false, true);
                    } else {
                        self.draw_thumbnail(context, item, tile, item.selected, icon_alpha);
                    }
                }
            } else if !has_remaining_icon {
                inflate(&mut tile, -self.widget().cu(2.0), -self.widget().cu(2.0));
                app.draw_d2d_rounded_rectangle(
                    &target,
                    tile,
                    self.widget().cu(3.0) as f32,
                    if light {
                        color(0.0, 0.0, 0.0, 0.12)
                    } else {
                        color(1.0, 1.0, 1.0, 0.24)
                    },
                    if light {
                        color(0.0, 0.0, 0.0, 0.20)
                    } else {
                        color(1.0, 1.0, 1.0, 0.32)
                    },
                );
            }
        }
    }

    /// Legacy `Collection::DrawButtons`.
    pub fn draw_buttons(&self, context: &ID2D1DeviceContext, handle_rect: RECT, _hovered: bool) {
        let Some(data) = self.data() else {
            return;
        };
        let Some(app) = self.app() else {
            return;
        };
        if !data.scroll_container_mode {
            return;
        }
        let bar_scale = self.widget().bar_scale();
        let button_size = self.widget().cu(14.0 * bar_scale);
        let gap = self.widget().cu(4.0 * bar_scale);
        let resize_reserve = self.widget().cu(20.0 * bar_scale);
        let toggle_button = make_rect(
            handle_rect.right - resize_reserve - gap - button_size,
            handle_rect.top + (handle_rect.bottom - handle_rect.top - button_size) / 2,
            handle_rect.right - resize_reserve - gap,
            handle_rect.top + (handle_rect.bottom - handle_rect.top + button_size) / 2,
        );
        let fluent_format = self
            .widget()
            .cu_fluent_text_format(14.0 * bar_scale)
            .or_else(|| app.fluent_icon_text_format())
            .or_else(|| app.fallback_list_item_text_format());
        let hot = pt_in_rect(&toggle_button, app.last_mouse_point());
        let light = app.is_light_content_theme();
        let text_color = if light {
            if hot {
                color(0.10, 0.12, 0.16, 0.85)
            } else {
                color(0.10, 0.12, 0.16, 0.50)
            }
        } else if hot {
            color(1.0, 1.0, 1.0, 0.95)
        } else {
            color(1.0, 1.0, 1.0, 0.60)
        };
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        app.draw_d2d_text(
            &target,
            if data.list_mode {
                "\u{F462}"
            } else {
                "\u{F4ED}"
            },
            toggle_button,
            fluent_format.as_ref(),
            text_color,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
    }

    /// Legacy `Collection::GetContentViewportRect`.
    #[must_use]
    pub fn content_viewport_rect(&self) -> RECT {
        let Some(data) = self.data() else {
            return self.scrolling.container.body_rect();
        };
        if !data.scroll_container_mode {
            return self.scrolling.container.body_rect();
        }
        self.scroll_content_rect()
    }

    /// Legacy `Collection::GetAllButtonRect`.
    #[must_use]
    pub fn all_button_rect(&self) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        if self.app().is_none() || data.scroll_container_mode {
            return RECT::default();
        }
        let mut body = self.scrolling.container.body_rect();
        let compact = data.grid_span.columns <= 1 && data.grid_span.rows <= 1;
        if compact {
            inflate(&mut body, -self.widget().cu(6.0), -self.widget().cu(6.0));
            return body;
        }
        match self.all_button_slot_for(data) {
            Some(slot) => self.slot_rect(slot, body),
            None => RECT::default(),
        }
    }

    /// Legacy `Collection::HitTestWidget`.
    #[must_use]
    pub fn collection_hit_test_widget(&self, pt: POINT) -> WidgetHit {
        let base = self.scrolling.container.hit_test_widget(pt);
        if matches!(base, WidgetHit::None | WidgetHit::ResizeHandle) {
            return base;
        }
        let Some(data) = self.data() else {
            return base;
        };
        if self.app().is_none() || data.widget_type != DesktopWidgetType::Collection {
            return base;
        }
        let frame = self.scrolling.container.frame_rect();
        if !pt_in_rect(&frame, pt) {
            return WidgetHit::None;
        }
        if data.scroll_container_mode {
            if base == WidgetHit::MoveHandle {
                let handle = self.scrolling.container.move_handle_rect();
                let bar_scale = self.widget().bar_scale();
                let button_size = self.widget().cu(14.0 * bar_scale);
                let gap = self.widget().cu(4.0 * bar_scale);
                let resize_reserve = self.widget().cu(20.0 * bar_scale);
                let toggle_button = make_rect(
                    handle.right - resize_reserve - gap - button_size,
                    handle.top + (handle.bottom - handle.top - button_size) / 2,
                    handle.right - resize_reserve - gap,
                    handle.top + (handle.bottom - handle.top + button_size) / 2,
                );
                if pt_in_rect(&toggle_button, pt) {
                    return WidgetHit::ListToggleBtn;
                }
            }
            return base;
        }
        if base == WidgetHit::MoveHandle {
            return base;
        }
        let compact = data.grid_span.columns <= 1 && data.grid_span.rows <= 1;
        if compact {
            return if base == WidgetHit::Content {
                WidgetHit::CollectionOpenBtn
            } else {
                base
            };
        }
        if let Some(all_slot) = self.all_button_slot_for(data) {
            let all_rect = self.slot_rect(all_slot, self.scrolling.container.body_rect());
            if pt_in_rect(&all_rect, pt) {
                return WidgetHit::CollectionOpenBtn;
            }
        }
        base
    }

    /// Legacy `Collection::HitTestDrag` post-processing.
    #[must_use]
    pub fn collection_hit_test_drag(
        &self,
        slot: Option<*mut Slot>,
        region: HitRegion,
        pt: POINT,
    ) -> HitRegion {
        let Some(data) = self.data() else {
            return region;
        };
        if region != HitRegion::Handoff {
            return region;
        }
        let compact = data.grid_span.columns <= 1 && data.grid_span.rows <= 1;
        if !compact {
            return region;
        }
        let Some(slot) = slot else {
            return HitRegion::SortAfter;
        };
        // SAFETY: the slot pointer is owned by the container cache.
        let bounds = unsafe { (*slot).bounds() };
        let cell_height = bounds.bottom - bounds.top;
        if pt.y < bounds.top + cell_height / 2 {
            HitRegion::SortBefore
        } else {
            HitRegion::SortAfter
        }
    }

    /// Legacy `Collection::GetDropInsertIndex`.
    #[must_use]
    pub fn drop_insert_index(&self, target_slot: Option<*mut Slot>, region: HitRegion) -> usize {
        let item_count = self.data().map_or(0, |data| data.item_keys.len());
        let mut insert_at = if let Some(slot) = target_slot {
            // SAFETY: the slot pointer is owned by the container cache.
            unsafe { (*slot).index() }
        } else {
            item_count
        };
        if target_slot.is_some() && region == HitRegion::SortAfter {
            insert_at += 1;
        }
        if self.data().is_some() {
            insert_at.min(item_count)
        } else {
            insert_at
        }
    }

    /// Legacy `Collection::ReorderMembers`.
    pub fn reorder_members(&mut self, indices: &[usize], insert_before: usize) {
        let Some(data) = self.scrolling.container.widget.data_mut() else {
            return;
        };
        let mut moving = Vec::new();
        for index in indices.iter().rev() {
            if *index >= data.item_keys.len() {
                continue;
            }
            moving.push(data.item_keys[*index].clone());
            data.item_keys.remove(*index);
        }
        let mut adjusted = insert_before;
        for index in indices {
            if *index < insert_before {
                adjusted -= 1;
            }
        }
        if adjusted > data.item_keys.len() {
            adjusted = data.item_keys.len();
        }
        for key in moving.iter().rev() {
            data.item_keys.insert(adjusted, key.clone());
            adjusted += 1;
        }
        self.scrolling.container.invalidate_slots();
    }

    /// Legacy `Collection::GetSelectedMemberIndices`.
    #[must_use]
    pub fn selected_member_indices(&self) -> Vec<usize> {
        let Some(data) = self.data() else {
            return Vec::new();
        };
        let Some(app) = self.app() else {
            return Vec::new();
        };
        let mut result = Vec::new();
        for (index, key) in data.item_keys.iter().enumerate() {
            let Some(item_index) = app.find_item_index_by_key(key) else {
                continue;
            };
            if let Some(item) = app.desktop_item_ptr(item_index) {
                // SAFETY: the app owns the desktop item.
                if unsafe { (*item).selected } {
                    result.push(index);
                }
            }
        }
        result
    }

    /// Legacy `Collection::GetSelectedItems`.
    #[must_use]
    pub fn selected_items(&self) -> Vec<*mut dyn Item> {
        let mut cache = self.drag_source_cache.borrow_mut();
        cache.clear();
        let mut result = Vec::new();
        let Some(data) = self.data() else {
            return result;
        };
        let Some(app) = self.app() else {
            return result;
        };
        for key in &data.item_keys {
            let Some(index) = app.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(index) else {
                continue;
            };
            // SAFETY: the app owns the desktop item.
            if !unsafe { (*item_ptr).selected } {
                continue;
            }
            let bounds = app.visible_collection_item_bounds(index);
            if is_rect_empty_rect(&bounds) {
                continue;
            }
            let icon = Box::new(DesktopIcon::new(
                item_ptr,
                Some(self.self_ptr()),
                Some(app.item_render_host_ptr()),
            ));
            cache.push(icon);
            let icon = cache.last_mut().expect("just pushed");
            Item::set_bounds(&mut **icon, bounds);
            result.push(&mut **icon as *mut DesktopIcon as *mut dyn Item);
        }
        result
    }

    /// Legacy `Collection::GetSelectedMemberIndices` accessor form used by
    /// the shared drag helpers.
    #[must_use]
    pub fn member_item(&self, index: usize) -> Option<ItemPtr> {
        let data = self.data()?;
        if index >= data.item_keys.len() {
            return None;
        }
        let app = self.app()?;
        let item_index = app.find_item_index_by_key(&data.item_keys[index])?;
        let item_ptr = app.desktop_item_ptr(item_index)?;
        Some(self.create_icon(item_ptr, &self.drag_source_cache))
    }

    /// Legacy `Collection::ApplyMarqueeSelection`.
    pub fn apply_marquee_selection(&self, content_rect: RECT) {
        let Some(data) = self.data() else {
            return;
        };
        if self.app().is_none() || !data.scroll_container_mode {
            return;
        }
        let scroll = self.scrolling.scroll_offset(self.scroll_max_offset());
        for (index, key) in data.item_keys.iter().enumerate() {
            let mut item_rect = self.item_rect(index);
            item_rect.top += scroll;
            item_rect.bottom += scroll;
            let Some(app) = self.app() else {
                return;
            };
            if let Some(item_index) = app.find_item_index_by_key(key) {
                if let Some(item) = app.desktop_item_ptr(item_index) {
                    // SAFETY: the app owns the desktop item.
                    unsafe { (*item).selected = rects_intersect(&item_rect, &content_rect) };
                }
            }
        }
    }

    fn build_collection_slots(&mut self) -> Vec<Slot> {
        self.slot_item_cache.borrow_mut().clear();
        let Some(data) = self.data().cloned() else {
            return Vec::new();
        };
        let mut slots = Vec::new();
        let parent = self.self_ptr();

        if data.scroll_container_mode {
            let (first, last) = self.visible_index_range(data.item_keys.len());
            for index in first..last {
                let cell = self.item_rect(index);
                if is_rect_empty_rect(&cell) {
                    continue;
                }
                let mut slot = Slot::new(Some(parent), cell, index);
                let item = self.create_slot_item(index);
                if let Some(item) = item {
                    // SAFETY: slot items are owned by the widget model.
                    unsafe { (*item).set_bounds(cell) };
                }
                slot.set_item(item);
                slots.push(slot);
            }
            return slots;
        }

        let inline_capacity = self.inline_capacity_for(&data);
        let visible = inline_capacity.min(data.item_keys.len());
        let body = self.scrolling.container.body_rect();
        for index in 0..visible {
            let cell = self.slot_rect(index, body);
            if is_rect_empty_rect(&cell) {
                continue;
            }
            let mut slot = Slot::new(Some(parent), cell, index);
            let item = self.create_slot_item(index);
            if let Some(item) = item {
                // SAFETY: slot items are owned by the widget model.
                unsafe { (*item).set_bounds(cell) };
            }
            slot.set_item(item);
            slots.push(slot);
        }
        slots
    }

    fn create_slot_item(&self, index: usize) -> Option<ItemPtr> {
        let data = self.data()?;
        if index >= data.item_keys.len() || self.app().is_none() {
            return None;
        }
        if !data.scroll_container_mode && index >= self.inline_capacity_for(data) {
            return None;
        }
        let item_ptr = self.resolve_item(&data.item_keys[index])?;
        Some(self.create_icon(item_ptr, &self.slot_item_cache))
    }

    fn slot_count(&self) -> usize {
        let Some(data) = self.data() else {
            return 0;
        };
        if data.item_keys.is_empty() {
            return 0;
        }
        if data.scroll_container_mode {
            return data.item_keys.len();
        }
        self.inline_capacity_for(data).min(data.item_keys.len())
    }

    fn insertion_style_value(&self) -> BarStyle {
        let Some(data) = self.data() else {
            return BarStyle::VBar;
        };
        if !data.scroll_container_mode {
            return BarStyle::VBar;
        }
        if data.list_mode {
            BarStyle::HBar
        } else {
            BarStyle::VBar
        }
    }

    fn item_height_value(&self) -> i32 {
        let Some(data) = self.data() else {
            return self.widget().cu(136.0);
        };
        if !data.scroll_container_mode {
            return self.widget().cu(136.0);
        }
        if data.list_mode {
            self.widget().cu(38.0)
        } else {
            self.cell_height()
        }
    }

    fn item_width_value(&self) -> i32 {
        let Some(data) = self.data() else {
            return self.widget().cu(92.0);
        };
        if !data.scroll_container_mode {
            return self.widget().cu(92.0);
        }
        let content = self.scroll_content_rect();
        if data.list_mode {
            return (content.right - content.left - self.widget().cu(8.0)).max(1);
        }
        let columns = data.grid_span.columns.max(1);
        ((content.right - content.left) / columns).max(1)
    }

    fn single_column_value(&self) -> bool {
        self.data()
            .is_some_and(|data| data.scroll_container_mode && data.list_mode)
    }
}

impl Item for Collection {
    fn kind(&self) -> crate::core::item::ItemKind {
        crate::core::item::ItemKind::Widget
    }

    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        self.widget().data()
    }

    fn title(&self) -> String {
        Item::title(self.widget())
    }

    fn path(&self) -> String {
        String::new()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        Item::bounds(self.widget())
    }

    fn set_bounds(&mut self, bounds: RECT) {
        if let Some(data) = self.scrolling.container.widget.data_mut() {
            data.bounds = bounds;
        }
    }

    fn is_selected(&self) -> bool {
        Item::is_selected(self.widget())
    }

    fn set_selected(&mut self, selected: bool) {
        if let Some(data) = self.scrolling.container.widget.data_mut() {
            data.selected = selected;
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        None
    }

    fn draw(&mut self, _context: &ID2D1RenderTarget, _rect: RECT, _state: i32) {}

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

impl Container for Collection {
    fn title(&self) -> String {
        Item::title(self.widget())
    }

    fn slot_surface_kind(&self) -> SlotSurfaceKind {
        slot_contract::surface_for_widget_type(DesktopWidgetType::Collection)
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.scrolling.container.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.scrolling.container.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        self.build_collection_slots()
    }

    fn on_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        let Some(app) = self.app() else {
            return;
        };
        app.execute_widget_drop(
            source_items,
            origin,
            self.self_ptr(),
            target_slot,
            region,
            mods,
        );
    }

    fn draw_chrome(&mut self, context: &ID2D1DeviceContext, mouse_pt: POINT) {
        let _ = self.slots();
        let metrics = WidgetScrollMetrics {
            scroll_offset: self.scrolling.scroll_offset(self.scroll_max_offset()),
            total_content_height: self.total_content_height_value(),
            visible_content_height: self.visible_content_height_value(),
        };
        self.scrolling.container.draw_chrome(
            context,
            mouse_pt,
            metrics,
            &|context, body| self.draw_content(context, body),
            &|context, handle, hovered| self.draw_buttons(context, handle, hovered),
        );
    }

    fn bounds(&self) -> RECT {
        Item::bounds(self.widget())
    }

    fn insertion_style(&self) -> BarStyle {
        self.insertion_style_value()
    }

    fn selected_items(&self) -> Vec<*mut dyn Item> {
        self.selected_items()
    }

    fn hit_test_drag(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        let (base_ptr, base_len) = {
            let slots = self.slots();
            (slots.as_ptr(), slots.len())
        };
        // SAFETY: the slot list is built and not mutated during this call.
        let slots = unsafe { std::slice::from_raw_parts(base_ptr, base_len) };
        let (base_index, base_region) =
            self.scrolling
                .container
                .hit_test_drag(slots, self.single_column_value(), pt);
        let slot_ptr = match base_index {
            Some(index) => {
                let slots = self.slots();
                // SAFETY: `index` is within the built slot list.
                unsafe { slots.as_ptr().add(index) as *mut Slot }
            }
            None => std::ptr::null_mut(),
        };
        let region = self.collection_hit_test_drag(Some(slot_ptr), base_region, pt);
        (slot_ptr, region)
    }

    fn drag_hint(
        &self,
        slot: *mut Slot,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        self.scrolling.container.drag_hint(
            self.self_ptr(),
            if slot.is_null() { None } else { Some(slot) },
            region,
            source_items,
            origin,
            mods,
        )
    }

    fn draw_drop_preview(&self, context: &ID2D1DeviceContext, slot: *mut Slot, region: HitRegion) {
        self.scrolling.container.draw_drop_preview(
            context,
            if slot.is_null() { None } else { Some(slot) },
            region,
            self.single_column_value(),
        );
    }

    fn needs_shell_reload_after_drop(&self) -> bool {
        false
    }
}

impl Collection {
    fn total_content_height_value(&self) -> i32 {
        self.data().map_or(0, |data| {
            if data.scroll_container_mode {
                self.scroll_content_height(data.item_keys.len())
            } else {
                0
            }
        })
    }

    fn visible_content_height_value(&self) -> i32 {
        let content = self.scroll_content_rect();
        (content.bottom - content.top).max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget_data() -> DesktopWidget {
        let mut data = DesktopWidget::new();
        data.bounds = make_rect(100, 100, 300, 300);
        data.item_keys = vec![
            "a".to_owned(),
            "b".to_owned(),
            "c".to_owned(),
            "d".to_owned(),
        ];
        data
    }

    fn make_collection(data: &mut DesktopWidget) -> Collection {
        Collection::new(Some(data as *mut DesktopWidget), None)
    }

    #[test]
    fn inline_capacity_matches_the_legacy_grid_rules() {
        let mut data = widget_data();
        data.grid_span = crate::types::GridSpan {
            columns: 1,
            rows: 1,
        };
        assert_eq!(Collection::inline_capacity(&data), 4);
        assert_eq!(Collection::all_button_slot(&data), None);
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        assert_eq!(Collection::inline_capacity(&data), 3);
        assert_eq!(Collection::all_button_slot(&data), Some(3));
    }

    #[test]
    fn compact_slots_split_the_body_into_a_2x2_grid() {
        let mut data = widget_data();
        let collection = make_collection(&mut data);
        let body = make_rect(0, 0, 100, 100);
        assert_eq!(
            collection.compact_slot_rect(0, body, 0),
            make_rect(0, 0, 50, 50)
        );
        assert_eq!(
            collection.compact_slot_rect(1, body, 0),
            make_rect(50, 0, 100, 50)
        );
        assert_eq!(
            collection.compact_slot_rect(2, body, 0),
            make_rect(0, 50, 50, 100)
        );
        assert_eq!(
            collection.compact_slot_rect(3, body, 0),
            make_rect(50, 50, 100, 100)
        );
        assert_eq!(collection.compact_slot_rect(4, body, 0), RECT::default());
    }

    #[test]
    fn list_mode_rows_are_stacked_and_scrolled() {
        let mut data = widget_data();
        data.scroll_container_mode = true;
        data.list_mode = true;
        let collection = make_collection(&mut data);
        let content = collection.scroll_content_rect();
        let first = collection.item_rect(0);
        let second = collection.item_rect(1);
        assert_eq!(first.left, content.left + collection.widget().cu(4.0));
        assert_eq!(second.top - first.top, collection.widget().cu(38.0));
        assert_eq!(first.top, content.top + collection.widget().cu(2.0));
    }

    #[test]
    fn reorder_members_matches_the_legacy_reverse_removal() {
        let mut data = widget_data();
        let mut collection = make_collection(&mut data);
        collection.reorder_members(&[3, 1], 4);
        let data = collection.widget().data_ref().expect("data");
        assert_eq!(
            data.item_keys,
            vec![
                "a".to_owned(),
                "c".to_owned(),
                "b".to_owned(),
                "d".to_owned()
            ]
        );
    }

    #[test]
    fn slot_count_is_clamped_to_inline_capacity() {
        let mut data = widget_data();
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        let collection = make_collection(&mut data);
        assert_eq!(collection.slot_count(), 3);
        let mut data = widget_data();
        data.scroll_container_mode = true;
        let collection = make_collection(&mut data);
        assert_eq!(collection.slot_count(), 4);
    }
}
