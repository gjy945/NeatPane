//! Port of the legacy `src/widget_preview_scene.h`,
//! `src/widget_preview_scene.cpp` and `src/widget_preview_scene_model.cpp`.

use windows::Win32::Foundation::{COLORREF, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject,
    DrawTextW, GdiFlush, RoundRect, SelectObject, SetBkMode, SetGraphicsMode, SetTextColor,
    ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_BLACK, GM_ADVANCED, HGDIOBJ,
    OUT_DEFAULT_PRECIS, PS_SOLID, TRANSPARENT,
};

use crate::types::{DesktopItem, DesktopWidget, FolderEntry, IconState, OwnedBitmap};
use crate::utils::create_top_down_32bpp_dib;

/// One mock item shown in a component preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetPreviewItem {
    /// Item layout key.
    pub key: String,
    /// Display title.
    pub title: String,
    /// Placeholder glyph.
    pub glyph: String,
    /// Category id; defaults to `"all"`.
    pub category_id: String,
    /// Date group label.
    pub date_group: String,
    /// Whether the item represents a folder.
    pub directory: bool,
}

impl Default for WidgetPreviewItem {
    fn default() -> Self {
        Self {
            key: String::new(),
            title: String::new(),
            glyph: String::new(),
            category_id: "all".to_string(),
            date_group: String::new(),
            directory: false,
        }
    }
}

/// In-memory data graph used only while a component preview is rendered.
#[derive(Debug, Default)]
pub struct WidgetPreviewScene {
    items: Vec<WidgetPreviewItem>,
    desktop_items: Vec<DesktopItem>,
    folder_entries: Vec<FolderEntry>,
    widgets: Vec<DesktopWidget>,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

fn create_letter_bitmap(
    glyph: &str,
    requested_size: i32,
    light_theme: bool,
    color_index: usize,
) -> Option<OwnedBitmap> {
    let size = requested_size.clamp(32, 256);
    let (bitmap, raw_pixels) = create_top_down_32bpp_dib(None, size, size)?;
    if raw_pixels.is_null() {
        // SAFETY: `bitmap` is owned here and was just created.
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        return None;
    }
    // SAFETY: `CreateCompatibleDC(None)` creates a memory DC.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.0.is_null() {
        // SAFETY: clean up the bitmap created above.
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        return None;
    }

    let pixel_count = (size as usize).saturating_mul(size as usize);
    let pixels = raw_pixels.cast::<u32>();
    // SAFETY: the DIB owns `size * size` BGRA pixels.
    unsafe {
        for index in 0..pixel_count {
            *pixels.add(index) = 0x00ff_ffff;
        }
    }

