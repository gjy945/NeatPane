//! Command-line quick search over desktop items, Start-menu apps and Everything.

use std::collections::HashSet;

use td_core::ItemKind;
use td_search::{
    scan_start_menu, start_menu_roots, EverythingCli, SearchEntry, SearchIndex, SearchKind,
};

use crate::desktop_items;

/// Runs one query and prints ranked results, one per line.
pub fn run(query: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut entries = Vec::new();
    for item in desktop_items::enumerate_desktop_items() {
        let kind = match item.kind {
            ItemKind::Folder => SearchKind::Folder,
            ItemKind::Shortcut => SearchKind::Shortcut,
            ItemKind::File => SearchKind::File,
            ItemKind::Other => SearchKind::Other,
        };
        entries.push(SearchEntry {
            title: item.name,
            path: item.source,
            kind,
        });
    }
    for app in scan_start_menu(&start_menu_roots()) {
        entries.push(SearchEntry {
            title: app.name,
            path: app.target.to_string_lossy().into_owned(),
            kind: SearchKind::App,
        });
    }
    if let Some(everything) = EverythingCli::locate() {
        if let Ok(results) = everything.search(query, 15) {
            entries.extend(results);
        }
    }

    let mut seen = HashSet::new();
    entries.retain(|entry| seen.insert(entry.path.to_lowercase()));

    let index = SearchIndex::new(entries);
    let hits = index.search(query, 20);
    if hits.is_empty() {
        println!("no results for {query}");
        return Ok(());
    }
    for hit in hits {
        println!(
            "{}\t{}\t{}",
            hit.entry.kind.label(),
            hit.entry.title,
            hit.entry.path
        );
    }
    Ok(())
}
