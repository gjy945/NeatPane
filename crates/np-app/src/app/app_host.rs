//! Host trait implementations that connect the runtime object tree to the app.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, ID2D1RenderTarget};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

use crate::app::desktop_app::DesktopApp;
use crate::core::item::ItemRenderHost;
use crate::personalization::PersonalizationSettings;

impl ItemRenderHost for DesktopApp {
    fn resolved_personalization(&self) -> PersonalizationSettings {
        self.get_resolved_personalization()
    }

    fn quick_nav_scale(&self, pixels: i32) -> i32 {
        DesktopApp::quick_nav_scale(self, pixels)
    }

    fn item_layout_scale(&self, bounds: RECT) -> f32 {
        self.get_item_layout_scale(bounds)
    }

    fn draw_d2d_rounded_rectangle(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
    ) {
        self.draw_d2d_rounded_rectangle_impl(context, rect, radius, fill, stroke);
    }

    fn quick_nav_item_icon_rect(&self, bounds: RECT) -> RECT {
        self.get_quick_nav_item_icon_rect(bounds)
    }

    fn item_icon_rect(&self, bounds: RECT) -> RECT {
        self.get_item_icon_rect(bounds)
    }

    fn item_selection_rect(&self, bounds: RECT, expanded: bool) -> RECT {
        self.get_item_selection_rect(bounds, expanded)
    }

    fn draw_placeholder_icon(
        &self,
        context: &ID2D1RenderTarget,
        sys_icon_index: i32,
        icon_rect: RECT,
        alpha: f32,
    ) {
        DesktopApp::draw_placeholder_icon(self, context, sys_icon_index, icon_rect, alpha);
    }

    fn get_or_create_d2d_bitmap(
        &self,
        context: &ID2D1RenderTarget,
        bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    ) -> Option<ID2D1Bitmap> {
        self.get_or_create_d2d_bitmap_for_target(context, bitmap)
    }

    fn should_draw_shortcut_arrow(&self, is_shortcut: bool, is_application_shortcut: bool) -> bool {
        if !is_shortcut {
            return false;
        }
        match self.shortcut_arrow_mode {
            1 => false,
            2 => true,
            _ => !is_application_shortcut,
        }
    }

    fn draw_shortcut_arrow_overlay(
        &self,
        context: &ID2D1RenderTarget,
        icon_rect: RECT,
        alpha: f32,
    ) {
        DesktopApp::draw_shortcut_arrow_overlay(self, context, icon_rect, alpha);
    }

    fn draw_item_text(
        &self,
        context: &ID2D1RenderTarget,
        bounds: RECT,
        text: &str,
        selected: bool,
        alpha: f32,
        light_theme: bool,
    ) {
        DesktopApp::draw_item_text(self, context, bounds, text, selected, alpha, light_theme);
    }
}

/// Keeps the unused imports referenced while the widget host lands.
const _: Option<POINT> = None;
const _: Option<IDWriteTextFormat> = None;
