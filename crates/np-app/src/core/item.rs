//! Port of legacy `src/core/item.h/.cpp`.
//!
//! Polymorphic items rendered and dragged by the desktop containers. The
//! legacy `DesktopApp` dependency is expressed through [`ItemRenderHost`] so
//! the core model stays independent from the app translation unit.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::IDataObject;

use crate::personalization::PersonalizationSettings;
use crate::types::{DesktopItem, DesktopWidget, FolderEntry, IconState, OwnedBitmap};

use super::container::ContainerPtr;

/// Application services used by concrete item drawing.
pub trait ItemRenderHost {
    fn resolved_personalization(&self) -> PersonalizationSettings;
    fn quick_nav_scale(&self, pixels: i32) -> i32;
    fn item_layout_scale(&self, bounds: RECT) -> f32;
    fn draw_d2d_rounded_rectangle(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
    );
    fn quick_nav_item_icon_rect(&self, bounds: RECT) -> RECT;
    fn item_icon_rect(&self, bounds: RECT) -> RECT;
    fn item_selection_rect(&self, bounds: RECT, expanded: bool) -> RECT;
    fn draw_placeholder_icon(
        &self,
        context: &ID2D1RenderTarget,
        sys_icon_index: i32,
        icon_rect: RECT,
        alpha: f32,
    );
    fn get_or_create_d2d_bitmap(
        &self,
        context: &ID2D1RenderTarget,
        bitmap: HBITMAP,
    ) -> Option<ID2D1Bitmap>;
    fn should_draw_shortcut_arrow(&self, is_shortcut: bool, is_application_shortcut: bool) -> bool;
    fn draw_shortcut_arrow_overlay(
        &self,
        context: &ID2D1RenderTarget,
        icon_rect: RECT,
        alpha: f32,
    );
    fn draw_item_text(
        &self,
        context: &ID2D1RenderTarget,
        bounds: RECT,
        text: &str,
        selected: bool,
        alpha: f32,
        light_theme: bool,
    );
}

/// Non-owning pointer to an item with a `'static` object lifetime.
pub type ItemPtr = *mut (dyn Item + 'static);

/// Concrete item family, replacing the legacy `dynamic_cast` probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// `DesktopIcon`.
    DesktopIcon,
    /// `FolderEntryIcon`.
    FolderEntryIcon,
    /// `ExternalFileItem`.
    ExternalFileItem,
    /// A widget.
    Widget,
    /// A collection-group label.
    CollectionGroupEntry,
    /// A file-group label.
    FileGroupEntry,
    /// A shared Dock entry adapter.
    DockEntry,
    /// A Dock running-application adapter.
    DockRunning,
    /// A Dock frequent-item adapter.
    DockFrequent,
    /// Anything else.
    Unknown,
}

/// An item that containers can render, select and drag.
pub trait Item {
    /// Runtime family of the item.
    fn kind(&self) -> ItemKind {
        ItemKind::Unknown
    }

    /// Widget data when the item is a widget.
    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        None
    }

    fn title(&self) -> String;
    fn path(&self) -> String;
    fn icon_bitmap(&self) -> Option<HBITMAP>;
    fn bounds(&self) -> RECT;
    fn set_bounds(&mut self, bounds: RECT);
    fn is_selected(&self) -> bool;
    fn set_selected(&mut self, selected: bool);
    fn container(&self) -> Option<ContainerPtr>;
    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32);
    fn create_data_object(&mut self) -> Option<IDataObject>;
}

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

fn bitmap_handle(bitmap: &Option<OwnedBitmap>) -> HBITMAP {
    bitmap
        .as_ref()
        .map(OwnedBitmap::handle)
        .unwrap_or(HBITMAP(std::ptr::null_mut()))
}

/// Adapts a `DesktopItem` for containers; it does not own the item.
pub struct DesktopIcon {
    item: *mut DesktopItem,
    container: Option<ContainerPtr>,
    app: Option<*mut dyn ItemRenderHost>,
    bounds_override: RECT,
    has_bounds_override: bool,
}

impl DesktopIcon {
    #[must_use]
    pub fn new(
        item: *mut DesktopItem,
        container: Option<ContainerPtr>,
        app: Option<*mut dyn ItemRenderHost>,
    ) -> Self {
        Self {
            item,
            container,
            app,
            bounds_override: RECT::default(),
            has_bounds_override: false,
        }
    }

