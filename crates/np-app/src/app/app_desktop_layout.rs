//! Port of the legacy `src/app/app_desktop_layout.cpp` model half.
//!
//! Grid geometry for desktop items and widgets, plus the runtime
//! container/object tree rebuild (`rebuild_containers_and_items`).

use windows::Win32::Foundation::RECT;

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::{get_grid_rect, slot_from_cell};
use crate::constants::DOCK_PAGE_ID;
use crate::types::{DesktopItem, DesktopWidget, GridSpan};
use crate::utils::{calculate_widget_cell_scale, to_upper_invariant};
use crate::widgets::guide_widget_rules;

impl DesktopApp {
    /// Legacy `IsItemInAnyWidget`.
    #[must_use]
    pub(crate) fn is_item_in_any_widget(&self, item: &DesktopItem) -> bool {
        // 旧版 `IsItemInAnyWidget` 走已收纳键缓存（collectedKeysCache_），
        // 每次查询 O(1)。此前这里逐个组件、逐个成员键做大写比较：拖拽桌面
        // 图标时热路径（命中占用检查/落点预览每帧多次）会放大成
        // O(项 × 组件 × 成员) 的分配风暴，表现为拖动非常卡顿甚至卡死。
        let key = to_upper_invariant(&item.layout_key);
        if key.is_empty() {
            return false;
        }
        self.collected_keys_cache.contains(&key)
    }

    /// Legacy `RemoveRedundantGuideWidgets`.
    pub(crate) fn remove_redundant_guide_widgets(&mut self) -> bool {
        let mut pages_with_visible_items = std::collections::HashSet::new();
        let mut pages_with_other_widgets = std::collections::HashSet::new();

        for item in &self.items {
            if !item.name.is_empty()
                && !item.grid_cell.page_id.is_empty()
                && item.grid_cell.page_id != DOCK_PAGE_ID
                && !self.is_item_in_any_widget(item)
            {
                pages_with_visible_items.insert(item.grid_cell.page_id.clone());
            }
        }
        for widget in &self.widgets {
            if widget.widget_type != crate::types::DesktopWidgetType::Guide
                && !self.is_grouped_widget(widget)
                && !widget.grid_cell.page_id.is_empty()
                && widget.grid_cell.page_id != DOCK_PAGE_ID
            {
                pages_with_other_widgets.insert(widget.grid_cell.page_id.clone());
            }
        }

        let previous_count = self.widgets.len();
        self.widgets.retain(|widget| {
            if widget.widget_type != crate::types::DesktopWidgetType::Guide {
                return true;
            }
            !guide_widget_rules::should_remove(
                pages_with_visible_items.contains(&widget.grid_cell.page_id),
                pages_with_other_widgets.contains(&widget.grid_cell.page_id),
            )
        });
        self.widgets.len() != previous_count
    }

    /// Legacy `ClampWidgetGridSpan`.
    #[must_use]
    pub(crate) fn clamp_widget_grid_span(
        widget: &DesktopWidget,
        span: GridSpan,
        available_columns: i32,
        available_rows: i32,
    ) -> GridSpan {
        let page_max_columns = available_columns.max(1);
        let page_max_rows = available_rows.max(1);
        let max_columns = if widget.max_grid_span.columns > 0 {
            page_max_columns.min(widget.max_grid_span.columns)
        } else {
            page_max_columns
        };
        let max_rows = if widget.max_grid_span.rows > 0 {
            page_max_rows.min(widget.max_grid_span.rows)
        } else {
            page_max_rows
        };
        let min_columns = max_columns.min(widget.min_grid_span.columns.max(1));
        let min_rows = max_rows.min(widget.min_grid_span.rows.max(1));
        GridSpan {
            columns: span.columns.clamp(min_columns, max_columns),
            rows: span.rows.clamp(min_rows, max_rows),
        }
    }

