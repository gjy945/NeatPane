//! Platform-neutral rendering contracts.

use std::sync::Arc;

use td_core::{Dpi, GridCell, GridMetrics, Rect};
use thiserror::Error;

/// Errors raised while attaching to the desktop or creating a surface.
#[derive(Debug, Error)]
pub enum RenderError {
    /// `Progman`/`WorkerW` could not be located.
    #[error("the desktop host window was not found")]
    DesktopHostNotFound,
    /// An operation needs an attached host first.
    #[error("the desktop host is not attached")]
    NotAttached,
    /// The graphics device was removed or reset.
    #[error("the graphics device was lost")]
    DeviceLost,
    /// The selected backend path is not implemented yet.
    #[error("this rendering path is not implemented yet")]
    NotImplemented,
    /// A Win32 call failed.
    #[error("platform error: {0}")]
    Platform(String),
    /// The current platform has no desktop renderer.
    #[error("the platform is not supported")]
    Unsupported,
}

/// One monitor that the desktop layer must cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopTarget {
    /// Stable monitor device name, for example `\\.\DISPLAY1`.
    pub monitor_id: String,
    /// Full monitor bounds in virtual-desktop coordinates.
    pub bounds: Rect,
    /// Work area excluding taskbars and other appbars.
    pub work_area: Rect,
    /// Effective DPI for this monitor.
    pub dpi: Dpi,
    /// Native host window handle, stored as an integer to keep this type safe.
    pub native_handle: usize,
    /// Whether Windows marks this monitor as primary.
    pub primary: bool,
}

/// Options for one desktop surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceConfig {
    /// The monitor this surface covers.
    pub target: DesktopTarget,
    /// Whether presentation should wait for vblank.
    pub vsync: bool,
    /// Whether the surface starts transparent.
    pub transparent: bool,
}

impl SurfaceConfig {
    /// Creates a vsynced, transparent surface for a monitor.
    #[must_use]
    pub fn for_target(target: DesktopTarget) -> Self {
        Self {
            target,
            vsync: true,
            transparent: true,
        }
    }
}

/// Visual category of an item drawn on a desktop surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// A regular file.
    File,
    /// A directory.
    Folder,
    /// A shortcut.
    Shortcut,
    /// A virtual shell item.
    Other,
}

/// A ready-to-upload icon bitmap.
///
/// Pixels are premultiplied BGRA, row-major, with `width * 4` bytes per row.
/// The shell layer extracts and resizes icons; the renderer only uploads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    /// Bitmap width in pixels.
    pub width: u32,
    /// Bitmap height in pixels.
    pub height: u32,
    /// Premultiplied BGRA pixels.
    pub pixels: Vec<u8>,
}

impl IconImage {
    /// Creates an icon bitmap if the buffer matches the dimensions.
    #[must_use]
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        (width > 0 && height > 0 && pixels.len() == expected).then_some(Self {
            width,
            height,
            pixels,
        })
    }
}

/// One desktop item to draw.
///
/// `bounds` uses virtual-desktop pixel coordinates, the same space as
/// [`DesktopTarget::bounds`]. Each surface translates the items for its own
/// monitor into local coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemVisual {
    /// Stable item identity.
    pub id: String,
    /// Display label.
    pub label: String,
    /// Visual category.
    pub kind: ItemKind,
    /// Item rectangle in virtual-desktop pixels.
    pub bounds: Rect,
    /// Whether the item is highlighted (pointer or selection).
    pub selected: bool,
    /// Extracted shell icon, shared by every monitor that draws the item.
    pub icon: Option<Arc<IconImage>>,
    /// Grid position, used for drag-and-drop.
    pub slot: Option<ItemSlot>,
    /// Whether this is a dock entry: it opens on a single click and never
    /// moves on the grid.
    pub dock: bool,
}