    #[must_use]
    pub fn desktop_item(&self) -> *mut DesktopItem {
        self.item
    }

    #[must_use]
    pub fn app(&self) -> Option<*mut dyn ItemRenderHost> {
        self.app
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_with_options(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        state: i32,
        light_theme: bool,
        draw_text: bool,
        quick_nav_layout: bool,
    ) {
        let Some(app) = self.app else {
            return;
        };
        if self.item.is_null() || rect.left >= rect.right || rect.top >= rect.bottom {
            return;
        }
        // SAFETY: the caller guarantees both raw pointers stay valid while drawing.
        let item = unsafe { &*self.item };
        let app = unsafe { &*app };

        let hovered = state == 1;
        let selected = state == 2 || state == 3;
        let dragged = state == 3;
        let cut_opacity = if item.is_cut { 0.4 } else { 1.0 };
        let drag_opacity = if dragged { 0.6 } else { 1.0 };
        let base_alpha = drag_opacity * cut_opacity;
        let personalization = app.resolved_personalization();
        let icon_alpha = base_alpha * personalization.icon_opacity.clamp(0.0, 1.0);
        let title_alpha = base_alpha * personalization.title_opacity.clamp(0.0, 1.0);

        if hovered && !selected {
            let radius = if quick_nav_layout {
                app.quick_nav_scale(6) as f32
            } else {
                6.0 * app.item_layout_scale(rect)
            };
            app.draw_d2d_rounded_rectangle(
                context,
                rect,
                radius,
                if light_theme {
                    color(0.0, 0.0, 0.0, 0.06 * base_alpha)
                } else {
                    color(1.0, 1.0, 1.0, 0.08 * base_alpha)
                },
                if light_theme {
                    color(0.0, 0.0, 0.0, 0.12 * base_alpha)
                } else {
                    color(1.0, 1.0, 1.0, 0.20 * base_alpha)
                },
            );
        }

        let icon_rect = if quick_nav_layout {
            app.quick_nav_item_icon_rect(rect)
        } else {
            app.item_icon_rect(rect)
        };

        if selected && !dragged {
            let selection = if quick_nav_layout {
                rect
            } else {
                app.item_selection_rect(rect, true)
            };
            let radius = if quick_nav_layout {
                app.quick_nav_scale(6) as f32
            } else {
                6.0 * app.item_layout_scale(rect)
            };
            app.draw_d2d_rounded_rectangle(
                context,
                selection,
                radius,
                if light_theme {
                    color(0.20, 0.40, 0.70, 0.18 * base_alpha)
                } else {
                    color(0.55, 0.55, 0.55, 0.34 * base_alpha)
                },
                if light_theme {
                    color(0.25, 0.50, 0.80, 0.40 * base_alpha)
                } else {
                    color(0.78, 0.78, 0.78, 0.55 * base_alpha)
                },
            );
        }

        if item.icon_state == IconState::Loading {
            app.draw_placeholder_icon(context, item.sys_icon_index, icon_rect, icon_alpha);
        } else {
            let bitmap = bitmap_handle(&item.icon_bitmap);
            if let Some(bitmap) = app.get_or_create_d2d_bitmap(context, bitmap) {
                // SAFETY: D2D drawing happens on the render thread owning the target.
                unsafe {
                    let destination = rect_f(&icon_rect);
                    context.DrawBitmap(
                        &bitmap,
                        Some(&destination),
                        icon_alpha,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            } else {
                app.draw_placeholder_icon(context, item.sys_icon_index, icon_rect, icon_alpha);
            }
        }

        if app.should_draw_shortcut_arrow(item.is_shortcut, item.is_application_shortcut)
            && item.icon_state != IconState::Loading
        {
            app.draw_shortcut_arrow_overlay(context, icon_rect, icon_alpha);
        }

        if !dragged && draw_text {
            app.draw_item_text(context, rect, &item.name, selected, title_alpha, light_theme);
        }
    }
}

impl Item for DesktopIcon {
    fn kind(&self) -> ItemKind {
        ItemKind::DesktopIcon
    }

    fn title(&self) -> String {
        if self.item.is_null() {
            return String::new();
        }
        // SAFETY: non-owning pointer, valid for the item's lifetime.
        unsafe { (*self.item).name.clone() }
    }

    fn path(&self) -> String {
        if self.item.is_null() {
            return String::new();
        }
        // SAFETY: non-owning pointer, valid for the item's lifetime.
        unsafe { (*self.item).parsing_name.clone() }
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        if self.item.is_null() {
            return None;
        }
        // SAFETY: non-owning pointer, valid for the item's lifetime.
        unsafe {
            (*self.item)
                .icon_bitmap
                .as_ref()
                .map(OwnedBitmap::handle)
        }
    }

    fn bounds(&self) -> RECT {
        if self.has_bounds_override {
            return self.bounds_override;
        }
        if self.item.is_null() {
            return RECT::default();
        }
        // SAFETY: non-owning pointer, valid for the item's lifetime.
        unsafe { (*self.item).bounds }
    }

    fn set_bounds(&mut self, bounds: RECT) {
        self.bounds_override = bounds;
        self.has_bounds_override = true;
    }

    fn is_selected(&self) -> bool {
        // SAFETY: non-owning pointer, valid for the item's lifetime.
        !self.item.is_null() && unsafe { (*self.item).selected }
    }

    fn set_selected(&mut self, selected: bool) {
        if !self.item.is_null() {
            // SAFETY: non-owning pointer, valid for the item's lifetime.
            unsafe {
                (*self.item).selected = selected;
            }
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        self.container
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        self.draw_with_options(context, rect, state, false, true, false);
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

/// Adapts a `FolderEntry` for containers; it does not own the entry.
pub struct FolderEntryIcon {
    entry: *mut FolderEntry,
    container: Option<ContainerPtr>,
    app: Option<*mut dyn ItemRenderHost>,
    bounds: RECT,
}

impl FolderEntryIcon {
    #[must_use]
    pub fn new(
        entry: *mut FolderEntry,
        container: Option<ContainerPtr>,
        app: Option<*mut dyn ItemRenderHost>,
    ) -> Self {
        Self {
            entry,
            container,
            app,
            bounds: RECT::default(),
        }
    }

    #[must_use]
    pub fn folder_entry(&self) -> *mut FolderEntry {
        self.entry
    }

    #[must_use]
    pub fn app(&self) -> Option<*mut dyn ItemRenderHost> {
        self.app
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_with_options(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        state: i32,
        light_theme: bool,
        draw_text: bool,
        quick_nav_layout: bool,
    ) {
        let Some(app) = self.app else {
            return;
        };
        if self.entry.is_null() || rect.left >= rect.right || rect.top >= rect.bottom {
            return;
        }
        // SAFETY: the caller guarantees both raw pointers stay valid while drawing.
        let entry = unsafe { &*self.entry };
        let app = unsafe { &*app };

        let hovered = state == 1;
        let selected = state == 2 || state == 3;
        let dragged = state == 3;
        let base_opacity = if dragged {
            0.6
        } else if entry.is_cut {
            0.4
        } else {
            1.0
        };
        let personalization = app.resolved_personalization();
        let icon_opacity = base_opacity * personalization.icon_opacity.clamp(0.0, 1.0);
        let title_opacity = base_opacity * personalization.title_opacity.clamp(0.0, 1.0);

        if hovered && !selected {
            let radius = if quick_nav_layout {
                app.quick_nav_scale(6) as f32
            } else {
                6.0 * app.item_layout_scale(rect)
            };
            app.draw_d2d_rounded_rectangle(
                context,
                rect,
                radius,
                if light_theme {
                    color(0.0, 0.0, 0.0, 0.06 * base_opacity)
                } else {
                    color(1.0, 1.0, 1.0, 0.08 * base_opacity)
                },
                if light_theme {
                    color(0.0, 0.0, 0.0, 0.12 * base_opacity)
                } else {
                    color(1.0, 1.0, 1.0, 0.20 * base_opacity)
                },
            );
        }

        let icon_rect = if quick_nav_layout {
            app.quick_nav_item_icon_rect(rect)
        } else {
            app.item_icon_rect(rect)
        };

        if selected && !dragged {
            let radius = if quick_nav_layout {
                app.quick_nav_scale(6) as f32
            } else {
                6.0 * app.item_layout_scale(rect)
            };
            app.draw_d2d_rounded_rectangle(
                context,
                if quick_nav_layout {
                    rect
                } else {
                    app.item_selection_rect(rect, true)
                },
                radius,
                if light_theme {
                    color(0.20, 0.40, 0.70, 0.18 * base_opacity)
                } else {
                    color(0.55, 0.55, 0.55, 0.34 * base_opacity)
                },
                if light_theme {
                    color(0.25, 0.50, 0.80, 0.40 * base_opacity)
                } else {
                    color(0.78, 0.78, 0.78, 0.55 * base_opacity)
                },
            );
        }

        if entry.icon_state == IconState::Loading {
            app.draw_placeholder_icon(context, entry.sys_icon_index, icon_rect, icon_opacity);
        } else {
            let bitmap = bitmap_handle(&entry.icon_bitmap);
            if let Some(bitmap) = app.get_or_create_d2d_bitmap(context, bitmap) {
                // SAFETY: D2D drawing happens on the render thread owning the target.
                unsafe {
                    let destination = rect_f(&icon_rect);
                    context.DrawBitmap(
                        &bitmap,
                        Some(&destination),
                        icon_opacity,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            } else {
                app.draw_placeholder_icon(context, entry.sys_icon_index, icon_rect, icon_opacity);
            }
        }

        if app.should_draw_shortcut_arrow(entry.is_shortcut, entry.is_application_shortcut)
            && entry.icon_state != IconState::Loading
        {
            app.draw_shortcut_arrow_overlay(context, icon_rect, icon_opacity);
        }

        if !dragged && draw_text {
            app.draw_item_text(
                context,
                rect,
                &entry.name,
                selected,
                title_opacity,
                light_theme,
            );
        }
    }
}

impl Item for FolderEntryIcon {
    fn kind(&self) -> ItemKind {
        ItemKind::FolderEntryIcon
    }

    fn title(&self) -> String {
        if self.entry.is_null() {
            return String::new();
        }
        // SAFETY: non-owning pointer, valid for the entry's lifetime.
        unsafe { (*self.entry).name.clone() }
    }

    fn path(&self) -> String {
        if self.entry.is_null() {
            return String::new();
        }
        // SAFETY: non-owning pointer, valid for the entry's lifetime.
        unsafe { (*self.entry).full_path.clone() }
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        if self.entry.is_null() {
            return None;
        }
        // SAFETY: non-owning pointer, valid for the entry's lifetime.
        unsafe {
            (*self.entry)
                .icon_bitmap
                .as_ref()
                .map(OwnedBitmap::handle)
        }
    }

    fn bounds(&self) -> RECT {
        self.bounds
    }

    fn set_bounds(&mut self, bounds: RECT) {
        self.bounds = bounds;
    }

    fn is_selected(&self) -> bool {
        // SAFETY: non-owning pointer, valid for the entry's lifetime.
        !self.entry.is_null() && unsafe { (*self.entry).selected }
    }

    fn set_selected(&mut self, selected: bool) {
        if !self.entry.is_null() {
            // SAFETY: non-owning pointer, valid for the entry's lifetime.
            unsafe {
                (*self.entry).selected = selected;
            }
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        self.container
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        self.draw_with_options(context, rect, state, false, true, false);
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

/// Lightweight item carrying a path dragged in from Explorer.
#[derive(Debug, Clone, Default)]
pub struct ExternalFileItem {
    path: String,
    title: String,
}

impl ExternalFileItem {
    #[must_use]
    pub fn new(file_path: &str) -> Self {
        let title = file_path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(file_path)
            .to_owned();
        Self {
            path: file_path.to_owned(),
            title,
        }
    }
}

impl Item for ExternalFileItem {
    fn kind(&self) -> ItemKind {
        ItemKind::ExternalFileItem
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn path(&self) -> String {
        self.path.clone()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        RECT::default()
    }

    fn set_bounds(&mut self, _bounds: RECT) {}

    fn is_selected(&self) -> bool {
        false
    }

    fn set_selected(&mut self, _selected: bool) {}

    fn container(&self) -> Option<ContainerPtr> {
        None
    }

    fn draw(&mut self, _context: &ID2D1RenderTarget, _rect: RECT, _state: i32) {}

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{ExternalFileItem, Item};

    #[test]
    fn external_file_title_is_last_path_component() {
        assert_eq!(
            ExternalFileItem::new(r"C:\Users\a\note.txt").title(),
            "note.txt"
        );
        assert_eq!(ExternalFileItem::new("dir/file.txt").title(), "file.txt");
        assert_eq!(ExternalFileItem::new("file.txt").title(), "file.txt");
    }
}
