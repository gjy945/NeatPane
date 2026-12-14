//! Maps enumerated desktop items onto per-monitor grid pages.

use std::collections::HashMap;
use std::sync::Arc;

use td_core::{
    DesktopItem, Dpi, GridMetrics, ItemKind, ItemPlacement, Layout, Monitor, Rect, SavedPlacement,
};
use td_render::{
    DesktopTarget, IconImage, ItemKind as RenderItemKind, ItemSlot, ItemVisual, PageGrid,
    WidgetVisual,
};

/// The render scene plus the positions to persist.
#[derive(Debug, Default)]
pub struct Scene {
    /// Items to draw.
    pub visuals: Vec<ItemVisual>,
    /// Current item positions, one entry per placed item.
    pub placements: Vec<SavedPlacement>,
    /// Grid pages used for drop targeting.
    pub grids: Vec<PageGrid>,
    /// Widget cards shown on the desktop.
    pub widgets: Vec<WidgetVisual>,
}

/// Builds the render scene for the current monitors.
///
/// Saved positions win when their item, monitor, page and cell are still valid;
/// remaining items fill the first free cells left to right. Items that fit
/// nowhere are omitted from the scene.
#[cfg(test)]
#[must_use]
pub fn build_scene(
    items: &[DesktopItem],
    targets: &[DesktopTarget],
    icons: &HashMap<String, Arc<IconImage>>,
    saved: &[SavedPlacement],
) -> Scene {
    build_scene_with_widgets(items, targets, icons, saved, &[])
}

/// Builds the scene and reserves the bottom grid row for a widget card.
///
/// The primary monitor loses one row of item cells; the widget spans two cells
/// at the bottom right of that row. Other monitors keep every row.
#[must_use]
pub fn build_scene_with_widgets(
    items: &[DesktopItem],
    targets: &[DesktopTarget],
    icons: &HashMap<String, Arc<IconImage>>,
    saved: &[SavedPlacement],
    widget_lines: &[String],
) -> Scene {
    if items.is_empty() || targets.is_empty() {
        return Scene::default();
    }

    let monitors: Vec<Monitor> = targets
        .iter()
        .map(|target| Monitor {
            id: target.monitor_id.clone(),
            bounds: target.bounds,
            work_area: target.work_area,
            dpi: target.dpi,
            is_primary: target.primary,
        })
        .collect();

    let mut layout = Layout::new();
    let order = layout.sync_monitors(&monitors);
    let mut pages = Vec::with_capacity(order.len());
    for (index, monitor_id) in order.iter().enumerate() {
        let Some(monitor) = layout.monitors.get(monitor_id) else {
            continue;
        };
        let primary = targets
            .iter()
            .find(|target| target.monitor_id == *monitor_id)
            .is_some_and(|target| target.primary);
        let reserved = if widget_lines.is_empty() || !primary {
            0
        } else {
            1
        };
        let metrics = grid_metrics_with_reserved(monitor.work_area, monitor.dpi, reserved);
        let page_id = format!("page-{index}");
        if layout
            .ensure_page_for_monitor(monitor_id, &page_id, metrics)
            .is_ok()
        {
            pages.push(page_id);
        }
    }

    let placement = ItemPlacement::arrange(items, &layout, &pages, saved);
    let mut scene = Scene {
        visuals: Vec::with_capacity(placement.placements.len()),
        placements: Vec::with_capacity(placement.placements.len()),
        grids: Vec::with_capacity(pages.len()),
        widgets: Vec::new(),
    };

    for page_id in &pages {
        let Some(page) = layout.pages.get(page_id) else {
            continue;
        };
        let Some(monitor_id) = page.monitor_id.clone() else {
            continue;
        };
        scene.grids.push(PageGrid {
            page_id: page_id.clone(),
            monitor_id,
            area: page.area,
            metrics: page.metrics.clone(),
        });
    }

    if !widget_lines.is_empty() {
        if let Some(grid) = scene.grids.iter().find(|grid| {
            targets
                .iter()
                .any(|target| target.primary && target.monitor_id == grid.monitor_id)
        }) {
            let span = 2.min(grid.metrics.columns);
            scene.widgets.push(WidgetVisual {
                id: "clock".into(),
                title: "时钟 / Clock".into(),
                lines: widget_lines.to_vec(),
                bounds: widget_bounds(grid.area, &grid.metrics, span),
                draws: Vec::new(),
                collection: None,
            });
        }
    }

    for placed in &placement.placements {
        let Some(monitor_id) = layout
            .pages
            .get(&placed.page_id)
            .and_then(|page| page.monitor_id.clone())
        else {
            continue;
        };
        scene.placements.push(SavedPlacement {
            item_id: placed.item.id.clone(),
            monitor_id,
            cell: placed.cell,
        });

        let Some(bounds) = placed.rect(&layout) else {
            continue;
        };
        scene.visuals.push(ItemVisual {
            id: placed.item.id.clone(),
            label: placed.item.name.clone(),
            kind: render_kind(placed.item.kind),
            bounds,
            selected: false,
            icon: icons.get(&placed.item.id).cloned(),
            dock: false,
            slot: Some(ItemSlot {
                page_id: placed.page_id.clone(),
                cell: placed.cell,
            }),
        });
    }

    scene
}