/// A grid page exposed to the session for drop targeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageGrid {
    /// Page identity.
    pub page_id: String,
    /// Monitor that owns the page.
    pub monitor_id: String,
    /// Work-area rectangle in virtual-desktop pixels.
    pub area: Rect,
    /// Grid geometry inside the work area.
    pub metrics: GridMetrics,
}

/// The grid position of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSlot {
    /// Page that holds the item.
    pub page_id: String,
    /// Top-left cell.
    pub cell: GridCell,
}

/// One entry of an overflowing collection, used by its "all" tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionEntry {
    /// Stable item identity.
    pub id: String,
    /// Display label.
    pub label: String,
    /// Extracted shell icon.
    pub icon: Option<Arc<IconImage>>,
}

/// A collection whose members do not all fit on the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionView {
    /// Identity of the "all" tile that opens this collection.
    pub id: String,
    /// Collection title from the old layout.
    pub title: String,
    /// Every member, in display order.
    pub entries: Vec<CollectionEntry>,
}

/// A new item scene produced in response to an action.
#[derive(Debug, Clone, PartialEq)]
pub struct DesktopUpdate {
    /// Replacement items.
    pub items: Vec<ItemVisual>,
    /// Replacement grid pages.
    pub grids: Vec<PageGrid>,
    /// Replacement widget cards.
    pub widgets: Vec<WidgetVisual>,
    /// Overflowing collections reachable from their "all" tiles.
    pub collections: Vec<CollectionView>,
    /// Active page-two search text.
    pub search_text: String,
    /// Zero-based page currently shown.
    pub page: u32,
    /// Number of pages the desktop currently has.
    pub page_count: u32,
}

