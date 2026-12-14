//! Imports layout and wallpaper settings from the original TidyDesktop app.
//!
//! The old app stored collections as widgets; the new desktop has no widget
//! containers, so each collection becomes a contiguous block of grid cells in
//! its original order. Files that no longer exist are skipped and everything
//! not covered by a collection is auto-placed by the normal desktop layout.

use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::path::{Path, PathBuf};

use serde_json::Value;
use td_core::{
    DesktopItem, Dpi, GridCell, GridMetrics, Rect, RulePolicy, SavedPlacement, WallpaperAction,
    WallpaperPlaybackSettings, WallpaperRule, WallpaperRules,
};

use crate::collection_store::{CollectionGroup, GroupKind, LegacyWidgetPlacement};
use crate::{collection_store, desktop_items, desktop_layout, layout_store, settings_store};

/// One collection widget from the old layout file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCollection {
    /// Display title of the collection.
    pub title: String,
    /// Member paths as written by the old app (usually upper case).
    pub items: Vec<String>,
    /// Widget height in grid rows; `1` marks a horizontal dock bar.
    pub height: i64,
    /// Old grid column of the widget.
    pub x: u32,
    /// Old grid row of the widget.
    pub y: u32,
    /// Old grid width of the widget.
    pub width: u32,
    /// Whether the old widget printed its title.
    pub show_title: bool,
}

/// Result of an import, used for the console summary.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Items placed from collections.
    pub placed: usize,
    /// Collections that contributed placements.
    pub groups: usize,
    /// Member paths that no longer exist on the desktop.
    pub missing: usize,
    /// Whether wallpaper playback settings were imported.
    pub wallpaper: bool,
}

/// Parses the old `TidyDesktop.layout.json` document.
pub fn parse_collections(text: &str) -> Result<Vec<LegacyCollection>, serde_json::Error> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value = serde_json::from_str(text)?;
    let mut collections = Vec::new();
    for widget in value["widgets"].as_array().into_iter().flatten() {
        if widget["type"].as_str() != Some("collection") {
            continue;
        }
        let title = widget["title"].as_str().unwrap_or_default().to_owned();
        let items = widget["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect();
        let height = widget["h"].as_i64().unwrap_or(1);
        collections.push(LegacyCollection {
            title,
            items,
            height,
            x: widget["x"].as_u64().unwrap_or(0) as u32,
            y: widget["y"].as_u64().unwrap_or(0) as u32,
            width: widget["w"].as_u64().unwrap_or(3) as u32,
            show_title: widget["showTitle"].as_bool().unwrap_or(false),
        });
    }
    Ok(collections)
}