/// Chooses a grid that fits the work area at the monitor's effective DPI.
#[cfg(test)]
#[must_use]
pub fn grid_metrics(area: Rect, dpi: Dpi) -> GridMetrics {
    grid_metrics_with_reserved(area, dpi, 0)
}

/// Chooses a grid that leaves `reserved_rows` free at the bottom.
#[must_use]
pub fn grid_metrics_with_reserved(area: Rect, dpi: Dpi, reserved_rows: u32) -> GridMetrics {
    let scale_x = dpi.scale_x();
    let scale_y = dpi.scale_y();
    let spacing = td_core::DesktopStyle::load().spacing_scale();
    let cell_width = (72.0 * scale_x).round().max(40.0) as u32;
    let cell_height = (92.0 * scale_y).round().max(48.0) as u32;
    let gap = (4.0 * scale_x * spacing).round().max(1.0) as u32;
    let margin = (8.0 * scale_x).round() as u32;

    let usable_width = area.width().saturating_sub(margin.saturating_mul(2));
    let usable_height = area.height().saturating_sub(margin.saturating_mul(2));
    let columns =
        ((usable_width.saturating_add(gap)) / (cell_width.saturating_add(gap))).clamp(1, 24);
    let rows = ((usable_height.saturating_add(gap)) / (cell_height.saturating_add(gap)))
        .clamp(1, 10)
        .saturating_sub(reserved_rows)
        .max(1);

    GridMetrics {
        columns,
        rows,
        cell_width,
        cell_height,
        gap_x: gap,
        gap_y: gap,
        margin_x: margin,
        margin_y: margin,
    }
}

fn widget_bounds(area: Rect, metrics: &GridMetrics, span: u32) -> Rect {
    let left = area.left
        + metrics.margin_x as i32
        + (metrics.columns - span) as i32 * metrics.pitch_x() as i32;
    let top = area.top + metrics.margin_y as i32 + metrics.rows as i32 * metrics.pitch_y() as i32;
    Rect::from_xywh(
        left,
        top,
        span * metrics.cell_width + (span - 1) * metrics.gap_x,
        metrics.cell_height,
    )
}

