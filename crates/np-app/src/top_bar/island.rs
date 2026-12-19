//! Dynamic center island state machine for the top shell bar.
//!
//! The island slot is completely hidden by default. Short-lived events
//! (media change, progress, clipboard/screenshot notice, quick status) expand
//! it into a frosted capsule inside the elastic center zone. It never pushes
//! the left/right zones because its width is clamped to the center slot.

use windows::Win32::Foundation::RECT;
use windows::Win32::System::WindowsProgramming::MulDiv;

pub const ISLAND_MAX_W_DIP: i32 = 360;
pub const ISLAND_MIN_W_DIP: i32 = 120;
pub const ISLAND_HEIGHT_DIP: i32 = 28;
pub const ISLAND_RADIUS_DIP: i32 = 14;
pub const ISLAND_PAD_X_DIP: i32 = 12;
pub const ISLAND_DURATION_MS: u64 = 3600;
pub const ISLAND_PROGRESS_DURATION_MS: u64 = 9000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandKind {
    Media,
    Progress,
    Clipboard,
    Status,
}

impl IslandKind {
    /// Segoe MDL2 Assets glyph used as the leading island icon.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Media => "\u{E768}",
            Self::Progress => "\u{E895}",
            Self::Clipboard => "\u{E8C8}",
            Self::Status => "\u{E946}",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DynamicIslandState {
    pub kind: Option<IslandKind>,
    pub title: String,
    pub detail: String,
    pub progress: Option<f32>,
    pub shown_at_ms: u64,
    pub expires_at_ms: u64,
    pub revision: u64,
}

impl DynamicIslandState {
    pub fn is_active(&self) -> bool {
        self.kind.is_some()
    }

    /// Shows or replaces the current island content. Progress events without
    /// an explicit duration stay until dismissed or replaced.
    pub fn show(
        &mut self,
        kind: IslandKind,
        title: impl Into<String>,
        detail: impl Into<String>,
        progress: Option<f32>,
        now_ms: u64,
        duration_ms: u64,
    ) -> bool {
        let title = title.into();
        if title.trim().is_empty() {
            return false;
        }
        let detail = detail.into();
        let progress = progress.map(|value| value.clamp(0.0, 1.0));
        let duration = if duration_ms == 0 {
            if progress.is_some() {
                ISLAND_PROGRESS_DURATION_MS
            } else {
                ISLAND_DURATION_MS
            }
        } else {
            duration_ms
        };
        self.kind = Some(kind);
        self.title = title;
        self.detail = detail;
        self.progress = progress;
        self.shown_at_ms = now_ms;
        self.expires_at_ms = now_ms.saturating_add(duration);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn dismiss(&mut self) -> bool {
        if self.kind.is_none() {
            return false;
        }
        self.kind = None;
        self.title.clear();
        self.detail.clear();
        self.progress = None;
        self.expires_at_ms = 0;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Dismisses the island once its auto-timeout elapsed.
    pub fn expire_if_due(&mut self, now_ms: u64) -> bool {
        if self.kind.is_some() && now_ms >= self.expires_at_ms {
            self.dismiss()
        } else {
            false
        }
    }
}

fn px(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

/// Computes the island capsule rect centered in `center_slot` (which already
/// excludes safe margins from the left/right zones). Returns `None` when the
/// slot is narrower than the minimum capsule width.
pub fn island_rect(
    center_slot: RECT,
    dpi: u32,
    title: &str,
    detail: &str,
    progress: Option<f32>,
) -> Option<RECT> {
    let slot_w = center_slot.right - center_slot.left;
    let slot_h = center_slot.bottom - center_slot.top;
    if slot_w <= 0 || slot_h <= 0 {
        return None;
    }
    let title_chars = title.chars().count().min(26) as i32;
    let detail_chars = detail.chars().count().min(32) as i32;
    let text_w = title_chars * 8 + if detail_chars > 0 { 10 + detail_chars * 7 } else { 0 };
    let wanted_dip = (text_w + ISLAND_PAD_X_DIP * 2 + 24).clamp(ISLAND_MIN_W_DIP, ISLAND_MAX_W_DIP);
    let max_w = px(ISLAND_MAX_W_DIP, dpi);
    let mut width = px(wanted_dip, dpi).min(max_w).min(slot_w);
    let min_w = px(ISLAND_MIN_W_DIP, dpi).min(slot_w);
    width = width.max(min_w);
    if width <= 0 {
        return None;
    }
    let height = px(ISLAND_HEIGHT_DIP, dpi);
    let mid_x = center_slot.left + slot_w / 2;
    let cy = center_slot.top + slot_h / 2;
    let _ = progress;
    Some(RECT {
        left: mid_x - width / 2,
        top: cy - height / 2,
        right: mid_x - width / 2 + width,
        bottom: cy - height / 2 + height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_is_hidden_by_default_and_auto_expires() {
        let mut state = DynamicIslandState::default();
        assert!(!state.is_active());
        assert!(state.show(IslandKind::Media, "Song", "Artist", None, 1000, 3600));
        assert!(state.is_active());
        assert!(!state.expire_if_due(2000));
        assert!(state.expire_if_due(4600));
        assert!(!state.is_active());
    }

    #[test]
    fn island_dismiss_and_clamp_progress() {
        let mut state = DynamicIslandState::default();
        state.show(IslandKind::Progress, "Download", "50%", Some(1.8), 0, 0);
        assert_eq!(state.progress, Some(1.0));
        assert!(state.dismiss());
        assert!(!state.dismiss());
    }

    #[test]
    fn island_width_clamps_to_slot_and_max() {
        let slot = RECT {
            left: 400,
            top: 0,
            right: 1400,
            bottom: 36,
        };
        let rect = island_rect(slot, 96, &"A".repeat(100), &"B".repeat(100), None).unwrap();
        assert_eq!(rect.right - rect.left, ISLAND_MAX_W_DIP);
        assert!(rect.top >= slot.top && rect.bottom <= slot.bottom);
        let narrow = RECT {
            left: 100,
            top: 0,
            right: 220,
            bottom: 36,
        };
        let rect = island_rect(narrow, 96, "媒体", "播放中", None).unwrap();
        assert!(rect.right - rect.left <= narrow.right - narrow.left);
        assert!(rect.left >= narrow.left && rect.right <= narrow.right);
        assert!(island_rect(RECT::default(), 96, "x", "", None).is_none());
    }
}