/// One drawing primitive recorded by a legacy Lua widget.
#[derive(Debug, Clone, PartialEq)]
pub enum WidgetDraw {
    /// Filled rectangle with an optional corner radius.
    Rect {
        /// Left edge, relative to the widget card.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        width: f32,
        /// Height.
        height: f32,
        /// Corner radius.
        radius: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Rectangle outline.
    StrokeRect {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        width: f32,
        /// Height.
        height: f32,
        /// Corner radius.
        radius: f32,
        /// Stroke thickness.
        thickness: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Filled circle.
    Circle {
        /// Center x.
        x: f32,
        /// Center y.
        y: f32,
        /// Radius.
        radius: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Straight line.
    Line {
        /// Start x.
        x1: f32,
        /// Start y.
        y1: f32,
        /// End x.
        x2: f32,
        /// End y.
        y2: f32,
        /// Line width.
        width: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Text run anchored at its top-left corner.
    Text {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Text content.
        text: String,
        /// Font size in widget pixels.
        size: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Whether to use a bold face.
        bold: bool,
        /// Opacity in `[0, 1]`.
        alpha: f32,
        /// Wrapping width; `0` draws a single unlimited line.
        max_width: f32,
    },
}

/// Grid geometry of a collection widget.
///
/// The legacy widget is a framed grid span with a bottom bar: the bar moves
/// the widget and its right end resizes it. Keeping the span here lets the
/// session drag the frame without repeating the layout model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionFrame {
    /// Collection title, also the stable identity.
    pub title: String,
    /// First grid column.
    pub column: u32,
    /// First grid row.
    pub row: u32,
    /// Columns covered by the widget.
    pub width: u32,
    /// Rows covered by the widget.
    pub height: u32,
    /// Whether the title is printed in the bottom bar.
    pub show_title: bool,
}

/// A widget card on the desktop.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetVisual {
    /// Stable widget identity.
    pub id: String,
    /// Card title.
    pub title: String,
    /// Body lines.
    pub lines: Vec<String>,
    /// Card rectangle in virtual-desktop pixels.
    pub bounds: Rect,
    /// Drawing primitives replayed on top of the card.
    pub draws: Vec<WidgetDraw>,
    /// Set when this card is a collection widget's frame.
    pub collection: Option<CollectionFrame>,
}

/// Ordering used when sorting a collection or the desktop grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    /// Display name.
    Name,
    /// File extension, then display name.
    Type,
    /// File size.
    Size,
    /// Last modification time.
    Modified,
}

/// Actions the desktop session forwards to the application.
#[derive(Debug, Clone, PartialEq)]
pub enum DesktopAction {
    /// Open the item with this id.
    Open {
        /// Item identity from [`ItemVisual::id`].
        id: String,
    },
    /// Move the item to a new grid cell.
    MoveItem {
        /// Item identity.
        id: String,
        /// Monitor that owns the target page.
        monitor_id: String,
        /// Target cell.
        cell: GridCell,
    },
    /// Drag a collection widget's frame to a new grid cell.
    MoveCollection {
        /// Collection title.
        title: String,
        /// Target top-left column.
        column: u32,
        /// Target top-left row.
        row: u32,
    },
    /// Resize a collection widget's grid span.
    ResizeCollection {
        /// Collection title.
        title: String,
        /// New column count.
        width: u32,
        /// New row count.
        height: u32,
    },
    /// The periodic refresh timer fired; rebuild the scene if needed.
    Refresh {
        /// Monitors currently covered by the session.
        targets: Vec<DesktopTarget>,
    },
    /// Create a new folder on the user's desktop.
    NewFolder,
    /// Create a new text file on the user's desktop.
    NewTextFile,
    /// Discard saved positions and re-place every item automatically.
    Tidy,
    /// Reveal the item in an Explorer window.
    ShowInFolder {
        /// Item identity.
        id: String,
    },
    /// Open the shell properties dialog for the item.
    Properties {
        /// Item identity.
        id: String,
    },
    /// Rename the item; `name` is the new file name without a directory.
    Rename {
        /// Item identity.
        id: String,
        /// New file name.
        name: String,
    },
    /// Open the item with the shell's "Open with" chooser.
    OpenWith {
        /// Item identity.
        id: String,
    },
    /// Paste files from the clipboard into the desktop folder.
    Paste,
    /// Jump to an absolute desktop page.
    GoToPage {
        /// Zero-based page index.
        page: u32,
    },
    /// Add a legacy Lua widget package to the desktop.
    AddWidget {
        /// Package directory name.
        package: String,
    },
    /// Scroll the dock to another page of entries.
    DockScroll {
        /// `1` for the next page, `-1` for the previous one.
        delta: i32,
    },
    /// Switch between desktop pages.
    SwitchPage {
        /// `1` for the next page, `-1` for the previous page.
        delta: i32,
    },
    /// Re-sort the items of every collection panel.
    Sort {
        /// Ordering to apply.
        key: SortKey,
        /// Whether to reverse the ordering.
        descending: bool,
    },
    /// Change the icon spacing percentage (50 to 200).
    SetIconSpacing {
        /// New percentage.
        percent: u32,
    },
    /// Change the label size in DIPs.
    SetFontSize {
        /// New size, e.g. `12.5`.
        size: f32,
    },
    /// Change the label weight (400, 600 or 700).
    SetFontWeight {
        /// New DirectWrite weight.
        weight: u32,
    },
    /// Add an empty desktop page.
    AddPage,
    /// Select one of the 桌面文件 category tabs (0 = 全部).
    SetFileTab {
        /// Zero-based tab index.
        tab: u32,
    },
    /// Scroll the 桌面文件 card by whole rows.
    ScrollFiles {
        /// Positive scrolls down, negative scrolls up.
        delta: i32,
    },
    /// Filter the 桌面文件 card by a search string.
    SetFileSearch {
        /// Query text; empty clears the filter.
        text: String,
    },
    /// Copy the item's path to the clipboard as text.
    CopyPath {
        /// Item identity.
        id: String,
    },
    /// Put the item on the clipboard and mark it for moving.
    Cut {
        /// Item identity.
        id: String,
    },
    /// Put the item on the clipboard.
    Copy {
        /// Item identity.
        id: String,
    },
    /// Launch the item elevated.
    RunAsAdministrator {
        /// Item identity.
        id: String,
    },
    /// Show the shell's own context menu ("展开更多选项").
    ShellMenu {
        /// Item identity, or `None` for the desktop background.
        id: Option<String>,
        /// Screen X of the menu.
        x: i32,
        /// Screen Y of the menu.
        y: i32,
        /// Owner window handle passed by the desktop session.
        owner: isize,
    },
    /// Show the shell "新建" menu from `CLSID_NewMenu`.
    NewMenu {
        /// Screen X of the menu.
        x: i32,
        /// Screen Y of the menu.
        y: i32,
        /// Owner window handle passed by the desktop session.
        owner: isize,
    },
    /// Import files dropped from Explorer onto the desktop.
    ImportFiles {
        /// Absolute source paths in drop order.
        paths: Vec<String>,
    },
    /// Hand the item to the shell drag-and-drop pipeline so it can be
    /// dropped on Explorer or another application.
    ShellDrag {
        /// Item identity.
        id: String,
    },
    /// Move the item to the Recycle Bin after confirmation.
    Delete {
        /// Item identity.
        id: String,
    },
    /// Open the settings window.
    OpenSettings,
}

/// Attaches the renderer to the desktop host and enumerates monitors.
pub trait DesktopHost {
    /// Finds `Progman`/`WorkerW` and refreshes the monitor list.
    fn attach(&mut self) -> Result<(), RenderError>;

