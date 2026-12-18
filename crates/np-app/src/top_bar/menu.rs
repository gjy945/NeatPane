//! Small Win32 popup-menu builder for the top bar context menus.
//!
//! Everything is a real `HMENU` tracked with `TrackPopupMenu`, so submenus,
//! check marks, keyboard navigation and dismissal all behave natively.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, TrackPopupMenu, TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Entry in a `show_bar_menu` popup.
#[derive(Clone, Debug)]
pub enum BarMenuEntry {
    Item {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Submenu {
        label: String,
        items: Vec<BarMenuEntry>,
    },
    Separator,
}

impl BarMenuEntry {
    pub fn item(id: u32, label: impl Into<String>) -> Self {
        Self::Item {
            id,
            label: label.into(),
            checked: false,
            enabled: true,
        }
    }

    pub fn checked(id: u32, label: impl Into<String>, checked: bool) -> Self {
        Self::Item {
            id,
            label: label.into(),
            checked,
            enabled: true,
        }
    }

    pub fn info(label: impl Into<String>) -> Self {
        Self::Item {
            id: 0,
            label: label.into(),
            checked: false,
            enabled: false,
        }
    }

    pub fn submenu(label: impl Into<String>, items: Vec<BarMenuEntry>) -> Self {
        Self::Submenu {
            label: label.into(),
            items,
        }
    }

    pub fn separator() -> Self {
        Self::Separator
    }
}

fn append_entries(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, entries: &[BarMenuEntry]) {
    for entry in entries {
        match entry {
            BarMenuEntry::Item {
                id,
                label,
                checked,
                enabled,
            } => {
                let mut flags = MF_STRING;
                if *checked {
                    flags |= MF_CHECKED;
                }
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                let wide = wide_z(label);
                // SAFETY: appends a NUL-terminated string item to the menu.
                unsafe {
                    let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(wide.as_ptr()));
                }
            }
            BarMenuEntry::Submenu { label, items } => {
                // SAFETY: creates a child popup owned by `menu`.
                let Ok(sub) = (unsafe { CreatePopupMenu() }) else {
                    continue;
                };
                append_entries(sub, items);
                let wide = wide_z(label);
                // SAFETY: attaches the child popup to the parent menu.
                unsafe {
                    let _ = AppendMenuW(
                        menu,
                        MENU_ITEM_FLAGS(MF_POPUP.0),
                        sub.0 as usize,
                        PCWSTR(wide.as_ptr()),
                    );
                }
            }
            BarMenuEntry::Separator => {
                // SAFETY: appends a separator line.
                unsafe {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(std::ptr::null()));
                }
            }
        }
    }
}

/// Shows a popup menu at `screen_point` and returns the selected command id
/// (0 when dismissed without choosing).
pub fn show_bar_menu(hwnd: HWND, screen_point: POINT, entries: &[BarMenuEntry]) -> u32 {
    if entries.is_empty() {
        return 0;
    }
    // SAFETY: creates a temporary popup menu destroyed before returning.
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return 0;
    };
    append_entries(menu, entries);
    // SAFETY: displays the menu and blocks until a choice or dismissal.
    let command = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            screen_point.x,
            screen_point.y,
            Some(0),
            hwnd,
            None,
        )
    };
    // SAFETY: destroys the menu and any attached submenus.
    unsafe {
        let _ = DestroyMenu(menu);
    }
    command.0 as u32
}
