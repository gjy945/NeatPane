//! Port of the legacy `app_drop_execution.cpp` file-backed half.
//!
//! The internal drop plan lands with the drag/drop suite; this module ports the
//! pending-landing cache and the Shell-backed copy/move/link materialization
//! used by clipboard paste and file drops.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHGetSpecialFolderPathW, CSIDL_DESKTOPDIRECTORY, FOF_NOCONFIRMATION,
    FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FO_COPY, FO_MOVE,
};

use crate::app::app_shell_file_operation::ShellFileCompletion;
use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::core::drop_model::{
    DragSourceList, DropAction, DropLandingKind, DropPreviewList, PendingLandingEntry,
};
use crate::folder_self_drop_rules;
use crate::shell_file_operation_worker::ShellFileOperationStep;
use crate::utils::{paths_equal_insensitive, trim_trailing_path_separators};

/// `CLSID_ShellLink`.
const CLSID_SHELL_LINK: windows::core::GUID =
    windows::core::GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

/// Whether a path exists on disk.
fn path_exists(path: &str) -> bool {
    let wide = wide_z(path);
    // SAFETY: NUL-terminated path buffer.
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) != INVALID_FILE_ATTRIBUTES }
}

/// Whether a path is an existing directory.
fn path_is_directory(path: &str) -> bool {
    let wide = wide_z(path);
    // SAFETY: NUL-terminated path buffer.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
}

