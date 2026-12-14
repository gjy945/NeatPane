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
