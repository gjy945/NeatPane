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

use crate::collection_store::CollectionGroup;
use crate::{collection_store, desktop_items, desktop_layout, layout_store, settings_store};

/// One collection widget from the old layout file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCollection {
    /// Display title of the collection.
    pub title: String,
    /// Member paths as written by the old app (usually upper case).
    pub items: Vec<String>,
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
        collections.push(LegacyCollection { title, items });
    }
    Ok(collections)
}

/// Builds saved placements for every collection, packed left to right.
///
/// A collection uses `ceil(count / rows)` columns and is skipped when the grid
/// runs out of columns; its items then fall back to automatic placement.
pub fn plan_placements(
    items: &[DesktopItem],
    collections: &[LegacyCollection],
    metrics: &GridMetrics,
    monitor_id: &str,
) -> (Vec<SavedPlacement>, Vec<CollectionGroup>, ImportReport) {
    let by_path: BTreeMap<String, &str> = items
        .iter()
        .map(|item| (item.id.to_lowercase(), item.id.as_str()))
        .collect();
    let rows = metrics.rows.max(1) as usize;
    let mut seen = HashSet::new();
    let mut placements = Vec::new();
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
        let width = members.len().div_ceil(rows) as u32;
        if cursor.saturating_add(width) > metrics.columns {
            continue;
        }
        for (index, id) in members.iter().enumerate() {
            placements.push(SavedPlacement {
                item_id: id.clone(),
                monitor_id: monitor_id.to_owned(),
                cell: GridCell::new(
                    cursor + index as u32 / rows as u32,
                    index as u32 % rows as u32,
                ),
            });
        }
        groups.push(CollectionGroup {
            title: collection.title.clone(),
            monitor_id: monitor_id.to_owned(),
            column: cursor,
            width,
        });
        report.placed += members.len();
        report.groups += 1;
        cursor += width;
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
    let metrics = desktop_layout::grid_metrics_with_reserved(targets.work_area, targets.dpi, 1);
    let (placements, groups, mut report) =
        plan_placements(&items, &collections, &metrics, &targets.monitor_id);

    backup_stores();
    layout_store::save(&placements);
    if !groups.is_empty() {
        collection_store::save(&groups)?;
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
            {\"type\":\"collection\",\"title\":\"开发\",\"items\":[\"A\",\"B\"]}]}";
        let collections = parse_collections(text).expect("parse");
        assert_eq!(
            collections,
            vec![LegacyCollection {
                title: "开发".into(),
                items: vec!["A".into(), "B".into()]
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
            },
            LegacyCollection {
                title: "two".into(),
                items: vec![r"E:\DESK\B.LNK".into()],
            },
            LegacyCollection {
                title: "gone".into(),
                items: vec![r"E:\DESK\MISSING.LNK".into()],
            },
        ];
        let (placements, groups, report) = plan_placements(&items, &collections, &metrics, "m");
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
        }];
        let (placements, groups, report) = plan_placements(&items, &collections, &metrics, "m");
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