/// File name portion of a path, matching `PathFindFileNameW`.
fn file_name_from_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Combines a folder and a name like `PathCombineW`.
fn combine_path(folder: &str, name: &str) -> String {
    Path::new(folder)
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// Desktop directory through `SHGetSpecialFolderPathW`.
fn desktop_directory() -> Option<String> {
    let mut buffer = [0u16; 260];
    // SAFETY: fixed desktop folder query into the buffer.
    let ok = unsafe {
        SHGetSpecialFolderPathW(
            None,
            &mut buffer,
            i32::try_from(CSIDL_DESKTOPDIRECTORY).unwrap_or(16),
            false,
        )
    }
    .as_bool();
    if !ok {
        return None;
    }
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

impl DesktopApp {
    /// Legacy `IsSelfContainedFolderDrop`: a folder cannot be dropped into
    /// itself or a sub-directory, resolving `.lnk` targets first.
    #[must_use]
    pub(crate) fn is_self_contained_folder_drop(
        &self,
        source_paths: &[String],
        target_folder: &str,
    ) -> bool {
        if source_paths.is_empty() || target_folder.is_empty() {
            return false;
        }
        let mut candidates: Vec<String> = Vec::with_capacity(source_paths.len() * 2);
        for path in source_paths {
            if path.is_empty() {
                continue;
            }
            candidates.push(path.clone());
            let extension = Path::new(path)
                .extension()
                .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
            if extension.as_deref() == Some("lnk") {
                let resolved = crate::item_location::resolve_folder_target(path);
                if !resolved.path.is_empty() {
                    candidates.push(resolved.path);
                }
            }
        }
        folder_self_drop_rules::is_self_contained_folder_drop(&candidates, target_folder)
    }

    /// Legacy `StorePendingLandingCache`.
    pub(crate) fn store_pending_landing_cache(
        &mut self,
        source_list: &DragSourceList,
        preview: &DropPreviewList,
        existing_keys: &HashSet<String>,
        created_paths_by_source: Option<&HashMap<usize, String>>,
    ) {
        self.pending_landing_cache.clear();
        self.pending_landing_cache.existing_desktop_keys = existing_keys.clone();
        // SAFETY: reads the system tick counter.
        self.pending_landing_cache.tick = unsafe { GetTickCount() };

        for landing in &preview.landings {
            if landing.kind != DropLandingKind::DesktopCell
                && landing.kind != DropLandingKind::WidgetIndex
            {
                continue;
            }
            let Some(source) = source_list
                .entries
                .iter()
                .find(|entry| entry.source_index == landing.source_index)
            else {
                continue;
            };

            let mut entry = PendingLandingEntry {
                source_index: source.source_index,
                action: preview.action,
                kind: landing.kind,
                source_path: source.file_path.clone(),
                source_name: if source.file_path.is_empty() {
                    source.display_name.clone()
                } else {
                    file_name_from_path(&source.file_path)
                },
                cell: landing.cell.clone(),
                insert_index: landing.insert_index,
                widget: landing.widget,
                widget_id: landing.widget_id.clone(),
                ..Default::default()
            };
            if let Some(created_paths) = created_paths_by_source {
                if let Some(created) = created_paths.get(&source.source_index) {
                    entry.created_path = created.clone();
                }
            }
            self.pending_landing_cache.entries.push(entry);
        }
        self.pending_landing_cache.active = !self.pending_landing_cache.entries.is_empty();
    }

    /// Legacy `MaterializeFilesToDesktop`.
    pub(crate) fn materialize_files_to_desktop(
        &mut self,
        source_list: &DragSourceList,
        action: DropAction,
        duplicate_desktop_copy_names: bool,
        mut created_paths_by_source: Option<&mut HashMap<usize, String>>,
        completion: Option<ShellFileCompletion>,
    ) -> bool {
        let paths = source_list.file_paths();
        if paths.is_empty() {
            return false;
        }
        if let Some(created) = created_paths_by_source.as_deref_mut() {
            created.clear();
        }
        let Some(desktop_path) = desktop_directory() else {
            return false;
        };
        let desktop_path = trim_trailing_path_separators(desktop_path);

        let same_parent_as_desktop = |path: &str| -> bool {
            Path::new(path).parent().is_some_and(|parent| {
                paths_equal_insensitive(parent.to_string_lossy().as_ref(), &desktop_path)
            })
        };

        let mut reserved_destinations: HashSet<String> = HashSet::new();
        let make_unique_copy_path = |path: &str,
                                     reserved: &mut HashSet<String>|
         -> String {
            let file_name = file_name_from_path(path);
            let is_directory = path_is_directory(path);
            let mut stem = file_name.clone();
            let mut extension = String::new();
            if !is_directory {
                let name_path = Path::new(&file_name);
                stem = name_path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some(ext) = name_path.extension() {
                    extension = format!(".{}", ext.to_string_lossy());
                }
            }
            for index in 1..1000 {
                let name = if index <= 1 {
                    format!("{stem}{}{extension}", crate::l10n::tr("app.grid.copy_suffix"))
                } else {
                    format!(
                        "{stem}{}{extension}",
                        crate::l10n::tr_format(
                            "app.grid.copy_suffix_num",
                            &[&index.to_string()],
                        )
                    )
                };
                let candidate = combine_path(&desktop_path, &name);
                let normalized = crate::utils::to_upper_invariant(&candidate);
                if !path_exists(&candidate) && !reserved.contains(&normalized) {
                    reserved.insert(normalized);
                    return candidate;
                }
            }
            let name = format!(
                "{stem}{}{extension}",
                crate::l10n::tr("app.grid.copy_suffix_1000")
            );
            combine_path(&desktop_path, &name)
        };

        let make_unique_shortcut_path = |path: &str| -> String {
            let file_name = file_name_from_path(path);
            let mut stem = Path::new(&file_name)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if stem.is_empty() {
                stem = crate::l10n::tr("widget.shortcut");
            }
            for index in 1..1000 {
                let name = if index <= 1 {
                    format!("{stem}.lnk")
                } else {
                    format!("{stem} ({index}).lnk")
                };
                let candidate = combine_path(&desktop_path, &name);
                if !path_exists(&candidate) {
                    return candidate;
                }
            }
            combine_path(&desktop_path, &format!("{stem} (1000).lnk"))
        };

        let mut operated = false;
        if action == DropAction::Link {
            for source in &source_list.entries {
                let path = &source.file_path;
                if path.is_empty() {
                    continue;
                }
                let destination = make_unique_shortcut_path(path);
                // SAFETY: standard COM activation of the in-proc ShellLink coclass.
                let shell_link: windows::core::Result<IShellLinkW> = unsafe {
                    CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
                };
                let Ok(shell_link) = shell_link else {
                    continue;
                };
                let path_wide = wide_z(path);
                let working_wide = wide_z(&desktop_path);
                let destination_wide = wide_z(&destination);
                // SAFETY: COM calls on the live shell link.
                let saved = unsafe {
                    shell_link.SetPath(PCWSTR(path_wide.as_ptr())).is_ok()
                        && shell_link
                            .SetWorkingDirectory(PCWSTR(working_wide.as_ptr()))
                            .is_ok()
                        && windows::core::Interface::cast::<IPersistFile>(&shell_link)
                            .is_ok_and(|persist| {
                                persist.Save(PCWSTR(destination_wide.as_ptr()), true).is_ok()
                            })
                };
                if saved {
                    if let Some(created) = created_paths_by_source.as_deref_mut() {
                        created.insert(source.source_index, destination);
                    }
                    operated = true;
                }
            }
        } else if action == DropAction::Copy {
            let mut steps: Vec<ShellFileOperationStep> = Vec::new();
            let mut normal_copies: Vec<String> = Vec::new();
            for path in &paths {
                if duplicate_desktop_copy_names && same_parent_as_desktop(path) {
                    steps.push(ShellFileOperationStep {
                        function: FO_COPY,
                        sources: vec![path.clone()],
                        destination: make_unique_copy_path(path, &mut reserved_destinations),
                        flags: (FOF_NOCONFIRMATION | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI | FOF_RENAMEONCOLLISION).0 as u16,
                    });
                } else {
                    normal_copies.push(path.clone());
                }
            }
            if !normal_copies.is_empty() {
                steps.push(ShellFileOperationStep {
                    function: FO_COPY,
                    sources: normal_copies,
                    destination: desktop_path.clone(),
                    flags: (FOF_NOCONFIRMATION | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI | FOF_RENAMEONCOLLISION).0 as u16,
                });
            }
            operated = self.queue_shell_file_operation(steps, completion);
        } else {
            let steps = vec![ShellFileOperationStep {
                function: FO_MOVE,
                sources: paths,
                destination: desktop_path.clone(),
                flags: (FOF_NOCONFIRMATION | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI | FOF_RENAMEONCOLLISION).0 as u16,
            }];
            operated = self.queue_shell_file_operation(steps, completion);
        }
        operated
    }

    /// Legacy `MaterializeFilesToFolder`.
    pub(crate) fn materialize_files_to_folder(
        &mut self,
        source_list: &DragSourceList,
        folder_path: &str,
        action: DropAction,
        completion: Option<ShellFileCompletion>,
    ) -> bool {
        let paths = source_list.file_paths();
        if paths.is_empty() || folder_path.is_empty() {
            return false;
        }
        if self.is_self_contained_folder_drop(&paths, folder_path) {
            return false;
        }

        let mut folder = folder_path.to_owned();
        if !folder.ends_with('\\') {
            folder.push('\\');
        }

        if action == DropAction::Link {
            let mut created_any = false;
            for path in &paths {
                let mut stem = file_name_from_path(path);
                if stem.len() > 4 && stem[stem.len() - 4..].eq_ignore_ascii_case(".lnk") {
                    stem.truncate(stem.len() - 4);
                }
                let mut link_path = String::new();
                for index in 1..1000 {
                    link_path = if index == 1 {
                        format!("{folder}{stem}.lnk")
                    } else {
                        format!("{folder}{stem} ({index}).lnk")
                    };
                    if !path_exists(&link_path) {
                        break;
                    }
                }

                // SAFETY: standard COM activation of the in-proc ShellLink coclass.
                let shell_link: windows::core::Result<IShellLinkW> = unsafe {
                    CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
                };
                let Ok(shell_link) = shell_link else {
                    continue;
                };
                let path_wide = wide_z(path);
                let folder_wide = wide_z(&folder);
                let link_wide = wide_z(&link_path);
                // SAFETY: COM calls on the live shell link.
                if unsafe {
                    shell_link.SetPath(PCWSTR(path_wide.as_ptr())).is_ok()
                        && shell_link
                            .SetWorkingDirectory(PCWSTR(folder_wide.as_ptr()))
                            .is_ok()
                        && windows::core::Interface::cast::<IPersistFile>(&shell_link)
                            .is_ok_and(|persist| {
                                persist.Save(PCWSTR(link_wide.as_ptr()), true).is_ok()
                            })
                } {
                    created_any = true;
                }
            }
            return created_any;
        }

        let steps = vec![ShellFileOperationStep {
            function: if action == DropAction::Move {
                FO_MOVE
            } else {
                FO_COPY
            },
            sources: paths,
            destination: folder,
            flags: (FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_RENAMEONCOLLISION).0 as u16,
        }];
        self.queue_shell_file_operation(steps, completion)
    }
}

// The Shell-backed drop pipeline lands with the drag/drop suite.
