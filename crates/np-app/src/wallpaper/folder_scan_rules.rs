//! Port of the legacy `src/wallpaper/folder_scan_rules.h/.cpp`.
//!
//! Pure local-folder image scanning rules (extension filter + traversal).

use std::path::Path;

/// Scan error classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScanError {
    #[default]
    None,
    DirectoryNotFound,
    AccessDenied,
    Cancelled,
}

/// Cancellation token; returning true aborts the scan as soon as possible.
pub trait ICancelToken {
    fn is_cancelled(&self) -> bool;
}

/// One scanned result (path only; thumbnails are generated separately).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScannedImage {
    pub path: String,
}

/// Detailed scan result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanResult {
    pub images: Vec<ScannedImage>,
    pub error: ScanError,
}

fn equals_ignore_case_ascii(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.eq_ignore_ascii_case(b)
}

/// True when the extension (including dot, case-insensitive) is a supported
/// image format: jpg/jpeg/png/bmp/webp.
pub fn is_supported_image_extension(extension: &str) -> bool {
    if extension.is_empty() || !extension.starts_with('.') {
        return false;
    }
    equals_ignore_case_ascii(extension, ".jpg")
        || equals_ignore_case_ascii(extension, ".jpeg")
        || equals_ignore_case_ascii(extension, ".png")
        || equals_ignore_case_ascii(extension, ".bmp")
        || equals_ignore_case_ascii(extension, ".webp")
}

fn append_directory_images(
    directory: &Path,
    recursive: bool,
    cancel: Option<&dyn ICancelToken>,
    result: &mut ScanResult,
) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        // Unreadable root is classified by the caller; unreadable
        // subdirectories are skipped silently.
        return;
    };
    for entry in entries.flatten() {
        if let Some(cancel) = cancel {
            if cancel.is_cancelled() {
                result.error = ScanError::Cancelled;
                return;
            }
        }
        let path = entry.path();
        let Ok(metadata) = std::fs::metadata(&path) else {
            // Matches the legacy error path: a failed type query skips the
            // entry without recursing.
            continue;
        };
        if metadata.is_dir() {
            if recursive {
                append_directory_images(&path, recursive, cancel, result);
            }
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .map(|value| format!(".{}", value.to_string_lossy()))
            .unwrap_or_default();
        if !is_supported_image_extension(&extension) {
            continue;
        }
        result.images.push(ScannedImage {
            path: path.to_string_lossy().to_string(),
        });
    }
}

/// Scans a single folder for images.
pub fn scan_folder_detailed(
    root: &str,
    recursive: bool,
    cancel: Option<&dyn ICancelToken>,
) -> ScanResult {
    let mut result = ScanResult::default();
    if !Path::new(root).exists() {
        result.error = ScanError::DirectoryNotFound;
        return result;
    }
    if !Path::new(root).is_dir() {
        result.error = ScanError::AccessDenied;
        return result;
    }
    append_directory_images(Path::new(root), recursive, cancel, &mut result);
    result
}

/// Convenience wrapper returning only the image list.
pub fn scan_folder_for_images(
    root: &str,
    recursive: bool,
    cancel: Option<&dyn ICancelToken>,
) -> Vec<ScannedImage> {
    scan_folder_detailed(root, recursive, cancel).images
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct FlagToken(Cell<bool>);
    impl ICancelToken for FlagToken {
        fn is_cancelled(&self) -> bool {
            self.0.get()
        }
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("np_folder_scan_{name}_{unique}"));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn supported_extensions() {
        assert!(is_supported_image_extension(".jpg"));
        assert!(is_supported_image_extension(".JPEG"));
        assert!(is_supported_image_extension(".Png"));
        assert!(is_supported_image_extension(".bmp"));
        assert!(is_supported_image_extension(".webp"));
        assert!(!is_supported_image_extension("jpg"));
        assert!(!is_supported_image_extension(".gif"));
        assert!(!is_supported_image_extension(""));
    }

    #[test]
    fn missing_and_file_roots() {
        assert_eq!(
            scan_folder_detailed("C:\\np_missing_dir_98765", false, None).error,
            ScanError::DirectoryNotFound
        );
        let dir = temp_dir("root");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            scan_folder_detailed(&file.to_string_lossy(), false, None).error,
            ScanError::AccessDenied
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_files_recursively_and_cancels() {
        let dir = temp_dir("scan");
        std::fs::write(dir.join("one.JPG"), b"x").unwrap();
        std::fs::write(dir.join("skip.txt"), b"x").unwrap();
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("two.png"), b"x").unwrap();

        let flat = scan_folder_for_images(&dir.to_string_lossy(), false, None);
        assert_eq!(flat.len(), 1);
        let nested = scan_folder_details(&dir);
        assert_eq!(nested.error, ScanError::None);
        assert_eq!(nested.images.len(), 2);

        let token = FlagToken(Cell::new(true));
        let cancelled = scan_folder_detailed(&dir.to_string_lossy(), true, Some(&token));
        assert_eq!(cancelled.error, ScanError::Cancelled);
        assert!(cancelled.images.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scan_folder_details(dir: &Path) -> ScanResult {
        scan_folder_detailed(&dir.to_string_lossy(), true, None)
    }
}
