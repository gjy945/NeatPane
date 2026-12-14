#![forbid(unsafe_code)]
//! Pure domain model for NeatPane.
//!
//! This crate contains no platform code and no `unsafe`. Rendering, media, and
//! shell integration consume these types through safe APIs.

pub mod dock;
pub mod geometry;
pub mod hook;
pub mod items;
pub mod layout;
pub mod persistence;
pub mod style;
pub mod wallpaper;

pub use dock::{DockEdge, DockItem, DockLayout, DockMetrics, DockPlacement};
pub use geometry::{Dpi, Point, Rect, Size};
pub use hook::{
    HookError, HookState, TaskbarAppearance, TaskbarStyle, HOOK_ACK_EVENT, HOOK_MAGIC,
    HOOK_MAPPING_NAME, HOOK_PROTOCOL_VERSION, HOOK_STATE_LEN, HOOK_UPDATE_EVENT,
};
pub use items::{DesktopItem, ItemId, ItemKind, ItemPlacement, PlacedItem, SavedPlacement};
pub use layout::{
    GridCell, GridMetrics, GridOccupancy, GridPage, GridSpan, Layout, LayoutError, Monitor,
    MonitorId, PageId,
};
pub use persistence::{
    from_json, load_item_layout, load_json, load_layout, load_settings, save_json_atomic,
    to_json_pretty, ItemLayoutDocument, LayoutDocument, PersistenceError, SettingsDocument,
    ITEM_LAYOUT_SCHEMA_VERSION, LAYOUT_SCHEMA_VERSION, SETTINGS_SCHEMA_VERSION,
};
pub use style::DesktopStyle;
pub use wallpaper::{
    clamp_volume, PlaybackDecision, RulePolicy, SystemState, WallpaperAction,
    WallpaperPlaybackSettings, WallpaperRule, WallpaperRules,
};
