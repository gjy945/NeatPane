//! Port of the legacy `src/app/app_dock_launch.cpp`.
//!
//! Dock launch animation, item activation and application identity
//! resolution.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_Link_TargetParsingPath};
use windows::Win32::UI::Shell::{
    ILFree, IShellItem2, IShellLinkW, SHCreateItemFromParsingName, SHGetFileInfoW,
    SHGetNameFromIDList, SHFILEINFOW, SHGFI_PIDL, SHGFI_TYPENAME,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, IsWindow, GA_ROOT,
};
use windows::Win32::System::Com::IPersistFile;
use windows::Win32::System::Com::STGM_READ;

use crate::app::app_dock_window_control::dock_item_window_key;
use crate::app::desktop_app::{
    DesktopApp, DockAppIdentity, DockAppIdentityKind, DockLaunchBounceState, DockWindowVisualState,
};
use crate::app::dock_platform_helpers::{
    dock_window_matches_app_identity, find_dock_steam_app_install_directory,
    normalize_dock_executable_path, parse_dock_steam_app_id, read_dock_app_user_model_id,
    read_dock_shell_item_string_property, read_dock_string_property,
};
use crate::dock_launch_animation::{
    is_resting_point, monotonic_time_milliseconds, offset_pixels, system_animations_enabled,
    MAXIMUM_DURATION_MS, MINIMUM_DURATION_MS,
};
use crate::dock_window_rules::should_suppress_dock_window_command;
use crate::shortcut_application_rules::{
    is_applications_shell_link_target, looks_like_applications_parsing_name,
};
use crate::types::DesktopItem;
use crate::utils::to_upper_invariant;

/// `CLSID_ShellLink`.
pub(crate) const CLSID_SHELL_LINK: windows::core::GUID =
    windows::core::GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn z_len(value: &[u16]) -> usize {
    value.iter().position(|&c| c == 0).unwrap_or(value.len())
}

fn path_extension(name: &str) -> &str {
    let file_name = name
        .rfind(['\\', '/'])
        .map_or(name, |index| &name[index + 1..]);
    match file_name.rfind('.') {
        Some(index) => &file_name[index..],
        None => "",
    }
}

