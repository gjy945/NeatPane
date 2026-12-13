//! Maps enumerated desktop items onto per-monitor grid pages.

use std::collections::HashMap;
use std::sync::Arc;

use td_core::{DesktopItem, Dpi, GridMetrics, ItemKind, ItemPlacement, Layout, Monitor, Rect};
use td_render::{DesktopTarget, IconImage, ItemKind as RenderItemKind, ItemVisual};

/// Builds the render scene for the current monitors.
///
/// Monitors are filled left to right; items that do not fit on any monitor are
/// omitted from the scene for now and stay in the placement result.
#[must_use]
pub fn build_scene(
    items: &[DesktopItem],
    targets: &[DesktopTarget],
    icons: &HashMap<String, Arc<IconImage>>,
) -> Vec<ItemVisual> {
    if items.is_empty() || targets.is_empty() {
        return Vec::new();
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
        let metrics = grid_metrics(monitor.work_area, monitor.dpi);
        let page_id = format!("page-{index}");
        if layout
            .ensure_page_for_monitor(monitor_id, &page_id, metrics)
            .is_ok()
        {
            pages.push(page_id);
        }
    }

    let placement = ItemPlacement::auto_place(items, &layout, &pages);
    placement
        .placements
        .iter()
        .filter_map(|placed| {
            let bounds = placed.rect(&layout)?;
            Some(ItemVisual {
                id: placed.item.id.clone(),
                label: placed.item.name.clone(),
                kind: render_kind(placed.item.kind),
                bounds,
                selected: false,
                icon: icons.get(&placed.item.id).cloned(),
            })
        })
        .collect()
}

/// Chooses a grid that fits the work area at the monitor's effective DPI.
#[must_use]
pub fn grid_metrics(area: Rect, dpi: Dpi) -> GridMetrics {
    let scale_x = dpi.scale_x();
    let scale_y = dpi.scale_y();
    let cell_width = (96.0 * scale_x).round().max(48.0) as u32;
    let cell_height = (116.0 * scale_y).round().max(56.0) as u32;
    let gap = (8.0 * scale_x).round().max(4.0) as u32;
    let margin = (16.0 * scale_x).round() as u32;

    let usable_width = area.width().saturating_sub(margin.saturating_mul(2));
    let usable_height = area.height().saturating_sub(margin.saturating_mul(2));
    let columns =
        ((usable_width.saturating_add(gap)) / (cell_width.saturating_add(gap))).clamp(1, 12);
    let rows =
        ((usable_height.saturating_add(gap)) / (cell_height.saturating_add(gap))).clamp(1, 10);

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

fn render_kind(kind: ItemKind) -> RenderItemKind {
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

    use super::{build_scene, grid_metrics};
    use td_core::{DesktopItem, Dpi, ItemKind, Rect};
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
        assert_eq!(metrics.cell_width, 96);
        assert_eq!(metrics.cell_height, 116);
        assert!(metrics.columns >= 1 && metrics.columns <= 12);
        assert!(metrics.rows >= 1 && metrics.rows <= 10);
        assert!(metrics.margin_x * 2 + metrics.columns * metrics.pitch_x() <= 1920);
    }

    #[test]
    fn scene_starts_on_the_left_monitor_and_overflows() {
        let targets = [target("m1", 0, true), target("m2", 1920, false)];
        let scene = build_scene(&items(100), &targets, &HashMap::new());
        assert_eq!(scene.len(), 100);
        assert!(scene[0].bounds.left < 1920);
        assert!(scene[99].bounds.left >= 1920);
    }

    #[test]
    fn scene_attaches_matching_icons() {
        let icon = Arc::new(IconImage::new(1, 1, vec![0, 0, 0, 0]).expect("icon"));
        let mut icons = HashMap::new();
        icons.insert("item-0".to_owned(), icon.clone());

        let scene = build_scene(&items(1), &[target("m1", 0, true)], &icons);
        assert_eq!(scene[0].icon.as_deref(), Some(icon.as_ref()));
    }

    #[test]
    fn empty_inputs_produce_an_empty_scene() {
        assert!(build_scene(&[], &[target("m1", 0, true)], &HashMap::new()).is_empty());
        assert!(build_scene(&items(2), &[], &HashMap::new()).is_empty());
    }
}
