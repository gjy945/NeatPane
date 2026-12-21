//! Drop-to-settle & target-glow integration for desktop list widgets.
//!
//! The hit-testing and target resolution remain in `core::drag_target_resolver`
//! and the widget `Container` implementations. This module reads that resolved
//! state, feeds candidate/target ids into the shared presentation state, and
//! paints the post-drop icon glide plus count-change badge. `WidgetContainer::
//! draw_chrome` paints the widget-scoped candidate border, target glow and
//! confirmation collapse from the same state.

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::app::desktop_app::DesktopApp;
use crate::core::container::ContainerPtr;
use crate::core::desktop::DesktopHost;
use crate::core::drag_target_resolver::DragTargetResolver;
use crate::core::drop_model::{DragSourceList, DropPreviewList, DropTargetKind};
use crate::core::slot::HitRegion;
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::ui_animation_scheduler::UiAnimationSurface;
use crate::island::motion::{drag_companion_offsets, hover_influence_smoothstep};
use crate::widgets::widget_drop_feedback::{
    WidgetDropSettleSeed, WidgetDropVisual, ACCENT_DARK, ACCENT_LIGHT,
};

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn rect_f(rect: &RECT) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left as f32,
        top: rect.top as f32,
        right: rect.right as f32,
        bottom: rect.bottom as f32,
    }
}

fn rect_center(rect: &RECT) -> (f32, f32) {
    (
        (rect.left + rect.right) as f32 * 0.5,
        (rect.top + rect.bottom) as f32 * 0.5,
    )
}

fn centered_square_rect(cx: f32, cy: f32, size: i32) -> RECT {
    let half = size.max(1) / 2;
    let x = cx.round() as i32;
    let y = cy.round() as i32;
    RECT {
        left: x - half,
        top: y - half,
        right: x + size - half,
        bottom: y + size - half,
    }
}

fn inflate_rect(rect: &mut RECT, dx: i32, dy: i32) {
    rect.left -= dx;
    rect.top -= dy;
    rect.right += dx;
    rect.bottom += dy;
}

fn rect_has_area(rect: &RECT) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

fn supported_widget_type(widget_type: DesktopWidgetType) -> bool {
    matches!(
        widget_type,
        DesktopWidgetType::Collection
            | DesktopWidgetType::CollectionGroup
            | DesktopWidgetType::FileGroup
            | DesktopWidgetType::FileCategories
            | DesktopWidgetType::FolderMapping
    )
}

pub(crate) fn widget_drop_now_ms() -> u64 {
    // SAFETY: plain monotonic system tick query.
    unsafe { GetTickCount64() }
}

impl DesktopApp {
    /// Whether a drag transport capable of highlighting widgets is active.
    pub(crate) fn widget_drop_transport_active(&self) -> bool {
        let external = self.drag_drop_controller.is_external_drag_active();
        let internal = self.drag_session.is_active() && !self.drag_session.source_list().is_empty();
        external || internal
    }

    fn widget_container_ptr_for_data(&self, data: *mut DesktopWidget) -> Option<ContainerPtr> {
        self.widget_container_ptrs
            .iter()
            .copied()
            .find(|&container| {
                !container.is_null()
                    && self
                        .container_widget_data
                        .get(&((container as *mut ()) as usize))
                        .is_some_and(|container_data| std::ptr::eq(*container_data, data))
            })
    }

    fn current_widget_drop_target_id(&self) -> Option<String> {
        if !self.widget_drop_transport_active() {
            return None;
        }
        let region = self.drag_session.target_region();
        if matches!(region, HitRegion::None | HitRegion::Blocked) {
            return None;
        }
        let container = self.drag_session.target_container()?;
        let data = self.widget_data_for_container(container)?;
        let index = self.widget_index_for_data_ptr(data)?;
        let id = self.widgets[index].id.clone();
        (!id.is_empty()).then_some(id)
    }

