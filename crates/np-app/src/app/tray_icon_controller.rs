//! Port of the legacy `src/app/tray_icon_controller.h` / `src/app/tray_icon_controller.cpp`.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetSystemMetrics, IsWindow, LoadImageW, HICON, IMAGE_FLAGS, IMAGE_ICON,
    SM_CXSMICON, SM_CYSMICON, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
};

use crate::constants::{TRAY_CALLBACK_MESSAGE, TRAY_ICON_ID};
use crate::resource::IDI_APPICON_SMALL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCallbackAction {
    None,
    ShowContextMenu,
    ReloadItems,
}

/// Owns the Windows notification icon and its resource lifetime.
#[derive(Debug, Default)]
pub struct TrayIconController {
    icon: Option<HICON>,
    owner: Option<HWND>,
    added: bool,
}

impl TrayIconController {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, owner: HWND, force: bool) -> bool {
        if owner.0.is_null() || !unsafe { IsWindow(Some(owner)) }.as_bool() {
            return false;
        }
        if self.added && !force {
            return true;
        }

        if force {
            self.remove(owner);
        }

        if self.icon.is_none() {
            // SAFETY: `IDI_APPICON_SMALL` is an integer resource identifier in the module image.
            let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok();
            let instance = module.map(|module| HINSTANCE(module.0));
            // SAFETY: all arguments follow `LoadImageW`'s documented contract.
            let loaded = unsafe {
                LoadImageW(
                    instance,
                    PCWSTR(IDI_APPICON_SMALL as usize as *const u16),
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXSMICON),
                    GetSystemMetrics(SM_CYSMICON),
                    IMAGE_FLAGS(0),
                )
            };
            if let Ok(handle) = loaded {
                self.icon = Some(HICON(handle.0));
            }
        }

        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: owner,
            uID: TRAY_ICON_ID as u32,
            // NIF_SHOWTIP: under NOTIFYICON_VERSION_4 tooltip text must be
            // requested explicitly or Win11 never sends NIN_POPUPOPEN.
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: TRAY_CALLBACK_MESSAGE,
            hIcon: self.icon.unwrap_or_default(),
            ..NOTIFYICONDATAW::default()
        };
        write_wide_z(&mut data.szTip, "NeatPane");
        // SAFETY: `data` is a valid NOTIFYICONDATAW for the duration of the call.
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
            return false;
        }

        self.added = true;
        self.owner = Some(owner);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: `data` is a valid NOTIFYICONDATAW for the duration of the call.
        let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) };
        true
    }

    pub fn remove(&mut self, fallback_owner: HWND) {
        if !self.added {
            return;
        }
        let owner = self.owner.unwrap_or(fallback_owner);
        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: owner,
            uID: TRAY_ICON_ID as u32,
            ..NOTIFYICONDATAW::default()
        };
        // SAFETY: `data` is a valid NOTIFYICONDATAW for the duration of the call.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
        self.added = false;
        self.owner = None;
    }

    pub fn show_balloon(&mut self, owner: HWND, title: &str, message: &str) -> bool {
        if owner.0.is_null() || !unsafe { IsWindow(Some(owner)) }.as_bool() || !self.add(owner, false) {
            return false;
        }

        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.owner.unwrap_or(owner),
            uID: TRAY_ICON_ID as u32,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..NOTIFYICONDATAW::default()
        };
        write_wide_truncate(&mut data.szInfoTitle, title);
        write_wide_truncate(&mut data.szInfo, message);
        data.Anonymous.uTimeout = 10000;
        // SAFETY: `data` is a valid NOTIFYICONDATAW for the duration of the call.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool()
    }

    #[must_use]
    pub fn is_added(&self) -> bool {
        self.added
    }

    #[must_use]
    pub fn classify_callback(value: LPARAM) -> TrayCallbackAction {
        let low_word = (value.0 as u32) & 0xFFFF;
        match low_word {
            value if value == WM_CONTEXTMENU || value == WM_RBUTTONUP => {
                TrayCallbackAction::ShowContextMenu
            }
            value if value == WM_LBUTTONDBLCLK => TrayCallbackAction::ReloadItems,
            _ => TrayCallbackAction::None,
        }
    }
}

impl Drop for TrayIconController {
    fn drop(&mut self) {
        self.remove(HWND::default());
        if let Some(icon) = self.icon.take() {
            // SAFETY: the icon was created by `LoadImageW` and is owned here.
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

fn write_wide_z(buffer: &mut [u16], text: &str) {
    buffer.fill(0);
    for (slot, unit) in buffer.iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

fn write_wide_truncate(buffer: &mut [u16], text: &str) {
    buffer.fill(0);
    if buffer.is_empty() {
        return;
    }
    let limit = buffer.len().saturating_sub(1);
    for (slot, unit) in buffer.iter_mut().take(limit).zip(text.encode_utf16()) {
        *slot = unit;
    }
}

// Keep `HANDLE` referenced for callers converting raw icon handles.
const _: fn(HANDLE) = |_| {};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callbacks_are_classified_by_low_word() {
        assert_eq!(
            TrayIconController::classify_callback(LPARAM(WM_CONTEXTMENU as isize)),
            TrayCallbackAction::ShowContextMenu
        );
        assert_eq!(
            TrayIconController::classify_callback(LPARAM(WM_RBUTTONUP as isize)),
            TrayCallbackAction::ShowContextMenu
        );
        assert_eq!(
            TrayIconController::classify_callback(LPARAM(WM_LBUTTONDBLCLK as isize)),
            TrayCallbackAction::ReloadItems
        );
        assert_eq!(
            TrayIconController::classify_callback(LPARAM(0x7FFF_0002)),
            TrayCallbackAction::None
        );
    }

    #[test]
    fn wide_buffer_helpers_terminate() {
        let mut z = [1u16; 8];
        write_wide_z(&mut z, "NeatPane");
        assert_eq!(&z[..8], &[78, 101, 97, 116, 80, 97, 110, 101]);
        let mut trunc = [1u16; 5];
        write_wide_truncate(&mut trunc, "abcdef");
        assert_eq!(&trunc[..], &[97, 98, 99, 100, 0]);
    }
}
