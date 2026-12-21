//! Port of the legacy `src/wallpaper/wallpaper_engine_rules.h/.cpp`.
//!
//! Wallpaper Engine library probing and `project.json` parsing (pure rules).

use std::path::Path;

use crate::json_value::parse_json;

/// One Wallpaper Engine workshop project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkshopProject {
    /// Workshop item id (directory name).
    pub workshop_id: String,
    /// `title` from project.json.
    pub title: String,
    /// `type` from project.json (`"web"`/`"video"`/`"scene"`/`"application"`).
    pub project_type: String,
    /// `file` from project.json (relative path).
    pub file: String,
    /// Absolute `preview.jpg` path; empty when missing.
    pub preview_path: String,
    /// Reserved preview placeholder flag for video items.
    pub is_video_placeholder: bool,
}

/// Result of parsing one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectParseResult {
    pub ok: bool,
    pub project: WorkshopProject,
}

/// Derives the workshop content root for one Steam library directory.
pub fn wallpaper_engine_workshop_content_path(steam_library: &str) -> String {
    Path::new(steam_library)
        .join("steamapps")
        .join("workshop")
        .join("content")
        .join("431960")
        .to_string_lossy()
        .to_string()
}

fn next_quoted_string(text: &[u8], pos: &mut usize, output: &mut Vec<u8>) -> bool {
    while *pos < text.len() && text[*pos] != b'"' {
        if text[*pos] == b'\\' {
            *pos += 1;
        }
        *pos += 1;
    }
    if *pos >= text.len() {
        return false;
    }
    *pos += 1; // skip opening quote
    output.clear();
    while *pos < text.len() && text[*pos] != b'"' {
        if text[*pos] == b'\\' && *pos + 1 < text.len() {
            *pos += 1;
        }
        output.push(text[*pos]);
        *pos += 1;
    }
    if *pos >= text.len() {
        return false;
    }
    *pos += 1; // skip closing quote
    true
}

/// Extracts all library root paths from Steam `libraryfolders.vdf` text.
pub fn parse_steam_library_folders(vdf_text: &str) -> Vec<String> {
    let bytes = vdf_text.as_bytes();
    let mut libraries: Vec<String> = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let mut key = Vec::new();
        if !next_quoted_string(bytes, &mut pos, &mut key) {
            break;
        }
        let mut value = Vec::new();
        if !next_quoted_string(bytes, &mut pos, &mut value) {
            break;
        }
        if key == b"path" {
            let library = String::from_utf8_lossy(&value).to_string();
            if !library.is_empty() && !libraries.contains(&library) {
                libraries.push(library);
            }
        }
    }
    libraries
}

/// Mimics `std::filesystem::path::filename()` including its trailing
/// separator behavior.
fn legacy_filename(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let bytes = path.as_bytes();
    let last = bytes.last().copied();
    if last == Some(b'\\') || last == Some(b'/') {
        // Root paths have no filename; other trailing separators also yield
        // an empty filename in std::filesystem.
        return String::new();
    }
    let root_len = if bytes.len() >= 2 && bytes[1] == b':' {
        2
    } else {
        0
    };
    match path.rfind(['\\', '/']) {
        Some(index) => {
            if index < root_len {
                path.to_string()
            } else {
                path[index + 1..].to_string()
            }
        }
        None => path.to_string(),
    }
}

/// Parses one workshop project's `project.json`.
pub fn parse_wallpaper_engine_project(project_dir: &str) -> ProjectParseResult {
    let result = ProjectParseResult::default();
    let dir = Path::new(project_dir);
    if !dir.is_dir() {
        return result;
    }
    let json_path = dir.join("project.json");
    let Ok(bytes) = std::fs::read(&json_path) else {
        return result;
    };
    if bytes.is_empty() {
        return result;
    }
    let text = String::from_utf8_lossy(&bytes);
    let Ok(root) = parse_json(&text) else {
        return result;
    };
    if !root.is_object() {
        return result;
    }

    let mut project = WorkshopProject {
        workshop_id: legacy_filename(project_dir),
        ..Default::default()
    };
    if let Some(value) = root.find("title") {
        if value.is_string() {
            project.title = value.string.clone();
        }
    }
    if let Some(value) = root.find("type") {
        if value.is_string() {
            project.project_type = value.string.clone();
        }
    }
    if let Some(value) = root.find("file") {
        if value.is_string() {
            project.file = value.string.clone();
        }
    }
    if project.title.is_empty() {
        project.title = project.workshop_id.clone();
    }
    project.is_video_placeholder = false;

    let preview = dir.join("preview.jpg");
    if preview.exists() {
        project.preview_path = preview.to_string_lossy().to_string();
    }

    ProjectParseResult { ok: true, project }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("np_we_{name}_{unique}"));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn content_path_joins_components() {
        let path = wallpaper_engine_workshop_content_path("D:\\SteamLibrary");
        assert_eq!(
            path,
            Path::new("D:\\SteamLibrary")
                .join("steamapps")
                .join("workshop")
                .join("content")
                .join("431960")
                .to_string_lossy()
        );
    }

    #[test]
    fn parses_vdf_library_paths_with_escapes_and_dedup() {
        let vdf = r#""libraryfolders"
{
    "0"
    {
        "path"        "C:\\Program Files (x86)\\Steam"
    }
    "1"
    {
        "path"        "D:\\SteamLibrary"
    }
    "2"
    {
        "path"        "C:\\Program Files (x86)\\Steam"
    }
}"#;
        // The legacy pair-wise scanner pairs consecutive quoted strings
        // across braces, so nested folder blocks only expose one path here.
        let libraries = parse_steam_library_folders(vdf);
        assert_eq!(
            libraries,
            vec!["C:\\Program Files (x86)\\Steam".to_string()]
        );
        assert_eq!(
            parse_steam_library_folders(
                r#""path" "D:\\SteamLibrary" "path" "D:\\SteamLibrary" "path" "E:\\Games""#
            ),
            vec!["D:\\SteamLibrary".to_string(), "E:\\Games".to_string()]
        );
    }

    #[test]
    fn parses_project_json_and_falls_back_to_folder_name() {
        let dir = temp_dir("proj");
        std::fs::write(
            dir.join("project.json"),
            br#"{"type":"video","file":"a.mp4"}"#,
        )
        .unwrap();
        let parsed = parse_wallpaper_engine_project(&dir.to_string_lossy());
        assert!(parsed.ok);
        let folder = legacy_filename(&dir.to_string_lossy());
        assert_eq!(parsed.project.title, folder);
        assert_eq!(parsed.project.project_type, "video");
        assert_eq!(parsed.project.file, "a.mp4");
        assert_eq!(parsed.project.preview_path, "");
        assert!(!parsed.project.is_video_placeholder);

        std::fs::write(dir.join("preview.jpg"), b"x").unwrap();
        let parsed = parse_wallpaper_engine_project(&dir.to_string_lossy());
        assert!(parsed.project.preview_path.ends_with("preview.jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_projects_fail() {
        assert!(!parse_wallpaper_engine_project("C:\\np_missing_we_123").ok);
        let dir = temp_dir("bad");
        assert!(!parse_wallpaper_engine_project(&dir.to_string_lossy()).ok);
        std::fs::write(dir.join("project.json"), b"[]").unwrap();
        assert!(!parse_wallpaper_engine_project(&dir.to_string_lossy()).ok);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
