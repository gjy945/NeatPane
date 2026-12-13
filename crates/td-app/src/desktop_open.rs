//! Handles desktop item actions: opening files and persisting moves.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use td_core::{DesktopItem, SavedPlacement};
use td_render::DesktopAction;
use windows::core::{w, PCWSTR};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::layout_store;

/// Builds the action handler for opening and moving desktop items.
pub fn action_handler(
    items: &[DesktopItem],
    placements: Rc<RefCell<Vec<SavedPlacement>>>,
) -> impl FnMut(DesktopAction) + 'static {
    let sources: HashMap<String, String> = items
        .iter()
        .map(|item| (item.id.clone(), item.source.clone()))
        .collect();

    move |action| match action {
        DesktopAction::Open { id } => {
            if let Some(source) = sources.get(&id) {
                open(source);
            }
        }
        DesktopAction::MoveItem {
            id,
            monitor_id,
            cell,
        } => {
            let mut placements = placements.borrow_mut();
            if let Some(placement) = placements
                .iter_mut()
                .find(|placement| placement.item_id == id)
            {
                placement.monitor_id = monitor_id;
                placement.cell = cell;
            } else {
                placements.push(SavedPlacement {
                    item_id: id,
                    monitor_id,
                    cell,
                });
            }
            layout_store::save(&placements[..]);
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
