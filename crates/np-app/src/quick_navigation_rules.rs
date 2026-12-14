//! Port of the legacy `src/quick_navigation_rules.h`.

use std::collections::HashMap;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{IsRectEmpty, PtInRect};

use crate::menu_fluent_glyphs as glyphs;
use crate::name_pinyin::build_name_pinyin_full_key;
use crate::navigation_settings::QuickNavigationDesktopViewMode;

pub fn next_quick_navigation_desktop_view_mode(
    mode: QuickNavigationDesktopViewMode,
) -> QuickNavigationDesktopViewMode {
    match mode {
        QuickNavigationDesktopViewMode::Tile => QuickNavigationDesktopViewMode::Source,
        QuickNavigationDesktopViewMode::Source => QuickNavigationDesktopViewMode::Initial,
        QuickNavigationDesktopViewMode::Initial => QuickNavigationDesktopViewMode::Tile,
    }
}

pub fn quick_navigation_desktop_view_mode_glyph(
    mode: QuickNavigationDesktopViewMode,
) -> &'static str {
    match mode {
        QuickNavigationDesktopViewMode::Source => glyphs::K_QUICK_NAVIGATION_SOURCE_VIEW,
        QuickNavigationDesktopViewMode::Initial => glyphs::K_QUICK_NAVIGATION_INITIAL_VIEW,
        QuickNavigationDesktopViewMode::Tile => glyphs::K_QUICK_NAVIGATION_TILE_VIEW,
    }
}

pub fn tab_strip_label_start(tabs_left: i32, mode_button_visible: bool, button_width: i32, gap: i32) -> i32 {
    tabs_left
        + if mode_button_visible {
            button_width.max(0) + gap.max(0)
        } else {
            0
        }
}

pub fn initial_jump_bucket_at(index: usize) -> u16 {
    if index < 26 {
        u16::from(b'A') + index as u16
    } else {
        u16::from(b'#')
    }
}

