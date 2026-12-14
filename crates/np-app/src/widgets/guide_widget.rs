//! Port of the legacy `src/widgets/guide_widget.cpp`.

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1RenderTarget};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::IDataObject;

use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
use crate::core::item::Item;
use crate::core::slot::{HitRegion, Slot};
use crate::core::slot_contract::{self, SlotSurfaceKind};
use crate::l10n;
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::utils::{is_rect_empty_rect, make_rect};

use super::widget_base::{WidgetAppPtr, WidgetContainer, WidgetHit, WidgetScrollMetrics};

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

/// Page guide / welcome-card widget.
pub struct GuideWidget {
    /// Shared widget container state.
    pub container: WidgetContainer,
    details_expanded: bool,
}

impl GuideWidget {
    /// Creates a guide widget over the legacy data and app pointers.
    #[must_use]
    pub fn new(data: Option<*mut DesktopWidget>, app: Option<WidgetAppPtr>) -> Self {
        Self {
            container: WidgetContainer::new(data, app),
            details_expanded: false,
        }
    }

    /// Legacy `ToggleDetails`.
    pub fn toggle_details(&mut self) {
        self.details_expanded = !self.details_expanded;
    }

    /// Legacy `detailsExpanded_`.
    #[must_use]
    pub fn details_expanded(&self) -> bool {
        self.details_expanded
    }

    /// Legacy `GetPrimaryButtonRect`.
    #[must_use]
    pub fn primary_button_rect(&self, body: RECT) -> RECT {
        let pad = self.container.widget.cu(22.0);
        let gap = self.container.widget.cu(10.0);
        let height = self.container.widget.cu(42.0);
        let bottom = body.bottom - self.container.widget.cu(32.0);
        let available = 2.max(body.right - body.left - pad * 2 - gap);
        let primary_width = available / 2;
        make_rect(
            body.left + pad,
            bottom - height,
            body.left + pad + primary_width,
            bottom,
        )
    }

    /// Legacy `GetSecondaryButtonRect`.
    #[must_use]
    pub fn secondary_button_rect(&self, body: RECT) -> RECT {
        let primary = self.primary_button_rect(body);
        let gap = self.container.widget.cu(10.0);
        make_rect(
            primary.right + gap,
            primary.top,
            body.right - self.container.widget.cu(22.0),
            primary.bottom,
        )
    }

    /// Legacy `GuideWidget::HitTestWidget`.
    #[must_use]
    pub fn guide_hit_test_widget(&self, pt: POINT) -> WidgetHit {
        let base = self.container.hit_test_widget(pt);
        if base != WidgetHit::Content {
            return base;
        }
        let body = self.container.body_rect();
        if pt_in_rect(&self.primary_button_rect(body), pt) {
            return WidgetHit::GuideAddWidgetBtn;
        }
        if pt_in_rect(&self.secondary_button_rect(body), pt) {
            return WidgetHit::GuideDetailsBtn;
        }
        base
    }

