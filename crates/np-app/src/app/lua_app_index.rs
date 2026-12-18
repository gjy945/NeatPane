//! Start-menu application index for Lua widget searches.
//!
//! Lua widgets (`desktop.findApplications`) need this enumeration, so it
//! lives here as a small process-wide cache.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    ILCombine, ILFree, IShellFolder, SHBindToObject, SHCONTF_NONFOLDERS, SHGDN_FORPARSING,
    SHGDN_NORMAL, SHParseDisplayName,
};

use crate::search_match::{name_search_match_rank, K_NAME_SEARCH_NO_MATCH_RANK};
use crate::types::Pidl;
use crate::utils::{str_ret_to_string, to_upper_invariant};

pub(crate) struct AppEntry {
    pub name: String,
    pub parsing_name: String,
}

static CACHE: OnceLock<Mutex<Vec<AppEntry>>> = OnceLock::new();

/// Enumerates `shell:AppsFolder` once and caches display/parsing names.
fn enumerate_apps() -> Vec<AppEntry> {
    let mut entries = Vec::new();
    let apps_path: Vec<u16> = "shell:AppsFolder"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut apps_pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: the path is NUL-terminated and the output pointer is valid.
    if unsafe { SHParseDisplayName(PCWSTR(apps_path.as_ptr()), None, &mut apps_pidl, 0, None) }
        .is_err()
        || apps_pidl.is_null()
    {
        return entries;
    }
    let apps_pidl_owned = Pidl::new(apps_pidl);
    // SAFETY: binds the parsed folder PIDL to its shell folder object.
    let apps_folder: Result<IShellFolder, _> = unsafe {
        SHBindToObject(
            None::<&IShellFolder>,
            apps_pidl_owned.get().cast_const(),
            None::<&windows::Win32::System::Com::IBindCtx>,
        )
    };
    let Ok(apps_folder) = apps_folder else {
        return entries;
    };

    let mut enumerator: Option<windows::Win32::UI::Shell::IEnumIDList> = None;
    // SAFETY: COM enumeration of the AppsFolder.
    if unsafe {
        apps_folder.EnumObjects(
            HWND::default(),
            SHCONTF_NONFOLDERS.0 as u32,
            &mut enumerator,
        )
    }
    .is_err()
        || enumerator.is_none()
    {
        return entries;
    }
    let enumerator = enumerator.unwrap();

    let mut seen: HashSet<String> = HashSet::new();
    loop {
        let mut child_slot: [*mut windows::Win32::UI::Shell::Common::ITEMIDLIST; 1] =
            [std::ptr::null_mut()];
        let mut fetched = 0u32;
        // SAFETY: one-element output slot.
        let next = unsafe { enumerator.Next(&mut child_slot, Some(&mut fetched)) };
        if next.is_err() || child_slot[0].is_null() {
            break;
        }
        let child = child_slot[0];
        // SAFETY: combines the root PIDL with the enumerated child.
        let absolute = unsafe {
            ILCombine(
                Some(apps_pidl_owned.get().cast_const()),
                Some(child.cast_const()),
            )
        };
        if absolute.is_null() {
            unsafe { ILFree(Some(child.cast_const())) };
            continue;
        }

        let name = str_ret_to_string(&apps_folder, child.cast_const(), SHGDN_NORMAL);
        let parsing_name = str_ret_to_string(&apps_folder, child.cast_const(), SHGDN_FORPARSING);
        let key = to_upper_invariant(if parsing_name.is_empty() {
            &name
        } else {
            &parsing_name
        });
        if name.is_empty() || key.is_empty() || seen.contains(&key) {
            unsafe {
                ILFree(Some(absolute.cast_const()));
                ILFree(Some(child.cast_const()));
            }
            continue;
        }
        seen.insert(key);
        entries.push(AppEntry {
            name,
            parsing_name,
        });

        unsafe { ILFree(Some(child.cast_const())) };
    }

    entries.sort_by_cached_key(|entry| to_upper_invariant(&entry.name));
    entries
}

/// Returns all cached Start-menu applications as `(name, parsing_name)`.
pub(crate) fn all_apps() -> Vec<(String, String)> {
    let cache = CACHE.get_or_init(|| Mutex::new(enumerate_apps()));
    let entries = cache.lock().unwrap_or_else(|error| error.into_inner());
    entries
        .iter()
        .map(|entry| (entry.name.clone(), entry.parsing_name.clone()))
        .collect()
}

/// Searches cached start-menu applications by display name.
pub(crate) fn search_apps(query: &str, max_results: i32) -> Vec<(String, String)> {
    if query.is_empty() || max_results <= 0 {
        return Vec::new();
    }
    let cache = CACHE.get_or_init(|| Mutex::new(enumerate_apps()));
    let entries = cache.lock().unwrap_or_else(|error| error.into_inner());
    let normalized = to_upper_invariant(query);
    let limit = max_results.clamp(1, 200) as usize;
    let mut ranked: Vec<(i32, String, &AppEntry)> = entries
        .iter()
        .filter_map(|entry| {
            let rank = name_search_match_rank(&entry.name, &normalized);
            (rank < K_NAME_SEARCH_NO_MATCH_RANK)
                .then(|| (rank, to_upper_invariant(&entry.name), entry))
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, _, entry)| (entry.name.clone(), entry.parsing_name.clone()))
        .collect()
}