    // SAFETY: valid DC and bitmap. Restore and release GDI objects below.
    let old_bitmap = unsafe { SelectObject(dc, HGDIOBJ(bitmap.0)) };
    let colors = [
        rgb(92, 160, 255),
        rgb(76, 190, 132),
        rgb(255, 166, 74),
        rgb(164, 118, 255),
        rgb(245, 101, 112),
        rgb(59, 190, 205),
        rgb(238, 105, 178),
        rgb(104, 126, 232),
    ];
    let background = colors[color_index % colors.len()];
    // SAFETY: GDI text setup on the memory DC.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(
            dc,
            if light_theme {
                rgb(20, 27, 38)
            } else {
                rgb(24, 28, 36)
            },
        );
        SetGraphicsMode(dc, GM_ADVANCED);
    }

    let margin = 2.max(size / 12);
    // SAFETY: GDI pen/brush creation returns owned handles cleaned up below.
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, background);
        let brush = CreateSolidBrush(background);
        let old_pen = if pen.0.is_null() {
            None
        } else {
            Some(SelectObject(dc, HGDIOBJ(pen.0)))
        };
        let old_brush = if brush.0.is_null() {
            None
        } else {
            Some(SelectObject(dc, HGDIOBJ(brush.0)))
        };
        let radius = 4.max(size / 3);
        let _ = RoundRect(
            dc,
            margin,
            margin,
            size - margin,
            size - margin,
            radius,
            radius,
        );
        if let Some(old_brush) = old_brush {
            SelectObject(dc, old_brush);
        }
        if let Some(old_pen) = old_pen {
            SelectObject(dc, old_pen);
        }
        if !brush.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
        if !pen.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
    }

    let font_name = [
        b'S' as u16,
        b'e' as u16,
        b'g' as u16,
        b'o' as u16,
        b'e' as u16,
        b' ' as u16,
        b'U' as u16,
        b'I' as u16,
        0,
    ];
    // SAFETY: GDI font creation and text render; handles restored below.
    unsafe {
        let font = CreateFontW(
            -12.max(size * 13 / 24),
            0,
            0,
            0,
            FW_BLACK.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            (DEFAULT_PITCH.0 as u32) | (FF_DONTCARE.0 as u32),
            windows::core::PCWSTR(font_name.as_ptr()),
        );
        let old_font = if font.0.is_null() {
            None
        } else {
            Some(SelectObject(dc, HGDIOBJ(font.0)))
        };
        let mut text_rect = RECT {
            left: margin,
            top: margin,
            right: size - margin,
            bottom: size - margin,
        };
        let mut glyph_units: Vec<u16> = glyph.encode_utf16().collect();
        let _ = DrawTextW(
            dc,
            &mut glyph_units,
            &mut text_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        if let Some(old_font) = old_font {
            SelectObject(dc, old_font);
        }
        if !font.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        let _ = GdiFlush();
    }

    // SAFETY: the pixel buffer is valid for `pixel_count` entries.
    let pixel_slice = unsafe { std::slice::from_raw_parts_mut(pixels, pixel_count) };
    for pixel in pixel_slice.iter_mut() {
        let source = *pixel;
        let blue = source & 0xff;
        let green = (source >> 8) & 0xff;
        let red = (source >> 16) & 0xff;
        let distance = (255 - red) + (255 - green) + (255 - blue);
        let alpha = (distance * 3).min(255);
        *pixel = (blue * alpha / 255)
            | ((green * alpha / 255) << 8)
            | ((red * alpha / 255) << 16)
            | (alpha << 24);
    }

    // SAFETY: release the GDI objects acquired above.
    unsafe {
        if !old_bitmap.0.is_null() {
            SelectObject(dc, old_bitmap);
        }
        let _ = DeleteDC(dc);
    }
    Some(OwnedBitmap::new(bitmap))
}

impl WidgetPreviewScene {
    /// Appends an item and returns a mutable reference to it.
    pub fn add_item(&mut self, item: WidgetPreviewItem) -> &mut WidgetPreviewItem {
        self.items.push(item);
        self.items.last_mut().expect("just pushed")
    }

    /// Appends a widget and returns a mutable reference to it.
    pub fn add_widget(&mut self, widget: DesktopWidget) -> &mut DesktopWidget {
        self.widgets.push(widget);
        self.widgets.last_mut().expect("just pushed")
    }

    /// Builds placeholder desktop/folder entries with colored letter bitmaps.
    pub fn prepare_placeholder_models(&mut self, bitmap_size: i32, light_theme: bool) {
        let bitmap_size = bitmap_size.clamp(32, 256);
        self.desktop_items.clear();
        self.folder_entries.clear();
        self.desktop_items.reserve(self.items.len());
        self.folder_entries.reserve(self.items.len());
        for index in 0..self.items.len() {
            let sample = &self.items[index];
            let desktop_bitmap =
                create_letter_bitmap(&sample.glyph, bitmap_size, light_theme, index);
            let desktop_state = if desktop_bitmap.is_some() {
                IconState::FullQuality
            } else {
                IconState::Loading
            };
            let desktop = DesktopItem {
                name: sample.title.clone(),
                parsing_name: sample.key.clone(),
                layout_key: sample.key.clone(),
                icon_bitmap: desktop_bitmap,
                icon_bitmap_size: SIZE {
                    cx: bitmap_size,
                    cy: bitmap_size,
                },
                selected: false,
                icon_state: desktop_state,
                ..Default::default()
            };
            self.desktop_items.push(desktop);

            let folder_bitmap =
                create_letter_bitmap(&sample.glyph, bitmap_size, light_theme, index);
            let folder_state = if folder_bitmap.is_some() {
                IconState::FullQuality
            } else {
                IconState::Loading
            };
            self.folder_entries.push(FolderEntry {
                name: sample.title.clone(),
                full_path: sample.key.clone(),
                is_directory: sample.directory,
                icon_bitmap: folder_bitmap,
                icon_bitmap_size: SIZE {
                    cx: bitmap_size,
                    cy: bitmap_size,
                },
                selected: false,
                icon_state: folder_state,
                ..Default::default()
            });
        }
    }

    /// Finds an item by key.
    pub fn find_item(&self, key: &str) -> Option<&WidgetPreviewItem> {
        self.items.iter().find(|item| item.key == key)
    }

