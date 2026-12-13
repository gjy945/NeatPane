//! Multi-monitor grid layout domain model.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::geometry::{Dpi, Point, Rect};

/// Stable identifier for a display.
pub type MonitorId = String;

/// Stable identifier for a grid page.
pub type PageId = String;

/// A display in the virtual desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    /// Stable display identity.
    pub id: MonitorId,
    /// Full virtual-desktop bounds.
    pub bounds: Rect,
    /// Work area excluding taskbars and reserved edges.
    pub work_area: Rect,
    /// Effective DPI.
    pub dpi: Dpi,
    /// Whether this is the primary display.
    pub is_primary: bool,
}

/// A cell in a page grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GridCell {
    /// Zero-based column.
    pub column: u32,
    /// Zero-based row.
    pub row: u32,
}

impl GridCell {
    /// Creates a grid cell.
    #[must_use]
    pub const fn new(column: u32, row: u32) -> Self {
        Self { column, row }
    }
}

/// A rectangular span of grid cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSpan {
    /// Number of columns covered.
    pub columns: u32,
    /// Number of rows covered.
    pub rows: u32,
}

impl GridSpan {
    /// Creates a span.
    #[must_use]
    pub const fn new(columns: u32, rows: u32) -> Self {
        Self { columns, rows }
    }

    /// Returns whether both dimensions are non-zero.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.columns > 0 && self.rows > 0
    }
}

impl Default for GridSpan {
    fn default() -> Self {
        Self {
            columns: 1,
            rows: 1,
        }
    }
}

/// Grid geometry for a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridMetrics {
    /// Number of columns.
    pub columns: u32,
    /// Number of rows.
    pub rows: u32,
    /// Width of one cell in pixels.
    pub cell_width: u32,
    /// Height of one cell in pixels.
    pub cell_height: u32,
    /// Horizontal gap between cells.
    pub gap_x: u32,
    /// Vertical gap between cells.
    pub gap_y: u32,
    /// Left/right margin around the grid.
    pub margin_x: u32,
    /// Top/bottom margin around the grid.
    pub margin_y: u32,
}

impl Default for GridMetrics {
    fn default() -> Self {
        Self {
            columns: 6,
            rows: 4,
            cell_width: 96,
            cell_height: 116,
            gap_x: 8,
            gap_y: 8,
            margin_x: 16,
            margin_y: 16,
        }
    }
}

impl GridMetrics {
    /// Validates that the grid has at least one usable cell.
    pub fn validate(&self) -> Result<(), LayoutError> {
        if self.columns == 0 || self.rows == 0 {
            return Err(LayoutError::InvalidMetrics(
                "columns and rows must be non-zero",
            ));
        }
        if self.cell_width == 0 || self.cell_height == 0 {
            return Err(LayoutError::InvalidMetrics(
                "cell width and height must be non-zero",
            ));
        }
        Ok(())
    }

    /// Returns whether a span starting at `cell` fits in the grid.
    #[must_use]
    pub fn accepts(&self, cell: GridCell, span: GridSpan) -> bool {
        span.is_valid()
            && cell.column.saturating_add(span.columns) <= self.columns
            && cell.row.saturating_add(span.rows) <= self.rows
    }

    /// Horizontal pitch of one cell including its gap.
    #[must_use]
    pub fn pitch_x(&self) -> u32 {
        self.cell_width.saturating_add(self.gap_x)
    }

    /// Vertical pitch of one cell including its gap.
    #[must_use]
    pub fn pitch_y(&self) -> u32 {
        self.cell_height.saturating_add(self.gap_y)
    }

    /// Returns the pixel rectangle of a cell inside `area`.
    #[must_use]
    pub fn cell_rect(&self, area: Rect, cell: GridCell) -> Option<Rect> {
        if !self.accepts(cell, GridSpan::default()) {
            return None;
        }
        let x = area
            .left
            .saturating_add(to_offset(self.margin_x))
            .saturating_add(to_offset(cell.column.saturating_mul(self.pitch_x())));
        let y = area
            .top
            .saturating_add(to_offset(self.margin_y))
            .saturating_add(to_offset(cell.row.saturating_mul(self.pitch_y())));
        Some(Rect::from_xywh(x, y, self.cell_width, self.cell_height))
    }

