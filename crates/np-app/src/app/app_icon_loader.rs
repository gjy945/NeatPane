//! Port of the legacy `src/app/app_icon_loader.cpp`.
//!
//! Asynchronous icon-loading lifecycle.

use std::ffi::c_void;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, SIZE};
use windows::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, BITMAP, HBITMAP, HGDIOBJ};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    ILClone, ILFree, IShellLinkW, SHGetNameFromIDList, SHGetPathFromIDListW,
    SHParseDisplayName, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::{
    PeekMessageW, PostMessageW, MSG, PM_NOREMOVE,
};

use crate::app::desktop_app::{
    DesktopApp, IconLoadPhase, IconLoadResult, IconLoadTask, SendPidl,
};
use crate::constants::{ICON_LOADED_MESSAGE, TRANSPARENT_KEY};
use crate::shortcut_application_rules as shortcut_rules;
use crate::utils::get_high_resolution_shell_icon_bitmap;

/// Clamps dark low-alpha pixels to the color key, matching the legacy helper.
fn clamp_alpha_to_color_key(bitmap: HBITMAP, _key: u32) {
    if bitmap.is_invalid() {
        return;
    }
    let mut info = BITMAP::default();
    // SAFETY: `info` is a writable BITMAP buffer.
    let copied = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut info as *mut BITMAP).cast::<c_void>()),
        )
    };
    if copied == 0 || info.bmBitsPixel != 32 || info.bmBits.is_null() {
        return;
    }
    let width = info.bmWidth;
    let height = info.bmHeight.abs();
    if width <= 0 || height <= 0 {
        return;
    }
    let count = width as usize * height as usize;
    // SAFETY: the DIB owns `width * height` BGRA pixels.
    let pixels = unsafe { std::slice::from_raw_parts_mut(info.bmBits.cast::<u32>(), count) };
    for pixel in pixels {
        let alpha = (*pixel >> 24) & 0xff;
        let red = (*pixel >> 16) & 0xff;
        let green = (*pixel >> 8) & 0xff;
        let blue = *pixel & 0xff;
        if alpha < 250 && red + green + blue < 150 {
            *pixel = 0;
        }
    }
}

/// `CLSID_ShellLink`.
const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