    /// Synchronises the animated target highlight with the resolved drag
    /// target. Called once at the start of the static composition pass.
    pub(crate) fn sync_widget_drop_feedback_target(&mut self) {
        let target_id = self.current_widget_drop_target_id();
        let now = widget_drop_now_ms();
        // Smoothstep proximity influence (150 DIP organizer grid radius): the
        // glow eases in as the drag approaches the target center instead of
        // snapping at the hit-test boundary.
        let influence = if self.drag_session.is_active() {
            target_id
                .as_deref()
                .and_then(|id| self.find_widget_index_by_id(id))
                .map(|index| {
                    let frame = self.get_standalone_widget_frame_rect(&self.widgets[index]);
                    let cx = (frame.left + frame.right) as f32 * 0.5;
                    let cy = (frame.top + frame.bottom) as f32 * 0.5;
                    let point = self.drag_session.current_point();
                    let dx = point.x as f32 - cx;
                    let dy = point.y as f32 - cy;
                    let scale = self.widgets[index].cell_scale.max(0.5);
                    hover_influence_smoothstep((dx * dx + dy * dy).sqrt(), 150.0 * scale)
                })
                .unwrap_or(1.0)
        } else {
            1.0
        };
        let changed = {
            let mut state = self.widget_drop_feedback.borrow_mut();
            state.set_reduced_motion(
                !crate::dock_launch_animation::system_animations_enabled(),
            );
            state.set_target_with_influence(target_id.as_deref(), now, influence)
        };
        if changed {
            self.ensure_widget_drop_feedback_animation_frame();
        }
    }

    /// Visual state for one widget chrome draw.
    pub(crate) fn widget_drop_visual_for_data(&self, data: *mut DesktopWidget) -> WidgetDropVisual {
        if data.is_null() {
            return WidgetDropVisual::default();
        }
        let Some(widget_index) = self.widget_index_for_data_ptr(data) else {
            return WidgetDropVisual::default();
        };
        let widget_id = self.widgets[widget_index].id.as_str();
        if widget_id.is_empty() {
            return WidgetDropVisual::default();
        }
        let now = widget_drop_now_ms();
        let state = self.widget_drop_feedback.borrow();
        let external_active = self.drag_drop_controller.is_external_drag_active();
        let internal_active =
            self.drag_session.is_active() && !self.drag_session.source_list().is_empty();
        let mut candidate = false;
        if external_active || internal_active {
            if let Some(container) = self.widget_container_ptr_for_data(data) {
                // SAFETY: the container lives in the app-owned widget tree.
                let container_ref = unsafe { &*container };
                candidate = if external_active {
                    DragTargetResolver::accepts_external(container_ref)
                } else {
                    DragTargetResolver::accepts_internal(
                        container_ref,
                        self.drag_session.source_list(),
                    )
                };
            }
        }

        let target_region = self.drag_session.target_region();
        let target_active = (external_active || internal_active)
            && !matches!(target_region, HitRegion::None | HitRegion::Blocked)
            && self
                .drag_session
                .target_container()
                .and_then(|container| self.widget_data_for_container(container))
                .is_some_and(|target_data| std::ptr::eq(target_data, data));
        let target = state.target_amount(widget_id, now);
        let candidate_dimmed = candidate && !target_active && !state.target_id().is_empty();
        let settle_glow = state.settle_glow(widget_id, now);
        WidgetDropVisual {
            candidate,
            candidate_dimmed,
            target,
            settle_glow,
        }
    }