/// Copies legacy Lua widget packages and records their grid placements.
fn import_legacy_widgets(
    text: &str,
    old_root: &Path,
    old_columns: u32,
    metrics: &GridMetrics,
    monitor_id: &str,
) -> Vec<LegacyWidgetPlacement> {
    let text = text.trim_start_matches('\u{feff}');
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let old_columns = old_columns.max(1);
    let Some(target_dir) = collection_store::widgets_dir() else {
        return Vec::new();
    };
    let mut placements = Vec::new();
    for widget in value["widgets"].as_array().into_iter().flatten() {
        let kind = widget["type"].as_str().unwrap_or_default();
        if kind == "collection" || kind == "fileCategories" {
            continue;
        }
        let height = widget["h"].as_u64().unwrap_or(2) as u32;
        if height < 2 {
            continue;
        }
        let candidates = [
            widget["packageId"].as_str().unwrap_or_default().to_owned(),
            widget["legacyScriptPath"]
                .as_str()
                .map(|path| {
                    Path::new(path)
                        .parent()
                        .and_then(Path::file_name)
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .unwrap_or_default(),
            kind.to_owned(),
        ];
        let Some((name, directory)) = candidates.iter().find_map(|candidate| {
            if candidate.is_empty() {
                return None;
            }
            find_package(&old_root.join("widgets"), candidate).map(|dir| (candidate.clone(), dir))
        }) else {
            continue;
        };
        let target = target_dir.join(&name);
        if copy_dir(&directory, &target).is_err() {
            continue;
        }
        let x = widget["x"].as_u64().unwrap_or(0) as u32;
        let y = widget["y"].as_u64().unwrap_or(0) as u32;
        let column = ((x as u64 * metrics.columns as u64 + old_columns as u64 / 2)
            / old_columns as u64) as u32;
        let width = (widget["w"].as_u64().unwrap_or(3) as u32).max(1);
        if column >= metrics.columns || y >= metrics.rows {
            continue;
        }
        placements.push(LegacyWidgetPlacement {
            package: name,
            title: widget["title"].as_str().unwrap_or(kind).to_owned(),
            monitor_id: monitor_id.to_owned(),
            column,
            row: y,
            width: width.min(metrics.columns - column),
            height: height.min(metrics.rows - y),
        });
    }
    placements
}

/// Finds a package directory by name, case-insensitively.
fn find_package(root: &Path, name: &str) -> Option<PathBuf> {
    if root.join(name).is_dir() {
        return Some(root.join(name));
    }
    std::fs::read_dir(root).ok()?.flatten().find_map(|entry| {
        let file_name = entry.file_name();
        (file_name.to_string_lossy().eq_ignore_ascii_case(name) && entry.path().is_dir())
            .then(|| entry.path())
    })
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let source = entry.path();
        let target = to.join(entry.file_name());
        if source.is_dir() {
            copy_dir(&source, &target)?;
        } else {
            std::fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

/// Restores the saved cells of This PC and the Recycle Bin.
pub fn virtual_placements(
    text: &str,
    old_columns: u32,
    metrics: &GridMetrics,
    monitor_id: &str,
) -> Vec<SavedPlacement> {
    let text = text.trim_start_matches('\u{feff}');
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let old_columns = old_columns.max(1);
    let mut placements = Vec::new();
    for item in value["items"].as_array().into_iter().flatten() {
        let Some(key) = item["key"].as_str() else {
            continue;
        };
        if !desktop_items::VIRTUAL_ITEMS
            .iter()
            .any(|virtual_id| virtual_id.eq_ignore_ascii_case(key))
        {
            continue;
        }
        let x = item["x"].as_u64().unwrap_or(0) as u32;
        let y = item["y"].as_u64().unwrap_or(0) as u32;
        let column = ((x as u64 * metrics.columns as u64 + old_columns as u64 / 2)
            / old_columns as u64) as u32;
        if column >= metrics.columns || y >= metrics.rows {
            continue;
        }
        placements.push(SavedPlacement {
            item_id: desktop_items::VIRTUAL_ITEMS
                .iter()
                .find(|virtual_id| virtual_id.eq_ignore_ascii_case(key))
                .map(|virtual_id| (*virtual_id).to_owned())
                .unwrap_or_else(|| key.to_owned()),
            monitor_id: monitor_id.to_owned(),
            cell: GridCell::new(column, y),
        });
    }
    placements
}

/// Reads the old grid width, used to scale collection positions.
pub fn parse_old_columns(text: &str) -> Option<u32> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value = serde_json::from_str(text).ok()?;
    value["pages"]
        .as_array()?
        .first()?
        .get("columns")?
        .as_u64()
        .map(|columns| columns as u32)
}

/// Parses the old page row count, used to map widget rows to the new grid.
pub fn parse_old_rows(text: &str) -> Option<u32> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value = serde_json::from_str(text).ok()?;
    value["pages"]
        .as_array()?
        .first()?
        .get("rows")?
        .as_u64()
        .map(|rows| rows as u32)
}

/// Builds saved placements for every collection, packed left to right.
///
/// A collection uses `ceil(count / rows)` columns and is skipped when the grid
/// runs out of columns; its items then fall back to automatic placement.
pub fn plan_placements(
    items: &[DesktopItem],
    collections: &[LegacyCollection],
    old_columns: u32,
    old_rows: u32,
    metrics: &GridMetrics,
    monitor_id: &str,
) -> (Vec<SavedPlacement>, Vec<CollectionGroup>, ImportReport) {
    let by_path: BTreeMap<String, &str> = items
        .iter()
        .map(|item| (item.id.to_lowercase(), item.id.as_str()))
        .collect();
    let rows = metrics.rows.max(1);
    let mut seen = HashSet::new();
    let mut placements: Vec<SavedPlacement> = Vec::new();
    let mut groups = Vec::new();
    let mut report = ImportReport::default();

    let mut cursor = 0u32;
    for collection in collections {
        let mut members = Vec::new();
        for path in &collection.items {
            let key = path.to_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            match by_path.get(&key) {
                Some(id) => members.push((*id).to_owned()),
                None => report.missing += 1,
            }
        }
        if members.is_empty() {
            continue;
        }
        if collection.height == 1 {
            let old_columns = old_columns.max(1);
            let wanted = ((collection.x as u64 * metrics.columns as u64 + old_columns as u64 / 2)
                / old_columns as u64) as u32;
            let width = collection.width.max(1).min(metrics.columns);
            let column = wanted.min(metrics.columns.saturating_sub(width));
            let old_rows = old_rows.max(1);
            let row = ((collection.y as u64 * metrics.rows as u64 + old_rows as u64 / 2)
                / old_rows as u64) as u32;
            let row = row.min(metrics.rows.saturating_sub(1));
            groups.push(CollectionGroup {
                title: collection.title.clone(),
                monitor_id: monitor_id.to_owned(),
                kind: GroupKind::Dock,
                column,
                row,
                width,
                height: 1,
                show_title: collection.show_title,
                item_ids: members.clone(),
            });
            report.placed += members.len();
            report.groups += 1;
            continue;
        }
        // The legacy collection widget keeps its authored footprint. When the
        // members overflow it, the last cell becomes the "all items" tile.
        let width = collection.width.max(1).min(metrics.columns);
        let height = (collection.height.max(1) as u32).min(rows).max(1);
        let capacity = (width * height) as usize;
        let visible = if members.len() > capacity {
            capacity.saturating_sub(1)
        } else {
            members.len()
        };
        if visible == 0 {
            continue;
        }
        let old_columns = old_columns.max(1);
        let wanted = ((collection.x as u64 * metrics.columns as u64 + old_columns as u64 / 2)
            / old_columns as u64) as u32;
        let mut taken = vec![false; metrics.columns as usize];
        for placement in &placements {
            if let Some(slot) = taken.get_mut(placement.cell.column as usize) {
                *slot = true;
            }
        }
        let preferred = wanted.min(metrics.columns - width);
        let column = if (preferred..preferred + width).all(|slot| !taken[slot as usize]) {
            preferred
        } else {
            cursor.min(metrics.columns - width)
        };
        let old_rows = old_rows.max(1);
        let wanted_row = ((collection.y as u64 * metrics.rows as u64 + old_rows as u64 / 2)
            / old_rows as u64) as u32;
        let row = wanted_row.min(metrics.rows.saturating_sub(height));
        for (index, id) in members.iter().take(visible).enumerate() {
            placements.push(SavedPlacement {
                item_id: id.clone(),
                monitor_id: monitor_id.to_owned(),
                cell: GridCell::new(column + index as u32 / height, row + index as u32 % height),
            });
        }
        groups.push(CollectionGroup {
            title: collection.title.clone(),
            monitor_id: monitor_id.to_owned(),
            kind: GroupKind::Panel,
            column,
            row,
            width,
            height,
            show_title: collection.show_title,
            item_ids: members.clone(),
        });
        report.placed += members.len();
        report.groups += 1;
        cursor = cursor.max(column + width);
    }
    (placements, groups, report)
}

/// Maps the old numeric rule value to the new action.
///
/// The old UI used `0 = keep`, `1 = pause`, `2 = stop`, `3 = mute` (only the
/// audio rule really supported mute; other categories treated it as pause).
#[must_use]
pub fn map_rule_action(value: i64, audio: bool) -> WallpaperAction {
    match value {
        1 => WallpaperAction::Pause,
        2 => WallpaperAction::Stop,
        3 if audio => WallpaperAction::MuteOnly,
        3 => WallpaperAction::Pause,
        _ => WallpaperAction::Keep,
    }
}

/// Parses the old `TidyDesktop.wallpaperPlayback.json` document.
pub fn parse_wallpaper_settings(
    text: &str,
) -> Result<WallpaperPlaybackSettings, serde_json::Error> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value = serde_json::from_str(text)?;
    let mut settings = WallpaperPlaybackSettings::default();
    settings.set_volume(value["volume"].as_f64().unwrap_or(0.5) as f32);
    settings.muted = value["muted"].as_bool().unwrap_or(false);
    settings.set_fps_limit(value["fpsLimit"].as_u64().unwrap_or(30) as u32);

    let rule = |key: &str, audio: bool| {
        RulePolicy::new(
            true,
            map_rule_action(value[key].as_i64().unwrap_or(0), audio),
        )
    };
    let rules = WallpaperRules {
        policies: BTreeMap::from([
            (WallpaperRule::ForegroundWindow, rule("ruleFocus", false)),
            (WallpaperRule::Maximized, rule("ruleMaximize", false)),
            (WallpaperRule::Fullscreen, rule("ruleFullscreen", false)),
            (WallpaperRule::OtherAudio, rule("ruleAudio", true)),
            (WallpaperRule::Suspend, rule("ruleSleep", false)),
            (WallpaperRule::ScreenSaver, rule("ruleScreenSaver", false)),
            (WallpaperRule::OnBattery, rule("ruleBattery", false)),
            (WallpaperRule::BatterySaver, rule("ruleBatterySaver", false)),
        ]),
    };
    settings.rules = rules;
    Ok(settings)
}

/// Runs the import and writes the new stores under `%APPDATA%\NeatPane`.
pub fn run(source: &str) -> Result<ImportReport, Box<dyn Error>> {
    let data = legacy_data_dir(Path::new(source));
    let layout_text = std::fs::read_to_string(data.join("TidyDesktop.layout.json"))?;
    let collections = parse_collections(&layout_text)?;

    let items = desktop_items::enumerate_desktop_items();
    let targets = primary_target();
    // The legacy layout uses all eight rows; panels and the dock overlap the
    // bottom row instead of reserving it.
    let metrics = desktop_layout::grid_metrics_with_reserved(targets.work_area, targets.dpi, 0);
    let old_columns = parse_old_columns(&layout_text).unwrap_or(20);
    let old_rows = parse_old_rows(&layout_text).unwrap_or(8);
    let (mut placements, groups, mut report) = plan_placements(
        &items,
        &collections,
        old_columns,
        old_rows,
        &metrics,
        &targets.monitor_id,
    );
    placements.extend(virtual_placements(
        &layout_text,
        old_columns,
        &metrics,
        &targets.monitor_id,
    ));

    backup_stores();
    layout_store::save(&placements);
    if !groups.is_empty() {
        collection_store::save(&groups)?;
    }
    let old_root = if Path::new(source).join("widgets").is_dir() {
        PathBuf::from(source)
    } else {
        Path::new(source)
            .parent()
            .unwrap_or(Path::new(source))
            .to_path_buf()
    };
    let widgets = import_legacy_widgets(
        &layout_text,
        &old_root,
        old_columns,
        &metrics,
        &targets.monitor_id,
    );
    if !widgets.is_empty() {
        collection_store::save_widgets(&widgets)?;
    }

    let wallpaper_path = data.join("TidyDesktop.wallpaperPlayback.json");
    if let Ok(text) = std::fs::read_to_string(&wallpaper_path) {
        if let Ok(settings) = parse_wallpaper_settings(&text) {
            settings_store::save(&settings)?;
            report.wallpaper = true;
        }
    }

    println!(
        "neatpane: imported {} legacy item(s) in {} collection(s), {} missing, wallpaper settings: {}",
        report.placed,
        report.groups,
        report.missing,
        if report.wallpaper { "yes" } else { "no" }
    );
    Ok(report)
}

/// Returns `<source>/data` when it exists, otherwise `<source>` itself.
#[must_use]
pub fn legacy_data_dir(source: &Path) -> PathBuf {
    let data = source.join("data");
    if data.is_dir() {
        data
    } else {
        source.to_path_buf()
    }
}

/// Copies the current stores aside before an import overwrites them.
fn backup_stores() {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return;
    };
    let dir = Path::new(&appdata).join("NeatPane");
    for name in ["item-layout.json", "settings.json"] {
        let path = dir.join(name);
        if path.is_file() {
            let _ = std::fs::copy(&path, dir.join(format!("{name}.bak")));
        }
    }
}