    /// Maps a point inside `area` to a cell, rejecting margins and gaps.
    #[must_use]
    pub fn cell_from_point(&self, area: Rect, point: Point) -> Option<GridCell> {
        if !area.contains(point) || self.cell_width == 0 || self.cell_height == 0 {
            return None;
        }

        let local_x = point
            .x
            .checked_sub(area.left)?
            .checked_sub(to_offset(self.margin_x))?;
        let local_y = point
            .y
            .checked_sub(area.top)?
            .checked_sub(to_offset(self.margin_y))?;
        if local_x < 0 || local_y < 0 {
            return None;
        }

        let pitch_x = self.pitch_x();
        let pitch_y = self.pitch_y();
        if pitch_x == 0 || pitch_y == 0 {
            return None;
        }

        let column = (local_x as u32) / pitch_x;
        let row = (local_y as u32) / pitch_y;
        if column >= self.columns || row >= self.rows {
            return None;
        }
        if (local_x as u32) % pitch_x >= self.cell_width
            || (local_y as u32) % pitch_y >= self.cell_height
        {
            return None;
        }
        Some(GridCell::new(column, row))
    }
}

/// A page of grid content, usually owned by one display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridPage {
    /// Stable page identifier.
    pub id: PageId,
    /// Owning display, or `None` for an overflow page.
    pub monitor_id: Option<MonitorId>,
    /// Work-area bounds used to place the grid.
    pub area: Rect,
    /// Grid geometry.
    pub metrics: GridMetrics,
}

/// Errors returned by layout operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LayoutError {
    /// A display id was not known.
    #[error("monitor '{0}' is unknown")]
    UnknownMonitor(MonitorId),
    /// A page id was not known.
    #[error("page '{0}' is unknown")]
    UnknownPage(PageId),
    /// Grid metrics are unusable.
    #[error("invalid grid metrics: {0}")]
    InvalidMetrics(&'static str),
    /// A cell/span does not fit on the page.
    #[error("cell ({cell:?}) with span({span:?}) exceeds the page grid")]
    SpanOutOfBounds {
        /// Requested cell.
        cell: GridCell,
        /// Requested span.
        span: GridSpan,
    },
}

/// Tracks occupied cells for free-area searches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridOccupancy {
    occupied: BTreeSet<GridCell>,
}

impl GridOccupancy {
    /// Creates an empty occupancy map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks every cell covered by a span.
    pub fn mark(&mut self, cell: GridCell, span: GridSpan) {
        for row in 0..span.rows {
            for column in 0..span.columns {
                self.occupied.insert(GridCell::new(
                    cell.column.saturating_add(column),
                    cell.row.saturating_add(row),
                ));
            }
        }
    }

    /// Returns whether a span is completely free.
    #[must_use]
    pub fn is_free(&self, cell: GridCell, span: GridSpan) -> bool {
        if !span.is_valid() {
            return false;
        }
        (0..span.rows).all(|row| {
            (0..span.columns).all(|column| {
                !self.occupied.contains(&GridCell::new(
                    cell.column.saturating_add(column),
                    cell.row.saturating_add(row),
                ))
            })
        })
    }

    /// Returns the occupied cells.
    #[must_use]
    pub fn occupied(&self) -> &BTreeSet<GridCell> {
        &self.occupied
    }
}

/// Complete multi-monitor desktop layout.
///
/// The `online` set is runtime state and is not persisted. Pages owned by a
/// display that disappears stay in the layout so they can be browsed offline
/// and restored when the display returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Layout {
    /// Known displays, including offline ones.
    pub monitors: BTreeMap<MonitorId, Monitor>,
    /// Known pages, including offline ones.
    pub pages: BTreeMap<PageId, GridPage>,
    /// Current page assignment per display.
    pub assignments: BTreeMap<MonitorId, PageId>,
    /// Persisted page order.
    pub saved_page_order: Vec<PageId>,
    /// Display pinned to the first page.
    pub first_page_pin: Option<MonitorId>,
    /// Display pinned to the last page.
    pub last_page_pin: Option<MonitorId>,
    /// Displays currently present.
    #[serde(skip)]
    pub online: BTreeSet<MonitorId>,
}