fn wide_z(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn z_len(value: &[u16]) -> usize {
    value.iter().position(|&c| c == 0).unwrap_or(value.len())
}

/// Legacy `IsApplicationsShellLinkTarget` without the property-store probes.
fn is_applications_shell_link_target(shell_link: &IShellLinkW) -> bool {
    let mut resolved = vec![0u16; 32768];
    // SAFETY: COM call with a writable buffer.
    let _ = unsafe { shell_link.GetPath(&mut resolved, std::ptr::null_mut(), 0) };
    let mut arguments = vec![0u16; 32768];
    // SAFETY: COM call with a writable buffer.
    let _ = unsafe { shell_link.GetArguments(&mut arguments) };
    let resolved = &resolved[..z_len(&resolved)];
    let arguments = &arguments[..z_len(&arguments)];

    let mut applications_pidl_target = false;
    // SAFETY: the returned PIDL is owned here and freed below.
    if let Ok(raw) = unsafe { shell_link.GetIDList() } {
        if !raw.is_null() {
            for kind in [
                SIGDN_DESKTOPABSOLUTEPARSING,
                SIGDN_PARENTRELATIVEPARSING,
                SIGDN_NORMALDISPLAY,
            ] {
                // SAFETY: `raw` is a valid PIDL.
                if let Ok(name) = unsafe { SHGetNameFromIDList(raw, kind) } {
                    if !name.is_null() {
                        let text = unsafe { name.to_string() }.unwrap_or_default();
                        let wide = wide_z(&text);
                        applications_pidl_target =
                            shortcut_rules::looks_like_applications_parsing_name(&wide);
                        // SAFETY: `name` is a CoTaskMem allocation.
                        unsafe {
                            windows::Win32::System::Com::CoTaskMemFree(Some(
                                name.0.cast::<c_void>(),
                            ));
                        }
                    }
                }
                if applications_pidl_target {
                    break;
                }
            }
            // SAFETY: `raw` is owned by this function.
            unsafe { ILFree(Some(raw.cast_const())) };
        }
    }

    shortcut_rules::is_applications_shell_link_target(
        resolved,
        arguments,
        &[],
        &[],
        applications_pidl_target,
    )
}

/// Phase-1 shortcut metadata inference.
fn detect_shortcut(task: &IconLoadTask) -> (bool, bool) {
    let parsing = wide_z(&task.parsing_name);
    let is_lnk = shortcut_rules::has_extension(&parsing, &wide_z(".lnk"));
    let is_url = shortcut_rules::has_extension(&parsing, &wide_z(".url"));
    let is_shortcut = is_lnk || is_url;
    let mut is_application_shortcut = false;
    if is_lnk {
        let pidl = task.absolute_pidl.get();
        let mut path = [0u16; 260];
        // SAFETY: `pidl` is valid for the call.
        if unsafe { SHGetPathFromIDListW(pidl, &mut path) }.as_bool() {
            // SAFETY: `path` contains a NUL-terminated string.
            let shell_link: windows::core::Result<IShellLinkW> = unsafe {
                CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
            };
            if let Ok(shell_link) = shell_link {
                let persist: windows::core::Result<IPersistFile> = windows::core::Interface::cast(&shell_link);
                if let Ok(persist) = persist {
                    let wide_path = PCWSTR(path.as_ptr());
                    // SAFETY: COM call on a live interface.
                    if unsafe { persist.Load(wide_path, STGM_READ) }.is_ok() {
                        if is_applications_shell_link_target(&shell_link) {
                            is_application_shortcut = true;
                        } else {
                            let mut target = vec![0u16; 32768];
                            // SAFETY: COM call with a writable buffer.
                            let _ = unsafe {
                                shell_link.GetPath(&mut target, std::ptr::null_mut(), 0)
                            };
                            let target = &target[..z_len(&target)];
                            is_application_shortcut = shortcut_rules::has_extension(
                                target,
                                &wide_z(".exe"),
                            );
                        }
                    }
                }
            }
        }
    } else if is_url {
        let mut url = vec![0u16; 32768];
        // SAFETY: reads a string from the shortcut INI file.
        let length = unsafe {
            windows::Win32::System::WindowsProgramming::GetPrivateProfileStringW(
                windows::core::w!("InternetShortcut"),
                windows::core::w!("URL"),
                windows::core::w!(""),
                Some(&mut url),
                windows::core::PCWSTR(wide_z(&task.parsing_name).as_ptr()),
            )
        };
        let url = &url[..length as usize];
        is_application_shortcut = shortcut_rules::is_steam_application_url(url);
    }
    (is_shortcut, is_application_shortcut)
}

impl DesktopApp {
    /// Legacy `StartIconLoader`.
    pub(crate) fn start_icon_loader(&mut self) {
        let shared = self.icon_loader.clone();
        {
            let (state, _) = &*shared;
            if let Ok(mut inner) = state.lock() {
                inner.running = true;
                inner.hwnd = self.hwnd.0 as usize;
            }
        }
        self.icon_loader_thread = Some(std::thread::spawn(move || {
            // SAFETY: the worker owns its COM apartment for its lifetime.
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let mut message = MSG::default();
            // SAFETY: creates the thread message queue and inspects it.
            unsafe {
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            }
            loop {
                let task = {
                    let (state, cv) = &*shared;
                    let Ok(mut inner) = state.lock() else {
                        break;
                    };
                    let task = loop {
                        if !inner.running {
                            break None;
                        }
                        if let Some(task) = inner.queue.pop_front() {
                            break Some(task);
                        }
                        inner = match cv.wait(inner) {
                            Ok(guard) => guard,
                            Err(error) => error.into_inner(),
                        };
                    };
                    match task {
                        Some(task) => task,
                        None => break,
                    }
                };

                let worker_target = {
                    let (state, _) = &*shared;
                    state.lock().map(|inner| inner.hwnd).unwrap_or(0)
                };
                let target = HWND(target_as_ptr(worker_target));

                if task.absolute_pidl.get().is_null() {
                    let (state, _) = &*shared;
                    if let Ok(mut inner) = state.lock() {
                        inner.pending_keys.remove(&task.request_key);
                    }
                    continue;
                }

                let mut bitmap_size = SIZE::default();
                let mut bitmap = get_high_resolution_shell_icon_bitmap(
                    task.absolute_pidl.get().cast_const(),
                    task.sys_icon_index,
                    task.phase == IconLoadPhase::Phase2,
                )
                .map(|(bitmap, size)| {
                    bitmap_size = size;
                    bitmap
                });
                if task.phase == IconLoadPhase::Phase1 {
                    if let Some(bitmap) = bitmap {
                        clamp_alpha_to_color_key(bitmap, TRANSPARENT_KEY);
                    }
                }

                let (is_shortcut, is_application_shortcut) = if task.phase
                    == IconLoadPhase::Phase1
                {
                    detect_shortcut(&task)
                } else {
                    (false, false)
                };

                if bitmap.is_some() || task.phase == IconLoadPhase::Phase2 {
                    let result = Box::new(IconLoadResult {
                        serial: task.serial,
                        request_key: task.request_key.clone(),
                        layout_key: task.layout_key.clone(),
                        widget_id: task.widget_id.clone(),
                        bitmap: bitmap.take(),
                        bitmap_size,
                        is_shortcut,
                        is_application_shortcut,
                        shortcut_arrow: is_shortcut && !is_application_shortcut,
                        phase: task.phase,
                        is_desktop_item: task.is_desktop_item,
                        folder_path: task.folder_path.clone(),
                    });
                    let raw = Box::into_raw(result);
                    // SAFETY: ownership of `raw` moves to the UI thread.
                    let posted = unsafe {
                        PostMessageW(
                            Some(target),
                            ICON_LOADED_MESSAGE,
                            windows::Win32::Foundation::WPARAM(0),
                            LPARAM(raw.cast::<c_void>() as isize),
                        )
                    };
                    if posted.is_err() {
                        // SAFETY: the message was not queued, reclaim it.
                        let result = unsafe { Box::from_raw(raw) };
                        {
                            let (state, _) = &*shared;
                            if let Ok(mut inner) = state.lock() {
                                inner.pending_keys.remove(&result.request_key);
                            }
                        }
                        if let Some(bitmap) = result.bitmap {
                            // SAFETY: the bitmap is owned here.
                            unsafe { let _ = DeleteObject(bitmap.into()); }
                        }
                    }
                } else {
                    let (state, _) = &*shared;
                    if let Ok(mut inner) = state.lock() {
                        inner.pending_keys.remove(&task.request_key);
                    }
                }
            }
            // SAFETY: balances CoInitializeEx.
            unsafe { CoUninitialize() };
        }));
    }

    /// Applies a phase-1/phase-2 icon result to the Dock folder popup or to
    /// the widget with the matching id.
    fn apply_folder_icon_result_for_widget_index(
        &mut self,
        result: &mut IconLoadResult,
        widget_index: usize,
    ) -> bool {
        if widget_index >= self.widgets.len()
            || self.widgets[widget_index].widget_type
                != crate::types::DesktopWidgetType::FolderMapping
            || self.widgets[widget_index].id != result.widget_id
            || self.widgets[widget_index].source_folder_path.is_empty()
        {
            return false;
        }
        let widget_ptr =
            &mut self.widgets[widget_index] as *mut crate::types::DesktopWidget;
        // SAFETY: the pointer targets the widget just indexed.
        self.apply_folder_icon_result_to_ptr(result, widget_ptr, false)
    }

    fn apply_folder_icon_result(&mut self, result: &mut IconLoadResult, popup: bool) -> bool {
        if !popup {
            return false;
        }
        let widget_ptr =
            &mut *self.dock_folder_popup_widget as *mut crate::types::DesktopWidget;
        self.apply_folder_icon_result_to_ptr(result, widget_ptr, true)
    }

    fn apply_folder_icon_result_to_ptr(
        &mut self,
        result: &mut IconLoadResult,
        widget_ptr: *mut crate::types::DesktopWidget,
        popup: bool,
    ) -> bool {
        // SAFETY: the widget pointer stays valid for this UI-thread call.
        let widget = unsafe { &mut *widget_ptr };
        if widget.id != result.widget_id || widget.source_folder_path.is_empty() {
            return false;
        }
        let widget_id = widget.id.clone();
        let target_path = crate::utils::to_upper_invariant(&result.folder_path);
        let mut matched = false;
        let mut phase2_pending: Option<(String, i32, String)> = None;
        for entry in &mut widget.folder_entries {
            if crate::utils::to_upper_invariant(&entry.full_path) != target_path {
                continue;
            }
            if let Some(bitmap) = result.bitmap.take() {
                entry.icon_bitmap = Some(crate::types::OwnedBitmap::new(bitmap));
                entry.icon_bitmap_size = result.bitmap_size;
            }
            matched = true;
            if result.phase == IconLoadPhase::Phase1 {
                entry.icon_state = crate::types::IconState::IconReady;
                entry.shortcut_arrow = result.shortcut_arrow;
                entry.is_shortcut = result.is_shortcut;
                entry.is_application_shortcut = result.is_application_shortcut;
                phase2_pending = Some((
                    entry.full_path.clone(),
                    entry.sys_icon_index,
                    entry.name.clone(),
                ));
            } else {
                entry.icon_state = crate::types::IconState::FullQuality;
            }
            break;
        }
        if !matched {
            return false;
        }
        if let Some((folder_path, sys_icon_index, parsing_name)) = phase2_pending {
            let wide = wide_z(&folder_path);
            let mut pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST =
                std::ptr::null_mut();
            // SAFETY: valid path; the returned PIDL is owned by the task.
            let parsed = unsafe {
                SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)
            };
            if parsed.is_ok() && !pidl.is_null() {
                self.enqueue_icon_load(IconLoadTask {
                    serial: result.serial,
                    request_key: String::new(),
                    layout_key: String::new(),
                    widget_id,
                    absolute_pidl: SendPidl::from_pidl(pidl),
                    sys_icon_index,
                    parsing_name,
                    is_desktop_item: false,
                    folder_path,
                    phase: IconLoadPhase::Phase2,
                });
            }
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    None,
                    false,
                );
            }
        }
        if popup {
            self.invalidate_drag_static_scene();
            self.invalidate_floating_dock_window(false);
        }
        true
    }

    /// Legacy `StopIconLoader`.
    pub(crate) fn stop_icon_loader(&mut self) {
        {
            let (state, cv) = &*self.icon_loader;
            if let Ok(mut inner) = state.lock() {
                inner.running = false;
                inner.queue.clear();
                inner.pending_keys.clear();
            }
            cv.notify_all();
        }
        if let Some(thread) = self.icon_loader_thread.take() {
            let _ = thread.join();
        }
        if !self.hwnd.0.is_null() {
            let mut message = MSG::default();
            // SAFETY: drains queued icon results owned by this thread.
            while unsafe {
                PeekMessageW(
                    &mut message,
                    Some(self.hwnd),
                    ICON_LOADED_MESSAGE,
                    ICON_LOADED_MESSAGE,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
            }
            .as_bool()
            {
                if message.lParam.0 != 0 {
                    // SAFETY: the worker allocated this result box.
                    let result = unsafe {
                        Box::from_raw(message.lParam.0 as usize as *mut IconLoadResult)
                    };
                    if let Some(bitmap) = result.bitmap {
                        // SAFETY: the bitmap is owned here.
                        unsafe { let _ = DeleteObject(bitmap.into()); }
                    }
                }
            }
        }
    }

    /// Legacy `BeginIconLoadGeneration`.
    pub(crate) fn begin_icon_load_generation(&mut self) {
        {
            let (state, _) = &*self.icon_loader;
            if let Ok(mut inner) = state.lock() {
                self.icon_load_serial += 1;
                inner.queue.clear();
                inner.pending_keys.clear();
            }
        }
    }

    /// Legacy `EnqueueIconLoad`.
    pub(crate) fn enqueue_icon_load(&self, mut task: IconLoadTask) {
        if task.request_key.is_empty() {
            let identity = if task.is_desktop_item {
                &task.layout_key
            } else {
                &task.folder_path
            };
            task.request_key = format!(
                "{}\n{}\n{}\n{}\n{}",
                task.serial,
                if task.is_desktop_item { "D" } else { "F" },
                task.widget_id,
                crate::utils::to_upper_invariant(identity),
                if task.phase == IconLoadPhase::Phase1 {
                    "1"
                } else {
                    "2"
                }
            );
        }
        let (state, cv) = &*self.icon_loader;
        if let Ok(mut inner) = state.lock() {
            if !inner.pending_keys.insert(task.request_key.clone()) {
                return;
            }
            inner.queue.push_back(task);
        }
        cv.notify_one();
    }

    /// Legacy `OnIconLoaded`.
    pub(crate) fn on_icon_loaded(&mut self, lparam: LPARAM) {
        if lparam.0 == 0 {
            return;
        }
        // SAFETY: the worker posted an owned `IconLoadResult` box.
        let mut result = unsafe { Box::from_raw(lparam.0 as usize as *mut IconLoadResult) };
        {
            let (state, _) = &*self.icon_loader;
            if let Ok(mut inner) = state.lock() {
                inner.pending_keys.remove(&result.request_key);
            }
        }
        if result.serial != self.icon_load_serial {
            if let Some(bitmap) = result.bitmap.take() {
                // SAFETY: the bitmap is owned here.
                unsafe { let _ = DeleteObject(bitmap.into()); }
            }
            return;
        }
        if result.is_desktop_item {
            let target_key = crate::utils::to_upper_invariant(&result.layout_key);
            let mut phase2_pidl = None;
            let mut phase2_meta = None;
            for item in &mut self.items {
                if crate::utils::to_upper_invariant(&item.layout_key) == target_key {
                    if let Some(bitmap) = result.bitmap.take() {
                        item.icon_bitmap = Some(crate::types::OwnedBitmap::new(bitmap));
                        item.icon_bitmap_size = result.bitmap_size;
                    }
                    if result.phase == IconLoadPhase::Phase1 {
                        item.icon_state = crate::types::IconState::IconReady;
                        item.shortcut_arrow = result.shortcut_arrow;
                        item.is_shortcut = result.is_shortcut;
                        item.is_application_shortcut = result.is_application_shortcut;
                        phase2_pidl = Some(item.absolute_pidl.get());
                        phase2_meta = Some((
                            item.layout_key.clone(),
                            item.sys_icon_index,
                            item.parsing_name.clone(),
                        ));
                    } else {
                        item.icon_state = crate::types::IconState::FullQuality;
                    }
                    break;
                }
            }
            if let (Some(pidl), Some((layout_key, sys_icon_index, parsing_name))) =
                (phase2_pidl, phase2_meta)
            {
                // SAFETY: the PIDL is valid for the clone call.
                let clone = unsafe { ILClone(pidl.cast_const()) };
                self.enqueue_icon_load(IconLoadTask {
                    serial: result.serial,
                    request_key: String::new(),
                    layout_key,
                    widget_id: String::new(),
                    absolute_pidl: SendPidl::from_pidl(clone),
                    sys_icon_index,
                    parsing_name,
                    is_desktop_item: true,
                    folder_path: String::new(),
                    phase: IconLoadPhase::Phase2,
                });
            }
        } else {
            let popup_matched = self.dock_folder_popup_open
                && result.widget_id == crate::constants::DOCK_FOLDER_POPUP_WIDGET_ID
                && self.apply_folder_icon_result(&mut result, true);
            if !popup_matched {
                for widget_index in 0..self.widgets.len() {
                    if self.widgets[widget_index].widget_type
                        != crate::types::DesktopWidgetType::FolderMapping
                    {
                        continue;
                    }
                    if self.apply_folder_icon_result_for_widget_index(&mut result, widget_index) {
                        break;
                    }
                }
            }
        }
        if let Some(bitmap) = result.bitmap {
            // SAFETY: the bitmap is owned here.
            unsafe { let _ = DeleteObject(bitmap.into()); }
        }
    }
}

fn target_as_ptr(value: usize) -> *mut c_void {
    value as *mut c_void
}