/// Legacy `DesktopApp::IsApplicationsShellLinkTarget`.
fn is_applications_shell_link_target_full(shell_link: &IShellLinkW, shortcut_path: &str) -> bool {
    let property_store: windows::core::Result<windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore> =
        windows::core::Interface::cast(shell_link);
    let mut app_user_model_id = String::new();
    let mut target_parsing_path = String::new();
    if let Ok(property_store) = &property_store {
        app_user_model_id = read_dock_string_property(Some(property_store), &PKEY_AppUserModel_ID);
        target_parsing_path =
            read_dock_string_property(Some(property_store), &PKEY_Link_TargetParsingPath);
    }

    if !shortcut_path.is_empty()
        && (app_user_model_id.is_empty() || target_parsing_path.is_empty())
    {
        let shortcut = wide_z(shortcut_path);
        // SAFETY: the parsing name is NUL-terminated.
        let shortcut_item: windows::core::Result<IShellItem2> = unsafe {
            SHCreateItemFromParsingName(PCWSTR(shortcut.as_ptr()), None)
        };
        if let Ok(shortcut_item) = shortcut_item {
            let mut value = windows::core::PWSTR::null();
            if app_user_model_id.is_empty() {
                value = unsafe {
                    shortcut_item.GetString(std::ptr::from_ref(&PKEY_AppUserModel_ID))
                }
                .unwrap_or_default();
                if !value.is_null() {
                    // SAFETY: the value is a COM-allocated NUL-terminated string.
                    app_user_model_id =
                        String::from_utf16_lossy(unsafe { value.as_wide() });
                }
            }
            if !value.is_null() {
                // SAFETY: the string is owned by the caller.
                unsafe { CoTaskMemFree(Some(value.0.cast())) };
                value = windows::core::PWSTR::null();
            }
            if target_parsing_path.is_empty() {
                value = unsafe {
                    shortcut_item.GetString(std::ptr::from_ref(&PKEY_Link_TargetParsingPath))
                }
                .unwrap_or_default();
                if !value.is_null() {
                    // SAFETY: the value is a COM-allocated NUL-terminated string.
                    target_parsing_path =
                        String::from_utf16_lossy(unsafe { value.as_wide() });
                }
            }
            if !value.is_null() {
                // SAFETY: the string is owned by the caller.
                unsafe { CoTaskMemFree(Some(value.0.cast())) };
            }
        }
    }

    let mut resolved = vec![0u16; 32768];
    // SAFETY: COM call with a writable buffer.
    let _ = unsafe { shell_link.GetPath(&mut resolved, std::ptr::null_mut(), 0) };
    let mut arguments = vec![0u16; 32768];
    // SAFETY: COM call with a writable buffer.
    let _ = unsafe { shell_link.GetArguments(&mut arguments) };
    let resolved = &resolved[..z_len(&resolved)];
    let arguments = &arguments[..z_len(&arguments)];

    let mut applications_pidl_target = false;
    // SAFETY: COM call; the returned PIDL is owned here.
    if let Ok(raw_pidl) = unsafe { shell_link.GetIDList() } {
        if !raw_pidl.is_null() {
            for name_kind in [
                SIGDN_DESKTOPABSOLUTEPARSING,
                SIGDN_PARENTRELATIVEPARSING,
                SIGDN_NORMALDISPLAY,
            ] {
                // SAFETY: `raw_pidl` is a valid PIDL.
                if let Ok(parsing_name) = unsafe { SHGetNameFromIDList(raw_pidl, name_kind) } {
                    if !parsing_name.is_null() {
                        // SAFETY: the name is a COM-allocated string.
                        let parsing_name_text =
                            String::from_utf16_lossy(unsafe { parsing_name.as_wide() });
                        let wide: Vec<u16> = parsing_name_text.encode_utf16().collect();
                        applications_pidl_target =
                            looks_like_applications_parsing_name(&wide);
                    }
                    // SAFETY: the name is owned here.
                    unsafe { CoTaskMemFree(Some(parsing_name.0.cast())) };
                }
                if applications_pidl_target {
                    break;
                }
            }

            if !applications_pidl_target {
                let mut info = SHFILEINFOW::default();
                // SAFETY: the PIDL is valid and the info buffer is writable.
                let file_info = unsafe {
                    SHGetFileInfoW(
                        PCWSTR(raw_pidl.cast()),
                        windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
                        Some(&mut info),
                        std::mem::size_of::<SHFILEINFOW>() as u32,
                        SHGFI_PIDL | SHGFI_TYPENAME,
                    )
                };
                if file_info != 0 && info.szTypeName[0] != 0 {
                    let type_name = to_upper_invariant(&String::from_utf16_lossy(
                        &info.szTypeName[..z_len(&info.szTypeName)],
                    ));
                    applications_pidl_target = type_name == "APPLICATION"
                        || type_name == "APPLICATIONS"
                        || type_name == to_upper_invariant(&crate::l10n::tr(
                            "app.nav.app_label",
                        ))
                        || type_name == to_upper_invariant(&crate::l10n::tr(
                            "app.interact.app_title",
                        ));
                }
            }
            // SAFETY: the PIDL is owned here.
            unsafe { ILFree(Some(raw_pidl.cast_const())) };
        }
    }

    is_applications_shell_link_target(
        resolved,
        arguments,
        &app_user_model_id.encode_utf16().collect::<Vec<u16>>(),
        &target_parsing_path.encode_utf16().collect::<Vec<u16>>(),
        applications_pidl_target,
    )
}

impl DesktopApp {
    /// Legacy `DockItemWindowKey`.
    fn launch_bounce_key(item: &DesktopItem) -> String {
        dock_item_window_key(item)
    }

    /// Legacy `StartDockLaunchBounce`.
    pub(crate) fn start_dock_launch_bounce(&mut self, item_index: usize) -> bool {
        // SAFETY: plain window query.
        if self.hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
            || item_index >= self.items.len()
            || !self.general_settings.dock_enabled
            || !system_animations_enabled()
        {
            return false;
        }

        let key = Self::launch_bounce_key(&self.items[item_index]);
        if key.is_empty() {
            return false;
        }

        let fixed = self.dock_entries.iter().any(|entry| {
            entry.entry_type == crate::types::DockEntryType::DesktopItem
                && to_upper_invariant(&entry.reference) == key
        });
        let mut frequent = false;
        if !fixed {
            frequent = self
                .get_frequent_dock_item_indices()
                .contains(&item_index);
        }
        if !fixed && !frequent {
            return false;
        }

        self.dock_launch_bounces.insert(
            key,
            DockLaunchBounceState {
                start_time_ms: monotonic_time_milliseconds(),
                stop_requested: false,
                observed_foreground: HWND::default(),
            },
        );
        self.ensure_ui_animation_frame();
        self.invalidate_dock_launch_bounce_rects();
        true
    }