pub fn initial_jump_bucket_index(bucket: u16) -> usize {
    if (u16::from(b'A')..=u16::from(b'Z')).contains(&bucket) {
        (bucket - u16::from(b'A')) as usize
    } else {
        26
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SectionLayout {
    pub first_item: usize,
    pub item_count: usize,
    pub header_top: i32,
    pub grid_top: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SectionItemCell {
    pub column: i32,
    pub row: i32,
    pub top: i32,
}

pub fn build_section_layouts(
    item_counts: &[usize],
    columns: i32,
    cell_height: i32,
    row_gap: i32,
    header_height: i32,
    header_gap: i32,
    section_gap: i32,
) -> Vec<SectionLayout> {
    let columns = columns.max(1);
    let cell_height = cell_height.max(1);
    let row_gap = row_gap.max(0);
    let header_height = header_height.max(0);
    let header_gap = header_gap.max(0);
    let section_gap = section_gap.max(0);

    let mut result = Vec::with_capacity(item_counts.len());
    let mut first_item = 0usize;
    let mut y = 0i32;
    for &count in item_counts {
        if count == 0 {
            continue;
        }
        let rows = (count as i32 + columns - 1) / columns;
        let grid_height = rows * cell_height + (rows - 1).max(0) * row_gap;
        let layout = SectionLayout {
            first_item,
            item_count: count,
            header_top: y,
            grid_top: y + header_height + header_gap,
            bottom: y + header_height + header_gap + grid_height,
        };
        result.push(layout);
        first_item += count;
        y = layout.bottom + section_gap;
    }
    result
}

pub fn sectioned_content_height(layouts: &[SectionLayout], _section_gap: i32) -> i32 {
    layouts.last().map_or(0, |layout| layout.bottom.max(0))
}

pub fn find_item_section(layouts: &[SectionLayout], item_index: usize) -> Option<&SectionLayout> {
    layouts.iter().find(|layout| {
        item_index >= layout.first_item && item_index < layout.first_item + layout.item_count
    })
}

pub fn try_get_section_item_cell(
    layouts: &[SectionLayout],
    item_index: usize,
    columns: i32,
    cell_height: i32,
    row_gap: i32,
    result: &mut SectionItemCell,
) -> bool {
    let Some(section) = find_item_section(layouts, item_index) else {
        return false;
    };
    let columns = columns.max(1) as usize;
    let local_index = item_index - section.first_item;
    result.column = (local_index % columns) as i32;
    result.row = (local_index / columns) as i32;
    result.top = section.grid_top + result.row * (cell_height.max(1) + row_gap.max(0));
    true
}

pub fn assign_source_owners(item_keys: &[String], source_keys: &[Vec<String>]) -> Vec<i32> {
    let mut first_owner: HashMap<&str, i32> = HashMap::new();
    for (source_index, keys) in source_keys.iter().enumerate() {
        for key in keys {
            first_owner.entry(key.as_str()).or_insert(source_index as i32);
        }
    }

    let mut result = vec![-1; item_keys.len()];
    for (item_index, key) in item_keys.iter().enumerate() {
        if let Some(&owner) = first_owner.get(key.as_str()) {
            result[item_index] = owner;
        }
    }
    result
}

/// Orders eligible widget indices by tab id, appending unregistered ones in stable order.
pub fn order_indices_by_tab_ids(tab_order: &[String], item_ids: &[String], eligible: &[bool]) -> Vec<usize> {
    let count = item_ids.len().min(eligible.len());
    let mut result = Vec::with_capacity(count);
    let mut seen = vec![false; count];

    for id in tab_order {
        for index in 0..count {
            if !seen[index] && eligible[index] && &item_ids[index] == id {
                result.push(index);
                seen[index] = true;
                break;
            }
        }
    }

    for index in 0..count {
        if eligible[index] && !seen[index] {
            result.push(index);
        }
    }
    result
}

pub fn initial_bucket(name: &[u16]) -> u16 {
    let Some(&first) = name.first() else {
        return u16::from(b'#');
    };
    let key = build_name_pinyin_full_key(&[first]);
    let Some(&first_byte) = key.as_bytes().first() else {
        return u16::from(b'#');
    };
    if first_byte.is_ascii_lowercase() {
        u16::from(first_byte - b'a' + b'A')
    } else if first_byte.is_ascii_uppercase() {
        u16::from(first_byte)
    } else {
        u16::from(b'#')
    }
}

pub fn initial_sort_key(name: &[u16]) -> String {
    build_name_pinyin_full_key(name)
        .bytes()
        .map(|ch| {
            if ch.is_ascii_lowercase() {
                (ch - b'a' + b'A') as char
            } else {
                ch as char
            }
        })
        .collect()
}

pub fn initial_name_less(lhs: &[u16], rhs: &[u16]) -> bool {
    let left_key = initial_sort_key(lhs);
    let right_key = initial_sort_key(rhs);
    if left_key != right_key {
        return left_key < right_key;
    }
    // `std::towupper` in the default C locale maps ASCII lower case only.
    let normalize = |value: &[u16]| -> Vec<u16> {
        value
            .iter()
            .map(|&ch| {
                if (b'a' as u16..=b'z' as u16).contains(&ch) {
                    ch - u16::from(b'a') + u16::from(b'A')
                } else {
                    ch
                }
            })
            .collect()
    };
    normalize(lhs) < normalize(rhs)
}

pub fn tab_strip_max_scroll_offset(content_width: i32, scroll_left: i32, clip_right: i32) -> i32 {
    let available = (clip_right - scroll_left).max(1);
    (content_width - available).max(0)
}

pub const fn should_close_on_deactivate(activated_within_interaction_surface: bool) -> bool {
    !activated_within_interaction_surface
}

pub const fn should_open_from_dock_search_press(dismissed_by_same_press: bool) -> bool {
    !dismissed_by_same_press
}

pub fn should_accept_pointer_hit(
    open: bool,
    desktop_point: POINT,
    panel_rect: &RECT,
    animated_visual_rect: &RECT,
) -> bool {
    // SAFETY: both rects are valid references for the duration of the calls.
    open && !unsafe { IsRectEmpty(panel_rect) }.as_bool()
        && !unsafe { IsRectEmpty(animated_visual_rect) }.as_bool()
        && unsafe { PtInRect(panel_rect, desktop_point) }.as_bool()
        && unsafe { PtInRect(animated_visual_rect, desktop_point) }.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_mode_cycle_and_glyphs() {
        assert_eq!(
            next_quick_navigation_desktop_view_mode(QuickNavigationDesktopViewMode::Tile),
            QuickNavigationDesktopViewMode::Source
        );
        assert_eq!(
            next_quick_navigation_desktop_view_mode(QuickNavigationDesktopViewMode::Source),
            QuickNavigationDesktopViewMode::Initial
        );
        assert_eq!(
            next_quick_navigation_desktop_view_mode(QuickNavigationDesktopViewMode::Initial),
            QuickNavigationDesktopViewMode::Tile
        );
        assert_eq!(
            quick_navigation_desktop_view_mode_glyph(QuickNavigationDesktopViewMode::Initial),
            "\u{F802}"
        );
        assert_eq!(tab_strip_label_start(10, true, -5, 4), 14);
        assert_eq!(tab_strip_label_start(10, false, 30, 4), 10);
    }

    #[test]
    fn section_layouts_skip_empty_sections() {
        let layouts = build_section_layouts(&[0, 5, 3], 2, 10, 4, 8, 2, 6);
        assert_eq!(layouts.len(), 2);
        assert_eq!(layouts[0].first_item, 0);
        assert_eq!(layouts[0].grid_top, 10);
        assert_eq!(layouts[0].bottom, 48);
        assert_eq!(layouts[1].first_item, 5);
        assert_eq!(layouts[1].header_top, 54);
        assert_eq!(layouts[1].grid_top, 64);
        assert_eq!(layouts[1].bottom, 88);
        assert_eq!(sectioned_content_height(&layouts, 6), 88);
        assert_eq!(sectioned_content_height(&[], 6), 0);

        let mut cell = SectionItemCell::default();
        assert!(try_get_section_item_cell(&layouts, 6, 2, 10, 4, &mut cell));
        assert_eq!(
            cell,
            SectionItemCell {
                column: 1,
                row: 0,
                top: 64
            }
        );
        assert!(try_get_section_item_cell(&layouts, 5, 2, 10, 4, &mut cell));
        assert_eq!(cell.top, 64);
        assert!(try_get_section_item_cell(&layouts, 7, 2, 10, 4, &mut cell));
        assert_eq!(cell.top, 78);
        assert!(!try_get_section_item_cell(&layouts, 8, 2, 10, 4, &mut cell));
    }

    #[test]
    fn source_owners_and_tab_ordering() {
        let item_keys = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let sources = vec![
            vec!["a".to_string(), "b".to_string()],
            vec!["b".to_string(), "c".to_string()],
        ];
        assert_eq!(assign_source_owners(&item_keys, &sources), vec![0, 0, 1]);

        let tab_order = vec!["c".to_string(), "x".to_string()];
        let ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(
            order_indices_by_tab_ids(&tab_order, &ids, &[true, false, true]),
            vec![2, 0]
        );
    }

    #[test]
    fn initial_buckets_and_name_order() {
        assert_eq!(initial_jump_bucket_at(0), u16::from(b'A'));
        assert_eq!(initial_jump_bucket_at(26), u16::from(b'#'));
        assert_eq!(initial_jump_bucket_index(u16::from(b'C')), 2);
        assert_eq!(initial_jump_bucket_index(u16::from(b'#')), 26);

        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(initial_bucket(&wide("中")), u16::from(b'Z'));
        assert_eq!(initial_bucket(&wide("")), u16::from(b'#'));
        assert_eq!(initial_bucket(&wide("1")), u16::from(b'#'));
        assert_eq!(initial_sort_key(&wide("中国")), "ZHONGGUO");
        assert!(initial_name_less(&wide("alpha"), &wide("beta")));
        assert!(initial_name_less(&wide("美国"), &wide("中国")));
        assert!(initial_name_less(&wide("abc"), &wide("ABD")));
    }

    #[test]
    fn pointer_hit_requires_both_rects() {
        let panel = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let animated = RECT {
            left: 10,
            top: 10,
            right: 90,
            bottom: 90,
        };
        let inside = POINT { x: 50, y: 50 };
        let outside = POINT { x: 95, y: 95 };
        assert!(should_accept_pointer_hit(true, inside, &panel, &animated));
        assert!(!should_accept_pointer_hit(true, outside, &panel, &animated));
        assert!(!should_accept_pointer_hit(false, inside, &panel, &animated));
        assert!(should_close_on_deactivate(false));
        assert!(should_open_from_dock_search_press(false));
        assert_eq!(tab_strip_max_scroll_offset(200, 10, 110), 100);
        assert_eq!(tab_strip_max_scroll_offset(50, 10, 110), 0);
    }
}
