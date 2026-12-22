//! Port of the legacy `src/types.h`.
//!
//! The structs keep the C++ field names (in snake case) and semantics so the
//! modules ported from `app_*.cpp` can be checked against the original code
//! line by line. Ownership wrappers replace the hand written move/copy
//! constructors: `Pidl` frees its shell allocation and `OwnedBitmap` deletes
//! its GDI bitmap.

use std::ffi::c_void;

use windows::Win32::Foundation::{FILETIME, HWND, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetObjectW,
    SelectObject, BITMAP, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::ILFree;

use crate::constants;

/// An absolute PIDL as used by the shell APIs.
pub type PidlAbsolute = *mut ITEMIDLIST;

/// Owns an absolute PIDL and frees it with `ILFree`.
#[derive(Debug, Default)]
pub struct Pidl {
    value: PidlAbsolute,
}

impl Pidl {
    /// Wraps an owned shell allocation.
    #[must_use]
    pub fn new(pidl: PidlAbsolute) -> Self {
        Self { value: pidl }
    }

    /// Replaces the allocation, freeing the previous one.
    pub fn reset(&mut self, pidl: PidlAbsolute) {
        if !self.value.is_null() {
            // SAFETY: `value` came from a shell allocation and is owned here.
            unsafe { ILFree(Some(self.value.cast_const())) };
        }
        self.value = pidl;
    }

    /// Returns the raw PIDL without transferring ownership.
    #[must_use]
    pub fn get(&self) -> PidlAbsolute {
        self.value
    }

    /// Releases the PIDL to the caller.
    pub fn take(&mut self) -> PidlAbsolute {
        std::mem::take(&mut self.value)
    }
}

impl Drop for Pidl {
    fn drop(&mut self) {
        self.reset(std::ptr::null_mut());
    }
}

/// Owns an `HBITMAP` and deletes it on drop.
#[derive(Debug)]
pub struct OwnedBitmap {
    handle: HBITMAP,
}

impl OwnedBitmap {
    /// Wraps a bitmap the caller transfers ownership of.
    #[must_use]
    pub fn new(handle: HBITMAP) -> Self {
        Self { handle }
    }

    /// Returns the GDI handle.
    #[must_use]
    pub fn handle(&self) -> HBITMAP {
        self.handle
    }

    /// Copies the bitmap, mirroring `CopyFolderEntryBitmap`.
    #[must_use]
    pub fn copy(&self) -> Option<(Self, SIZE)> {
        copy_bitmap(self.handle)
    }
}

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.handle.0.is_null() {
            // SAFETY: the bitmap is owned by this value.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.handle.0));
            }
        }
    }
}

/// Copies a GDI bitmap and reports its size, like `CopyFolderEntryBitmap`.
fn copy_bitmap(source: HBITMAP) -> Option<(OwnedBitmap, SIZE)> {
    if source.0.is_null() {
        return None;
    }
    let mut bitmap = BITMAP::default();
    // SAFETY: `bitmap` is a valid out parameter.
    if unsafe {
        GetObjectW(
            source.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut bitmap).cast()),
        )
    } == 0
    {
        return None;
    }
    // SAFETY: plain GDI resource handling on the calling thread.
    unsafe {
        let screen_dc: HDC = GetDC(None);
        let src_dc = CreateCompatibleDC(Some(screen_dc));
        let dst_dc = CreateCompatibleDC(Some(screen_dc));
        let result = CreateCompatibleBitmap(screen_dc, bitmap.bmWidth, bitmap.bmHeight);
        let old_src = SelectObject(src_dc, source.into());
        let old_dst = SelectObject(dst_dc, result.into());
        let _ = BitBlt(
            dst_dc,
            0,
            0,
            bitmap.bmWidth,
            bitmap.bmHeight,
            Some(src_dc),
            0,
            0,
            SRCCOPY,
        );
        SelectObject(src_dc, old_src);
        SelectObject(dst_dc, old_dst);
        let _ = DeleteDC(src_dc);
        let _ = DeleteDC(dst_dc);
        let _ = windows::Win32::Graphics::Gdi::ReleaseDC(None, screen_dc);
        Some((
            OwnedBitmap::new(result),
            SIZE {
                cx: bitmap.bmWidth,
                cy: bitmap.bmHeight,
            },
        ))
    }
}