impl Layout {
    /// Creates an empty layout.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces a display record.
    pub fn upsert_monitor(&mut self, monitor: Monitor) {
        self.monitors.insert(monitor.id.clone(), monitor);
    }

    /// Removes a display but keeps its pages for offline browsing.
    pub fn remove_monitor(&mut self, monitor_id: &str) -> Option<Monitor> {
        self.online.remove(monitor_id);
        self.assignments.remove(monitor_id);
        self.monitors.remove(monitor_id)
    }

    /// Synchronizes the online display set and refreshes page areas.
    ///
    /// Returns the online display order, left to right.
    pub fn sync_monitors(&mut self, monitors: &[Monitor]) -> Vec<MonitorId> {
        self.online.clear();
        for monitor in monitors {
            self.online.insert(monitor.id.clone());
            self.monitors.insert(monitor.id.clone(), monitor.clone());
            if let Some(page_id) = self.assignments.get(&monitor.id).cloned() {
                if let Some(page) = self.pages.get_mut(&page_id) {
                    page.monitor_id = Some(monitor.id.clone());
                    page.area = monitor.work_area;
                }
            }
        }
        self.monitor_order()
            .into_iter()
            .map(|monitor| monitor.id.clone())
            .collect()
    }

    /// Returns online displays sorted left to right.
    #[must_use]
    pub fn monitor_order(&self) -> Vec<&Monitor> {
        let mut monitors: Vec<&Monitor> = self
            .monitors
            .values()
            .filter(|monitor| self.online.contains(&monitor.id))
            .collect();
        monitors.sort_by_key(|monitor| (monitor.bounds.left, monitor.bounds.top));
        monitors
    }

    /// Creates a page if needed and assigns it to a display.
    pub fn ensure_page_for_monitor(
        &mut self,
        monitor_id: &str,
        page_id: &str,
        metrics: GridMetrics,
    ) -> Result<&GridPage, LayoutError> {
        metrics.validate()?;
        let area = self
            .monitors
            .get(monitor_id)
            .ok_or_else(|| LayoutError::UnknownMonitor(monitor_id.to_owned()))?
            .work_area;

        {
            let page = self
                .pages
                .entry(page_id.to_owned())
                .or_insert_with(|| GridPage {
                    id: page_id.to_owned(),
                    monitor_id: Some(monitor_id.to_owned()),
                    area,
                    metrics: metrics.clone(),
                });
            page.monitor_id = Some(monitor_id.to_owned());
            page.area = area;
            page.metrics = metrics;
        }

        if !self.saved_page_order.iter().any(|id| id == page_id) {
            self.saved_page_order.push(page_id.to_owned());
        }
        self.assignments
            .insert(monitor_id.to_owned(), page_id.to_owned());

        self.pages
            .get(page_id)
            .ok_or_else(|| LayoutError::UnknownPage(page_id.to_owned()))
    }

    /// Assigns an existing page to a known display.
    pub fn assign_page(&mut self, monitor_id: &str, page_id: &str) -> Result<(), LayoutError> {
        let area = self
            .monitors
            .get(monitor_id)
            .ok_or_else(|| LayoutError::UnknownMonitor(monitor_id.to_owned()))?
            .work_area;
        let page = self
            .pages
            .get_mut(page_id)
            .ok_or_else(|| LayoutError::UnknownPage(page_id.to_owned()))?;
        page.monitor_id = Some(monitor_id.to_owned());
        page.area = area;
        self.assignments
            .insert(monitor_id.to_owned(), page_id.to_owned());
        Ok(())
    }