    /// Legacy `GetDockLaunchBounceOffset`.
    #[must_use]
    pub(crate) fn get_dock_launch_bounce_offset(
        &self,
        item_index: usize,
        icon_size: i32,
    ) -> f32 {
        let Some(item) = self.items.get(item_index) else {
            return 0.0;
        };
        let Some(found) = self
            .dock_launch_bounces
            .get(&Self::launch_bounce_key(item))
        else {
            return 0.0;
        };
        offset_pixels(
            monotonic_time_milliseconds() - found.start_time_ms,
            icon_size,
        )
    }

    /// Legacy `OnDockLaunchBounceTimer`.
    pub(crate) fn on_dock_launch_bounce_timer(&mut self) {
        if self.dock_launch_bounces.is_empty() {
            return;
        }

        let now = monotonic_time_milliseconds();

        // Include the previous frame before removing completed bounces so
        // their last translated pixels are cleared by the same coalesced
        // paint.
        self.invalidate_dock_launch_bounce_rects();

        let keys: Vec<String> = self.dock_launch_bounces.keys().cloned().collect();
        for key in keys {
            let Some(state) = self.dock_launch_bounces.get(&key).copied() else {
                continue;
            };
            let item_index = self.find_item_index_by_key(&key);
            let elapsed = now - state.start_time_ms;
            let Some(item_index) = item_index else {
                self.dock_launch_bounces.remove(&key);
                continue;
            };
            if elapsed >= MAXIMUM_DURATION_MS as f64 {
                self.dock_launch_bounces.remove(&key);
                continue;
            }

            if elapsed >= MINIMUM_DURATION_MS as f64 {
                let known_running =
                    self.get_dock_window_visual_state(item_index) != DockWindowVisualState::Closed;
                // SAFETY: plain window queries.
                let foreground = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
                let mut launched_window_is_foreground = false;
                if !known_running
                    && !foreground.0.is_null()
                    && foreground != state.observed_foreground
                {
                    if let Some(bounce) = self.dock_launch_bounces.get_mut(&key) {
                        bounce.observed_foreground = foreground;
                    }
                    launched_window_is_foreground = dock_window_matches_app_identity(
                        foreground,
                        &self.resolve_dock_app_identity(item_index),
                    );
                }
                if known_running || launched_window_is_foreground {
                    if let Some(bounce) = self.dock_launch_bounces.get_mut(&key) {
                        bounce.stop_requested = true;
                    }
                }
            }
            let stop_requested = self
                .dock_launch_bounces
                .get(&key)
                .is_some_and(|bounce| bounce.stop_requested);
            if stop_requested && is_resting_point(elapsed) {
                self.dock_launch_bounces.remove(&key);
            }
        }

        self.invalidate_dock_launch_bounce_rects();
    }