/// Shell icon loading state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconState {
    /// Icon requested but not loaded yet.
    #[default]
    Loading,
    /// Bitmap is available.
    IconReady,
    /// Full quality shell image list entry.
    FullQuality,
}

/// A cell in the desktop grid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GridCell {
    /// Page identity.
    pub page_id: String,
    /// Zero-based column.
    pub column: i32,
    /// Zero-based row.
    pub row: i32,
}

/// A widget's grid span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSpan {
    /// Columns covered.
    pub columns: i32,
    /// Rows covered.
    pub rows: i32,
}

impl Default for GridSpan {
    fn default() -> Self {
        Self {
            columns: 1,
            rows: 1,
        }
    }
}

/// Saved layout for one desktop item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayoutRecord {
    /// Cell position.
    pub cell: GridCell,
    /// Cell span.
    pub span: GridSpan,
    /// Whether `cell` is authoritative.
    pub has_grid: bool,
    /// Legacy slot index, `-1` when unused.
    pub legacy_slot: i32,
}

/// One monitor's grid page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GridPage {
    /// Page identity.
    pub id: String,
    /// Monitor device name.
    pub monitor_id: String,
    /// Monitor rectangle.
    pub bounds: RECT,
    /// Work area excluding taskbars.
    pub work_area: RECT,
    /// Whether this is the primary monitor.
    pub is_primary: bool,
    /// Effective horizontal DPI.
    pub dpi_x: u32,
    /// Effective vertical DPI.
    pub dpi_y: u32,
    /// Number of columns.
    pub columns: i32,
    /// Number of rows.
    pub rows: i32,
    /// Cell width in pixels.
    pub cell_width: i32,
    /// Cell height in pixels.
    pub cell_height: i32,
    /// Horizontal gap.
    pub gap_x: i32,
    /// Vertical gap.
    pub gap_y: i32,
    /// Horizontal margin.
    pub margin_x: i32,
    /// Vertical margin.
    pub margin_y: i32,
}

impl GridPage {
    /// Builds a page with the legacy defaults from `types.h`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            columns: 1,
            rows: 1,
            cell_width: constants::CELL_WIDTH,
            cell_height: constants::MIN_CELL_HEIGHT,
            margin_x: constants::GRID_MARGIN_X,
            margin_y: constants::GRID_MARGIN_Y,
            dpi_x: 96,
            dpi_y: 96,
            ..Default::default()
        }
    }
}

/// Pending desktop item move.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingGridMove {
    /// Item index.
    pub index: usize,
    /// Target cell.
    pub cell: GridCell,
}

/// Pending widget move.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingWidgetMove {
    /// Widget index.
    pub index: usize,
    /// Target cell.
    pub cell: GridCell,
}

/// Desktop widget kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DesktopWidgetType {
    /// Collection widget.
    #[default]
    Collection,
    /// Collection group widget.
    CollectionGroup,
    /// File group widget.
    FileGroup,
    /// File categories widget.
    FileCategories,
    /// Folder mapping widget.
    FolderMapping,
    /// Lua script widget.
    LuaScript,
    /// Page guide widget.
    Guide,
    /// Registry boundary; never persisted.
    Count,
}

