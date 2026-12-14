//! Desktop state controller: opening items, persisting moves and live refresh.

use std::collections::{HashMap, HashSet};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use std::ffi::c_void;

use td_core::{DesktopStyle, Rect, SavedPlacement};
use td_lua::{LegacyDraw, LegacyLayout, LegacyWidgetRuntime, NullHost, SandboxLimits};
use td_render::{
    CollectionEntry, CollectionView, DesktopAction, DesktopTarget, DesktopUpdate, IconImage,
    ItemSlot, ItemVisual, SortKey, WidgetDraw, WidgetVisual,
};
use windows::core::{implement, Interface as _, BOOL, HRESULT, PCSTR};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HANDLE, HWND, POINT,
};
use windows::Win32::System::Com::{CoCreateInstance, IBindCtx, IDataObject, CLSCTX_INPROC_SERVER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, CF_HDROP, CF_UNICODETEXT, DROPEFFECT,
    DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_SFUIObject, CLSID_NewMenu, DragQueryFileW, IContextMenu, IShellExtInit,
    IShellItem, SHCreateItemFromParsingName, SHFileOperationW, SHGetDesktopFolder,
    SHObjectProperties, SHParseDisplayName, ShellExecuteExW, ShellExecuteW, CMF_NORMAL,
    CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, DROPFILES, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FO_COPY, FO_DELETE, FO_MOVE, HDROP, SEE_MASK_FLAG_NO_UI,
    SHELLEXECUTEINFOW, SHFILEOPSTRUCTW, SHOP_FILEPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetSubMenu, SetForegroundWindow, TrackPopupMenu, SW_SHOWNORMAL,
    TPM_LEFTALIGN, TPM_LEFTBUTTON, TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

use crate::{collection_store, desktop_icons, desktop_items, desktop_layout, layout_store};

/// `CMIC_MASK_UNICODE` from `shlobj.h` (missing from the windows crate).
const CMIC_MASK_UNICODE: u32 = 0x0000_0040;

/// Synthetic item identity for a collection's "all items" tile.
const ALL_TILE_PREFIX: &str = "collection-all::";

/// Visible grid of the legacy 桌面文件 card: six columns, five item rows.
const DOC_COLUMNS: usize = 6;
const DOC_ROWS: usize = 5;

fn all_tile_id(title: &str) -> String {
    format!("{ALL_TILE_PREFIX}{title}")
}

/// Number of members shown directly in a collection panel.
///
/// When the collection overflows, the last cell is reserved for the tile that
/// opens the full list, so one fewer member is drawn on the grid.
fn visible_member_count(group: &collection_store::CollectionGroup) -> usize {
    let capacity = group.width.max(1) as usize * group.height.max(1) as usize;
    if group.item_ids.len() > capacity {
        capacity.saturating_sub(1)
    } else {
        group.item_ids.len()
    }
}

fn all_tile_items(groups: &[collection_store::CollectionGroup]) -> Vec<td_core::DesktopItem> {
    groups
        .iter()
        .filter(|group| {
            group.kind == collection_store::GroupKind::Panel
                && group.item_ids.len() > visible_member_count(group)
        })
        .map(|group| {
            td_core::DesktopItem::new(
                all_tile_id(&group.title),
                group.title.clone(),
                String::new(),
                td_core::ItemKind::Folder,
            )
        })
        .collect()
}

/// Dock columns: the authored legacy width, or ten when an older store kept 0.
fn dock_capacity(group: &collection_store::CollectionGroup) -> usize {
    if group.width == 0 {
        10
    } else {
        group.width as usize
    }
}

fn dock_visible_count(group: &collection_store::CollectionGroup) -> usize {
    let capacity = dock_capacity(group);
    if group.item_ids.len() > capacity {
        capacity.saturating_sub(1)
    } else {
        group.item_ids.len()
    }
}

/// Builds a 2 x 2 mosaic from up to four member icons.
fn mosaic_icon(icons: &[Arc<IconImage>]) -> Option<IconImage> {
    const SIZE: u32 = 64;
    if icons.is_empty() {
        return None;
    }
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    for (slot, icon) in icons.iter().take(4).enumerate() {
        let cell = (slot % 2) as u32 * (SIZE / 2);
        let row = (slot / 2) as u32 * (SIZE / 2);
        for y in 0..SIZE / 2 {
            let src_y = (y * icon.height / (SIZE / 2)).min(icon.height - 1);
            for x in 0..SIZE / 2 {
                let src_x = (x * icon.width / (SIZE / 2)).min(icon.width - 1);
                let src = ((src_y * icon.width + src_x) * 4) as usize;
                let dest = (((row + y) * SIZE + cell + x) * 4) as usize;
                pixels[dest..dest + 4].copy_from_slice(&icon.pixels[src..src + 4]);
            }
        }
    }
    IconImage::new(SIZE, SIZE, pixels)
}

/// Owns the item identities, cached icons and saved positions for a session.
///
/// The session forwards every action here. [`DesktopAction::Refresh`] is
/// emitted on a timer, so a new or removed desktop file reaches the scene
/// within a few seconds without restarting NeatPane.
pub struct DesktopController {
    sources: HashMap<String, String>,
    icons: HashMap<String, Arc<IconImage>>,
    placements: Vec<SavedPlacement>,
    last_targets: Vec<DesktopTarget>,
    item_count: usize,
    page: usize,
    extra_pages: usize,
    file_tab: usize,
    file_search: String,
    file_scroll: usize,
    persist: bool,
    groups: Vec<collection_store::CollectionGroup>,
    legacy_widgets: Vec<collection_store::LegacyWidgetPlacement>,
    widget_runtimes: HashMap<String, LegacyWidgetRuntime>,
}

impl DesktopController {
    /// Creates a controller from previously saved positions.
    ///
    /// `persist` is false for bounded or single-frame runs that must not
    /// rewrite the user's layout store.
    #[must_use]
    pub fn new(saved: Vec<SavedPlacement>, persist: bool) -> Self {
        Self {
            sources: HashMap::new(),
            icons: HashMap::new(),
            placements: saved,
            last_targets: Vec::new(),
            item_count: 0,
            page: 0,
            extra_pages: 0,
            file_tab: 0,
            file_search: String::new(),
            file_scroll: 0,
            persist,
            groups: Vec::new(),
            legacy_widgets: Vec::new(),
            widget_runtimes: HashMap::new(),
        }
    }

    /// Sets the decorative collection panels drawn behind imported groups.
    pub fn set_groups(&mut self, groups: Vec<collection_store::CollectionGroup>) {
        self.groups = groups;
    }

    /// Lists legacy widget packages available in the app data folder.
    #[must_use]
    pub fn widget_menu(&self) -> Vec<(String, String)> {
        let Some(directory) = collection_store::widgets_dir() else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(&directory) else {
            return Vec::new();
        };
        let mut widgets: Vec<(String, String)> = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let title = legacy_widget_title(&entry.path()).unwrap_or_else(|| name.clone());
                (name, title)
            })
            .collect();
        widgets.sort_by(|left, right| left.1.cmp(&right.1));
        widgets
    }

    /// Places a legacy widget in the first free 3 x 4 area.
    #[allow(clippy::needless_range_loop)]
    fn add_widget(&mut self, package: &str) {
        let Some(target) = self.last_targets.iter().find(|target| target.primary) else {
            return;
        };
        let metrics = desktop_layout::grid_metrics_with_reserved(target.work_area, target.dpi, 1);
        let (width, height) = (3u32.min(metrics.columns), 4u32.min(metrics.rows));
        let mut blocked = vec![vec![false; metrics.columns as usize]; metrics.rows as usize];
        for group in &self.groups {
            if group.kind != collection_store::GroupKind::Panel
                || group.monitor_id != target.monitor_id
            {
                continue;
            }
            for row in 0..metrics.rows as usize {
                for column in group.column as usize
                    ..(group.column + group.width).min(metrics.columns) as usize
                {
                    blocked[row][column] = true;
                }
            }
        }
        for placement in &self.legacy_widgets {
            if placement.monitor_id != target.monitor_id {
                continue;
            }
            for row in placement.row as usize
                ..(placement.row + placement.height).min(metrics.rows) as usize
            {
                for column in placement.column as usize
                    ..(placement.column + placement.width).min(metrics.columns) as usize
                {
                    blocked[row][column] = true;
                }
            }
        }
        let mut spot = None;
        'search: for row in 0..=metrics.rows.saturating_sub(height) {
            for column in 0..=metrics.columns.saturating_sub(width) {
                let free = (row..row + height).all(|row| {
                    (column..column + width).all(|column| !blocked[row as usize][column as usize])
                });
                if free {
                    spot = Some((column, row));
                    break 'search;
                }
            }
        }
        let Some((column, row)) = spot else {
            return;
        };
        let title = collection_store::widgets_dir()
            .map(|dir| dir.join(package))
            .and_then(|dir| legacy_widget_title(&dir))
            .unwrap_or_else(|| package.to_owned());
        self.legacy_widgets
            .push(collection_store::LegacyWidgetPlacement {
                package: package.to_owned(),
                title,
                monitor_id: target.monitor_id.clone(),
                column,
                row,
                width,
                height,
            });
        let _ = collection_store::save_widgets(&self.legacy_widgets);
    }

    /// Number of pages currently available.
    #[must_use]
    pub fn page_count(&self) -> usize {
        if self.groups.is_empty() {
            1
        } else {
            2 + self.extra_pages
        }
    }

    /// Starts on the given zero-based page (clamped to the page count).
    pub fn set_page(&mut self, page: usize) {
        self.page = page.min(self.page_count().saturating_sub(1));
    }

    /// Sets the legacy Lua widgets placed on the grid.
    pub fn set_legacy_widgets(&mut self, widgets: Vec<collection_store::LegacyWidgetPlacement>) {
        self.legacy_widgets = widgets;
        self.widget_runtimes.clear();
    }

    /// Number of desktop items in the last refresh.
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Number of cached icons in the last refresh.
    #[must_use]
    pub fn icon_count(&self) -> usize {
        self.icons.len()
    }

    /// Returns the items visible on the current page.
    ///
    /// Without imported collections everything stays on one page. With
    /// collections, page one holds the virtual items and collection members
    /// while page two holds the remaining desktop files, matching the legacy
    /// layout where documents lived inside a file widget on a second page.
    fn active_items(&self, items: &[td_core::DesktopItem]) -> Vec<td_core::DesktopItem> {
        if self.groups.is_empty() {
            return if self.page > 0 {
                Vec::new()
            } else {
                items.to_vec()
            };
        }
        if self.page >= 2 {
            return Vec::new();
        }
        let panels: HashSet<&str> = self
            .groups
            .iter()
            .filter(|group| group.kind == collection_store::GroupKind::Panel)
            .flat_map(|group| group.item_ids.iter().map(String::as_str))
            .collect();
        let grouped: HashSet<&str> = self
            .groups
            .iter()
            .flat_map(|group| group.item_ids.iter().map(String::as_str))
            .collect();
        if self.page != 0 {
            return items
                .iter()
                .filter(|item| {
                    !grouped.contains(item.id.as_str())
                        && !desktop_items::VIRTUAL_ITEMS.contains(&item.id.as_str())
                        && self.file_matches(item)
                })
                .skip(self.file_scroll * DOC_COLUMNS)
                .take(DOC_COLUMNS * DOC_ROWS)
                .cloned()
                .collect();
        }
        // Members beyond a panel's capacity stay inside the collection and
        // are reached through the "all" tile, exactly like the legacy widget.
        let hidden: HashSet<&str> = self
            .groups
            .iter()
            .filter(|group| group.kind == collection_store::GroupKind::Panel)
            .flat_map(|group| {
                group
                    .item_ids
                    .iter()
                    .skip(visible_member_count(group))
                    .map(String::as_str)
            })
            .collect();
        let mut documents: Vec<td_core::DesktopItem> = items
            .iter()
            .filter(|item| {
                desktop_items::VIRTUAL_ITEMS.contains(&item.id.as_str())
                    || (panels.contains(item.id.as_str()) && !hidden.contains(item.id.as_str()))
            })
            .cloned()
            .collect();
        documents.extend(all_tile_items(&self.groups));
        documents
    }

    /// Largest first-row offset for the page-two card.
    fn max_file_scroll(&self, items: &[td_core::DesktopItem]) -> usize {
        let grouped: HashSet<&str> = self
            .groups
            .iter()
            .flat_map(|group| group.item_ids.iter().map(String::as_str))
            .collect();
        let count = items
            .iter()
            .filter(|item| {
                !grouped.contains(item.id.as_str())
                    && !desktop_items::VIRTUAL_ITEMS.contains(&item.id.as_str())
                    && self.file_matches(item)
            })
            .count();
        count.div_ceil(DOC_COLUMNS).saturating_sub(DOC_ROWS)
    }

    /// Whether a document passes the active category tab and search query.
    fn file_matches(&self, item: &td_core::DesktopItem) -> bool {
        if self.file_tab != 0 && file_category(item) != self.file_tab {
            return false;
        }
        if self.file_search.trim().is_empty() {
            return true;
        }
        item.name
            .to_lowercase()
            .contains(&self.file_search.trim().to_lowercase())
    }

    /// Adds the legacy "桌面文件" widget card on the document page.
    ///
    /// The imported layout placed the file-categories widget at column 7 with
    /// six columns and six rows, so the card keeps that footprint instead of
    /// covering the whole page.
    fn add_files_panel(
        &self,
        widgets: &mut Vec<WidgetVisual>,
        grids: &[td_render::PageGrid],
    ) -> Option<Rect> {
        let grid = grids.iter().find(|grid| {
            self.last_targets
                .iter()
                .any(|target| target.primary && target.monitor_id == grid.monitor_id)
        })?;
        let metrics = &grid.metrics;
        let (column, row, columns, rows) = (7u32, 0u32, 6u32, 6u32);
        let left =
            grid.area.left + metrics.margin_x as i32 + column as i32 * metrics.pitch_x() as i32;
        let top = grid.area.top + metrics.margin_y as i32 + row as i32 * metrics.pitch_y() as i32;
        let right = left + columns as i32 * metrics.pitch_x() as i32 - metrics.gap_x as i32;
        let bottom = top + rows as i32 * metrics.pitch_y() as i32 - metrics.gap_y as i32;
        let bounds = Rect::new(left, top, right, bottom);
        let width = bounds.width() as f32;
        let mut draws = vec![
            WidgetDraw::Rect {
                x: 10.0,
                y: 6.0,
                width: width - 20.0,
                height: 30.0,
                radius: 8.0,
                color: 0xFFFFFF,
                alpha: 0.06,
            },
            WidgetDraw::StrokeRect {
                x: 10.0,
                y: 6.0,
                width: width - 20.0,
                height: 30.0,
                radius: 8.0,
                thickness: 1.0,
                color: 0xFFFFFF,
                alpha: 0.14,
            },
            WidgetDraw::Text {
                x: 20.0,
                y: 11.0,
                text: if self.file_search.is_empty() {
                    "搜索".into()
                } else {
                    self.file_search.clone()
                },
                size: 14.0,
                color: 0xFFFFFF,
                bold: false,
                alpha: if self.file_search.is_empty() {
                    0.55
                } else {
                    0.95
                },
                max_width: 0.0,
            },
        ];
        let mut tab_x = 12.0;
        for (index, label) in ["全部", "文档", "图片", "视频", "文件夹", "其他"]
            .iter()
            .enumerate()
        {
            let active = index == self.file_tab;
            draws.push(WidgetDraw::Text {
                x: tab_x,
                y: 44.0,
                text: (*label).into(),
                size: 13.0,
                color: if active { 0x5B9BFF } else { 0xFFFFFF },
                bold: active,
                alpha: if active { 1.0 } else { 0.62 },
                max_width: 0.0,
            });
            if active {
                draws.push(WidgetDraw::Rect {
                    x: tab_x,
                    y: 62.0,
                    width: 24.0,
                    height: 2.0,
                    radius: 1.0,
                    color: 0x5B9BFF,
                    alpha: 1.0,
                });
            }
            tab_x += label.chars().count() as f32 * 13.0 + 18.0;
        }
        widgets.push(WidgetVisual {
            id: "files-panel".into(),
            title: "桌面文件".into(),
            lines: Vec::new(),
            bounds,
            draws,
            collection: None,
        });
        Some(bounds)
    }

    /// Re-enumerates the desktop and rebuilds the scene for `targets`.
    ///
    /// Icons are extracted only for items seen for the first time. Saved
    /// positions for items that disappeared are dropped, and a changed layout
    /// is written back to the store when persistence is enabled.
    pub fn refresh(&mut self, targets: &[DesktopTarget]) -> DesktopUpdate {
        self.last_targets = targets.to_vec();
        let items = desktop_items::enumerate_desktop_items();

        let missing: Vec<_> = items
            .iter()
            .filter(|item| !self.icons.contains_key(&item.id))
            .cloned()
            .collect();
        if !missing.is_empty() {
            self.icons.extend(desktop_icons::load_icons(&missing));
        }

        let live: HashSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
        self.icons
            .retain(|id, _| live.contains(id.as_str()) || id.starts_with(ALL_TILE_PREFIX));
        if self.page == 1 {
            self.file_scroll = self.file_scroll.min(self.max_file_scroll(&items));
        }
        self.sources = items
            .iter()
            .map(|item| (item.id.clone(), item.source.clone()))
            .collect();
        self.item_count = items.len();

        let lines = [local_time(), local_date()];
        let active = self.active_items(&items);
        // Imported collections keep the legacy eight-row footprint; the dock sits
        // on the last row instead of reserving a new one.
        let lines: &[String] = if self.page == 0 && self.groups.is_empty() {
            &lines
        } else {
            &[]
        };
        let mut saved = Vec::new();
        if self.page == 0 {
            for group in &self.groups {
                if group.kind != collection_store::GroupKind::Panel
                    || group.item_ids.len() <= visible_member_count(group)
                {
                    continue;
                }
                let cell = (visible_member_count(group)) as u32;
                let height = group.height.max(1);
                saved.push(SavedPlacement {
                    item_id: all_tile_id(&group.title),
                    monitor_id: group.monitor_id.clone(),
                    cell: td_core::GridCell::new(group.column + cell / height, cell % height),
                });
                let member_icons: Vec<Arc<IconImage>> = group
                    .item_ids
                    .iter()
                    .skip(visible_member_count(group))
                    .take(4)
                    .filter_map(|id| self.icons.get(id).cloned())
                    .collect();
                if let Some(icon) = mosaic_icon(&member_icons) {
                    self.icons.insert(all_tile_id(&group.title), Arc::new(icon));
                }
            }
        }
        saved.extend(self.placements.iter().cloned());
        let mut scene =
            desktop_layout::build_scene_with_widgets(&active, targets, &self.icons, &saved, lines);
        if self.page == 0 {
            self.add_group_panels(&mut scene.widgets, &scene.grids);
            if self
                .groups
                .iter()
                .any(|group| group.kind == collection_store::GroupKind::Dock)
            {
                scene.widgets.retain(|widget| widget.id != "clock");
            }
            let (dock_items, dock_panels) = dock_visuals(
                &self.groups,
                &items,
                &self.icons,
                &scene.grids,
                &mut self.sources,
            );
            scene.visuals.extend(dock_items);
            scene.widgets.extend(dock_panels);
            self.add_legacy_widgets(&scene.grids, &mut scene.widgets);
            self.avoid_legacy_widgets(&mut scene);
        } else {
            scene.widgets.retain(|widget| widget.id != "clock");
            if self.page == 1 {
                if scene.grids.is_empty() {
                    // A filter can leave the page without items; the card must
                    // stay visible so the tabs and search box remain usable.
                    for (index, target) in targets.iter().enumerate() {
                        let metrics = desktop_layout::grid_metrics_with_reserved(
                            target.work_area,
                            target.dpi,
                            1,
                        );
                        scene.grids.push(td_render::PageGrid {
                            page_id: format!("page-{index}"),
                            monitor_id: target.monitor_id.clone(),
                            area: target.work_area,
                            metrics,
                        });
                    }
                }
                if let Some(bounds) = self.add_files_panel(&mut scene.widgets, &scene.grids) {
                    layout_document_items(&mut scene.visuals, bounds);
                }
            }
        }

        let active_ids: HashSet<&str> = active.iter().map(|item| item.id.as_str()).collect();
        let live: HashSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
        let mut merged: Vec<SavedPlacement> = self
            .placements
            .iter()
            .filter(|placement| {
                !active_ids.contains(placement.item_id.as_str())
                    && live.contains(placement.item_id.as_str())
            })
            .cloned()
            .collect();
        merged.extend(scene.placements.iter().cloned());
        merged.sort_by(|left, right| left.item_id.cmp(&right.item_id));
        if merged != self.placements {
            self.placements = merged;
            if self.persist {
                layout_store::save(&self.placements);
            }
        }

        DesktopUpdate {
            items: scene.visuals,
            grids: scene.grids,
            widgets: scene.widgets,
            collections: self.collection_views(&items),
            search_text: self.file_search.clone(),
            page: self.page as u32,
            page_count: self.page_count() as u32,
        }
    }

    /// Lists every overflowing collection so the "all" tile can open it.
    fn collection_views(&self, items: &[td_core::DesktopItem]) -> Vec<CollectionView> {
        let by_id: HashMap<&str, &td_core::DesktopItem> =
            items.iter().map(|item| (item.id.as_str(), item)).collect();
        self.groups
            .iter()
            .filter(|group| match group.kind {
                collection_store::GroupKind::Panel => {
                    group.item_ids.len() > visible_member_count(group)
                }
                collection_store::GroupKind::Dock => {
                    group.item_ids.len() > dock_visible_count(group)
                }
            })
            .map(|group| CollectionView {
                id: all_tile_id(&group.title),
                title: group.title.clone(),
                entries: group
                    .item_ids
                    .iter()
                    .filter_map(|id| by_id.get(id.as_str()).map(|item| (*item, id)))
                    .map(|(item, id)| CollectionEntry {
                        id: id.clone(),
                        label: item.name.clone(),
                        icon: self.icons.get(id).cloned(),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Reorders every collection panel's members in place.
    /// Rewrites member placements after a collection frame moved or resized.
    ///
    /// Members beyond the new capacity keep their saved placement but stay
    /// hidden behind the "all items" tile, matching the legacy widget.
    fn reflow_collection_members(&mut self, title: &str) {
        let Some(group) = self
            .groups
            .iter()
            .find(|group| group.title == title)
            .cloned()
        else {
            return;
        };
        let rows = group.height.max(1);
        let capacity = if group.kind == collection_store::GroupKind::Dock {
            dock_capacity(&group)
        } else {
            (group.width.max(1) * rows) as usize
        };
        let visible = if group.item_ids.len() > capacity {
            capacity.saturating_sub(1)
        } else {
            group.item_ids.len()
        };
        for (index, id) in group.item_ids.iter().take(visible).enumerate() {
            let cell = td_core::GridCell::new(
                group.column + index as u32 / rows,
                group.row + index as u32 % rows,
            );
            if let Some(placement) = self
                .placements
                .iter_mut()
                .find(|placement| placement.item_id == *id)
            {
                placement.cell = cell;
                placement.monitor_id.clone_from(&group.monitor_id);
            } else {
                self.placements.push(SavedPlacement {
                    item_id: id.clone(),
                    monitor_id: group.monitor_id.clone(),
                    cell,
                });
            }
        }
        if self.persist {
            layout_store::save(&self.placements);
            let _ = collection_store::save(&self.groups);
        }
    }

    fn sort_groups(&mut self, key: SortKey, descending: bool) {
        let Some(target) = self.last_targets.iter().find(|target| target.primary) else {
            return;
        };
        for group in &self.groups {
            if group.kind != collection_store::GroupKind::Panel
                || group.monitor_id != target.monitor_id
            {
                continue;
            }
            let mut members: Vec<String> = group
                .item_ids
                .iter()
                .filter(|id| self.sources.contains_key(id.as_str()))
                .cloned()
                .collect();
            if members.len() < 2 {
                continue;
            }
            let sources = self.sources.clone();
            members.sort_by(|left, right| {
                let order = compare_items(&sources[left.as_str()], &sources[right.as_str()], key);
                if descending {
                    order.reverse()
                } else {
                    order
                }
            });
            let rows = group.height.max(1);
            for (index, id) in members.iter().take(visible_member_count(group)).enumerate() {
                let cell =
                    td_core::GridCell::new(group.column + index as u32 / rows, index as u32 % rows);
                if let Some(placement) = self
                    .placements
                    .iter_mut()
                    .find(|placement| placement.item_id == *id)
                {
                    placement.cell = cell;
                    placement.monitor_id.clone_from(&target.monitor_id);
                } else {
                    self.placements.push(SavedPlacement {
                        item_id: id.clone(),
                        monitor_id: target.monitor_id.clone(),
                        cell,
                    });
                }
            }
        }
        if self.persist {
            layout_store::save(&self.placements);
        }
    }

    /// Renders every placed legacy widget and adds it to the scene.
    fn add_legacy_widgets(
        &mut self,
        grids: &[td_render::PageGrid],
        widgets: &mut Vec<WidgetVisual>,
    ) {
        let placements = self.legacy_widgets.clone();
        for placement in placements {
            let Some(grid) = grids
                .iter()
                .find(|grid| grid.monitor_id == placement.monitor_id)
            else {
                continue;
            };
            let metrics = &grid.metrics;
            if placement.column >= metrics.columns || placement.row >= metrics.rows {
                continue;
            }
            let width = placement
                .width
                .min(metrics.columns - placement.column)
                .max(1);
            let height = placement.height.min(metrics.rows - placement.row).max(1);
            let left = grid.area.left
                + metrics.margin_x as i32
                + placement.column as i32 * metrics.pitch_x() as i32;
            let top = grid.area.top
                + metrics.margin_y as i32
                + placement.row as i32 * metrics.pitch_y() as i32;
            let bounds = Rect::from_xywh(
                left,
                top,
                width * metrics.cell_width + (width - 1) * metrics.gap_x,
                height * metrics.cell_height + (height - 1) * metrics.gap_y,
            );
            let key = format!("{}:{}", placement.package, bounds.width());
            if !self.widget_runtimes.contains_key(&key) {
                let Some(directory) =
                    collection_store::widgets_dir().map(|dir| dir.join(&placement.package))
                else {
                    continue;
                };
                let runtime = LegacyWidgetRuntime::open(
                    &directory,
                    Arc::new(NullHost),
                    SandboxLimits::default(),
                    LegacyLayout {
                        width: bounds.width() as f32,
                        height: bounds.height() as f32,
                        columns: width,
                        rows: height,
                        cell_width: metrics.cell_width as f32,
                        cell_height: metrics.cell_height as f32,
                    },
                    Arc::new(local_time_parts),
                );
                match runtime {
                    Ok(runtime) => {
                        self.widget_runtimes.insert(key.clone(), runtime);
                    }
                    Err(_) => continue,
                }
            }
            let Some(runtime) = self.widget_runtimes.get(&key) else {
                continue;
            };
            let Ok(draws) = runtime.render() else {
                continue;
            };
            widgets.push(WidgetVisual {
                id: format!("legacy-{}", placement.package),
                title: placement.title.clone(),
                lines: Vec::new(),
                bounds,
                draws: draws.into_iter().map(convert_draw).collect(),
                collection: None,
            });
        }
    }

    /// Moves grid items out of cells covered by legacy widgets.
    fn avoid_legacy_widgets(&self, scene: &mut desktop_layout::Scene) {
        if self.legacy_widgets.is_empty() {
            return;
        }
        let mut blocked: HashMap<String, Vec<(u32, u32, u32, u32)>> = HashMap::new();
        for placement in &self.legacy_widgets {
            if let Some(grid) = scene
                .grids
                .iter()
                .find(|grid| grid.monitor_id == placement.monitor_id)
            {
                blocked.entry(grid.page_id.clone()).or_default().push((
                    placement.column,
                    placement.row,
                    placement.width,
                    placement.height,
                ));
            }
        }
        let mut occupied: HashMap<String, std::collections::HashSet<(u32, u32)>> = HashMap::new();
        for placement in &scene.placements {
            if let Some(grid) = scene
                .grids
                .iter()
                .find(|grid| grid.monitor_id == placement.monitor_id)
            {
                occupied
                    .entry(grid.page_id.clone())
                    .or_default()
                    .insert((placement.cell.column, placement.cell.row));
            }
        }

        let is_blocked = |page: &str, cell: (u32, u32)| {
            blocked.get(page).is_some_and(|ranges| {
                ranges.iter().any(|&(column, row, width, height)| {
                    cell.0 >= column
                        && cell.0 < column + width
                        && cell.1 >= row
                        && cell.1 < row + height
                })
            })
        };

        for index in 0..scene.visuals.len() {
            let Some(slot) = scene.visuals[index].slot.clone() else {
                continue;
            };
            if scene.visuals[index].dock {
                continue;
            }
            let cell = (slot.cell.column, slot.cell.row);
            if !is_blocked(&slot.page_id, cell) {
                continue;
            }
            let Some(grid) = scene.grids.iter().find(|grid| grid.page_id == slot.page_id) else {
                continue;
            };
            let metrics = &grid.metrics;
            if let Some(set) = occupied.get_mut(&slot.page_id) {
                set.remove(&cell);
            }
            let mut freed = None;
            'search: for row in 0..metrics.rows {
                for column in 0..metrics.columns {
                    let candidate = (column, row);
                    if is_blocked(&slot.page_id, candidate)
                        || occupied
                            .get(&slot.page_id)
                            .is_some_and(|set| set.contains(&candidate))
                    {
                        continue;
                    }
                    freed = Some(td_core::GridCell::new(column, row));
                    break 'search;
                }
            }
            let Some(new_cell) = freed else {
                continue;
            };
            occupied
                .entry(slot.page_id.clone())
                .or_default()
                .insert((new_cell.column, new_cell.row));
            let Some(bounds) = metrics.cell_rect(grid.area, new_cell) else {
                continue;
            };
            let id = scene.visuals[index].id.clone();
            scene.visuals[index].bounds = bounds;
            scene.visuals[index].slot = Some(ItemSlot {
                page_id: slot.page_id.clone(),
                cell: new_cell,
            });
            if let Some(placement) = scene
                .placements
                .iter_mut()
                .find(|placement| placement.item_id == id)
            {
                placement.cell = new_cell;
            }
        }
    }

    /// Adds one decorative panel per imported collection.
    fn add_group_panels(
        &self,
        widgets: &mut Vec<td_render::WidgetVisual>,
        grids: &[td_render::PageGrid],
    ) {
        for group in &self.groups {
            let Some(grid) = grids
                .iter()
                .find(|grid| grid.monitor_id == group.monitor_id)
            else {
                continue;
            };
            let metrics = &grid.metrics;
            let width = group
                .width
                .min(metrics.columns.saturating_sub(group.column));
            if width == 0 {
                continue;
            }
            if group.row >= metrics.rows {
                continue;
            }
            let height = group.height.max(1);
            let left = grid.area.left
                + metrics.margin_x as i32
                + group.column as i32 * metrics.pitch_x() as i32;
            let top = grid.area.top
                + metrics.margin_y as i32
                + group.row as i32 * metrics.pitch_y() as i32;
            let right = left + width as i32 * metrics.pitch_x() as i32 - metrics.gap_x as i32;
            let bottom = top + height as i32 * metrics.pitch_y() as i32 - metrics.gap_y as i32;
            widgets.push(td_render::WidgetVisual {
                id: format!("group-{}", group.title),
                title: if group.show_title {
                    group.title.clone()
                } else {
                    String::new()
                },
                lines: Vec::new(),
                bounds: td_core::Rect::new(left, top, right, bottom),
                draws: Vec::new(),
                collection: Some(td_render::CollectionFrame {
                    title: group.title.clone(),
                    column: group.column,
                    row: group.row,
                    width,
                    height,
                    show_title: group.show_title,
                }),
            });
        }
    }

    /// Handles one session action, returning a replacement scene when the
    /// action changed the desktop contents.
    pub fn handle(&mut self, action: DesktopAction) -> Option<DesktopUpdate> {
        match action {
            DesktopAction::Open { id } => {
                if let Some(source) = self.sources.get(&id) {
                    open(source);
                }
                None
            }
            DesktopAction::MoveItem {
                id,
                monitor_id,
                cell,
            } => {
                if let Some(placement) = self
                    .placements
                    .iter_mut()
                    .find(|placement| placement.item_id == id)
                {
                    placement.monitor_id = monitor_id;
                    placement.cell = cell;
                } else {
                    self.placements.push(SavedPlacement {
                        item_id: id,
                        monitor_id,
                        cell,
                    });
                }
                if self.persist {
                    layout_store::save(&self.placements);
                }
                None
            }
            DesktopAction::MoveCollection { title, column, row } => {
                let mut changed = false;
                if let Some(group) = self.groups.iter_mut().find(|group| group.title == title) {
                    group.column = column;
                    group.row = row;
                    changed = true;
                }
                if changed {
                    self.reflow_collection_members(&title);
                    let targets = self.last_targets.clone();
                    Some(self.refresh(&targets))
                } else {
                    None
                }
            }
            DesktopAction::ResizeCollection {
                title,
                width,
                height,
            } => {
                let width = width.max(1);
                let height = height.max(1);
                let mut changed = false;
                if let Some(group) = self.groups.iter_mut().find(|group| group.title == title) {
                    group.width = width;
                    group.height = height;
                    changed = true;
                }
                if changed {
                    self.reflow_collection_members(&title);
                    let targets = self.last_targets.clone();
                    Some(self.refresh(&targets))
                } else {
                    None
                }
            }
            DesktopAction::Refresh { targets } => Some(self.refresh(&targets)),
            DesktopAction::NewFolder => {
                if let Err(error) = desktop_items::create_desktop_folder() {
                    eprintln!("neatpane: cannot create desktop folder: {error}");
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::NewTextFile => {
                if let Err(error) = desktop_items::create_desktop_text_file() {
                    eprintln!("neatpane: cannot create text file: {error}");
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::Tidy => {
                self.placements.clear();
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::ShowInFolder { id } => {
                if let Some(source) = self.sources.get(&id) {
                    show_in_folder(source);
                }
                None
            }
            DesktopAction::Properties { id } => {
                if let Some(source) = self.sources.get(&id) {
                    show_properties(source);
                }
                None
            }
            DesktopAction::Delete { id } => {
                if let Some(source) = self.sources.get(&id) {
                    delete_to_recycle_bin(source);
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::GoToPage { page } => {
                if self.groups.is_empty() {
                    return None;
                }
                self.page = (page as usize).min(self.page_count().saturating_sub(1));
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::AddWidget { package } => {
                self.add_widget(&package);
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::DockScroll { .. } => None,
            DesktopAction::SwitchPage { delta } => {
                let last = self.page_count().saturating_sub(1);
                if last == 0 {
                    return None;
                }
                let next = if delta > 0 {
                    (self.page + 1).min(last)
                } else {
                    self.page.saturating_sub(1)
                };
                if next == self.page {
                    return None;
                }
                self.page = next;
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::AddPage => {
                if self.groups.is_empty() {
                    return None;
                }
                self.extra_pages += 1;
                self.page = self.page_count() - 1;
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::SetFileTab { tab } => {
                self.file_tab = (tab as usize).min(5);
                self.file_scroll = 0;
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::ScrollFiles { delta } => {
                let next = if delta >= 0 {
                    self.file_scroll
                        .saturating_add(delta.unsigned_abs() as usize)
                } else {
                    self.file_scroll
                        .saturating_sub(delta.unsigned_abs() as usize)
                };
                let max = self.max_file_scroll(&desktop_items::enumerate_desktop_items());
                self.file_scroll = next.min(max);
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::SetFileSearch { text } => {
                self.file_search = text;
                self.file_scroll = 0;
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::Sort { key, descending } => {
                self.sort_groups(key, descending);
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::Paste => {
                let paths = clipboard_files();
                if !paths.is_empty() {
                    transfer_files(&paths, FO_COPY);
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::ImportFiles { paths } => {
                import_files(&paths);
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::ShellDrag { id } => {
                if let Some(source) = self.sources.get(&id) {
                    shell_drag(source);
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::OpenWith { id } => {
                if let Some(source) = self.sources.get(&id) {
                    open_with(source);
                }
                None
            }
            DesktopAction::SetIconSpacing { percent } => {
                let mut style = DesktopStyle::load();
                style.icon_spacing = percent;
                style.normalize();
                if let Err(error) = style.save() {
                    eprintln!("neatpane: cannot save desktop style: {error}");
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::SetFontSize { size } => {
                let mut style = DesktopStyle::load();
                style.font_size = size;
                style.normalize();
                if let Err(error) = style.save() {
                    eprintln!("neatpane: cannot save desktop style: {error}");
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::SetFontWeight { weight } => {
                let mut style = DesktopStyle::load();
                style.font_weight = weight;
                style.normalize();
                if let Err(error) = style.save() {
                    eprintln!("neatpane: cannot save desktop style: {error}");
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::CopyPath { id } => {
                if let Some(source) = self.sources.get(&id) {
                    copy_text(source);
                }
                None
            }
            DesktopAction::Cut { id } => {
                if let Some(source) = self.sources.get(&id).cloned() {
                    put_files_on_clipboard(&[source], true);
                }
                None
            }
            DesktopAction::Copy { id } => {
                if let Some(source) = self.sources.get(&id).cloned() {
                    put_files_on_clipboard(&[source], false);
                }
                None
            }
            DesktopAction::RunAsAdministrator { id } => {
                if let Some(source) = self.sources.get(&id) {
                    run_as_administrator(source);
                }
                None
            }
            DesktopAction::ShellMenu { id, x, y, owner } => {
                let source = id.as_deref().and_then(|id| self.sources.get(id)).cloned();
                show_shell_menu(source.as_deref(), x, y, owner);
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::NewMenu { x, y, owner } => {
                show_new_menu(x, y, owner);
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::OpenSettings => {
                open_settings();
                None
            }
            DesktopAction::Rename { id, name } => {
                let source = self.sources.get(&id).cloned()?;
                match rename_source(&source, &name) {
                    Ok(renamed) => {
                        let new_id = renamed.to_string_lossy().into_owned();
                        for placement in &mut self.placements {
                            if placement.item_id == id {
                                placement.item_id.clone_from(&new_id);
                            }
                        }
                        self.icons.remove(&id);
                        let targets = self.last_targets.clone();
                        Some(self.refresh(&targets))
                    }
                    Err(error) => {
                        eprintln!("neatpane: cannot rename {source}: {error}");
                        None
                    }
                }
            }
        }
    }
}

fn local_date() -> String {
    // SAFETY: `GetLocalTime` only reads the current local time.
    let now = unsafe { GetLocalTime() };
    format!("{:04}/{:02}/{:02}", now.wYear, now.wMonth, now.wDay)
}

fn local_time() -> String {
    // SAFETY: `GetLocalTime` fills a plain value and cannot fail.
    let time = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", time.wHour, time.wMinute)
}

fn open_settings() {
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let mut command = std::process::Command::new(executable);
    command.arg("--settings");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: the settings child should not show a console.
        command.creation_flags(0x0800_0000);
    }
    let _ = command.spawn();
}

fn show_in_folder(source: &str) {
    let params: Vec<u16> = format!("/select,\"{source}\"")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: the parameter string is NUL-terminated and stays alive.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("explorer.exe"),
            PCWSTR(params.as_ptr()),
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Reads a legacy widget's localized title from `widget.json`.
fn legacy_widget_title(directory: &Path) -> Option<String> {
    let text = std::fs::read_to_string(directory.join("widget.json")).ok()?;
    let value: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if let Some(key) = value["nameKey"].as_str() {
        if let Some(title) = value["locales"]["zh-CN"][key].as_str() {
            return Some(title.to_owned());
        }
    }
    value["name"].as_str().map(str::to_owned)
}

/// Converts a legacy drawing command into the renderer contract.
fn convert_draw(draw: LegacyDraw) -> td_render::WidgetDraw {
    match draw {
        LegacyDraw::Rect {
            x,
            y,
            width,
            height,
            radius,
            color,
            alpha,
        } => td_render::WidgetDraw::Rect {
            x,
            y,
            width,
            height,
            radius,
            color,
            alpha,
        },
        LegacyDraw::StrokeRect {
            x,
            y,
            width,
            height,
            radius,
            thickness,
            color,
            alpha,
        } => td_render::WidgetDraw::StrokeRect {
            x,
            y,
            width,
            height,
            radius,
            thickness,
            color,
            alpha,
        },
        LegacyDraw::Circle {
            x,
            y,
            radius,
            color,
            alpha,
        } => td_render::WidgetDraw::Circle {
            x,
            y,
            radius,
            color,
            alpha,
        },
        LegacyDraw::Line {
            x1,
            y1,
            x2,
            y2,
            width,
            color,
            alpha,
        } => td_render::WidgetDraw::Line {
            x1,
            y1,
            x2,
            y2,
            width,
            color,
            alpha,
        },
        LegacyDraw::Text {
            x,
            y,
            text,
            size,
            color,
            bold,
            alpha,
            max_width,
        } => td_render::WidgetDraw::Text {
            x,
            y,
            text,
            size,
            color,
            bold,
            alpha,
            max_width,
        },
    }
}

/// Local time for legacy `sys.getTime()`.
fn local_time_parts() -> [u32; 7] {
    // SAFETY: `GetLocalTime` fills a plain value and cannot fail.
    let time = unsafe { GetLocalTime() };
    [
        u32::from(time.wYear),
        u32::from(time.wMonth),
        u32::from(time.wDay),
        u32::from(time.wDayOfWeek),
        u32::from(time.wHour),
        u32::from(time.wMinute),
        u32::from(time.wSecond),
    ]
}

/// Compares two item sources for the requested sort order.
fn compare_items(left: &str, right: &str, key: SortKey) -> std::cmp::Ordering {
    let path_left = Path::new(left);
    let path_right = Path::new(right);
    let name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let extension = |path: &Path| {
        path.extension()
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    match key {
        SortKey::Name => name(path_left).cmp(&name(path_right)),
        SortKey::Type => extension(path_left)
            .cmp(&extension(path_right))
            .then_with(|| name(path_left).cmp(&name(path_right))),
        SortKey::Size => metadata_key(path_left)
            .0
            .cmp(&metadata_key(path_right).0)
            .then_with(|| name(path_left).cmp(&name(path_right))),
        SortKey::Modified => metadata_key(path_left)
            .1
            .cmp(&metadata_key(path_right).1)
            .then_with(|| name(path_left).cmp(&name(path_right))),
    }
}

/// Returns `(size, modified)` for a path, or zeros when unavailable.
fn metadata_key(path: &Path) -> (u64, u64) {
    std::fs::metadata(path)
        .map(|metadata| {
            let size = metadata.len();
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs())
                .unwrap_or(0);
            (size, modified)
        })
        .unwrap_or((0, 0))
}

/// Category tab (0..=5) a document belongs to.
fn file_category(item: &td_core::DesktopItem) -> usize {
    if item.kind == td_core::ItemKind::Folder {
        return 4;
    }
    let extension = Path::new(&item.id)
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" | "txt" | "md" | "rtf" | "csv"
        | "paper" | "sql" | "pages" | "numbers" | "key" => 1,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "heic" => 2,
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "mp3" | "wav" | "flac" => {
            3
        }
        _ => 5,
    }
}

/// Arranges document icons inside the "桌面文件" card.
///
/// The legacy widget used a six-column grid under a title/search header. The
/// item visuals were already built against the page grid, so their bounds are
/// remapped here; ordering is left as the scene produced it.
fn layout_document_items(items: &mut [ItemVisual], panel: Rect) {
    const COLUMNS: usize = DOC_COLUMNS;
    const ROWS: usize = DOC_ROWS;
    const PADDING: i32 = 8;
    const HEADER: i32 = 72;
    let usable_width = panel.width() as i32 - PADDING * 2;
    let usable_height = panel.height() as i32 - HEADER - PADDING - 24;
    if usable_width <= 0 || usable_height <= 0 {
        return;
    }
    let cell_width = usable_width / COLUMNS as i32;
    let cell_height = usable_height / ROWS as i32;
    for (index, item) in items.iter_mut().enumerate() {
        if index >= COLUMNS * ROWS {
            item.slot = None;
            continue;
        }
        let column = (index % COLUMNS) as i32;
        let row = (index / COLUMNS) as i32;
        item.bounds = Rect::from_xywh(
            panel.left + PADDING + column * cell_width,
            panel.top + HEADER + row * cell_height,
            cell_width as u32 - 2,
            cell_height as u32 - 2,
        );
        item.slot = None;
    }
}

/// Builds the dock entries and the bar behind them for every dock group.
fn dock_visuals(
    groups: &[collection_store::CollectionGroup],
    items: &[td_core::DesktopItem],
    icons: &HashMap<String, Arc<IconImage>>,
    grids: &[td_render::PageGrid],
    sources: &mut HashMap<String, String>,
) -> (Vec<ItemVisual>, Vec<WidgetVisual>) {
    let mut visuals = Vec::new();
    let mut panels = Vec::new();
    let by_id: HashMap<&str, &td_core::DesktopItem> =
        items.iter().map(|item| (item.id.as_str(), item)).collect();

    for group in groups {
        if group.kind != collection_store::GroupKind::Dock {
            continue;
        }
        let Some(grid) = grids
            .iter()
            .find(|grid| grid.monitor_id == group.monitor_id)
        else {
            continue;
        };
        let members: Vec<&td_core::DesktopItem> = group
            .item_ids
            .iter()
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect();
        if members.is_empty() {
            continue;
        }
        // The legacy dock keeps its authored column span and reserves the last
        // slot for a mosaic tile labelled with the collection title.
        let capacity = dock_capacity(group).max(1);
        let visible = dock_visible_count(group).min(members.len());
        let metrics = &grid.metrics;
        if group.row >= metrics.rows {
            continue;
        }
        let height = group.height.max(1);
        let bar_width = (capacity as i32 * metrics.pitch_x() as i32 - metrics.gap_x as i32).max(1);
        let height = (height as i32 * metrics.pitch_y() as i32 - metrics.gap_y as i32)
            .min(grid.area.height() as i32)
            .max(1);
        let left = grid.area.left
            + metrics.margin_x as i32
            + group.column as i32 * metrics.pitch_x() as i32;
        let top =
            grid.area.top + metrics.margin_y as i32 + group.row as i32 * metrics.pitch_y() as i32;
        let slot = (bar_width / capacity as i32).max(1);
        for (index, item) in members.iter().take(visible).enumerate() {
            let dock_id = format!("dock::{}", item.id);
            sources.insert(dock_id.clone(), item.source.clone());
            visuals.push(ItemVisual {
                id: dock_id,
                label: item.name.clone(),
                kind: desktop_layout::render_kind(item.kind),
                bounds: Rect::from_xywh(
                    left + index as i32 * slot + (slot - 76) / 2,
                    top + 6,
                    76,
                    100,
                ),
                selected: false,
                icon: icons.get(&item.id).cloned(),
                slot: None,
                dock: true,
            });
        }
        if members.len() > capacity {
            let tile_icons: Vec<Arc<IconImage>> = group
                .item_ids
                .iter()
                .skip(visible)
                .take(4)
                .filter_map(|id| icons.get(id).cloned())
                .collect();
            visuals.push(ItemVisual {
                id: all_tile_id(&group.title),
                label: group.title.clone(),
                kind: td_render::ItemKind::Folder,
                bounds: Rect::from_xywh(
                    left + visible as i32 * slot + (slot - 76) / 2,
                    top + 6,
                    76,
                    100,
                ),
                selected: false,
                icon: mosaic_icon(&tile_icons).map(Arc::new),
                slot: None,
                dock: true,
            });
        }
        panels.push(WidgetVisual {
            id: format!("dock-panel-{}", group.title),
            title: if group.show_title {
                group.title.clone()
            } else {
                String::new()
            },
            lines: Vec::new(),
            bounds: Rect::new(left, top, left + bar_width, top + height),
            draws: Vec::new(),
            collection: Some(td_render::CollectionFrame {
                title: group.title.clone(),
                column: group.column,
                row: group.row,
                width: capacity as u32,
                height: group.height.max(1),
                show_title: group.show_title,
            }),
        });
    }
    (visuals, panels)
}

fn delete_to_recycle_bin(source: &str) {
    let path: Vec<u16> = source.encode_utf16().chain([0u16, 0u16]).collect();
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(path.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0) as u16,
        ..Default::default()
    };
    // SAFETY: `pFrom` is a double-NUL-terminated path and the operation is
    // synchronous; failures leave the file in place.
    let _ = unsafe { SHFileOperationW(&mut operation) };
}

/// Puts plain text on the clipboard ("复制路径").
fn copy_text(text: &str) {
    // SAFETY: the clipboard is opened on this thread and the HGLOBAL is only
    // handed over after the bytes are copied into it.
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let bytes = (text.encode_utf16().count() + 1) * 2;
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let target = GlobalLock(memory);
            if !target.is_null() {
                let buffer = std::slice::from_raw_parts_mut(target.cast::<u16>(), bytes / 2);
                for (slot, unit) in buffer.iter_mut().zip(text.encode_utf16()) {
                    *slot = unit;
                }
                buffer[bytes / 2 - 1] = 0;
                let _ = GlobalUnlock(memory);
                let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Puts file paths on the clipboard as `CF_HDROP` plus the preferred drop
/// effect so Explorer shows them as cut or copied.
fn put_files_on_clipboard(paths: &[String], cut: bool) {
    if paths.is_empty() {
        return;
    }
    // SAFETY: the clipboard is opened on this thread; each HGLOBAL is filled
    // completely before it is handed to `SetClipboardData`.
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let header = std::mem::size_of::<DROPFILES>();
        let mut bytes = vec![0u8; header];
        let files = DROPFILES {
            pFiles: header as u32,
            pt: POINT::default(),
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        std::ptr::copy_nonoverlapping(
            (&files as *const DROPFILES).cast::<u8>(),
            bytes.as_mut_ptr(),
            header,
        );
        for path in paths {
            for unit in path.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            bytes.extend_from_slice(&0u16.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());

        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
            let target = GlobalLock(memory);
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
                let _ = GlobalUnlock(memory);
                let _ = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(memory.0)));
            }
        }

        let format = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if format != 0 {
            if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, 4) {
                let target = GlobalLock(memory);
                if !target.is_null() {
                    let effect = if cut {
                        DROPEFFECT_MOVE.0
                    } else {
                        DROPEFFECT_COPY.0
                    };
                    std::ptr::copy_nonoverlapping(
                        (&effect as *const u32).cast::<u8>(),
                        target.cast::<u8>(),
                        4,
                    );
                    let _ = GlobalUnlock(memory);
                    let _ = SetClipboardData(format, Some(HANDLE(memory.0)));
                }
            }
        }
        let _ = CloseClipboard();
    }
}

/// Returns whether the extension is one the legacy menu offers "run as
/// administrator" for.
fn is_administrator_runnable(path: &Path) -> bool {
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        extension.as_str(),
        "exe" | "com" | "bat" | "cmd" | "msi" | "msc" | "cpl" | "scr" | "lnk"
    )
}

fn run_as_administrator(source: &str) {
    let path = Path::new(source);
    if !is_administrator_runnable(path) {
        return;
    }
    let file: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let mut execute = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: both strings are NUL-terminated and live for the call.
    let _ = unsafe { ShellExecuteExW(&mut execute) };
}

/// Builds and shows the shell's own context menu for an item or for the
/// desktop background.
fn show_shell_menu(source: Option<&str>, x: i32, y: i32, owner: isize) {
    let owner = HWND(owner as *mut c_void);
    // SAFETY: COM is initialized on this thread; the context menu object and
    // popup menu stay alive until after invocation.
    unsafe {
        let context: IContextMenu = if let Some(source) = source {
            let path: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
            let Ok(item) = SHCreateItemFromParsingName::<_, Option<&IBindCtx>, IShellItem>(
                PCWSTR(path.as_ptr()),
                None,
            ) else {
                eprintln!("neatpane: shell menu: cannot parse {source}");
                return;
            };
            let Ok(context) =
                item.BindToHandler::<Option<&IBindCtx>, IContextMenu>(None, &BHID_SFUIObject)
            else {
                eprintln!("neatpane: shell menu: no IContextMenu for {source}");
                return;
            };
            context
        } else {
            let Ok(folder) = SHGetDesktopFolder() else {
                return;
            };
            let Ok(context) = folder.CreateViewObject::<IContextMenu>(owner) else {
                eprintln!("neatpane: shell menu: desktop view object failed");
                return;
            };
            context
        };
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        if context
            .QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL)
            .is_err()
        {
            eprintln!("neatpane: shell menu: QueryContextMenu failed");
            let _ = DestroyMenu(menu);
            return;
        }
        let _ = SetForegroundWindow(owner);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            y,
            None,
            owner,
            None,
        )
        .0 as usize;
        if command > 0 {
            invoke_shell_command(&context, command - 1, x, y, owner);
        }
        let _ = DestroyMenu(menu);
    }
}

/// Shows `CLSID_NewMenu` (the shell's "新建" submenu) at the cursor.
fn show_new_menu(x: i32, y: i32, owner: isize) {
    let owner = HWND(owner as *mut c_void);
    let Some(desktop) = desktop_items::user_desktop() else {
        return;
    };
    let name: Vec<u16> = desktop
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: COM is initialized on this thread; the PIDL is freed after the
    // extension initializes and the popup menus are destroyed at the end.
    unsafe {
        let Ok(context) =
            CoCreateInstance::<_, IContextMenu>(&CLSID_NewMenu, None, CLSCTX_INPROC_SERVER)
        else {
            return;
        };
        let Ok(initializer) = context.cast::<IShellExtInit>() else {
            return;
        };
        let mut pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None).is_err()
            || pidl.is_null()
        {
            return;
        }
        let initialized = initializer.Initialize(Some(pidl), None::<&IDataObject>, None);
        windows::Win32::UI::Shell::ILFree(Some(pidl));
        if initialized.is_err() {
            return;
        }
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        if context
            .QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL)
            .is_err()
        {
            let _ = DestroyMenu(menu);
            return;
        }
        let submenu = GetSubMenu(menu, 0);
        if submenu.0.is_null() {
            let _ = DestroyMenu(menu);
            return;
        }
        let _ = SetForegroundWindow(owner);
        let command = TrackPopupMenu(
            submenu,
            TPM_RETURNCMD | TPM_LEFTALIGN | TPM_LEFTBUTTON,
            x,
            y,
            None,
            owner,
            None,
        )
        .0 as usize;
        if command > 0 {
            invoke_shell_command(&context, command - 1, x, y, owner);
        }
        let _ = DestroyMenu(menu);
    }
}

/// Invokes a shell context-menu command selected by `TrackPopupMenu`.
fn invoke_shell_command(context: &IContextMenu, verb: usize, x: i32, y: i32, owner: HWND) {
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd: owner,
        lpVerb: PCSTR(verb as *const u8),
        lpVerbW: PCWSTR(verb as *const u16),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: POINT { x, y },
        ..Default::default()
    };
    // SAFETY: the extended structure is valid for the call and `verb` is the
    // command offset returned by the same context menu.
    let _ = unsafe {
        context.InvokeCommand((&info as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>())
    };
}

/// Minimal drop source: the shell supplies the drag image and cursors.
#[implement(IDropSource)]
struct ShellDropSource;

impl IDropSource_Impl for ShellDropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.contains(MK_LBUTTON) {
            HRESULT(0)
        } else {
            DRAGDROP_S_DROP
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Starts an OLE drag for `source`, letting Explorer or another application
/// accept the drop. Blocks until the user releases the mouse or cancels.
/// Moves files dropped from Explorer into the user's desktop folder.
fn import_files(paths: &[String]) {
    transfer_files(paths, FO_MOVE);
}

/// Copies or moves `paths` into the user's desktop folder.
fn transfer_files(paths: &[String], function: u32) {
    let Some(desktop) = desktop_items::user_desktop() else {
        return;
    };
    let desktop_text = desktop.to_string_lossy().to_lowercase();
    let sources: Vec<&String> = paths
        .iter()
        .filter(|path| {
            Path::new(path)
                .parent()
                .is_none_or(|parent| parent.to_string_lossy().to_lowercase() != desktop_text)
        })
        .collect();
    if sources.is_empty() {
        return;
    }
    let mut from: Vec<u16> = Vec::new();
    for source in sources {
        from.extend(source.encode_utf16());
        from.push(0);
    }
    from.push(0);
    let mut to: Vec<u16> = desktop.as_os_str().encode_wide().collect();
    to.extend([0u16, 0u16]);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: function,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR(to.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0) as u16,
        ..Default::default()
    };
    // SAFETY: both path lists are double-NUL terminated and the operation is
    // synchronous.
    let _ = unsafe { SHFileOperationW(&mut operation) };
}

/// Reads file paths from the clipboard, if it currently holds files.
fn clipboard_files() -> Vec<String> {
    // SAFETY: the clipboard is opened and closed on this thread; the HDROP
    // handle stays valid until `CloseClipboard`.
    unsafe {
        if OpenClipboard(None).is_err() {
            return Vec::new();
        }
        let mut paths = Vec::new();
        if let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) {
            let drop = HDROP(handle.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            for index in 0..count {
                let length = DragQueryFileW(drop, index, None) as usize;
                let mut buffer = vec![0u16; length + 1];
                let written = DragQueryFileW(drop, index, Some(&mut buffer));
                if written > 0 {
                    paths.push(String::from_utf16_lossy(&buffer[..written as usize]));
                }
            }
        }
        let _ = CloseClipboard();
        paths
    }
}

fn shell_drag(source: &str) {
    let path: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated, COM is initialized on this thread,
    // and the data object keeps its own reference to the item.
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, Option<&IBindCtx>, IShellItem>(
            PCWSTR(path.as_ptr()),
            None,
        ) else {
            return;
        };
        let Ok(object) =
            item.BindToHandler::<Option<&IBindCtx>, IDataObject>(None, &BHID_DataObject)
        else {
            return;
        };
        let source: IDropSource = ShellDropSource.into();
        let mut effect = DROPEFFECT_NONE;
        let _ = DoDragDrop(
            &object,
            &source,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
            &mut effect,
        );
    }
}

fn open_with(source: &str) {
    let path: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated and stays alive for the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("openas"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn show_properties(source: &str) {
    let path: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated and stays alive for the call.
    unsafe {
        let _ = SHObjectProperties(None, SHOP_FILEPATH, PCWSTR(path.as_ptr()), PCWSTR::null());
    }
}

/// Renames `source` to `name` inside the same directory.
fn rename_source(source: &str, name: &str) -> std::io::Result<PathBuf> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with('.')
        || name.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                )
        })
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid file name",
        ));
    }

    let source = Path::new(source);
    if source.file_name().and_then(|name| name.to_str()) == Some(name) {
        return Ok(source.to_path_buf());
    }
    let parent = source.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "source has no parent directory",
        )
    })?;
    let target = parent.join(name);
    if target.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "target already exists",
        ));
    }
    std::fs::rename(source, &target)?;
    Ok(target)
}

fn open(source: &str) {
    let target = if source.eq_ignore_ascii_case("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}") {
        "shell:MyComputerFolder"
    } else if source.eq_ignore_ascii_case("::{645FF040-5081-101B-9F08-00AA002F954E}") {
        "shell:RecycleBinFolder"
    } else {
        source
    };
    let path: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated and stays alive for the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::DesktopController;

    #[test]
    fn new_controller_is_empty_and_honours_persistence() {
        let controller = DesktopController::new(Vec::new(), false);
        assert_eq!(controller.item_count(), 0);
        assert_eq!(controller.icon_count(), 0);
    }

    #[test]
    fn dock_and_panel_tiles_reserve_one_cell() {
        use crate::collection_store::{CollectionGroup, GroupKind};

        let dock = CollectionGroup {
            title: "游戏".into(),
            monitor_id: "m1".into(),
            kind: GroupKind::Dock,
            column: 0,
            row: 0,
            width: 10,
            height: 1,
            show_title: false,
            item_ids: (0..24).map(|index| format!("g{index}")).collect(),
        };
        assert_eq!(super::dock_visible_count(&dock), 9);

        let panel = CollectionGroup {
            title: "办公".into(),
            monitor_id: "m1".into(),
            kind: GroupKind::Panel,
            column: 17,
            row: 0,
            width: 3,
            height: 8,
            show_title: false,
            item_ids: (0..30).map(|index| format!("p{index}")).collect(),
        };
        let tiles = super::all_tile_items(&[panel]);
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].name, "办公");
        assert_eq!(tiles[0].id, "collection-all::办公");
        assert!(super::all_tile_items(&[dock]).is_empty());
    }

    #[test]
    fn imported_groups_become_full_height_panels() {
        use crate::collection_store::CollectionGroup;
        use td_core::{GridMetrics, Rect};
        use td_render::PageGrid;

        let mut controller = DesktopController::new(Vec::new(), false);
        controller.set_groups(vec![CollectionGroup {
            title: "开发".into(),
            monitor_id: "m1".into(),
            kind: crate::collection_store::GroupKind::Panel,
            column: 0,
            row: 0,
            width: 3,
            height: 8,
            show_title: false,
            item_ids: Vec::new(),
        }]);
        let grid = PageGrid {
            page_id: "page-0".into(),
            monitor_id: "m1".into(),
            area: Rect::from_xywh(0, 0, 1920, 1020),
            metrics: GridMetrics {
                columns: 20,
                rows: 7,
                cell_width: 90,
                cell_height: 115,
                gap_x: 5,
                gap_y: 5,
                margin_x: 10,
                margin_y: 10,
            },
        };
        let mut widgets = Vec::new();
        controller.add_group_panels(&mut widgets, &[grid]);
        assert_eq!(widgets.len(), 1);
        assert!(widgets[0].lines.is_empty());
        assert_eq!(widgets[0].bounds, Rect::new(10, 10, 290, 965));
    }

    #[test]
    fn rename_moves_the_file_and_rejects_bad_names() {
        let root =
            std::env::temp_dir().join(format!("neatpane-rename-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");

        let source = root.join("old.txt");
        std::fs::write(&source, b"data").expect("source");
        let source_text = source.to_str().expect("utf-8");

        let renamed = super::rename_source(source_text, "new.txt").expect("rename should succeed");
        assert!(!source.exists());
        assert!(renamed.exists());
        assert_eq!(
            renamed.file_name().and_then(|name| name.to_str()),
            Some("new.txt")
        );

        assert!(super::rename_source(source_text, "a/b.txt").is_err());
        assert!(super::rename_source(source_text, "..").is_err());

        let other = root.join("other.txt");
        std::fs::write(&other, b"other").expect("other");
        assert!(super::rename_source(
            other.to_str().expect("utf-8"),
            renamed
                .file_name()
                .and_then(|name| name.to_str())
                .expect("name")
        )
        .is_err());

        std::fs::remove_dir_all(&root).expect("cleanup");
    }
}