    /// Returns the page currently assigned to a display.
    #[must_use]
    pub fn page_for_monitor(&self, monitor_id: &str) -> Option<&GridPage> {
        self.assignments
            .get(monitor_id)
            .and_then(|page_id| self.pages.get(page_id))
    }

    /// Returns pages whose display is currently offline.
    #[must_use]
    pub fn offline_pages(&self) -> Vec<&GridPage> {
        self.pages
            .values()
            .filter(|page| {
                page.monitor_id
                    .as_ref()
                    .is_some_and(|monitor_id| !self.online.contains(monitor_id))
            })
            .collect()
    }

    /// Returns the pixel rectangle of a single cell.
    #[must_use]
    pub fn cell_rect(&self, page_id: &str, cell: GridCell) -> Option<Rect> {
        let page = self.pages.get(page_id)?;
        page.metrics.cell_rect(page.area, cell)
    }

    /// Returns the pixel rectangle covered by a cell and span.
    #[must_use]
    pub fn span_rect(&self, page_id: &str, cell: GridCell, span: GridSpan) -> Option<Rect> {
        let page = self.pages.get(page_id)?;
        if !page.metrics.accepts(cell, span) {
            return None;
        }
        let start = self.cell_rect(page_id, cell)?;
        let end_cell = GridCell::new(
            cell.column.saturating_add(span.columns.saturating_sub(1)),
            cell.row.saturating_add(span.rows.saturating_sub(1)),
        );
        let end = self.cell_rect(page_id, end_cell)?;
        Some(Rect::new(start.left, start.top, end.right, end.bottom))
    }

    /// Maps a point to a cell, rejecting margins and gaps.
    #[must_use]
    pub fn cell_from_point(&self, page_id: &str, point: Point) -> Option<GridCell> {
        let page = self.pages.get(page_id)?;
        page.metrics.cell_from_point(page.area, point)
    }

    /// Finds the first free cell for a span.
    ///
    /// `preferred` is tried first, then cells are scanned row by row.
    #[must_use]
    pub fn find_free_cell(
        &self,
        page_id: &str,
        span: GridSpan,
        occupancy: &GridOccupancy,
        preferred: Option<GridCell>,
    ) -> Option<GridCell> {
        let metrics = &self.pages.get(page_id)?.metrics;
        if let Some(cell) = preferred {
            if metrics.accepts(cell, span) && occupancy.is_free(cell, span) {
                return Some(cell);
            }
        }
        for row in 0..metrics.rows {
            for column in 0..metrics.columns {
                let cell = GridCell::new(column, row);
                if metrics.accepts(cell, span) && occupancy.is_free(cell, span) {
                    return Some(cell);
                }
            }
        }
        None
    }

    /// Validates page metrics, assignments, and the saved page order.
    pub fn validate(&self) -> Result<(), LayoutError> {
        for page in self.pages.values() {
            page.metrics.validate()?;
        }
        for (monitor_id, page_id) in &self.assignments {
            if !self.monitors.contains_key(monitor_id) {
                return Err(LayoutError::UnknownMonitor(monitor_id.clone()));
            }
            if !self.pages.contains_key(page_id) {
                return Err(LayoutError::UnknownPage(page_id.clone()));
            }
        }
        for page_id in &self.saved_page_order {
            if !self.pages.contains_key(page_id) {
                return Err(LayoutError::UnknownPage(page_id.clone()));
            }
        }
        Ok(())
    }
}

fn to_offset(value: u32) -> i32 {
    value.min(i32::MAX as u32) as i32
}

#[cfg(test)]
mod tests {
    use super::{GridCell, GridMetrics, GridOccupancy, GridSpan, Layout, LayoutError, Monitor};
    use crate::geometry::{Dpi, Point, Rect};

    fn metrics() -> GridMetrics {
        GridMetrics {
            columns: 4,
            rows: 3,
            cell_width: 100,
            cell_height: 100,
            gap_x: 10,
            gap_y: 10,
            margin_x: 10,
            margin_y: 10,
        }
    }