    /// Legacy `GuideWidget::DrawContent`.
    pub fn draw_content(&self, context: &ID2D1DeviceContext, body: RECT) {
        let Some(app) = self.container.widget.app_ref() else {
            return;
        };
        let Some(data) = self.container.widget.data_ref() else {
            return;
        };
        if is_rect_empty_rect(&body) {
            return;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };

        if let Some(data_ptr) = self.container.widget.data() {
            // SAFETY: the desktop model owns the widget data.
            unsafe { (*data_ptr).scroll_offset = 0 };
        }

        // Guide has a product-defined light acrylic appearance and deliberately
        // does not inherit the global component preset.
        let light_theme = true;
        let primary_text = if light_theme {
            color(0.06, 0.08, 0.12, 0.94)
        } else {
            color(1.0, 1.0, 1.0, 0.96)
        };
        let secondary_text = if light_theme {
            color(0.10, 0.13, 0.18, 0.64)
        } else {
            color(1.0, 1.0, 1.0, 0.66)
        };
        let hint_text = if light_theme {
            color(0.10, 0.13, 0.18, 0.48)
        } else {
            color(1.0, 1.0, 1.0, 0.50)
        };
        let accent = color(0.18, 0.47, 0.96, 0.96);

        let saved_page_ids = app.saved_page_ids();
        let page_index = saved_page_ids
            .iter()
            .position(|id| id == &data.grid_cell.page_id)
            .unwrap_or(0);
        let page_count = saved_page_ids.len().max(1);
        let monitor_count = app.grid_page_count();

        let primary_button = self.primary_button_rect(body);
        let secondary_button = self.secondary_button_rect(body);
        let primary_hovered = pt_in_rect(&primary_button, app.last_mouse_point());
        let secondary_hovered = pt_in_rect(&secondary_button, app.last_mouse_point());
        let primary_pressed = primary_hovered
            && app.mouse_down()
            && app.pending_guide_action() == WidgetHit::GuideAddWidgetBtn;
        let secondary_pressed = secondary_hovered
            && app.mouse_down()
            && app.pending_guide_action() == WidgetHit::GuideDetailsBtn;

        let secondary_fill = if light_theme {
            color(
                0.04,
                0.08,
                0.14,
                if secondary_pressed {
                    0.16
                } else if secondary_hovered {
                    0.11
                } else {
                    0.065
                },
            )
        } else {
            color(
                1.0,
                1.0,
                1.0,
                if secondary_pressed {
                    0.20
                } else if secondary_hovered {
                    0.14
                } else {
                    0.085
                },
            )
        };
        let secondary_stroke = if light_theme {
            color(0.05, 0.09, 0.16, 0.13)
        } else {
            color(1.0, 1.0, 1.0, 0.15)
        };
        let primary_fill = if primary_pressed {
            color(0.13, 0.39, 0.84, 1.0)
        } else if primary_hovered {
            color(0.23, 0.52, 1.0, 1.0)
        } else {
            accent
        };
        app.draw_d2d_rounded_rectangle(
            &target,
            primary_button,
            self.container.widget.cu(10.0) as f32,
            primary_fill,
            color(1.0, 1.0, 1.0, 0.18),
        );
        app.draw_d2d_rounded_rectangle(
            &target,
            secondary_button,
            self.container.widget.cu(10.0) as f32,
            secondary_fill,
            secondary_stroke,
        );

        let button_format = self.container.widget.cu_text_format_weight(
            15.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            true,
        );
        app.draw_d2d_text(
            &target,
            &l10n::tr("guide.add_widget"),
            primary_button,
            button_format.as_ref(),
            color(1.0, 1.0, 1.0, 0.98),
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
        app.draw_d2d_text(
            &target,
            &l10n::tr(if self.details_expanded {
                "guide.back"
            } else {
                "guide.learn_more"
            }),
            secondary_button,
            button_format.as_ref(),
            primary_text,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );

        let hint_rect = make_rect(
            body.left + self.container.widget.cu(16.0),
            primary_button.bottom + self.container.widget.cu(3.0),
            body.right - self.container.widget.cu(16.0),
            body.bottom - self.container.widget.cu(1.0),
        );
        app.draw_d2d_text(
            &target,
            &l10n::tr("guide.remove_hint"),
            hint_rect,
            self.container
                .widget
                .cu_text_format_weight(12.0, DWRITE_FONT_WEIGHT_NORMAL, true)
                .as_ref(),
            hint_text,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );

        if !self.details_expanded {
            let title = make_rect(
                body.left + self.container.widget.cu(26.0),
                body.top + self.container.widget.cu(17.0),
                body.right - self.container.widget.cu(26.0),
                body.top + self.container.widget.cu(57.0),
            );
            app.draw_d2d_text(
                &target,
                &l10n::tr_format(
                    "guide.new_page_title",
                    &[&(page_index + 1).to_string()],
                ),
                title,
                self.container
                    .widget
                    .cu_text_format_weight(25.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)
                    .as_ref(),
                primary_text,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            );

            let subtitle = make_rect(
                title.left,
                title.bottom,
                body.right - self.container.widget.cu(26.0),
                primary_button.top - self.container.widget.cu(10.0),
            );
            app.draw_d2d_text(
                &target,
                &l10n::tr("guide.new_page_subtitle"),
                subtitle,
                self.container
                    .widget
                    .cu_text_format_weight(15.5, DWRITE_FONT_WEIGHT_NORMAL, false)
                    .as_ref(),
                secondary_text,
                DWRITE_WORD_WRAPPING_WRAP,
            );
            return;
        }

        let title = make_rect(
            body.left + self.container.widget.cu(24.0),
            body.top + self.container.widget.cu(14.0),
            body.right - self.container.widget.cu(24.0),
            body.top + self.container.widget.cu(50.0),
        );
        app.draw_d2d_text(
            &target,
            &l10n::tr("guide.details_title"),
            title,
            self.container
                .widget
                .cu_text_format_weight(23.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)
                .as_ref(),
            primary_text,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );

        let status = make_rect(
            body.left + self.container.widget.cu(24.0),
            title.bottom,
            body.right - self.container.widget.cu(24.0),
            title.bottom + self.container.widget.cu(25.0),
        );
        app.draw_d2d_text(
            &target,
            &l10n::tr_format(
                "guide.page_status",
                &[
                    &(page_index + 1).to_string(),
                    &page_count.to_string(),
                    &monitor_count.to_string(),
                ],
            ),
            status,
            self.container
                .widget
                .cu_text_format_weight(12.5, DWRITE_FONT_WEIGHT_NORMAL, false)
                .as_ref(),
            hint_text,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );

        let detail_keys = [
            "guide.details_pages",
            "guide.details_drag",
            "guide.details_remove",
        ];
        let detail_count = detail_keys.len() as i32;
        let detail_top = status.bottom + self.container.widget.cu(2.0);
        let detail_bottom = primary_button.top - self.container.widget.cu(7.0);
        let row_height = 1.max((detail_bottom - detail_top) / detail_count);
        for (index, key) in detail_keys.iter().enumerate() {
            let bullet = make_rect(
                body.left + self.container.widget.cu(26.0),
                detail_top + index as i32 * row_height,
                body.right - self.container.widget.cu(26.0),
                detail_top + (index as i32 + 1) * row_height,
            );
            let text = format!("•  {}", l10n::tr(key));
            app.draw_d2d_text(
                &target,
                &text,
                bullet,
                self.container
                    .widget
                    .cu_text_format_weight(14.0, DWRITE_FONT_WEIGHT_NORMAL, false)
                    .as_ref(),
                secondary_text,
                DWRITE_WORD_WRAPPING_WRAP,
            );
        }
    }
}

impl Item for GuideWidget {
    fn kind(&self) -> crate::core::item::ItemKind {
        crate::core::item::ItemKind::Widget
    }

    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        self.container.widget.data()
    }