struct PrimaryTarget {
    monitor_id: String,
    work_area: Rect,
    dpi: Dpi,
}

#[cfg(windows)]
fn primary_target() -> PrimaryTarget {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::HiDpi::GetDpiForSystem;

    // SAFETY: all calls use valid stack values; failures fall back to defaults.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let work = info.rcWork;
            let dpi = GetDpiForSystem().max(96);
            return PrimaryTarget {
                monitor_id: r"\\.\DISPLAY1".into(),
                work_area: Rect::from_xywh(
                    work.left,
                    work.top,
                    (work.right - work.left).max(0) as u32,
                    (work.bottom - work.top).max(0) as u32,
                ),
                dpi: Dpi::new(dpi, dpi),
            };
        }
    }
    PrimaryTarget {
        monitor_id: r"\\.\DISPLAY1".into(),
        work_area: Rect::from_xywh(0, 0, 1920, 1040),
        dpi: Dpi::default(),
    }
}

#[cfg(not(windows))]
fn primary_target() -> PrimaryTarget {
    PrimaryTarget {
        monitor_id: "monitor-0".into(),
        work_area: Rect::from_xywh(0, 0, 1920, 1040),
        dpi: Dpi::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        map_rule_action, parse_collections, parse_wallpaper_settings, plan_placements,
        LegacyCollection,
    };
    use td_core::{DesktopItem, GridMetrics, ItemKind, WallpaperAction};

    fn item(path: &str) -> DesktopItem {
        DesktopItem::new(path, path, path, ItemKind::Shortcut)
    }

    #[test]
    fn parses_collections_and_ignores_other_widgets() {
        let text = "\u{feff}{\"widgets\":[\
            {\"type\":\"fileCategories\",\"items\":[\"a\"]},\
            {\"type\":\"collection\",\"title\":\"开发\",\"items\":[\"A\",\"B\"],\"h\":8,\"x\":0,\"w\":3}]}";
        let collections = parse_collections(text).expect("parse");
        assert_eq!(
            collections,
            vec![LegacyCollection {
                title: "开发".into(),
                items: vec!["A".into(), "B".into()],
                height: 8,
                x: 0,
                y: 0,
                width: 3,
                show_title: false,
            }]
        );
    }

    #[test]
    fn collections_become_contiguous_blocks() {
        let items = vec![item(r"E:\Desk\A.lnk"), item(r"E:\Desk\B.lnk")];
        let metrics = GridMetrics {
            columns: 6,
            rows: 2,
            ..GridMetrics::default()
        };
        let collections = vec![
            LegacyCollection {
                title: "one".into(),
                items: vec![r"E:\DESK\A.LNK".into()],
                height: 2,
                x: 0,
                width: 3,
                y: 0,
                show_title: false,
            },
            LegacyCollection {
                title: "two".into(),
                items: vec![r"E:\DESK\B.LNK".into()],
                height: 2,
                x: 3,
                width: 3,
                y: 0,
                show_title: false,
            },
            LegacyCollection {
                title: "gone".into(),
                items: vec![r"E:\DESK\MISSING.LNK".into()],
                height: 2,
                x: 6,
                width: 3,
                y: 0,
                show_title: false,
            },
        ];
        let (placements, groups, report) =
            plan_placements(&items, &collections, 20, 8, &metrics, "m");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].column, 0);
        assert_eq!(groups[1].column, 1);
        assert_eq!(report.placed, 2);
        assert_eq!(report.groups, 2);
        assert_eq!(report.missing, 1);
        assert_eq!(placements[0].item_id, r"E:\Desk\A.lnk");
        assert_eq!(placements[0].cell.column, 0);
        assert_eq!(placements[1].cell.column, 1);
    }

    #[test]
    fn overflowing_collections_keep_their_authored_footprint() {
        let items: Vec<DesktopItem> = (0..30)
            .map(|index| item(&format!(r"E:\Desk\{index:02}.lnk")))
            .collect();
        let metrics = GridMetrics {
            columns: 20,
            rows: 8,
            ..GridMetrics::default()
        };
        let paths: Vec<String> = (0..30)
            .map(|index| format!(r"E:\DESK\{index:02}.LNK"))
            .collect();
        let collections = vec![LegacyCollection {
            title: "办公".into(),
            items: paths,
            height: 8,
            x: 17,
            width: 3,
            y: 0,
            show_title: false,
        }];
        let (placements, groups, report) =
            plan_placements(&items, &collections, 20, 8, &metrics, "m");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].width, 3);
        assert_eq!(groups[0].height, 8);
        assert_eq!(groups[0].item_ids.len(), 30);
        assert_eq!(placements.len(), 23);
        assert_eq!(placements[22].cell.column, 19);
        assert_eq!(placements[22].cell.row, 6);
        assert_eq!(report.placed, 30);
    }

    #[test]
    fn collections_beyond_the_grid_fall_back() {
        let items = vec![item("a"), item("b"), item("c")];
        let metrics = GridMetrics {
            columns: 1,
            rows: 1,
            ..GridMetrics::default()
        };
        let collections = vec![LegacyCollection {
            title: "x".into(),
            items: vec!["a".into(), "b".into()],
            height: 2,
            x: 0,
            width: 3,
            y: 0,
            show_title: false,
        }];
        let (placements, groups, report) =
            plan_placements(&items, &collections, 20, 8, &metrics, "m");
        assert!(placements.is_empty());
        assert!(groups.is_empty());
        assert_eq!(report.placed, 0);
    }

    #[test]
    fn legacy_rule_numbers_map_to_actions() {
        assert_eq!(map_rule_action(0, false), WallpaperAction::Keep);
        assert_eq!(map_rule_action(1, false), WallpaperAction::Pause);
        assert_eq!(map_rule_action(2, false), WallpaperAction::Stop);
        assert_eq!(map_rule_action(3, true), WallpaperAction::MuteOnly);
        assert_eq!(map_rule_action(3, false), WallpaperAction::Pause);
    }

    #[test]
    fn wallpaper_settings_are_mapped() {
        let text = r#"{
            "volume": 0.25, "muted": true, "fpsLimit": 60,
            "ruleFocus": 1, "ruleMaximize": 2, "ruleFullscreen": 2,
            "ruleAudio": 3, "ruleSleep": 2, "ruleBattery": 2,
            "ruleScreenSaver": 2, "ruleBatterySaver": 2
        }"#;
        let settings = parse_wallpaper_settings(text).expect("parse");
        assert_eq!(settings.volume, 0.25);
        assert!(settings.muted);
        assert_eq!(settings.fps_limit, 60);
        assert_eq!(
            settings
                .rules
                .policy(td_core::WallpaperRule::OtherAudio)
                .action,
            WallpaperAction::MuteOnly
        );
        assert_eq!(
            settings
                .rules
                .policy(td_core::WallpaperRule::ForegroundWindow)
                .action,
            WallpaperAction::Pause
        );
    }
}