    /// Returns whether the host is attached.
    fn is_attached(&self) -> bool;

    /// Returns whether the native host window still exists.
    ///
    /// Explorer restarts destroy the host; callers use this to decide whether
    /// to attach again before presenting.
    fn is_host_alive(&self) -> bool {
        self.is_attached()
    }

    /// Returns the monitors discovered during the last attach or refresh.
    fn targets(&self) -> &[DesktopTarget];

    /// Re-enumerates monitors after a display topology change.
    fn refresh(&mut self) -> Result<(), RenderError>;
}

/// A renderable surface covering one monitor.
pub trait DesktopSurface {
    /// Updates the surface after a DPI or topology change.
    fn resize(&mut self, bounds: Rect, dpi: Dpi) -> Result<(), RenderError>;

    /// Replaces the items drawn on this surface.
    ///
    /// Backends without item rendering keep the default no-op.
    fn set_items(&mut self, _items: Vec<ItemVisual>) {}

    /// Replaces the widget cards drawn on this surface.
    fn set_widgets(&mut self, _widgets: Vec<WidgetVisual>) {}

    /// Presents the current frame.
    fn present(&mut self) -> Result<(), RenderError>;

    /// Returns the native window handle backing this surface.
    fn native_handle(&self) -> usize;
}

/// Creates surfaces for monitor targets.
pub trait RenderBackend {
    /// Creates a surface for one monitor.
    fn create_surface(
        &mut self,
        config: &SurfaceConfig,
    ) -> Result<Box<dyn DesktopSurface>, RenderError>;
}

#[cfg(test)]
mod tests {
    use super::{DesktopTarget, IconImage, SurfaceConfig};
    use td_core::{Dpi, Rect};

    fn target() -> DesktopTarget {
        DesktopTarget {
            monitor_id: r"\\.\DISPLAY1".into(),
            bounds: Rect::from_xywh(0, 0, 1920, 1080),
            work_area: Rect::from_xywh(0, 0, 1920, 1040),
            dpi: Dpi::new(120, 120),
            native_handle: 42,
            primary: true,
        }
    }

    #[test]
    fn surface_config_defaults_to_vsync_and_transparency() {
        let target = target();
        let config = SurfaceConfig::for_target(target.clone());
        assert!(config.vsync);
        assert!(config.transparent);
        assert_eq!(config.target, target);
    }

    #[test]
    fn icon_image_rejects_mismatched_buffers() {
        assert!(IconImage::new(2, 2, vec![0; 16]).is_some());
        assert!(IconImage::new(2, 2, vec![0; 15]).is_none());
        assert!(IconImage::new(0, 2, Vec::new()).is_none());
    }
}
