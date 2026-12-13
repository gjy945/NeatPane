//! Opens desktop items through the Windows shell.

use std::collections::HashMap;

use td_core::DesktopItem;
use windows::core::{w, PCWSTR};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Builds the action handler that opens an item by its id.
pub fn action_handler(items: &[DesktopItem]) -> impl Fn(td_render::DesktopAction) + 'static {
    let sources: HashMap<String, String> = items
        .iter()
        .map(|item| (item.id.clone(), item.source.clone()))
        .collect();

    move |action| match action {
        td_render::DesktopAction::Open { id } => {
            if let Some(source) = sources.get(&id) {
                open(source);
            }
        }
    }
}

fn open(source: &str) {
    let path: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated and stays alive for the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}
