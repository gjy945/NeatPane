//! Port of the legacy `src/app/app_desktop_enumeration.cpp`.
//!
//! Shell desktop enumeration and display-topology refresh.

use std::collections::HashMap;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::UI::Shell::{
    ILClone, ILCombine, ILFree, IEnumIDList, SHGetDesktopFolder, SHGetFileInfoW,
    SHGetPathFromIDListW, SHGetSpecialFolderLocation, SHGetSpecialFolderPathW, SHCONTF_FOLDERS,
    SHCONTF_INCLUDEHIDDEN, SHCONTF_NONFOLDERS, SHFILEINFOW, SHGDN_FORPARSING, SHGDN_NORMAL,
    SHGFI_DISPLAYNAME, SHGFI_FLAGS, SHGFI_PIDL, SHGFI_SYSICONINDEX, SHGFI_TYPENAME, CSIDL_COMMON_DESKTOPDIRECTORY,
    CSIDL_DESKTOP, CSIDL_DESKTOPDIRECTORY, CSIDL_PROFILE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetParent, GetSystemMetrics, GetWindowRect, IsWindow, SetTimer, SetWindowPos, HWND_TOP,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_FRAMECHANGED, SWP_NOACTIVATE,
};

use crate::app::desktop_app::{
    DesktopApp, IconLoadPhase, IconLoadTask, SendPidl,
};
use crate::app::grid_geometry::slot_from_cell;
use crate::constants::{
    DISPLAY_TOPOLOGY_REFRESH_DEBOUNCE_MS, DISPLAY_TOPOLOGY_REFRESH_TIMER_ID,
};
use crate::display_topology_refresh;
use crate::types::{DesktopItem, GridCell, GridSpan, IconState, OwnedBitmap, Pidl};
use crate::utils::{
    are_explorer_hidden_items_visible, is_visible_by_desktop_icon_settings,
    resolve_desktop_icon_clsid, str_ret_to_string, to_upper_invariant,
    write_diagnostic_log_entry, DiagnosticLogLevel,
};

/// `SFGAO_HIDDEN`.
const SFGAO_HIDDEN: u32 = 0x0008_0000;
/// `SFGAO_NONENUMERATED`.
const SFGAO_NONENUMERATED: u32 = 0x0010_0000;

/// Converts a NUL-terminated wide field.
fn wide_field(value: &[u16]) -> String {
    let len = value.iter().position(|&unit| unit == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..len])
}

/// One cached icon preserved across reloads (`LoadDesktopItems::OldIcon`).
struct OldIcon {
    bitmap: Option<OwnedBitmap>,
    size: windows::Win32::Foundation::SIZE,
    sys_icon_index: i32,
    shortcut_arrow: bool,
    is_shortcut: bool,
    is_application_shortcut: bool,
    icon_state: IconState,
}

#[derive(Default)]
struct DisplayRecord {
    device_name: String,
    monitor: RECT,
    work: RECT,
    flags: u32,
    dpi_x: u32,
    dpi_y: u32,
}

impl DesktopApp {
    /// Legacy `GetStableLayoutKey`.
    #[must_use]
    pub(crate) fn get_stable_layout_key(
        pidl: crate::types::PidlAbsolute,
        parsing_name: &str,
        desktop_icon_clsid: &str,
    ) -> String {
        if !desktop_icon_clsid.is_empty() {
            return to_upper_invariant(desktop_icon_clsid);
        }
        let mut path = [0u16; 260];
        // SAFETY: `pidl` is valid for the call.
        if unsafe { SHGetPathFromIDListW(pidl.cast_const(), &mut path) }.as_bool() {
            let len = path.iter().position(|&c| c == 0).unwrap_or(0);
            if len != 0 {
                return to_upper_invariant(&String::from_utf16_lossy(&path[..len]));
            }
        }
        to_upper_invariant(parsing_name)
    }