    /// Legacy `InvalidateDockLaunchBounceRects`.
    pub(crate) fn invalidate_dock_launch_bounce_rects(&mut self) {
        let mut invalidate_floating_dock = false;
        for key in self.dock_launch_bounces.keys() {
            let Some(item_index) = self.find_item_index_by_key(key) else {
                continue;
            };
            for container in &self.dock_container_ptrs {
                if container.is_null() {
                    continue;
                }
                // SAFETY: dock containers live in the app-owned runtime tree.
                let dock = unsafe { &mut **container }
                    as *mut dyn crate::core::container::Container
                    as *mut crate::core::dock::DockContainer;
                // SAFETY: `dock` points at the same live container.
                let dock = unsafe { &mut *dock };
                let dirty = dock
                    .get_desktop_item_visual_rect(item_index, self.last_mouse_point);
                if crate::utils::is_rect_empty_rect(&dirty) {
                    continue;
                }
                let short_side = (dirty.right - dirty.left)
                    .min(dirty.bottom - dirty.top)
                    .max(1);
                let padding = ((short_side as f64 * 0.42).ceil() as i32).max(4);
                let mut dirty = dirty;
                crate::app::app_rename_editor::inflate_rect(&mut dirty, padding, padding);
                if self.floating_dock_visible
                    && std::ptr::eq(
                        dock as *const crate::core::dock::DockContainer,
                        self.floating_dock_container,
                    )
                {
                    invalidate_floating_dock = true;
                } else if !self.hwnd.0.is_null()
                    && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
                {
                    // SAFETY: plain invalidation of the app-owned overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            Some(&dirty),
                            false,
                        );
                    }
                }
            }
        }
        if invalidate_floating_dock {
            self.invalidate_floating_dock_window(false);
        }
    }

    /// Legacy `LaunchDesktopItem`.
    pub(crate) fn launch_desktop_item(
        &mut self,
        item_index: usize,
        animate_dock_launch: bool,
    ) -> bool {
        let Some(item) = self.items.get(item_index) else {
            return false;
        };
        let desktop_icon_clsid = item.desktop_icon_clsid.clone();
        let parsing_name = item.parsing_name.clone();
        let pidl = item.absolute_pidl.get() as *const std::ffi::c_void;
        if parsing_name.is_empty() && pidl.is_null() && desktop_icon_clsid.is_empty() {
            return false;
        }
        if animate_dock_launch {
            let identity = self.resolve_dock_app_identity(item_index);
            if should_suppress_dock_window_command(
                self.is_dock_app_close_pending(&identity),
            ) {
                return false;
            }
        }
        if let Some(transition) = self.dock_window_transition.as_mut() {
            if transition.is_active() {
                transition.cancel();
            }
        }
        if animate_dock_launch {
            self.dismiss_dock_window_preview_until_leave();
        }
        let was_closed =
            self.get_dock_window_visual_state(item_index) == DockWindowVisualState::Closed;
        let owner = self.shell_dialog_owner_hwnd();
        if !crate::shell_launch::launch_shell_item(
            owner,
            &parsing_name,
            &desktop_icon_clsid,
            pidl,
        ) {
            return false;
        }
        self.record_dock_item_usage(item_index);
        self.record_desktop_item_launch(item_index);
        if animate_dock_launch && was_closed {
            self.start_dock_launch_bounce(item_index);
        }
        true
    }

    /// Opens a plain file-system path with the app's Shell launch fallbacks.
    pub(crate) fn open_shell_path(&self, path: &str) -> bool {
        crate::shell_launch::open_shell_path(self.shell_dialog_owner_hwnd(), path)
    }

    /// Legacy `ResolveDockAppIdentity`.
    pub(crate) fn resolve_dock_app_identity(&mut self, item_index: usize) -> DockAppIdentity {
        let Some(item) = self.items.get(item_index) else {
            return DockAppIdentity::default();
        };
        let key = Self::launch_bounce_key(item);
        if key.is_empty() || item.parsing_name.is_empty() || !item.desktop_icon_clsid.is_empty() {
            return DockAppIdentity::default();
        }
        let parsing_name = item.parsing_name.clone();

        if let Some(cached) = self.dock_app_identity_cache.get(&key) {
            if cached.source_parsing_name == parsing_name {
                return cached.clone();
            }
        }

        let mut identity = DockAppIdentity {
            source_parsing_name: parsing_name.clone(),
            ..Default::default()
        };
        let extension = path_extension(&parsing_name);
        if extension.eq_ignore_ascii_case(".exe") {
            identity.kind = DockAppIdentityKind::Executable;
            identity.executable_path = normalize_dock_executable_path(&parsing_name);
        } else if extension.eq_ignore_ascii_case(".url") {
            identity.steam_app_id = parse_dock_steam_app_id(&parsing_name);
            if !identity.steam_app_id.is_empty() {
                identity.kind = DockAppIdentityKind::Steam;
                identity.app_user_model_id = format!("STEAM://RUNGAMEID/{}", identity.steam_app_id);
                identity.steam_install_directory =
                    find_dock_steam_app_install_directory(&identity.steam_app_id);
            }
        } else if extension.eq_ignore_ascii_case(".lnk") {
            self.resolve_shortcut_dock_app_identity(&parsing_name, &mut identity);
        }

        self.dock_app_identity_cache.insert(key, identity.clone());
        identity
    }

    fn resolve_shortcut_dock_app_identity(
        &mut self,
        parsing_name: &str,
        identity: &mut DockAppIdentity,
    ) {
        let shortcut: windows::core::Result<IShellLinkW> = unsafe {
            CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
        };
        let Ok(shell_link) = shortcut else {
            return;
        };
        let persist_file: windows::core::Result<IPersistFile> = shell_link.cast();
        let Ok(persist_file) = persist_file else {
            return;
        };
        let wide_path = wide_z(parsing_name);
        // SAFETY: the path is NUL-terminated and COM calls use live interfaces.
        if unsafe { persist_file.Load(PCWSTR(wide_path.as_ptr()), STGM_READ) }.is_err() {
            return;
        }

        let mut target = vec![0u16; 32768];
        // SAFETY: COM call with a writable buffer.
        let target_ok =
            unsafe { shell_link.GetPath(&mut target, std::ptr::null_mut(), 0) }.is_ok();
        let target_length = z_len(&target);
        if target_ok && target_length > 0 {
            let target_text = String::from_utf16_lossy(&target[..target_length]);
            if path_extension(&target_text).eq_ignore_ascii_case(".exe") {
                identity.kind = DockAppIdentityKind::Executable;
                identity.executable_path = normalize_dock_executable_path(&target_text);
            }
        }

        // 普通 EXE 快捷方式使用独立的进程路径匹配，不读取 AUMID。
        // 只有无法解析出 EXE 的虚拟 Applications 项才进入下方分支。
        if identity.kind != DockAppIdentityKind::Executable {
            let property_store: windows::core::Result<
                windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore,
            > = shell_link.cast();
            let mut target_parsing_path = String::new();
            if let Ok(property_store) = &property_store {
                identity.app_user_model_id = read_dock_app_user_model_id(Some(property_store));
                target_parsing_path =
                    read_dock_string_property(Some(property_store), &PKEY_Link_TargetParsingPath);
            }
            if identity.app_user_model_id.is_empty() {
                identity.app_user_model_id = to_upper_invariant(&read_dock_shell_item_string_property(
                    parsing_name,
                    &PKEY_AppUserModel_ID,
                ));
            }
            if target_parsing_path.is_empty() {
                target_parsing_path = read_dock_shell_item_string_property(
                    parsing_name,
                    &PKEY_Link_TargetParsingPath,
                );
            }

            let looks_like_app_user_model_id = !target_parsing_path.is_empty()
                && !target_parsing_path.contains('\\')
                && !target_parsing_path.contains('/')
                && !target_parsing_path.contains(':');
            if target_length == 0 && looks_like_app_user_model_id {
                identity.kind = DockAppIdentityKind::Applications;
                identity.app_user_model_id = to_upper_invariant(&target_parsing_path);
            }
        }

        if identity.kind == DockAppIdentityKind::None {
            // SAFETY: COM call; the returned PIDL is owned here.
            if let Ok(target_pidl) = unsafe { shell_link.GetIDList() } {
                if !target_pidl.is_null() {
                    // SAFETY: `target_pidl` is a valid PIDL.
                    if let Ok(parsing_name_ptr) =
                        unsafe { SHGetNameFromIDList(target_pidl, SIGDN_DESKTOPABSOLUTEPARSING) }
                    {
                        if !parsing_name_ptr.is_null() {
                            // SAFETY: the name is a COM-allocated string.
                            let target_name = String::from_utf16_lossy(unsafe {
                                parsing_name_ptr.as_wide()
                            });
                            let upper = to_upper_invariant(&target_name);
                            if let Some(apps_folder) = upper.find("APPSFOLDER\\") {
                                identity.kind = DockAppIdentityKind::Applications;
                                identity.app_user_model_id =
                                    to_upper_invariant(&target_name[apps_folder + "APPSFOLDER\\".len()..]);
                            } else if is_applications_shell_link_target_full(
                                &shell_link,
                                parsing_name,
                            ) {
                                identity.kind = DockAppIdentityKind::Applications;
                                if identity.app_user_model_id.is_empty() {
                                    identity.app_user_model_id = upper;
                                }
                            }
                            // SAFETY: the name is owned here.
                            unsafe { CoTaskMemFree(Some(parsing_name_ptr.0.cast())) };
                        }
                    }
                    // SAFETY: the PIDL is owned here.
                    unsafe { ILFree(Some(target_pidl.cast_const())) };
                }
            }
        }
    }
}
