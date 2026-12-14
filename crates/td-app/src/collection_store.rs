//! Persists collection panels imported from the original TidyDesktop app.
//!
//! The new desktop has no widget containers, so an imported collection is
//! drawn as a rounded panel behind its block of icons. The panel itself is
//! decorative; moving or deleting items does not change it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use td_core::{load_json, save_json_atomic};

const FILE_NAME: &str = "collections.json";
const WIDGETS_FILE_NAME: &str = "widgets.json";
const SCHEMA_VERSION: u32 = 1;

/// How a collection is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    /// A panel behind a block of grid cells.
    #[default]
    Panel,
    /// A bottom dock bar whose entries launch on a single click.
    Dock,
}

/// One collection panel or dock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionGroup {
    /// Title from the old layout.
    pub title: String,
    /// Monitor that shows the group.
    pub monitor_id: String,
    /// How the group is drawn.
    #[serde(default)]
    pub kind: GroupKind,
    /// First grid column of a panel.
    #[serde(default)]
    pub column: u32,
    /// First grid row of a panel.
    #[serde(default)]
    pub row: u32,
    /// Number of grid columns covered by a panel.
    #[serde(default)]
    pub width: u32,
    /// Number of grid rows covered by a panel.
    #[serde(default = "default_panel_height")]
    pub height: u32,
    /// Whether the widget prints its title in the bottom bar.
    #[serde(default)]
    pub show_title: bool,
    /// Member item identities, used by dock groups.
    #[serde(default)]
    pub item_ids: Vec<String>,
}

fn default_panel_height() -> u32 {
    8
}

/// A legacy Lua widget placed on the desktop grid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyWidgetPlacement {
    /// Package directory name under the app data `widgets` folder.
    pub package: String,
    /// Display title.
    pub title: String,
    /// Monitor that shows the widget.
    pub monitor_id: String,
    /// First grid column.
    pub column: u32,
    /// First grid row.
    pub row: u32,
    /// Grid columns covered.
    pub width: u32,
    /// Grid rows covered.
    pub height: u32,
}

/// On-disk document for legacy widget placements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WidgetDocument {
    schema_version: u32,
    widgets: Vec<LegacyWidgetPlacement>,
}

/// Loads legacy widget placements.
#[must_use]
pub fn load_widgets() -> Vec<LegacyWidgetPlacement> {
    let Some(path) = store_path_from_env(WIDGETS_FILE_NAME) else {
        return Vec::new();
    };
    load_json::<WidgetDocument>(&path)
        .map(|document| document.widgets)
        .unwrap_or_default()
}

/// Saves legacy widget placements.
pub fn save_widgets(widgets: &[LegacyWidgetPlacement]) -> std::io::Result<()> {
    let Some(path) = store_path_from_env(WIDGETS_FILE_NAME) else {
        return Ok(());
    };
    save_json_atomic(
        &path,
        &WidgetDocument {
            schema_version: SCHEMA_VERSION,
            widgets: widgets.to_vec(),
        },
    )
    .map_err(|error| std::io::Error::other(error.to_string()))
}

/// On-disk document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CollectionDocument {
    schema_version: u32,
    groups: Vec<CollectionGroup>,
}

impl CollectionDocument {
    fn new(groups: Vec<CollectionGroup>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            groups,
        }
    }
}

/// Loads imported collection panels, or nothing when no file exists.
#[must_use]
pub fn load() -> Vec<CollectionGroup> {
    let Some(path) = store_path_from_env(FILE_NAME) else {
        return Vec::new();
    };
    load_json::<CollectionDocument>(&path)
        .map(|document| document.groups)
        .unwrap_or_default()
}

/// Saves imported collection panels.
pub fn save(groups: &[CollectionGroup]) -> std::io::Result<()> {
    let Some(path) = store_path_from_env(FILE_NAME) else {
        return Ok(());
    };
    save_json_atomic(&path, &CollectionDocument::new(groups.to_vec()))
        .map_err(|error| std::io::Error::other(error.to_string()))
}

fn store_path_from_env(file_name: &str) -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(store_path(Path::new(&appdata)).with_file_name(file_name))
}

fn store_path(appdata: &Path) -> PathBuf {
    appdata.join("NeatPane").join(FILE_NAME)
}

/// Directory holding copied legacy widget packages.
#[must_use]
pub fn widgets_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(Path::new(&appdata).join("NeatPane").join("widgets"))
}

#[cfg(test)]
mod tests {
    use super::store_path;
    use std::path::Path;

    #[test]
    fn store_path_lives_under_the_appdata_directory() {
        let path = store_path(Path::new(r"C:\Users\test\AppData\Roaming"));
        assert!(path.ends_with(r"NeatPane\collections.json"));
    }
}