    /// Captures the visual seed for a widget-targeted drop before execution.
    pub(crate) fn build_widget_drop_settle_seed(
        &self,
        source_list: &DragSourceList,
        preview: &DropPreviewList,
    ) -> Option<WidgetDropSettleSeed> {
        let target_container = preview.target_container?;
        if !matches!(
            preview.target_kind,
            DropTargetKind::KeyedWidget | DropTargetKind::FolderMapping
        ) {
            return None;
        }
        if self.is_dock_folder_popup_container(target_container) {
            return None;
        }
        let target_data = self.widget_data_for_container(target_container)?;
        let widget_index = self.widget_index_for_data_ptr(target_data)?;
        // SAFETY: widget data lives in the app-owned model.
        let (widget_type, widget_id, cell_scale) = unsafe {
            (
                (*target_data).widget_type,
                (*target_data).id.clone(),
                (*target_data).cell_scale,
            )
        };
        if widget_id.is_empty() || !supported_widget_type(widget_type) {
            return None;
        }

        let icon_size = crate::utils::scale_widget_cu(36.0, cell_scale).clamp(24, 64);
        let mut target_rect = self
            .drag_session
            .target_slot()
            .map(|slot| {
                // SAFETY: the target slot lives while the drag context holds.
                unsafe { (*slot).bounds() }
            })
            .filter(rect_has_area)
            .unwrap_or_default();
        if !rect_has_area(&target_rect) {
            let body_rect = self
                .widget_instance_index_for_data(widget_index)
                .and_then(|instance| {
                    self.widget_instances[instance]
                        .widget_container_ref()
                        .map(|container| container.body_rect())
                })
                .filter(rect_has_area);
            let fallback = self.get_standalone_widget_frame_rect(&self.widgets[widget_index]);
            let source_rect = body_rect.unwrap_or(fallback);
            let (cx, cy) = rect_center(&source_rect);
            target_rect = centered_square_rect(cx, cy, icon_size);
        }

        let icon = source_list.entries.iter().find_map(|entry| {
            let item = entry.item?;
            if item.is_null() {
                return None;
            }
            // SAFETY: source items stay valid while the drop context lives.
            let bitmap = unsafe { (*item).icon_bitmap() }?;
            (!bitmap.is_invalid()).then_some(bitmap)
        });
        let mut drop_point = self.drag_session.current_point();
        if drop_point.x == 0 && drop_point.y == 0 {
            let (cx, cy) = rect_center(&target_rect);
            drop_point = POINT {
                x: cx.round() as i32,
                y: cy.round() as i32,
            };
        }
        let count_target = preview.target_widget.unwrap_or(target_data);
        let already_present =
            Self::widget_drop_entries_already_present(source_list, count_target, widget_type);
        let added_count = if source_list.origin == preview.target_container {
            0
        } else {
            source_list
                .entries
                .len()
                .saturating_sub(already_present)
                .min(99) as u32
        };
        Some(WidgetDropSettleSeed {
            widget_id,
            drop_point,
            target_rect,
            icon,
            icon_size,
            added_count,
        })
    }

    fn widget_drop_entries_already_present(
        source_list: &DragSourceList,
        widget_data: *mut DesktopWidget,
        widget_type: DesktopWidgetType,
    ) -> usize {
        if widget_data.is_null() {
            return 0;
        }
        // SAFETY: widget data lives in the app-owned model.
        let data = unsafe { &*widget_data };
        source_list
            .entries
            .iter()
            .filter(|entry| match widget_type {
                DesktopWidgetType::Collection
                | DesktopWidgetType::FileCategories
                | DesktopWidgetType::FolderMapping => {
                    (!entry.desktop_key.is_empty()
                        && data.item_keys.iter().any(|key| {
                            crate::utils::paths_equal_insensitive(key, &entry.desktop_key)
                        }))
                        || (!entry.file_path.is_empty()
                            && data.folder_entries.iter().any(|folder_entry| {
                                crate::utils::paths_equal_insensitive(
                                    &folder_entry.full_path,
                                    &entry.file_path,
                                )
                            }))
                }
                DesktopWidgetType::CollectionGroup | DesktopWidgetType::FileGroup => {
                    !entry.widget_id.is_empty()
                        && data
                            .child_widget_ids
                            .iter()
                            .any(|id| id.eq_ignore_ascii_case(&entry.widget_id))
                }
                DesktopWidgetType::LuaScript
                | DesktopWidgetType::Guide
                | DesktopWidgetType::Count => false,
            })
            .count()
    }

    /// Consumes the pending settle seed once the drop reports its result.
    pub(crate) fn finish_pending_widget_drop_settle(&mut self, succeeded: bool) {
        let Some(seed) = self.pending_widget_drop_settle.take() else {
            return;
        };
        if !succeeded {
            return;
        }
        let now = widget_drop_now_ms();
        self.widget_drop_feedback
            .borrow_mut()
            .start_settle(seed, now);
        self.ensure_widget_drop_feedback_animation_frame();
    }