    /// Legacy `LoadDesktopItems`.
    pub(crate) fn load_desktop_items(&mut self) {
        let mut old_icon_cache: HashMap<String, OldIcon> = HashMap::new();
        for item in &mut self.items {
            if !item.layout_key.is_empty() {
                if let Some(bitmap) = item.icon_bitmap.take() {
                    old_icon_cache.insert(
                        to_upper_invariant(&item.layout_key),
                        OldIcon {
                            bitmap: Some(bitmap),
                            size: item.icon_bitmap_size,
                            sys_icon_index: item.sys_icon_index,
                            shortcut_arrow: item.shortcut_arrow,
                            is_shortcut: item.is_shortcut,
                            is_application_shortcut: item.is_application_shortcut,
                            icon_state: item.icon_state,
                        },
                    );
                }
            }
        }
        self.items.clear();
        self.item_lookup_cache.borrow_mut().take();
        write_diagnostic_log_entry("LoadItems start", DiagnosticLogLevel::Info);

        // SAFETY: COM call; the returned interface is owned here.
        let desktop_folder = match unsafe { SHGetDesktopFolder() } {
            Ok(folder) => folder,
            Err(_) => {
                write_diagnostic_log_entry("SHGetDesktopFolder FAILED", DiagnosticLogLevel::Error);
                return;
            }
        };
        write_diagnostic_log_entry("DesktopFolder ok", DiagnosticLogLevel::Info);
        self.desktop_folder = Some(desktop_folder.clone());

        // SAFETY: COM call; the returned PIDL is owned here.
        match unsafe { SHGetSpecialFolderLocation(None, CSIDL_DESKTOP as i32) } {
            Ok(raw) if !raw.is_null() => {
                self.desktop_pidl.reset(raw);
            }
            _ => {
                write_diagnostic_log_entry(
                    "SHGetSpecialFolderLocation FAILED",
                    DiagnosticLogLevel::Error,
                );
                return;
            }
        }
        write_diagnostic_log_entry("DesktopPidl ok", DiagnosticLogLevel::Info);

        let mut user_desktop = [0u16; 260];
        let mut common_desktop = [0u16; 260];
        let mut user_profile = [0u16; 260];
        // SAFETY: fixed buffers and well-known CSIDLs.
        unsafe {
            let _ = SHGetSpecialFolderPathW(
                None,
                &mut user_desktop,
                CSIDL_DESKTOPDIRECTORY as i32,
                false,
            );
            let _ = SHGetSpecialFolderPathW(
                None,
                &mut common_desktop,
                CSIDL_COMMON_DESKTOPDIRECTORY as i32,
                false,
            );
            let _ = SHGetSpecialFolderPathW(None, &mut user_profile, CSIDL_PROFILE as i32, false);
        }
        let user_desktop_len = user_desktop.iter().position(|&c| c == 0).unwrap_or(0);
        let common_desktop_len = common_desktop.iter().position(|&c| c == 0).unwrap_or(0);
        let user_desktop_path = String::from_utf16_lossy(&user_desktop[..user_desktop_len]);
        let common_desktop_path = String::from_utf16_lossy(&common_desktop[..common_desktop_len]);
        let user_profile_path = {
            let len = user_profile.iter().position(|&c| c == 0).unwrap_or(0);
            String::from_utf16_lossy(&user_profile[..len])
        };

        let show_hidden_items = are_explorer_hidden_items_visible();
        let mut enum_flags =
            SHCONTF_FOLDERS.0 as u32 | SHCONTF_NONFOLDERS.0 as u32;
        if show_hidden_items {
            enum_flags |= SHCONTF_INCLUDEHIDDEN.0 as u32;
        }

        let mut enumerator: Option<IEnumIDList> = None;
        // SAFETY: out pointer is valid; COM enumeration.
        let enum_result = unsafe {
            desktop_folder.EnumObjects(self.hwnd, enum_flags, &mut enumerator)
        };
        let Some(enumerator) = enumerator.filter(|_| enum_result.is_ok()) else {
            write_diagnostic_log_entry("EnumObjects FAILED", DiagnosticLogLevel::Error);
            return;
        };
        write_diagnostic_log_entry("EnumObjects ok", DiagnosticLogLevel::Info);

        let mut seen_keys = std::collections::HashSet::new();
        let mut count = 0;
        loop {
            let mut child_slot: [*mut windows::Win32::UI::Shell::Common::ITEMIDLIST; 1] =
                [std::ptr::null_mut()];
            let mut fetched = 0u32;
            // SAFETY: one-element output slot.
            let next = unsafe { enumerator.Next(&mut child_slot, Some(&mut fetched)) };
            if !next.is_ok() || child_slot[0].is_null() {
                break;
            }
            let child = child_slot[0];
            // SAFETY: combines the desktop root with the child PIDL.
            let absolute = unsafe {
                ILCombine(
                    Some(self.desktop_pidl.get().cast_const()),
                    Some(child.cast_const()),
                )
            };
            if absolute.is_null() {
                // SAFETY: the child is owned here.
                unsafe { ILFree(Some(child.cast_const())) };
                continue;
            }

            // SAFETY: shell string extraction; child is live.
            let parsing_name =
                str_ret_to_string(&desktop_folder, child.cast_const(), SHGDN_FORPARSING);

            let mut item_path_buffer = [0u16; 260];
            let item_path = if unsafe {
                SHGetPathFromIDListW(absolute.cast_const(), &mut item_path_buffer)
            }
            .as_bool()
            {
                let len = item_path_buffer
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(0);
                if len != 0 {
                    String::from_utf16_lossy(&item_path_buffer[..len])
                } else {
                    String::new()
                }
            } else {
                String::new()
            };

            if crate::shell_item_visibility::is_always_hidden(if item_path.is_empty() {
                &parsing_name
            } else {
                &item_path
            }) {
                // SAFETY: both allocations are owned here.
                unsafe {
                    ILFree(Some(absolute.cast_const()));
                    ILFree(Some(child.cast_const()));
                }
                continue;
            }

            let clsid =
                resolve_desktop_icon_clsid(&parsing_name, &item_path, &user_profile_path);
            let is_desktop_icon = !clsid.is_empty();

            if !is_desktop_icon {
                let mut attrs = SFGAO_HIDDEN | SFGAO_NONENUMERATED;
                let child_refs = [child.cast_const()];
                // SAFETY: attribute query on a live child PIDL.
                if unsafe { desktop_folder.GetAttributesOf(&child_refs, &mut attrs) }.is_ok()
                    && ((attrs & SFGAO_NONENUMERATED) != 0
                        || (!show_hidden_items && (attrs & SFGAO_HIDDEN) != 0))
                {
                        // SAFETY: both allocations are owned here.
                        unsafe {
                            ILFree(Some(absolute.cast_const()));
                            ILFree(Some(child.cast_const()));
                        }
                        continue;
                }
            }

            let mut info = SHFILEINFOW::default();
            // SAFETY: PIDL-based file info query with a writable output.
            unsafe {
                SHGetFileInfoW(
                    windows::core::PCWSTR(absolute as *const u16),
                    FILE_ATTRIBUTE_NORMAL,
                    Some(&mut info),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_FLAGS(
                        SHGFI_PIDL.0
                            | SHGFI_SYSICONINDEX.0
                            | SHGFI_DISPLAYNAME.0
                            | SHGFI_TYPENAME.0,
                    ),
                );
            }

            if !is_visible_by_desktop_icon_settings(&clsid, &self.settings_icon_visibility) {
                // SAFETY: both allocations are owned here.
                unsafe {
                    ILFree(Some(absolute.cast_const()));
                    ILFree(Some(child.cast_const()));
                }
                continue;
            }

            if !is_desktop_icon && !item_path.is_empty() {
                let under_user = item_path.len() > user_desktop_len
                    && item_path
                        .get(..user_desktop_len)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&user_desktop_path))
                    && item_path.as_bytes().get(user_desktop_len) == Some(&b'\\');
                let under_common = item_path.len() > common_desktop_len
                    && item_path
                        .get(..common_desktop_len)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&common_desktop_path))
                    && item_path.as_bytes().get(common_desktop_len) == Some(&b'\\');
                if !under_user && !under_common {
                    // SAFETY: both allocations are owned here.
                    unsafe {
                        ILFree(Some(absolute.cast_const()));
                        ILFree(Some(child.cast_const()));
                    }
                    continue;
                }
            }

            let mut item = DesktopItem::default();
            let layout_key = Self::get_stable_layout_key(absolute, &parsing_name, &clsid);
            item.absolute_pidl = Pidl::new(absolute);
            item.child_pidl = Pidl::new(child);
            item.parsing_name = parsing_name;
            item.desktop_icon_clsid = clsid;
            let display_name = wide_field(&info.szDisplayName);
            item.name = if !display_name.is_empty() {
                display_name
            } else {
                // SAFETY: shell string extraction; child is live.
                str_ret_to_string(
                    &desktop_folder,
                    item.child_pidl.get().cast_const(),
                    SHGDN_NORMAL,
                )
            };
            item.type_name = wide_field(&info.szTypeName);
            item.sys_icon_index = info.iIcon;
            item.layout_key = layout_key;

            let upper_key = to_upper_invariant(&item.layout_key);
            if let Some(old) = old_icon_cache.get_mut(&upper_key) {
                if old.sys_icon_index == item.sys_icon_index {
                    item.icon_bitmap = old.bitmap.take();
                    item.icon_bitmap_size = old.size;
                    item.shortcut_arrow = old.shortcut_arrow;
                    item.is_shortcut = old.is_shortcut;
                    item.is_application_shortcut = old.is_application_shortcut;
                    item.icon_state = old.icon_state;
                    if item.icon_state == IconState::IconReady {
                        // SAFETY: the PIDL is valid for the clone call.
                        let clone = unsafe { ILClone(item.absolute_pidl.get().cast_const()) };
                        self.enqueue_icon_load(IconLoadTask {
                            serial: self.icon_load_serial,
                            request_key: String::new(),
                            layout_key: item.layout_key.clone(),
                            widget_id: String::new(),
                            absolute_pidl: SendPidl::from_pidl(clone),
                            sys_icon_index: item.sys_icon_index,
                            parsing_name: item.parsing_name.clone(),
                            is_desktop_item: true,
                            folder_path: String::new(),
                            phase: IconLoadPhase::Phase2,
                        });
                    }
                    old_icon_cache.remove(&upper_key);
                } else {
                    old_icon_cache.remove(&upper_key);
                    item.icon_state = IconState::Loading;
                    // SAFETY: the PIDL is valid for the clone call.
                    let clone = unsafe { ILClone(item.absolute_pidl.get().cast_const()) };
                    self.enqueue_icon_load(IconLoadTask {
                        serial: self.icon_load_serial,
                        request_key: String::new(),
                        layout_key: item.layout_key.clone(),
                        widget_id: String::new(),
                        absolute_pidl: SendPidl::from_pidl(clone),
                        sys_icon_index: item.sys_icon_index,
                        parsing_name: item.parsing_name.clone(),
                        is_desktop_item: true,
                        folder_path: String::new(),
                        phase: IconLoadPhase::Phase1,
                    });
                }
            } else {
                item.icon_state = IconState::Loading;
                // SAFETY: the PIDL is valid for the clone call.
                let clone = unsafe { ILClone(item.absolute_pidl.get().cast_const()) };
                self.enqueue_icon_load(IconLoadTask {
                    serial: self.icon_load_serial,
                    request_key: String::new(),
                    layout_key: item.layout_key.clone(),
                    widget_id: String::new(),
                    absolute_pidl: SendPidl::from_pidl(clone),
                    sys_icon_index: item.sys_icon_index,
                    parsing_name: item.parsing_name.clone(),
                    is_desktop_item: true,
                    folder_path: String::new(),
                    phase: IconLoadPhase::Phase1,
                });
            }

            if !seen_keys.insert(item.layout_key.clone()) {
                continue;
            }

            if let Some(record) = self.layout_records.get(&item.layout_key) {
                if record.has_grid {
                    item.grid_cell = record.cell.clone();
                    item.grid_span = record.span;
                    item.slot = slot_from_cell(&self.grid_pages, &item.grid_cell);
                } else {
                    item.grid_cell = GridCell::default();
                    item.grid_span = GridSpan::default();
                    item.slot = -1;
                }
            } else {
                item.grid_cell = GridCell::default();
                item.grid_span = GridSpan::default();
                item.slot = -1;
            }

            self.items.push(item);
            count += 1;
        }

        // SAFETY: releases cached icon handles owned by the old generation.
        for old in old_icon_cache.values_mut() {
            old.bitmap.take();
        }

        write_diagnostic_log_entry(
            &format!("Loaded {count} items"),
            DiagnosticLogLevel::Info,
        );
    }

    /// Legacy `CaptureDisplayTopologySignature`.
    #[must_use]
    pub(crate) fn capture_display_topology_signature(&self) -> String {
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, MONITORINFOEXW,
        };
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

        let mut records: Vec<DisplayRecord> = Vec::new();
        unsafe extern "system" fn callback(
            monitor: HMONITOR,
            _hdc: windows::Win32::Graphics::Gdi::HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> windows::core::BOOL {
            let output = &mut *(lparam.0 as *mut Vec<DisplayRecord>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if !GetMonitorInfoW(monitor, (&mut info.monitorInfo) as *mut _ as *mut _).as_bool() {
                return true.into();
            }
            let device = info.szDevice.iter().position(|&c| c == 0).unwrap_or(0);
            let mut record = DisplayRecord {
                device_name: String::from_utf16_lossy(&info.szDevice[..device]),
                monitor: info.monitorInfo.rcMonitor,
                work: info.monitorInfo.rcWork,
                flags: info.monitorInfo.dwFlags,
                ..DisplayRecord::default()
            };
            let _ = GetDpiForMonitor(
                monitor,
                MDT_EFFECTIVE_DPI,
                &mut record.dpi_x,
                &mut record.dpi_y,
            );
            output.push(record);
            true.into()
        }

        // SAFETY: the callback fills `records`, which outlives the call.
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(callback),
                LPARAM((&mut records as *mut Vec<DisplayRecord>) as isize),
            );
        }
        records.sort_by(|a, b| {
            a.device_name
                .to_lowercase()
                .cmp(&b.device_name.to_lowercase())
                .then(a.monitor.left.cmp(&b.monitor.left))
                .then(a.monitor.top.cmp(&b.monitor.top))
                .then(a.monitor.right.cmp(&b.monitor.right))
                .then(a.monitor.bottom.cmp(&b.monitor.bottom))
        });

        // SAFETY: plain system metric queries.
        let (virtual_left, virtual_top, virtual_width, virtual_height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        let mut signature = format!(
            "{virtual_left},{virtual_top},{virtual_width},{virtual_height}"
        );
        for record in &records {
            signature.push('|');
            signature.push_str(&record.device_name);
            signature.push_str(&format!(
                ":{},{},{},{}:{},{},{},{}:{}:{},{}",
                record.monitor.left,
                record.monitor.top,
                record.monitor.right,
                record.monitor.bottom,
                record.work.left,
                record.work.top,
                record.work.right,
                record.work.bottom,
                record.flags,
                record.dpi_x,
                record.dpi_y
            ));
        }
        signature
    }

    /// Legacy `ScheduleDisplayTopologyRefresh`.
    pub(crate) fn schedule_display_topology_refresh(&self) {
        let timer_window = if !self.control_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.control_hwnd)) }.as_bool()
        {
            self.control_hwnd
        } else if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            self.hwnd
        } else {
            HWND::default()
        };
        if !timer_window.0.is_null() {
            // SAFETY: timer belongs to the app's control or overlay window.
            unsafe {
                let _ = SetTimer(
                    Some(timer_window),
                    DISPLAY_TOPOLOGY_REFRESH_TIMER_ID,
                    DISPLAY_TOPOLOGY_REFRESH_DEBOUNCE_MS,
                    None,
                );
            }
        }
    }

    /// Legacy `DesktopWindowNeedsDisplaySynchronization`.
    #[must_use]
    pub(crate) fn desktop_window_needs_display_synchronization(&self) -> bool {
        if !self.custom_desktop_visible
            || self.hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
        {
            return false;
        }
        let mut window_rect = RECT::default();
        // SAFETY: valid window handle.
        if unsafe { GetWindowRect(self.hwnd, &mut window_rect) }.is_err() {
            return true;
        }
        // SAFETY: plain system metric queries.
        let (virtual_left, virtual_top, virtual_width, virtual_height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        if virtual_width <= 0 || virtual_height <= 0 {
            return false;
        }
        window_rect.left != virtual_left
            || window_rect.top != virtual_top
            || window_rect.right != virtual_left + virtual_width
            || window_rect.bottom != virtual_top + virtual_height
    }

    /// Legacy `PollDisplayTopology`.
    pub(crate) fn poll_display_topology(&self) {
        if self.exit_requested {
            return;
        }
        if self.capture_display_topology_signature() != self.display_topology_signature
            || self.desktop_window_needs_display_synchronization()
        {
            self.schedule_display_topology_refresh();
        }
    }

    /// Legacy `RefreshDisplayTopologyIfChanged`.
    pub(crate) fn refresh_display_topology_if_changed(&mut self) {
        if self.exit_requested {
            return;
        }
        let current_signature = self.capture_display_topology_signature();
        let topology_changed = current_signature != self.display_topology_signature;
        let window_bounds_out_of_sync = self.desktop_window_needs_display_synchronization();
        let refresh_action = display_topology_refresh::resolve_action(
            topology_changed,
            self.display_topology_window_sync_pending,
            window_bounds_out_of_sync,
        );
        if refresh_action == display_topology_refresh::Action::None {
            return;
        }
        if self.reloading {
            self.schedule_display_topology_refresh();
            return;
        }

        let mut recreate_expanded_overlay = false;
        if topology_changed {
            // SAFETY: plain system metric queries.
            let (new_virtual_left, new_virtual_top, new_virtual_width, new_virtual_height) = unsafe {
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                )
            };
            if new_virtual_width <= 0 || new_virtual_height <= 0 {
                self.schedule_display_topology_refresh();
                return;
            }

            let previous_bounds = display_topology_refresh::Bounds {
                left: self.virtual_left,
                top: self.virtual_top,
                right: self.virtual_left + self.virtual_width,
                bottom: self.virtual_top + self.virtual_height,
            };
            let current_bounds = display_topology_refresh::Bounds {
                left: new_virtual_left,
                top: new_virtual_top,
                right: new_virtual_left + new_virtual_width,
                bottom: new_virtual_top + new_virtual_height,
            };
            recreate_expanded_overlay = self.custom_desktop_visible
                && !self.hwnd.0.is_null()
                && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
                && display_topology_refresh::extends_beyond(&previous_bounds, &current_bounds);

            self.virtual_left = new_virtual_left;
            self.virtual_top = new_virtual_top;
            self.virtual_width = new_virtual_width;
            self.virtual_height = new_virtual_height;

            self.update_layout_work_area(true);
            self.layout_items();
        }

        if recreate_expanded_overlay {
            // Scheduler deadlines are independent of HWND lifetime; the widget
            // engine re-registers its timers after the host is recreated.
            let previous_window = self.hwnd;
            // SAFETY: tears down the old overlay window.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(previous_window);
            }
            if !unsafe { self.create_desktop_overlay_window() } {
                write_diagnostic_log_entry(
                    "Display topology overlay recreation failed",
                    DiagnosticLogLevel::Error,
                );
                self.schedule_display_topology_refresh();
                return;
            }
            unsafe {
                self.hide_explorer_icons();
                self.update_host_input_ime_position();
            }
        } else if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: valid overlay window.
            let parent = unsafe { GetParent(self.hwnd) }.unwrap_or_default();
            self.updating_display_topology = true;
            if self.custom_desktop_visible
                && !parent.0.is_null()
                && unsafe { IsWindow(Some(parent)) }.as_bool()
            {
                unsafe {
                    self.attach_window_to_desktop_host(parent);
                    self.update_host_input_ime_position();
                }
            } else {
                let mut origin = windows::Win32::Foundation::POINT {
                    x: self.virtual_left,
                    y: self.virtual_top,
                };
                if !parent.0.is_null() && unsafe { IsWindow(Some(parent)) }.as_bool() {
                    // SAFETY: converts screen to parent client coordinates.
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::ScreenToClient(parent, &mut origin)
                    };
                }
                // SAFETY: repositions the overlay window.
                let _ = unsafe {
                    SetWindowPos(
                        self.hwnd,
                        Some(HWND_TOP),
                        origin.x,
                        origin.y,
                        self.virtual_width,
                        self.virtual_height,
                        SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    )
                };
            }
            self.updating_display_topology = false;

            if topology_changed {
                self.dcomp_surface = None;
                self.composition_width = 0;
                self.composition_height = 0;
            }
        }

        if topology_changed {
            self.scheduler.refresh_display_rate();
            self.display_topology_signature = current_signature;

            // Monitor APIs can settle before Explorer has finished resizing and
            // reordering Progman/WorkerW. Run one more native-window-only pass
            // after the debounce interval even though the signature is equal.
            self.display_topology_window_sync_pending = true;
            self.schedule_display_topology_refresh();
        } else {
            self.display_topology_window_sync_pending = false;
        }

        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: invalidates the overlay for repaint.
            let _ = unsafe {
                windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true)
            };
        }
    }
}