    /// Legacy `LayoutItems`.
    pub(crate) fn layout_items(&mut self) {
        // Guide is a temporary empty-page placeholder. It is removed once
        // another visible item or standalone widget occupies the page.
        self.remove_redundant_guide_widgets();

        let first_page_id = self.get_first_page_grid_page().map(|page| page.id.clone());
        let resolved_personalization = self.get_resolved_personalization();
        let compact_item_grid = !resolved_personalization.show_icon_titles;
        // Widget frames and desktop rows are laid out on a fixed compact grid:
        // changing 「隐藏名称时的行间距」 only affects icon spacing inside
        // widgets, never widget heights or desktop row positions.
        let compact_gap_scale = 1.0;
        let pages: Vec<(String, i32, i32, i32, i32)> = self
            .grid_pages
            .iter()
            .map(|page| {
                (
                    page.id.clone(),
                    page.columns,
                    page.rows,
                    page.cell_width,
                    page.cell_height,
                )
            })
            .collect();

        for item in &mut self.items {
            if item.name.is_empty() {
                item.bounds = RECT::default();
                continue;
            }
            if !pages.is_empty() && item.grid_cell.page_id.is_empty() {
                if let Some(first_page_id) = &first_page_id {
                    item.grid_cell.page_id = first_page_id.clone();
                }
            }
            if let Some((_, columns, rows, _, _)) =
                pages.iter().find(|page| page.0 == item.grid_cell.page_id)
            {
                item.grid_span.columns = item.grid_span.columns.clamp(1, (*columns).max(1));
                item.grid_span.rows = item.grid_span.rows.clamp(1, (*rows).max(1));
                item.grid_cell.column = item
                    .grid_cell
                    .column
                    .clamp(0, (*columns - item.grid_span.columns).max(0));
                item.grid_cell.row = item
                    .grid_cell
                    .row
                    .clamp(0, (*rows - item.grid_span.rows).max(0));
            }
            item.slot = slot_from_cell(&self.grid_pages, &item.grid_cell);
            item.bounds = crate::app::grid_geometry::get_item_grid_rect_scaled(
                &self.grid_pages,
                &item.grid_cell,
                item.grid_span,
                compact_item_grid,
                compact_gap_scale,
            );
        }

        let grouped: Vec<bool> = self
            .widgets
            .iter()
            .map(|widget| self.is_grouped_widget(widget))
            .collect();
        for (index, widget) in self.widgets.iter_mut().enumerate() {
            if grouped[index] {
                widget.bounds = RECT::default();
                widget.cell_scale = 1.0;
                continue;
            }
            if !pages.is_empty() && widget.grid_cell.page_id.is_empty() {
                if let Some(first_page_id) = &first_page_id {
                    widget.grid_cell.page_id = first_page_id.clone();
                }
            }
            if let Some((_, columns, rows, cell_width, cell_height)) =
                pages.iter().find(|page| page.0 == widget.grid_cell.page_id)
            {
                let current_span = widget.grid_span;
                widget.grid_span =
                    DesktopApp::clamp_widget_grid_span(widget, current_span, *columns, *rows);
                widget.grid_cell.column = widget
                    .grid_cell
                    .column
                    .clamp(0, (*columns - widget.grid_span.columns).max(0));
                widget.grid_cell.row = widget
                    .grid_cell
                    .row
                    .clamp(0, (*rows - widget.grid_span.rows).max(0));
                widget.cell_scale = calculate_widget_cell_scale(*cell_width, *cell_height);
            } else {
                widget.cell_scale = 1.0;
            }
            widget.bounds = if compact_item_grid {
                crate::app::grid_geometry::get_compact_widget_grid_rect(
                    &self.grid_pages,
                    &widget.grid_cell,
                    widget.grid_span,
                    compact_gap_scale,
                )
            } else {
                get_grid_rect(&self.grid_pages, &widget.grid_cell, widget.grid_span)
            };
        }

        self.rebuild_containers_and_items();
    }
}

impl DesktopApp {
    /// 与旧版 `containers_` 相同的命中测试容器顺序：桌面网格、独立组件容器、
    /// Dock 容器。组件容器由组件实例持有（在 `widget_container_ptrs` 中），
    /// 与 `self.containers` 里的拥有型容器一起按旧版顺序暴露给拖放命中测试。
    pub(crate) fn container_hit_test_ptrs(&self) -> Vec<crate::core::container::ContainerPtr> {
        let mut ptrs = Vec::with_capacity(self.containers.len() + self.widget_container_ptrs.len());
        if let Some(grid) = self.containers.first() {
            ptrs.push(
                &**grid as *const dyn crate::core::container::Container
                    as *mut dyn crate::core::container::Container,
            );
        }
        for &container in &self.widget_container_ptrs {
            if !container.is_null() {
                ptrs.push(container);
            }
        }
        for container in self.containers.iter().skip(1) {
            ptrs.push(
                &**container as *const dyn crate::core::container::Container
                    as *mut dyn crate::core::container::Container,
            );
        }
        ptrs
    }