    fn title(&self) -> String {
        Item::title(&self.container.widget)
    }

    fn path(&self) -> String {
        String::new()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        Item::bounds(&self.container.widget)
    }

    fn set_bounds(&mut self, bounds: RECT) {
        Item::set_bounds(&mut self.container.widget, bounds);
    }

    fn is_selected(&self) -> bool {
        Item::is_selected(&self.container.widget)
    }

    fn set_selected(&mut self, selected: bool) {
        Item::set_selected(&mut self.container.widget, selected);
    }

    fn container(&self) -> Option<ContainerPtr> {
        None
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        Item::draw(&mut self.container.widget, context, rect, state);
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

impl Container for GuideWidget {
    fn title(&self) -> String {
        Item::title(&self.container.widget)
    }

    fn slot_surface_kind(&self) -> SlotSurfaceKind {
        slot_contract::surface_for_widget_type(DesktopWidgetType::Guide)
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.container.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.container.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        Vec::new()
    }

    fn on_items_dropped(
        &mut self,
        _source_items: &[*mut dyn Item],
        _origin: ContainerPtr,
        _target_slot: *mut Slot,
        _region: HitRegion,
        _mods: i32,
    ) {
    }

    fn draw_chrome(&mut self, context: &ID2D1DeviceContext, mouse_pt: POINT) {
        self.container.draw_chrome(
            context,
            mouse_pt,
            WidgetScrollMetrics::default(),
            &|context, body| self.draw_content(context, body),
            &|_, _, _| {},
        );
    }

    fn bounds(&self) -> RECT {
        Item::bounds(&self.container.widget)
    }

    fn insertion_style(&self) -> BarStyle {
        BarStyle::HBar
    }

    fn hit_test_drag(&mut self, _pt: POINT) -> (*mut Slot, HitRegion) {
        (std::ptr::null_mut(), HitRegion::None)
    }

    fn drag_hint(
        &self,
        _slot: *mut Slot,
        _region: HitRegion,
        _source_items: &[*mut dyn Item],
        _origin: Option<ContainerPtr>,
        _mods: i32,
    ) -> String {
        String::new()
    }

    fn needs_shell_reload_after_drop(&self) -> bool {
        true
    }
}

