//! Versioned JSON persistence for domain documents.

use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::items::SavedPlacement;
use crate::layout::Layout;
use crate::wallpaper::WallpaperPlaybackSettings;

/// Current layout document schema version.
pub const LAYOUT_SCHEMA_VERSION: u32 = 1;

/// Current item layout document schema version.
pub const ITEM_LAYOUT_SCHEMA_VERSION: u32 = 1;

/// Current settings document schema version.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Errors returned by persistence operations.
#[derive(Debug, thiserror::Error)]
pub enum PersistenceError {
    /// Filesystem error.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// JSON serialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// The document was written by an unsupported schema version.
    #[error("unsupported schema version {found} (expected {expected})")]
    UnsupportedSchema {
        /// Version found in the document.
        found: u32,
        /// Version supported by this build.
        expected: u32,
    },
}

/// Layout document stored on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutDocument {
    /// Document schema version.
    pub schema_version: u32,
    /// Layout payload.
    pub layout: Layout,
}

impl LayoutDocument {
    /// Wraps a layout in the current schema version.
    #[must_use]
    pub fn new(layout: Layout) -> Self {
        Self {
            schema_version: LAYOUT_SCHEMA_VERSION,
            layout,
        }
    }
}

/// Item position document stored on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemLayoutDocument {
    /// Document schema version.
    pub schema_version: u32,
    /// Item positions.
    pub placements: Vec<SavedPlacement>,
}

impl ItemLayoutDocument {
    /// Wraps placements in the current schema version.
    #[must_use]
    pub fn new(placements: Vec<SavedPlacement>) -> Self {
        Self {
            schema_version: ITEM_LAYOUT_SCHEMA_VERSION,
            placements,
        }
    }
}

/// Settings document stored on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsDocument {
    /// Document schema version.
    pub schema_version: u32,
    /// Wallpaper playback settings.
    pub wallpaper: WallpaperPlaybackSettings,
}

impl SettingsDocument {
    /// Wraps settings in the current schema version.
    #[must_use]
    pub fn new(wallpaper: WallpaperPlaybackSettings) -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            wallpaper,
        }
    }
}

/// Serializes a value as pretty JSON.
pub fn to_json_pretty<T: Serialize>(value: &T) -> Result<String, PersistenceError> {
    Ok(serde_json::to_string_pretty(value)?)
}

/// Deserializes a value from JSON.
pub fn from_json<T: DeserializeOwned>(text: &str) -> Result<T, PersistenceError> {
    Ok(serde_json::from_str(text)?)
}

/// Loads a JSON document from disk.
pub fn load_json<T: DeserializeOwned>(path: &Path) -> Result<T, PersistenceError> {
    let text = std::fs::read_to_string(path)?;
    from_json(&text)
}

/// Writes JSON atomically: serialize to a sibling temporary file, then rename.
pub fn save_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), PersistenceError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("json");
    let temporary = path.with_extension(format!("{extension}.tmp"));
    std::fs::write(&temporary, to_json_pretty(value)?)?;

    if let Err(error) = std::fs::rename(&temporary, path) {
        if path.exists() {
            std::fs::remove_file(path)?;
            std::fs::rename(&temporary, path)?;
        } else {
            return Err(error.into());
        }
    }
    Ok(())
}

/// Loads a layout document and validates its schema version.
pub fn load_layout(path: &Path) -> Result<LayoutDocument, PersistenceError> {
    let document: LayoutDocument = load_json(path)?;
    if document.schema_version != LAYOUT_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            found: document.schema_version,
            expected: LAYOUT_SCHEMA_VERSION,
        });
    }
    Ok(document)
}

/// Loads an item layout document and validates its schema version.
pub fn load_item_layout(path: &Path) -> Result<ItemLayoutDocument, PersistenceError> {
    let document: ItemLayoutDocument = load_json(path)?;
    if document.schema_version != ITEM_LAYOUT_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            found: document.schema_version,
            expected: ITEM_LAYOUT_SCHEMA_VERSION,
        });
    }
    Ok(document)
}

/// Loads a settings document and validates its schema version.
pub fn load_settings(path: &Path) -> Result<SettingsDocument, PersistenceError> {
    let document: SettingsDocument = load_json(path)?;
    if document.schema_version != SETTINGS_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            found: document.schema_version,
            expected: SETTINGS_SCHEMA_VERSION,
        });
    }
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::{
        from_json, load_item_layout, load_layout, load_settings, save_json_atomic, to_json_pretty,
        ItemLayoutDocument, LayoutDocument, PersistenceError, SettingsDocument,
        LAYOUT_SCHEMA_VERSION,
    };
    use crate::geometry::{Dpi, Rect};
    use crate::items::SavedPlacement;
    use crate::layout::{GridCell, GridMetrics, Layout, Monitor};
    use crate::wallpaper::WallpaperPlaybackSettings;

    fn sample_layout() -> Layout {
        let mut layout = Layout::new();
        let monitor = Monitor {
            id: "m1".to_owned(),
            bounds: Rect::from_xywh(0, 0, 1920, 1080),
            work_area: Rect::from_xywh(0, 0, 1920, 1040),
            dpi: Dpi::default(),
            is_primary: true,
        };
        layout.sync_monitors(std::slice::from_ref(&monitor));
        layout
            .ensure_page_for_monitor("m1", "p1", GridMetrics::default())
            .expect("page");
        layout.online.clear();
        layout
    }

    #[test]
    fn json_round_trip() {
        let layout = sample_layout();
        let text = to_json_pretty(&LayoutDocument::new(layout.clone())).expect("serialize");
        let decoded: LayoutDocument = from_json(&text).expect("deserialize");
        assert_eq!(decoded.layout, layout);
    }

    #[test]
    fn atomic_save_creates_parent_and_round_trips() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("nested").join("layout.json");
        let layout = sample_layout();
        save_json_atomic(&path, &LayoutDocument::new(layout.clone())).expect("save");
        let loaded = load_layout(&path).expect("load");
        assert_eq!(loaded.layout, layout);
    }

    #[test]
    fn item_layout_round_trip() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("items.json");
        let placements = vec![SavedPlacement {
            item_id: "item-0".to_owned(),
            monitor_id: "m1".to_owned(),
            cell: GridCell::new(2, 1),
        }];

        save_json_atomic(&path, &ItemLayoutDocument::new(placements.clone())).expect("save");
        let loaded = load_item_layout(&path).expect("load");
        assert_eq!(loaded.placements, placements);
    }

    #[test]
    fn settings_round_trip() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("settings.json");
        let settings = WallpaperPlaybackSettings::default();
        save_json_atomic(&path, &SettingsDocument::new(settings.clone())).expect("save");
        let loaded = load_settings(&path).expect("load");
        assert_eq!(loaded.wallpaper, settings);
    }

    #[test]
    fn future_schema_is_rejected() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("layout.json");
        let mut document = LayoutDocument::new(sample_layout());
        document.schema_version = 999;
        save_json_atomic(&path, &document).expect("save");
        let error = load_layout(&path).expect_err("reject schema");
        assert!(matches!(
            error,
            PersistenceError::UnsupportedSchema {
                found: 999,
                expected: LAYOUT_SCHEMA_VERSION
            }
        ));
    }
}
