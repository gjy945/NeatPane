#![forbid(unsafe_code)]
//! Pure domain model for NeatPane.
//!
//! This crate contains no platform code and no `unsafe`. Rendering, media, and
//! shell integration consume these types through safe APIs.

pub mod geometry;
pub mod items;
pub mod layout;
pub mod persistence;
pub mod wallpaper;

pub use geometry::{Dpi, Point, Rect, Size};
pub use items::{DesktopItem, ItemId, ItemKind, ItemPlacement, PlacedItem};
pub use layout::{
    GridCell, GridMetrics, GridOccupancy, GridPage, GridSpan, Layout, LayoutError, Monitor,
    MonitorId, PageId,
};
pub use persistence::{
    from_json, load_json, load_layout, load_settings, save_json_atomic, to_json_pretty,
    LayoutDocument, PersistenceError, SettingsDocument, LAYOUT_SCHEMA_VERSION,
    SETTINGS_SCHEMA_VERSION,
};
pub use wallpaper::{
    clamp_volume, PlaybackDecision, RulePolicy, SystemState, WallpaperAction,
    WallpaperPlaybackSettings, WallpaperRule, WallpaperRules,
};
