//! Notification-area icon for the desktop session.

use std::cell::RefCell;
use std::mem::size_of;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    NOTIFY_ICON_DATA_FLAGS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, TrackPopupMenu, HICON, IDI_APPLICATION, MF_SEPARATOR, MF_STRING,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CONTEXTMENU,
    WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW,
};

const TRAY_UID: u32 = 1;
const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 10;
/// Posted to the tray window when the user asks for settings.
pub(crate) const TRAY_SETTINGS_MESSAGE: u32 = WM_APP + 11;
const TRAY_SETTINGS: usize = 1;
const TRAY_EXIT: usize = 2;
const TRAY_TIP: &str = "清序桌面 · NeatPane";

struct TrayState {
    icon: HICON,
    taskbar_created: u32,
}

thread_local! {
    static TRAY: RefCell<Option<TrayState>> = const { RefCell::new(None) };
}

/// Owns the hidden tray window and its notification-area icon.
pub(crate) struct TrayIcon {
    hwnd: HWND,
}

impl TrayIcon {
    /// Creates the tray icon; returns `None` when the shell is unavailable.
    pub(crate) fn create() -> Option<Self> {
        // SAFETY: the window class and icon are created on this thread and the
        // window is destroyed in `Drop`.
        unsafe {
            let instance = GetModuleHandleW(None).ok()?;
            let class = w!("NeatPaneTrayWindow");
            let class_info = WNDCLASSW {
                lpfnWndProc: Some(tray_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&class_info);

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("NeatPane"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .ok()?;
            let icon = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            TRAY.with(|tray| {
                *tray.borrow_mut() = Some(TrayState {
                    icon,
                    taskbar_created,
                });
            });

            let _ = Shell_NotifyIconW(NIM_ADD, &notify_data(hwnd, icon));
            Some(Self { hwnd })
        }
    }

    /// Hidden window that receives the tray callback.
    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        // SAFETY: removes the icon and destroys the window owned by this
        // thread. The shell ignores a delete for an icon that was never added.
        unsafe {
            let data = notify_data(self.hwnd, HICON::default());
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = DestroyWindow(self.hwnd);
        }
        TRAY.with(|tray| {
            *tray.borrow_mut() = None;
        });
    }
}

fn notify_data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let flags = NOTIFY_ICON_DATA_FLAGS(NIF_MESSAGE.0 | NIF_ICON.0 | NIF_TIP.0);
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: flags,
        uCallbackMessage: TRAY_CALLBACK_MESSAGE,
        hIcon: icon,
        ..Default::default()
    };
    let tip: Vec<u16> = TRAY_TIP.encode_utf16().collect();
    let count = tip.len().min(data.szTip.len() - 1);
    data.szTip[..count].copy_from_slice(&tip[..count]);
    data
}

unsafe extern "system" fn tray_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = TRAY.with(|tray| {
        tray.borrow()
            .as_ref()
            .map_or(0, |state| state.taskbar_created)
    });
    if taskbar_created != 0 && message == taskbar_created {
        // Explorer restarted and recreated the notification area.
        let icon = TRAY.with(|tray| tray.borrow().as_ref().map(|state| state.icon));
        if let Some(icon) = icon {
            // SAFETY: re-adds this tray icon after the taskbar was recreated.
            let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &notify_data(hwnd, icon)) };
        }
        return LRESULT(0);
    }

    match message {
        TRAY_CALLBACK_MESSAGE => {
            match lparam.0 as u32 & 0xFFFF {
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    // SAFETY: the menu and window are owned by this thread.
                    unsafe { show_menu(hwnd) };
                }
                WM_LBUTTONDBLCLK => {
                    // SAFETY: posts to a live window on this thread.
                    unsafe {
                        let _ =
                            PostMessageW(Some(hwnd), TRAY_SETTINGS_MESSAGE, WPARAM(0), LPARAM(0));
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        // SAFETY: forwards unhandled messages to the default procedure.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe fn show_menu(hwnd: HWND) {
    // SAFETY: menu APIs are balanced below; the window is live.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, TRAY_SETTINGS, w!("设置 / Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, TRAY_EXIT, w!("退出 NeatPane / Exit"));

        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
        .0 as usize;
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), 0, WPARAM(0), LPARAM(0));

        match command {
            TRAY_SETTINGS => {
                let _ = PostMessageW(Some(hwnd), TRAY_SETTINGS_MESSAGE, WPARAM(0), LPARAM(0));
            }
            TRAY_EXIT => PostQuitMessage(0),
            _ => {}
        }
    }
}
