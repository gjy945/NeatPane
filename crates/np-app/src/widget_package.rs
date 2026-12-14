//! Port of the legacy `src/widget_package.h/.cpp` and
//! `src/widget_package_paths.cpp`.
//!
//! Currently covers the package format constants and the `PackagePaths`
//! resolution used by the component package manager.

use std::path::PathBuf;

use crate::data_paths::{get_data_directory_path, get_executable_directory_path};

/// Package manifest schema version.
pub const K_PACKAGE_SCHEMA_VERSION: i32 = 1;
/// Host API version exposed to components.
pub const K_HOST_API_VERSION: i32 = 1;
/// Maximum archive size accepted by the validator.
pub const K_MAX_ARCHIVE_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum total extracted size accepted by the validator.
pub const K_MAX_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum entry Lua file size.
pub const K_MAX_ENTRY_LUA_BYTES: u64 = 1024 * 1024;
/// Maximum preview asset size.
pub const K_MAX_PREVIEW_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum number of files allowed in a package.
pub const K_MAX_PACKAGE_FILES: usize = 512;

/// Localized metadata override for one locale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalizedMetadata {
    pub title: String,
    pub description: String,
    pub strings: std::collections::HashMap<String, String>,
}

/// One preview variant supplied by a package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewVariant {
    pub id: String,
    pub title: String,
    pub title_key: String,
    pub description: String,
    pub description_key: String,
    pub columns: i32,
    pub rows: i32,
    pub storage: std::collections::HashMap<String, String>,
    pub storage_keys: std::collections::HashMap<String, String>,
}

/// Parsed component package manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    pub schema_version: i32,
    pub id: String,
    pub slug: String,
    pub version: String,
    pub api_version: i32,
    pub data_version: i32,
    pub entry: String,
    pub min_host_version: String,
    pub name: String,
    pub name_key: String,
    pub description: String,
    pub description_key: String,
    pub author: String,
    pub license: String,
    pub preview: String,
    pub preview_introduction: String,
    pub preview_introduction_key: String,
    pub preview_storage: std::collections::HashMap<String, String>,
    pub preview_storage_keys: std::collections::HashMap<String, String>,
    pub preview_variants: Vec<PreviewVariant>,
    pub default_columns: i32,
    pub default_rows: i32,
    pub min_columns: i32,
    pub min_rows: i32,
    pub max_columns: i32,
    pub max_rows: i32,
    pub refresh_interval_ms: i32,
    pub permissions: Vec<String>,
    pub network_domains: Vec<String>,
    pub locales: std::collections::HashMap<String, LocalizedMetadata>,
}

impl Default for PackageManifest {
    fn default() -> Self {
        Self {
            schema_version: 0,
            id: String::new(),
            slug: String::new(),
            version: String::new(),
            api_version: 0,
            data_version: 1,
            entry: "main.lua".to_owned(),
            min_host_version: String::new(),
            name: String::new(),
            name_key: String::new(),
            description: String::new(),
            description_key: String::new(),
            author: String::new(),
            license: String::new(),
            preview: String::new(),
            preview_introduction: String::new(),
            preview_introduction_key: String::new(),
            preview_storage: std::collections::HashMap::new(),
            preview_storage_keys: std::collections::HashMap::new(),
            preview_variants: Vec::new(),
            default_columns: 1,
            default_rows: 1,
            min_columns: 1,
            min_rows: 1,
            max_columns: 0,
            max_rows: 0,
            refresh_interval_ms: 0,
            permissions: Vec::new(),
            network_domains: Vec::new(),
            locales: std::collections::HashMap::new(),
        }
    }
}

/// Reference back to the provider a package came from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageSourceRef {
    pub provider_id: String,
    pub external_item_id: String,
}

/// Details of a package offered by a provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageDetails {
    pub manifest: PackageManifest,
    pub source: PackageSourceRef,
    pub versions: Vec<String>,
    pub withdrawn: bool,
}

/// A package installed on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledPackage {
    pub manifest: PackageManifest,
    pub source: PackageSourceRef,
    pub root: PathBuf,
    pub sha256: String,
    pub granted_permissions: Vec<String>,
    pub granted_network_domains: Vec<String>,
    pub builtin: bool,
    pub development: bool,
    pub enabled: bool,
    pub active: bool,
}

/// Package locations for the current deployment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackagePaths {
    /// Built-in components shipped beside the executable.
    pub builtin: PathBuf,
    /// Installed user components.
    pub installed: PathBuf,
    /// Development component packages.
    pub development: PathBuf,
    /// Staging directory used during installation.
    pub staging: PathBuf,
    /// Quarantined invalid packages.
    pub quarantine: PathBuf,
    /// Migration state directory.
    pub migrations: PathBuf,
    /// Package registry manifest.
    pub registry: PathBuf,
}

impl PackagePaths {
    /// Resolves package paths for the current deployment, mirroring
    /// `PackagePaths::ForCurrentDeployment`.
    pub fn for_current_deployment() -> Self {
        let executable = get_executable_directory_path();
        let data = get_data_directory_path();
        let widgets = data.join("widgets");
        Self {
            builtin: executable.join("widgets"),
            installed: widgets.join("installed"),
            development: widgets.join("dev"),
            staging: widgets.join("staging"),
            quarantine: widgets.join("quarantine"),
            migrations: widgets.join("migrations"),
            registry: widgets.join("packages.json"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_legacy() {
        assert_eq!(K_PACKAGE_SCHEMA_VERSION, 1);
        assert_eq!(K_HOST_API_VERSION, 1);
        assert_eq!(K_MAX_ARCHIVE_BYTES, 20 * 1024 * 1024);
        assert_eq!(K_MAX_EXTRACTED_BYTES, 64 * 1024 * 1024);
        assert_eq!(K_MAX_ENTRY_LUA_BYTES, 1024 * 1024);
        assert_eq!(K_MAX_PREVIEW_BYTES, 2 * 1024 * 1024);
        assert_eq!(K_MAX_PACKAGE_FILES, 512);
    }

    #[test]
    fn deployment_paths_are_relative_to_executable_and_data() {
        let paths = PackagePaths::for_current_deployment();
        let executable = get_executable_directory_path();
        let data = get_data_directory_path();
        assert_eq!(paths.builtin, executable.join("widgets"));
        assert_eq!(paths.installed, data.join("widgets").join("installed"));
        assert_eq!(paths.development, data.join("widgets").join("dev"));
        assert_eq!(paths.staging, data.join("widgets").join("staging"));
        assert_eq!(paths.quarantine, data.join("widgets").join("quarantine"));
        assert_eq!(paths.migrations, data.join("widgets").join("migrations"));
        assert_eq!(paths.registry, data.join("widgets").join("packages.json"));
    }
}
