//! Persists collection panels imported from the original TidyDesktop app.
//!
//! The new desktop has no widget containers, so an imported collection is
//! drawn as a rounded panel behind its block of icons. The panel itself is
//! decorative; moving or deleting items does not change it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use td_core::{load_json, save_json_atomic};

const FILE_NAME: &str = "collections.json";
const SCHEMA_VERSION: u32 = 1;

/// One collection panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionGroup {
    /// Title from the old layout.
    pub title: String,
    /// Monitor that shows the panel.
    pub monitor_id: String,
    /// First grid column of the panel.
    pub column: u32,
    /// Number of grid columns covered.
    pub width: u32,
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
    let Some(path) = store_path_from_env() else {
        return Vec::new();
    };
    load_json::<CollectionDocument>(&path)
        .map(|document| document.groups)
        .unwrap_or_default()
}

/// Saves imported collection panels.
pub fn save(groups: &[CollectionGroup]) -> std::io::Result<()> {
    let Some(path) = store_path_from_env() else {
        return Ok(());
    };
    save_json_atomic(&path, &CollectionDocument::new(groups.to_vec()))
        .map_err(|error| std::io::Error::other(error.to_string()))
}

fn store_path_from_env() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(store_path(Path::new(&appdata)))
}

fn store_path(appdata: &Path) -> PathBuf {
    appdata.join("NeatPane").join(FILE_NAME)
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