    /// Finds a desktop item by layout key.
    pub fn find_desktop_item(&mut self, key: &str) -> Option<&mut DesktopItem> {
        self.desktop_items
            .iter_mut()
            .find(|item| item.layout_key == key)
    }

    /// Finds a folder entry by full path.
    pub fn find_folder_entry(&mut self, key: &str) -> Option<&mut FolderEntry> {
        self.folder_entries
            .iter_mut()
            .find(|item| item.full_path == key)
    }

    /// Finds a widget by id.
    pub fn find_widget(&mut self, id: &str) -> Option<&mut DesktopWidget> {
        self.widgets.iter_mut().find(|widget| widget.id == id)
    }

    /// Finds a widget by id (const overload).
    pub fn find_widget_const(&self, id: &str) -> Option<&DesktopWidget> {
        self.widgets.iter().find(|widget| widget.id == id)
    }

    /// All mock items.
    pub fn items(&self) -> &[WidgetPreviewItem] {
        &self.items
    }

    /// All widgets.
    pub fn widgets(&self) -> &[DesktopWidget] {
        &self.widgets
    }

    /// Prepared desktop items (used by rendering).
    pub fn desktop_items(&self) -> &[DesktopItem] {
        &self.desktop_items
    }

    /// Prepared folder entries (used by rendering).
    pub fn folder_entries(&self) -> &[FolderEntry] {
        &self.folder_entries
    }
}

/// Options passed while rendering a component preview.
pub struct WidgetRenderOptions {
    /// Optional preview scene supplying mock items.
    pub preview_scene: Option<*mut WidgetPreviewScene>,
    /// Optional Lua engine pointer (owned by the caller).
    pub lua_engine: Option<*mut dyn crate::widgets::lua_script::LuaWidgetEngine>,
    /// Pointer position in scene coordinates.
    pub pointer: POINT,
    /// Frame rectangle.
    pub frame: RECT,
    /// Whether the preview reacts to pointer input.
    pub interactive: bool,
    /// Whether the scene registers a backdrop.
    pub register_backdrop: bool,
}

impl Default for WidgetRenderOptions {
    fn default() -> Self {
        Self {
            preview_scene: None,
            lua_engine: None,
            pointer: POINT {
                x: -32000,
                y: -32000,
            },
            frame: RECT::default(),
            interactive: false,
            register_backdrop: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_defaults_to_all_category() {
        let item = WidgetPreviewItem::default();
        assert_eq!(item.category_id, "all");
        assert!(!item.directory);
    }

    #[test]
    fn scene_lookup_and_placeholder_generation() {
        let mut scene = WidgetPreviewScene::default();
        {
            let item = scene.add_item(WidgetPreviewItem {
                key: "k1".into(),
                title: "Title".into(),
                glyph: "A".into(),
                directory: true,
                ..Default::default()
            });
            item.date_group = "Today".into();
        }
        let widget = DesktopWidget {
            id: "w1".into(),
            ..Default::default()
        };
        scene.add_widget(widget);

        assert_eq!(
            scene.find_item("k1").map(|i| i.title.as_str()),
            Some("Title")
        );
        assert!(scene.find_item("missing").is_none());
        assert!(scene.find_widget("w1").is_some());
        assert!(scene.find_widget_const("nope").is_none());

        scene.prepare_placeholder_models(64, true);
        assert_eq!(scene.desktop_items().len(), 1);
        assert_eq!(scene.folder_entries().len(), 1);
        assert_eq!(
            scene.find_desktop_item("k1").map(|i| i.name.as_str()),
            Some("Title")
        );
        assert_eq!(
            scene.find_folder_entry("k1").map(|i| i.is_directory),
            Some(true)
        );
        assert_eq!(scene.desktop_items()[0].icon_bitmap_size.cx, 64);
        assert!(scene.desktop_items()[0].icon_bitmap.is_some());
    }

    #[test]
    fn placeholder_size_is_clamped() {
        let mut scene = WidgetPreviewScene::default();
        scene.add_item(WidgetPreviewItem {
            key: "k".into(),
            title: "T".into(),
            glyph: "B".into(),
            ..Default::default()
        });
        scene.prepare_placeholder_models(1, false);
        assert_eq!(scene.desktop_items()[0].icon_bitmap_size.cx, 32);
        assert_eq!(scene.folder_entries()[0].icon_bitmap_size.cx, 32);
    }
}