    /// Legacy `RebuildContainersAndItems`.
    pub(crate) fn rebuild_containers_and_items(&mut self) {
        let was_dragging = self.drag_session.is_active();
        if was_dragging {
            self.drag_session.detach_runtime_bindings();
        }

        // Everything below points into the runtime tree that is about to be
        // destroyed.
        self.dock_container_ptrs.clear();
        self.container_widget_data.clear();
        self.widget_container_ptrs.clear();
        self.containers.clear();
        self.items_oo.clear();
        self.widget_instances.clear();
        self.desktop_grid_ptr = crate::app::app_host::null_container_ptr();

        self.refresh_collected_keys_cache();
        let collected_keys = self.collected_keys_cache.clone();

        let app_ptr = self.self_ptr.get();
        let host_ptr: Option<*mut dyn crate::core::desktop::DesktopHost> = if app_ptr.is_null() {
            None
        } else {
            Some(app_ptr as *mut dyn crate::core::desktop::DesktopHost)
        };
        let render_host_ptr: Option<*mut dyn crate::core::item::ItemRenderHost> =
            if app_ptr.is_null() {
                None
            } else {
                Some(app_ptr as *mut dyn crate::core::item::ItemRenderHost)
            };
        let widget_app_ptr: Option<crate::widgets::widget_base::WidgetAppPtr> = if app_ptr.is_null()
        {
            None
        } else {
            Some(app_ptr as *mut dyn crate::widgets::widget_base::WidgetApp)
        };

        // DesktopGrid.
        let pages_ptr: *mut Vec<crate::types::GridPage> = &mut self.grid_pages;
        let items_ptr: *mut Vec<crate::types::DesktopItem> = &mut self.items;
        let mut grid = Box::new(crate::core::desktop::DesktopGrid::new(
            Some(pages_ptr),
            Some(items_ptr),
            host_ptr,
        ));
        let grid_ptr: crate::core::container::ContainerPtr = &mut *grid
            as *mut crate::core::desktop::DesktopGrid
            as crate::core::container::ContainerPtr;
        self.desktop_grid_ptr = grid_ptr;
        self.containers
            .push(grid as Box<dyn crate::core::container::Container>);

        // DesktopIcon for each non-collected desktop item.
        for index in 0..self.items.len() {
            let item = &mut self.items[index];
            if item.name.is_empty() {
                continue;
            }
            if collected_keys.contains(&to_upper_invariant(&item.layout_key)) {
                continue;
            }
            self.items_oo
                .push(Box::new(crate::core::item::DesktopIcon::new(
                    item as *mut DesktopItem,
                    Some(grid_ptr),
                    render_host_ptr,
                )));
        }

        // Widgets.
        for index in 0..self.widgets.len() {
            let widget_type = self.widgets[index].widget_type;
            let widget_key = to_upper_invariant(&self.widgets[index].id);
            let grouped = self.is_grouped_widget(&self.widgets[index]);
            if grouped && widget_type != crate::types::DesktopWidgetType::Collection {
                continue;
            }
            let dock_exclusive = self.is_dock_exclusive_widget_id(&widget_key);
            let data_ptr = &mut self.widgets[index] as *mut DesktopWidget;
            let Some(mut instance) =
                crate::widgets::widget_base::create_widget(Some(data_ptr), widget_app_ptr)
            else {
                continue;
            };
            if let Some(container_ptr) = instance.container_ptr() {
                self.widget_container_ptrs.push(container_ptr);
                self.container_widget_data
                    .insert((container_ptr as *mut ()) as usize, data_ptr);
            } else if dock_exclusive {
                // Dock-exclusive non-container widgets stay model-only.
            }
            self.widget_instances.push(instance);
        }

        // Dock containers.
        if self.general_settings.dock_enabled {
            let dock_areas = self.dock_areas.clone();
            for area in dock_areas {
                if area.right <= area.left || area.bottom <= area.top {
                    continue;
                }
                let dock_host_ptr: Option<crate::core::dock::DockHostPtr> = if app_ptr.is_null() {
                    None
                } else {
                    Some(app_ptr as *mut dyn crate::core::dock::DockHost)
                };
                let entries_ptr: *mut Vec<crate::types::DockEntry> = &mut self.dock_entries;
                let mut dock = Box::new(crate::core::dock::DockContainer::new(
                    dock_host_ptr,
                    Some(entries_ptr),
                    area,
                ));
                let dock_ptr: crate::core::container::ContainerPtr = &mut *dock
                    as *mut crate::core::dock::DockContainer
                    as crate::core::container::ContainerPtr;
                self.dock_container_ptrs.push(dock_ptr);
                self.containers
                    .push(dock as Box<dyn crate::core::container::Container>);
            }
        }

        self.rebind_drag_source_after_rebuild();
        if was_dragging && !self.drag_session.is_active() {
            self.mouse_down = false;
            self.mouse_down_widget_index = usize::MAX;
            self.hide_drag_hint_window();
            // SAFETY: releases the capture owned by the overlay window.
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
        }
        self.invalidate_drag_static_scene();
    }
}