/// One desktop icon.
#[derive(Debug, Default)]
pub struct DesktopItem {
    /// Display name.
    pub name: String,
    /// Parsing name from the shell.
    pub parsing_name: String,
    /// Stable layout key.
    pub layout_key: String,
    /// Shell icon CLSID for special items.
    pub desktop_icon_clsid: String,
    /// Human readable type name.
    pub type_name: String,
    /// Absolute PIDL.
    pub absolute_pidl: Pidl,
    /// Child PIDL.
    pub child_pidl: Pidl,
    /// Cached icon bitmap.
    pub icon_bitmap: Option<OwnedBitmap>,
    /// Cached bitmap size.
    pub icon_bitmap_size: SIZE,
    /// System image list index.
    pub sys_icon_index: i32,
    /// Item rectangle.
    pub bounds: RECT,
    /// Legacy slot index.
    pub slot: i32,
    /// Grid cell.
    pub grid_cell: GridCell,
    /// Grid span.
    pub grid_span: GridSpan,
    /// Selection flag.
    pub selected: bool,
    /// Whether to draw the shortcut arrow.
    pub shortcut_arrow: bool,
    /// Whether the item is a shortcut.
    pub is_shortcut: bool,
    /// Whether the shortcut points at an application.
    pub is_application_shortcut: bool,
    /// Whether the item is cut.
    pub is_cut: bool,
    /// Icon loading state.
    pub icon_state: IconState,
}

/// A folder mapping entry.
#[derive(Debug, Default)]
pub struct FolderEntry {
    /// Display name.
    pub name: String,
    /// Full file-system path.
    pub full_path: String,
    /// Whether this is a directory.
    pub is_directory: bool,
    /// Last write time.
    pub last_write_time: FILETIME,
    /// System image list index.
    pub sys_icon_index: i32,
    /// Cached icon bitmap.
    pub icon_bitmap: Option<OwnedBitmap>,
    /// Cached bitmap size.
    pub icon_bitmap_size: SIZE,
    /// Selection flag.
    pub selected: bool,
    /// Whether the entry is cut.
    pub is_cut: bool,
    /// Whether to draw the shortcut arrow.
    pub shortcut_arrow: bool,
    /// Whether the entry is a shortcut.
    pub is_shortcut: bool,
    /// Whether the shortcut points at an application.
    pub is_application_shortcut: bool,
    /// Icon loading state.
    pub icon_state: IconState,
}

impl Clone for FolderEntry {
    fn clone(&self) -> Self {
        let mut copy = Self {
            name: self.name.clone(),
            full_path: self.full_path.clone(),
            is_directory: self.is_directory,
            last_write_time: self.last_write_time,
            sys_icon_index: self.sys_icon_index,
            icon_bitmap: None,
            icon_bitmap_size: self.icon_bitmap_size,
            selected: self.selected,
            is_cut: self.is_cut,
            shortcut_arrow: self.shortcut_arrow,
            is_shortcut: self.is_shortcut,
            is_application_shortcut: self.is_application_shortcut,
            icon_state: self.icon_state,
        };
        if let Some(bitmap) = &self.icon_bitmap {
            if let Some((bitmap, size)) = bitmap.copy() {
                copy.icon_bitmap = Some(bitmap);
                copy.icon_bitmap_size = size;
            }
        }
        copy
    }
}