pub(crate) fn render_kind(kind: ItemKind) -> RenderItemKind {
    match kind {
        ItemKind::File => RenderItemKind::File,
        ItemKind::Folder => RenderItemKind::Folder,
        ItemKind::Shortcut => RenderItemKind::Shortcut,
        ItemKind::Other => RenderItemKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::{build_scene, build_scene_with_widgets, grid_metrics};
    use td_core::{DesktopItem, Dpi, GridCell, ItemKind, Rect, SavedPlacement};
    use td_render::{DesktopTarget, IconImage};

    fn target(id: &str, left: i32, primary: bool) -> DesktopTarget {
        DesktopTarget {
            monitor_id: id.to_owned(),
            bounds: Rect::from_xywh(left, 0, 1920, 1080),
            work_area: Rect::from_xywh(left, 0, 1920, 1040),
            dpi: Dpi::default(),
            native_handle: 1,
            primary,
        }
    }

    fn items(count: usize) -> Vec<DesktopItem> {
        (0..count)
            .map(|index| {
                DesktopItem::new(
                    format!("item-{index}"),
                    format!("Item {index}"),
                    format!("C:/Desktop/item-{index}.txt"),
                    ItemKind::File,
                )
            })
            .collect()
    }

    #[test]
    fn grid_metrics_fit_the_work_area() {
        let metrics = grid_metrics(Rect::from_xywh(0, 0, 1920, 1040), Dpi::default());
        assert_eq!(metrics.cell_width, 72);
        assert_eq!(metrics.cell_height, 92);
        assert!(metrics.columns >= 1 && metrics.columns <= 24);
        assert!(metrics.rows >= 1 && metrics.rows <= 10);
        assert!(metrics.margin_x * 2 + metrics.columns * metrics.pitch_x() <= 1920);
    }

    #[test]
    fn scene_starts_on_the_left_monitor_and_overflows() {
        let targets = [target("m1", 0, true), target("m2", 1920, false)];
        let scene = build_scene(&items(250), &targets, &HashMap::new(), &[]);
        assert_eq!(scene.visuals.len(), 250);
        assert_eq!(scene.placements.len(), 250);
        assert!(scene.visuals[0].bounds.left < 1920);
        assert!(scene.visuals[249].bounds.left >= 1920);
    }

    #[test]
    fn scene_restores_saved_positions() {
        let saved = [SavedPlacement {
            item_id: "item-1".to_owned(),
            monitor_id: "m1".to_owned(),
            cell: GridCell::new(2, 1),
        }];
        let scene = build_scene(&items(2), &[target("m1", 0, true)], &HashMap::new(), &saved);

        let item_1 = scene
            .visuals
            .iter()
            .find(|visual| visual.id == "item-1")
            .expect("item-1");
        // margin 8 + 2 * pitch 76, margin 8 + 1 * pitch 96.
        assert_eq!(item_1.bounds.left, 160);
        assert_eq!(item_1.bounds.top, 104);
        assert!(scene
            .placements
            .iter()
            .any(|placement| placement.item_id == "item-1"
                && placement.monitor_id == "m1"
                && placement.cell == GridCell::new(2, 1)));
    }

    #[test]
    fn scene_attaches_matching_icons() {
        let icon = Arc::new(IconImage::new(1, 1, vec![0, 0, 0, 0]).expect("icon"));
        let mut icons = HashMap::new();
        icons.insert("item-0".to_owned(), icon.clone());

        let scene = build_scene(&items(1), &[target("m1", 0, true)], &icons, &[]);
        assert_eq!(scene.visuals[0].icon.as_deref(), Some(icon.as_ref()));
    }

    #[test]
    fn widget_reserves_the_bottom_row_and_avoids_items() {
        let targets = [target("m1", 0, true)];
        let lines = ["12:00".to_owned()];
        let scene = build_scene_with_widgets(&items(20), &targets, &HashMap::new(), &[], &lines);

        assert_eq!(scene.grids[0].metrics.rows, 9);
        assert_eq!(scene.widgets.len(), 1);
        let widget = &scene.widgets[0];
        assert_eq!(widget.title, "时钟 / Clock");
        assert_eq!(widget.lines, lines);
        // The reserved row starts below nine 92 DIP cells and their gaps.
        assert!(widget.bounds.top >= 8 + 9 * 96);
        assert!(scene
            .visuals
            .iter()
            .all(|item| item.bounds.intersect(&widget.bounds).is_none()));
    }

    #[test]
    fn empty_inputs_produce_an_empty_scene() {
        let empty = build_scene(&[], &[target("m1", 0, true)], &HashMap::new(), &[]);
        assert!(empty.visuals.is_empty());
        assert!(empty.placements.is_empty());
        assert!(empty.grids.is_empty());
        assert!(build_scene(&items(2), &[], &HashMap::new(), &[])
            .visuals
            .is_empty());
    }
}