    /// Schedules the shared UI-animation frame track for hover transitions and
    /// scoped settle-overlay invalidation.
    pub(crate) fn ensure_widget_drop_feedback_animation_frame(&mut self) {
        if self.widget_drop_feedback_frame_token != 0 {
            return;
        }
        let now = widget_drop_now_ms();
        if !self.widget_drop_feedback.borrow().is_animating(now) {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.start_animation(
            UiAnimationSurface::Desktop,
            Some(Box::new(move |_now_milliseconds| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                let now = widget_drop_now_ms();
                let (widget_ids, settle_rects, keep) = {
                    let mut state = app.widget_drop_feedback.borrow_mut();
                    let widget_ids = state.widgets_needing_redraw(now);
                    let settle_rects = state.settle_dirty_rects();
                    state.prune(now);
                    let keep = state.is_animating(now);
                    (widget_ids, settle_rects, keep)
                };
                app.invalidate_widget_drop_feedback_regions(&widget_ids, &settle_rects);
                if !keep {
                    app.widget_drop_feedback_frame_token = 0;
                }
                keep
            })),
        );
        self.widget_drop_feedback_frame_token = token;
    }

    fn invalidate_widget_drop_feedback_regions(
        &self,
        widget_ids: &[String],
        settle_rects: &[RECT],
    ) {
        if self.hwnd.0.is_null() {
            return;
        }
        let invalidate = |rect: &RECT| {
            let mut dirty = *rect;
            inflate_rect(&mut dirty, 4, 4);
            if !rect_has_area(&dirty) {
                return;
            }
            // SAFETY: plain invalidation of the app-owned overlay window.
            let _ = unsafe {
                windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), Some(&dirty), false)
            };
        };
        for widget_id in widget_ids {
            let Some(index) = self.find_widget_index_by_id(widget_id) else {
                continue;
            };
            let frame = self.get_standalone_widget_frame_rect(&self.widgets[index]);
            invalidate(&frame);
            // The count badge anchors inside the top-right corner and can sit
            // just outside the frame on tiny widgets.
            let mut badge_zone = frame;
            inflate_rect(&mut badge_zone, 8, 8);
            invalidate(&badge_zone);
        }
        for rect in settle_rects {
            invalidate(rect);
        }
    }

    fn create_widget_drop_badge_format(&self) -> Option<IDWriteTextFormat> {
        let factory = self.dwrite_factory.as_ref()?;
        // SAFETY: plain DWrite format creation with a static family/locale.
        let format = unsafe {
            factory.CreateTextFormat(
                windows::core::w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                11.0,
                windows::core::w!("en-us"),
            )
        }
        .ok()?;
        // SAFETY: plain DWrite setters on the live format.
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        Some(format)
    }

    /// Paints the landing icon glide and count-change badge for live settles.
    pub(crate) fn draw_widget_drop_settle_overlays(
        &self,
        context: &ID2D1DeviceContext,
        hidden_mode: bool,
    ) {
        if hidden_mode || self.rendering_floating_dock {
            return;
        }
        let now = widget_drop_now_ms();
        let snapshots = self.widget_drop_feedback.borrow().settle_snapshots(now);
        if snapshots.is_empty() {
            return;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let light = DesktopApp::is_light_content_theme(self);
        let accent = if light { ACCENT_LIGHT } else { ACCENT_DARK };
        let badge_format = self.create_widget_drop_badge_format();
        for snapshot in snapshots {
            let frame = snapshot.frame;
            let widget_frame = self
                .find_widget_index_by_id(&snapshot.widget_id)
                .map(|index| self.get_standalone_widget_frame_rect(&self.widgets[index]));

            if frame.glide_alpha > 0.001 {
                // Closed-form spring position (0,0 is a valid drop point, so
                // the frame always carries the sampled coordinates).
                let cx = frame.glide_x;
                let cy = frame.glide_y;
                let size = ((frame.icon_size as f32) * (0.88 + 0.12 * frame.glide_progress))
                    .round()
                    .clamp(16.0, 96.0) as i32;
                let alpha = frame.glide_alpha.clamp(0.0, 1.0);
                // Trailing companion chips (max 2) at 8/6 DIP offsets.
                for (index, (dx, dy)) in drag_companion_offsets(frame.companion_count as usize)
                    .into_iter()
                    .enumerate()
                {
                    let companion_size = ((size as f32) * (0.82 - 0.08 * index as f32))
                        .round()
                        .max(12.0) as i32;
                    let companion_rect =
                        centered_square_rect(cx + dx, cy + dy, companion_size);
                    let companion_alpha = alpha * (0.58 - 0.16 * index as f32);
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        &target,
                        companion_rect,
                        (companion_size as f32 * 0.22).min(10.0),
                        color(
                            accent[0],
                            accent[1],
                            accent[2],
                            companion_alpha.clamp(0.0, 1.0),
                        ),
                        color(0.0, 0.0, 0.0, 0.0),
                        0.0,
                    );
                }
                let draw_rect = centered_square_rect(cx, cy, size);
                let radius = (size as f32 * 0.22).min(10.0);
                if let Some(icon) = frame.icon {
                    if let Some(bitmap) = self.get_or_create_d2d_bitmap_for_target(&target, icon) {
                        let destination = rect_f(&draw_rect);
                        // SAFETY: the cached bitmap and render target are live.
                        unsafe {
                            target.DrawBitmap(
                                &bitmap,
                                Some(&destination),
                                alpha,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        }
                        continue;
                    }
                }
                // Neutral fallback chip when the source has no cached icon.
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    &target,
                    draw_rect,
                    radius,
                    color(accent[0], accent[1], accent[2], 0.78 * alpha),
                    color(0.0, 0.0, 0.0, 0.0),
                    0.0,
                );
                let inner_size = ((size as f32) * 0.42).round().max(8.0) as i32;
                let inner = centered_square_rect(cx, cy, inner_size);
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    &target,
                    inner,
                    (inner_size as f32 * 0.16).min(4.0),
                    color(1.0, 1.0, 1.0, 0.88 * alpha),
                    color(0.0, 0.0, 0.0, 0.0),
                    0.0,
                );
            }

            if frame.added_count > 0 && frame.badge_alpha > 0.001 && badge_format.is_some() {
                let Some(widget_frame) = widget_frame else {
                    continue;
                };
                if !rect_has_area(&widget_frame) {
                    continue;
                }
                let text = format!("+{}", frame.added_count);
                let text_width = 11.0 * text.chars().count() as f32 * 0.62;
                let base_height = 18.0f32;
                let base_width = (text_width + 14.0).clamp(26.0, 64.0);
                let scale = frame.badge_scale.clamp(0.8, 1.2);
                let width = (base_width * scale).round().max(20.0) as i32;
                let height = (base_height * scale).round().max(14.0) as i32;
                let right = widget_frame.right - 8;
                let top = widget_frame.top + 8;
                let pill = RECT {
                    left: right - width,
                    top,
                    right,
                    bottom: top + height,
                };
                let alpha = frame.badge_alpha.clamp(0.0, 1.0);
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    &target,
                    pill,
                    height as f32 * 0.5,
                    color(
                        accent[0],
                        accent[1],
                        accent[2],
                        if light { 0.90 } else { 0.84 } * alpha,
                    ),
                    color(1.0, 1.0, 1.0, 0.24 * alpha),
                    1.0,
                );
                if let Some(format) = badge_format.as_ref() {
                    let mut text_rect = pill;
                    // SAFETY: plain text coordinates.
                    text_rect.top += 1;
                    self.draw_d2d_text(
                        &target,
                        &text,
                        text_rect,
                        Some(format),
                        color(1.0, 1.0, 1.0, 0.96 * alpha),
                        DWRITE_WORD_WRAPPING_NO_WRAP,
                    );
                }
            }
        }
    }
}