/// One desktop widget instance.
#[derive(Debug, Clone, Default)]
pub struct DesktopWidget {
    /// Widget identity.
    pub id: String,
    /// Widget kind.
    pub widget_type: DesktopWidgetType,
    /// Display title.
    pub title: String,
    /// User title override.
    pub custom_title: String,
    /// Title reported by a Lua script.
    pub script_title: String,
    /// Folder mapping source.
    pub source_folder_path: String,
    /// Grid cell.
    pub grid_cell: GridCell,
    /// Grid span.
    pub grid_span: GridSpan,
    /// Minimum span.
    pub min_grid_span: GridSpan,
    /// Maximum span; zero means unrestricted.
    pub max_grid_span: GridSpan,
    /// Cached pixel rectangle.
    pub bounds: RECT,
    /// Runtime cell scale.
    pub cell_scale: f32,
    /// Selection flag.
    pub selected: bool,
    /// Auto-collect from the desktop.
    pub auto_collect: bool,
    /// List layout.
    pub list_mode: bool,
    /// Whether the title is shown.
    pub show_title: bool,
    /// Whether the bottom bar only appears on hover.
    pub bottom_bar_hover: bool,
    /// Vertical scroll offset.
    pub scroll_offset: i32,
    /// Tab strip scroll offset.
    pub tab_scroll_offset: i32,
    /// Folder sort mode, `-1` keeps manual order.
    pub folder_sort_mode: i32,
    /// Folder sort direction.
    pub folder_sort_ascending: bool,
    /// Active category identity.
    pub active_category_id: String,
    /// Lua package identity.
    pub package_id: String,
    /// Loose legacy script path.
    pub legacy_script_path: String,
    /// Only visible on hover.
    pub show_on_hover_only: bool,
    /// Keep visible while desktop icons are hidden.
    pub keep_when_desktop_hidden: bool,
    /// Replace names with placeholders.
    pub privacy_mode: bool,
    /// Scroll the whole widget body.
    pub scroll_container_mode: bool,
    /// Compatibility mirror of a non-empty custom title.
    pub user_renamed: bool,
    /// Group entries by date.
    pub date_headers: bool,
    /// Show category tabs.
    pub show_file_categories: bool,
    /// Show the search box.
    pub show_search_box: bool,
    /// Member layout keys.
    pub item_keys: Vec<String>,
    /// Child widget identities.
    pub child_widget_ids: Vec<String>,
    /// Folder mapping entries.
    pub folder_entries: Vec<FolderEntry>,
    /// Per-widget appearance override; empty fields follow the global style.
    pub style: crate::personalization::WidgetStyle,
}

impl DesktopWidget {
    /// Builds a widget with the legacy defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            grid_span: GridSpan {
                columns: 1,
                rows: 1,
            },
            min_grid_span: GridSpan {
                columns: 1,
                rows: 1,
            },
            max_grid_span: GridSpan {
                columns: 0,
                rows: 0,
            },
            cell_scale: 1.0,
            bottom_bar_hover: true,
            folder_sort_mode: -1,
            folder_sort_ascending: true,
            ..Default::default()
        }
    }
}

/// Dock entry reference kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockEntryType {
    /// Reference is a desktop item layout key.
    #[default]
    DesktopItem,
    /// Reference is a collection widget id.
    Collection,
    /// Reference is a folder mapping widget id.
    FolderMapping,
}

/// One main-screen dock entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockEntry {
    /// Reference kind.
    pub entry_type: DockEntryType,
    /// Layout key or widget identity.
    pub reference: String,
    /// Keep the item on the desktop as a fake copy.
    pub keep_on_desktop: bool,
    /// Selection flag.
    pub selected: bool,
    /// Folder popup sort mode.
    pub folder_sort_mode: i32,
    /// Folder popup sort direction.
    pub folder_sort_ascending: bool,
    /// Folder popup item keys.
    pub folder_item_keys: Vec<String>,
}

/// Dock usage counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DockUsageRecord {
    /// Number of launches.
    pub launch_count: i32,
    /// Last used tick.
    pub last_used: i32,
}

/// Cached desktop window handles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesktopWindows {
    /// `Progman` window.
    pub progman: HWND,
    /// `SHELLDLL_DefView` window.
    pub def_view: HWND,
    /// Explorer's list view.
    pub list_view: HWND,
    /// Host window that owns NeatPane's surfaces.
    pub host: HWND,
    /// Whether the list view was visible before takeover.
    pub list_view_was_visible: bool,
}

/// Result of the DefView search.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefViewSearch {
    /// Found view window.
    pub def_view: HWND,
    /// Parent window.
    pub parent: HWND,
    /// Explorer process id.
    pub shell_process_id: u32,
}

/// Monitor enumeration context.
#[derive(Debug, Default)]
pub struct MonitorEnumContext {
    /// Virtual desktop left edge.
    pub virtual_left: i32,
    /// Virtual desktop top edge.
    pub virtual_top: i32,
    /// Pages collected while enumerating.
    pub pages: Vec<GridPage>,
}

/// Keeps `std::ffi::c_void` referenced for the windows raw pointer types.
const _: Option<*mut c_void> = None;