    fn monitor(id: &str, left: i32) -> Monitor {
        Monitor {
            id: id.to_owned(),
            bounds: Rect::from_xywh(left, 0, 1920, 1080),
            work_area: Rect::from_xywh(left, 0, 1920, 1040),
            dpi: Dpi::default(),
            is_primary: left == 0,
        }
    }

    fn layout_with_page() -> Layout {
        let mut layout = Layout::new();
        layout.sync_monitors(&[monitor("m1", 0)]);
        layout
            .ensure_page_for_monitor("m1", "p1", metrics())
            .expect("page");
        layout
    }

    #[test]
    fn cell_rect_and_hit_test() {
        let layout = layout_with_page();
        assert_eq!(
            layout.cell_rect("p1", GridCell::new(1, 1)),
            Some(Rect::new(120, 120, 220, 220))
        );
        assert_eq!(
            layout.cell_from_point("p1", Point::new(125, 125)),
            Some(GridCell::new(1, 1))
        );
        assert_eq!(layout.cell_from_point("p1", Point::new(115, 115)), None);
        assert_eq!(layout.cell_from_point("p1", Point::new(5, 5)), None);
    }

    #[test]
    fn metrics_map_points_and_cells() {
        let metrics = metrics();
        let area = Rect::from_xywh(0, 0, 1920, 1080);
        let cell = metrics
            .cell_from_point(area, Point::new(125, 125))
            .expect("cell");
        assert_eq!(cell, GridCell::new(1, 1));
        assert_eq!(
            metrics.cell_rect(area, cell),
            Some(Rect::new(120, 120, 220, 220))
        );
        assert!(metrics
            .cell_from_point(area, Point::new(115, 115))
            .is_none());
    }

    #[test]
    fn span_rect_covers_all_cells() {
        let layout = layout_with_page();
        assert_eq!(
            layout.span_rect("p1", GridCell::new(0, 0), GridSpan::new(2, 2)),
            Some(Rect::new(10, 10, 220, 220))
        );
        assert_eq!(
            layout.span_rect("p1", GridCell::new(3, 2), GridSpan::new(2, 1)),
            None
        );
    }

    #[test]
    fn find_free_cell_skips_occupied_spans() {
        let layout = layout_with_page();
        let mut occupancy = GridOccupancy::new();
        occupancy.mark(GridCell::new(0, 0), GridSpan::new(2, 1));
        assert_eq!(
            layout.find_free_cell(
                "p1",
                GridSpan::new(2, 1),
                &occupancy,
                Some(GridCell::new(0, 0))
            ),
            Some(GridCell::new(2, 0))
        );
    }

    #[test]
    fn hot_plug_keeps_offline_pages() {
        let mut layout = Layout::new();
        let monitors = [monitor("m1", 0), monitor("m2", 1920)];
        layout.sync_monitors(&monitors);
        layout
            .ensure_page_for_monitor("m1", "p1", metrics())
            .expect("p1");
        layout
            .ensure_page_for_monitor("m2", "p2", metrics())
            .expect("p2");

        layout.sync_monitors(&monitors[..1]);
        assert_eq!(layout.offline_pages().len(), 1);
        assert!(layout.pages.contains_key("p2"));
        assert!(layout.page_for_monitor("m2").is_some());

        layout.sync_monitors(&monitors);
        assert!(layout.offline_pages().is_empty());
        assert_eq!(
            layout.page_for_monitor("m2").map(|page| page.id.as_str()),
            Some("p2")
        );
    }

    #[test]
    fn assign_unknown_page_fails() {
        let mut layout = layout_with_page();
        assert_eq!(
            layout.assign_page("m1", "missing"),
            Err(LayoutError::UnknownPage("missing".to_owned()))
        );
    }

    #[test]
    fn metrics_validation_rejects_empty_grid() {
        let mut invalid = metrics();
        invalid.columns = 0;
        assert_eq!(
            invalid.validate(),
            Err(LayoutError::InvalidMetrics(
                "columns and rows must be non-zero"
            ))
        );
    }
}
