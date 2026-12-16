//! Port of the legacy `src/app/app_text_render.cpp`.
//!
//! Item label layouts, two-line truncation and styled text drawing.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::{ID2D1RenderTarget, D2D1_DRAW_TEXT_OPTIONS_CLIP};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_WEIGHT, DWRITE_LINE_METRICS,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};

use crate::app::desktop_app::DesktopApp;
use crate::app::quick_navigation_theme::{K_QUICK_NAV_DARK, K_QUICK_NAV_LIGHT};
use crate::app::app_render_primitives::to_d2d_color;
use crate::item_layout_rules::{visible_text_length_for_line_limit, LineMetric};
use crate::utils::is_rect_empty_rect;

impl LineMetric for DWRITE_LINE_METRICS {
    fn length(&self) -> usize {
        self.length as usize
    }

    fn newline_length(&self) -> usize {
        self.newlineLength as usize
    }
}

fn color(r: f32, g: f32, b: f32, a: f32) -> windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
    windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F { r, g, b, a }
}

impl DesktopApp {
    /// Legacy `DrawD2DText`.
    pub(crate) fn draw_d2d_text(
        &self,
        context: &ID2D1RenderTarget,
        text: &str,
        rect: RECT,
        format: Option<&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat>,
        fill: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
        wrapping: DWRITE_WORD_WRAPPING,
    ) {
        let Some(format) = format else {
            return;
        };
        if text.is_empty() || is_rect_empty_rect(&rect) {
            return;
        }
        self.ensure_brush_cache(context);
        let Some(brush) = self.cached_brush(context, fill) else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wrapping != DWRITE_WORD_WRAPPING_NO_WRAP {
            let width = (rect.right - rect.left).max(1) as f32;
            let height = (rect.bottom - rect.top).max(1) as f32;
            let factory = self.dwrite_factory.as_ref();
            if let Some(factory) = factory {
                // SAFETY: COM call with valid buffers.
                if let Ok(layout) = unsafe {
                    factory.CreateTextLayout(&wide, format, width, height)
                } {
                    // SAFETY: COM setter on a live layout.
                    let _ = unsafe { layout.SetWordWrapping(wrapping) };
                    // SAFETY: drawing on the render target that owns the brush.
                    unsafe {
                        context.DrawTextLayout(
                            windows_numerics::Vector2 {
                                X: rect.left as f32,
                                Y: rect.top as f32,
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                    return;
                }
            }
        }
        let destination = Self::to_d2d_rect_impl(rect);
        // SAFETY: drawing on the render target that owns the brush.
        unsafe {
            context.DrawText(
                &wide,
                format,
                &destination,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// Legacy `DrawStyledItemTextLayout`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_styled_item_text_layout(
        &self,
        context: &ID2D1RenderTarget,
        layout: &IDWriteTextLayout,
        _shadow_key: &str,
        origin: (f32, f32),
        _size: (f32, f32),
        _layout_scale: f32,
        opacity: f32,
        light_theme: bool,
    ) {
        self.ensure_brush_cache(context);
        if !light_theme {
            if let Some(shadow) = self.cached_brush(context, color(0.0, 0.0, 0.0, 0.38 * opacity)) {
                // SAFETY: drawing on the render target that owns the brush.
                unsafe {
                    context.DrawTextLayout(
                        windows_numerics::Vector2 {
                            X: origin.0 + 1.0,
                            Y: origin.1 + 1.0,
                        },
                        layout,
                        &shadow,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
            }
        }
        let Some(text) = self.cached_brush(
            context,
            if light_theme {
                color(0.10, 0.12, 0.16, opacity)
            } else {
                color(1.0, 1.0, 1.0, opacity)
            },
        ) else {
            return;
        };
        // SAFETY: drawing on the render target that owns the brush.
        unsafe {
            context.DrawTextLayout(
                windows_numerics::Vector2 {
                    X: origin.0,
                    Y: origin.1,
                },
                layout,
                &text,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    /// Legacy `DrawItemText`.
    pub(crate) fn draw_item_text(
        &self,
        context: &ID2D1RenderTarget,
        bounds: RECT,
        text: &str,
        selected: bool,
        opacity: f32,
        light_theme: bool,
    ) {
        let (Some(factory), Some(item_format)) =
            (self.dwrite_factory.as_ref(), self.item_text_format.as_ref())
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let text_rect = self.get_item_text_rect(bounds, selected);
        let tw = (text_rect.right - text_rect.left).max(1) as f32;
        let th = (text_rect.bottom - text_rect.top).max(1) as f32;
        let layout_scale = self.get_item_layout_scale(bounds);
        let scale_key = (layout_scale * 1000.0).round() as i32;
        let layout_key = format!(
            "grid\x1f{text}\x1f{}x{}@{scale_key}@{}{}",
            text_rect.right - text_rect.left,
            text_rect.bottom - text_rect.top,
            i32::from(light_theme),
            i32::from(selected)
        );

        let cached = self.item_text_layout_cache.borrow().get(&layout_key).cloned();
        let layout = if let Some(layout) = cached {
            layout
        } else {
            let create_configured = |layout_text: &str, max_width: f32, max_height: f32| {
                let wide: Vec<u16> = layout_text.encode_utf16().collect();
                // SAFETY: COM call with valid buffers.
                let layout = unsafe {
                    factory.CreateTextLayout(&wide, item_format, max_width, max_height)
                }
                .ok()?;
                let range = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: wide.len() as u32,
                };
                // SAFETY: COM setters on a live layout.
                unsafe {
                    let _ = layout.SetFontSize(self.item_font_size * layout_scale, range);
                    if light_theme {
                        let weight = DWRITE_FONT_WEIGHT((self.item_font_weight - 200).max(100));
                        let _ = layout.SetFontWeight(weight, range);
                    }
                    let _ = layout.SetLineSpacing(
                        DWRITE_LINE_SPACING_METHOD_UNIFORM,
                        self.item_font_size * 7.0 / 6.0 * layout_scale,
                        self.item_font_size * 5.0 / 6.0 * layout_scale,
                    );
                }
                Some(layout)
            };

            // 名称两行封顶：超过两行时截到前两行，并在第二行能放下的前提下
            // 末尾补省略号。DWrite 的高度修剪在部分行高下仍会露出第三行笔画，
            // 所以直接在文本层面截断。
            let mut visible_text = text.to_owned();
            if !selected {
                if let Some(measure) = create_configured(text, tw, 10000.0) {
                    // 注意：GetLineMetrics(NULL, 0, &count) 在部分 DirectWrite 版本会
                    // 返回 E_INVALIDARG，但仍会把真实行数写进 count；不能以 HRESULT
                    // 判定成功，否则两行截断永远不会执行。
                    let mut line_count = 0u32;
                    // SAFETY: COM measure call with a writable count.
                    let _ = unsafe { measure.GetLineMetrics(None, &mut line_count) };
                    if line_count > 2 {
                        let mut lines = vec![DWRITE_LINE_METRICS::default(); line_count as usize];
                        let mut actual = 0u32;
                        // SAFETY: the buffer is sized for `line_count` entries.
                        let _ = unsafe { measure.GetLineMetrics(Some(&mut lines), &mut actual) };
                        let actual = (actual as usize).min(lines.len());
                        if actual > 0 {
                            let units: Vec<u16> = text.encode_utf16().collect();
                            let length = visible_text_length_for_line_limit(
                                &lines[..actual],
                                2,
                                units.len(),
                            );
                            let mut prefix =
                                String::from_utf16_lossy(&units[..length.min(units.len())]);
                            // 第二行通常已被占满，追加省略号会挤出第三行，逐字回退。
                            loop {
                                let mut candidate = prefix.clone();
                                candidate.push('\u{2026}');
                                let fits = create_configured(&candidate, tw, 10000.0)
                                    .is_some_and(|candidate_layout| {
                                        let mut count = 0u32;
                                        // SAFETY: COM measure call with a writable count.
                                        // HRESULT 同样不可靠，直接使用写回的 count。
                                        unsafe {
                                            let _ = candidate_layout
                                                .GetLineMetrics(None, &mut count);
                                        }
                                        count <= 2
                                    });
                                if fits || prefix.is_empty() {
                                    visible_text = candidate;
                                    break;
                                }
                                prefix.pop();
                            }
                        }
                    }
                }
            }

            let Some(layout) = create_configured(&visible_text, tw, th) else {
                return;
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            // SAFETY: COM getter with a writable structure.
            let _ = unsafe { layout.GetMetrics(&mut metrics) };
            let mut single_line = metrics.lineCount == 1;
            if !single_line {
                let wide: Vec<u16> = text.encode_utf16().collect();
                // SAFETY: COM measure call.
                if let Ok(measure) = unsafe {
                    factory.CreateTextLayout(&wide, item_format, 10000.0, 10000.0)
                } {
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    };
                    // SAFETY: COM setters/getters on a live layout.
                    unsafe {
                        let _ = measure.SetFontSize(self.item_font_size * layout_scale, range);
                    }
                    let mut measure_metrics = DWRITE_TEXT_METRICS::default();
                    let _ = unsafe { measure.GetMetrics(&mut measure_metrics) };
                    single_line =
                        measure_metrics.widthIncludingTrailingWhitespace <= tw + 2.0;
                }
            }
            if single_line {
                // SAFETY: COM setter on a live layout.
                let _ = unsafe { layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER) };
            }
            self.item_text_layout_cache
                .borrow_mut()
                .insert(layout_key.clone(), layout.clone());
            layout
        };

        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: COM getter with a writable structure.
        let _ = unsafe { layout.GetMetrics(&mut metrics) };
        let mut single_line = metrics.lineCount == 1;
        if !single_line {
            let wide: Vec<u16> = text.encode_utf16().collect();
            // SAFETY: COM measure call.
            if let Ok(measure) = unsafe {
                factory.CreateTextLayout(&wide, item_format, 10000.0, 10000.0)
            } {
                let range = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: wide.len() as u32,
                };
                // SAFETY: COM setters/getters on a live layout.
                unsafe {
                    let _ = measure.SetFontSize(self.item_font_size * layout_scale, range);
                }
                let mut measure_metrics = DWRITE_TEXT_METRICS::default();
                let _ = unsafe { measure.GetMetrics(&mut measure_metrics) };
                single_line = measure_metrics.widthIncludingTrailingWhitespace <= tw + 2.0;
            }
        }
        let mut top = text_rect.top as f32;
        if single_line && selected {
            let collapsed = self.get_item_text_rect(bounds, false);
            let collapsed_height = (collapsed.bottom - collapsed.top) as f32;
            top = collapsed.top as f32 + (collapsed_height - th) * 0.5;
        }
        self.draw_styled_item_text_layout(
            context,
            &layout,
            &layout_key,
            (text_rect.left as f32, top),
            (tw, th),
            layout_scale,
            opacity,
            light_theme,
        );
    }

    /// Legacy `DrawD2DTextEllipsis`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_d2d_text_ellipsis(
        &self,
        context: &ID2D1RenderTarget,
        text: &str,
        rect: RECT,
        format: Option<&IDWriteTextFormat>,
        fill: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
        h_align: DWRITE_TEXT_ALIGNMENT,
        v_align: DWRITE_PARAGRAPH_ALIGNMENT,
        ellipsis: bool,
    ) {
        let (Some(format), Some(factory)) = (format, self.dwrite_factory.as_ref()) else {
            return;
        };
        if text.is_empty() || is_rect_empty_rect(&rect) {
            return;
        }
        self.ensure_brush_cache(context);
        let Some(brush) = self.cached_brush(context, fill) else {
            return;
        };
        let w = (rect.right - rect.left).max(1) as f32;
        let h = (rect.bottom - rect.top).max(1) as f32;
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: COM call with valid buffers.
        let Ok(layout) = (unsafe { factory.CreateTextLayout(&wide, format, w, h) }) else {
            return;
        };
        // SAFETY: COM setters on a live layout.
        unsafe {
            let _ = layout.SetTextAlignment(h_align);
            let _ = layout.SetParagraphAlignment(v_align);
            if ellipsis {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(sign) = factory.CreateEllipsisTrimmingSign(format) {
                    let _ = layout.SetTrimming(&trimming, &sign);
                }
            }
        }
        // SAFETY: drawing on the render target that owns the brush.
        unsafe {
            context.DrawTextLayout(
                windows_numerics::Vector2 {
                    X: rect.left as f32,
                    Y: rect.top as f32,
                },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    /// Legacy `DrawQuickNavItemText`.
    pub(crate) fn draw_quick_nav_item_text(
        &self,
        context: &ID2D1RenderTarget,
        bounds: RECT,
        text: &str,
        _selected: bool,
        light_theme: bool,
    ) {
        let (Some(format), Some(factory)) =
            (self.quick_nav_item_text_format.as_ref(), self.dwrite_factory.as_ref())
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        // SAFETY: COM getter.
        let font_size = unsafe { format.GetFontSize() };
        let line_spacing = (font_size * 1.08).floor().max(1.0);
        let baseline = (font_size * 0.84).floor().max(1.0);
        let text_height = ((line_spacing * 2.0).ceil() as i32).max(1);
        let icon_rect = self.get_quick_nav_item_icon_rect(bounds);
        let horizontal_pad = self.quick_nav_scale(4);
        let top_gap = self.quick_nav_scale(2).max(1);
        let text_top = bounds.top.max(icon_rect.bottom + top_gap);
        let text_rect = RECT {
            left: bounds.left + horizontal_pad,
            top: text_top,
            right: bounds.right - horizontal_pad,
            bottom: bounds.bottom.min(text_top + text_height),
        };
        if is_rect_empty_rect(&text_rect) {
            return;
        }
        let tw = (text_rect.right - text_rect.left).max(1) as f32;
        let th = (text_rect.bottom - text_rect.top).max(1) as f32;
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: COM call with valid buffers.
        let Ok(layout) = (unsafe { factory.CreateTextLayout(&wide, format, tw, th) }) else {
            return;
        };
        // SAFETY: COM setters on a live layout.
        unsafe {
            let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ =
                layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line_spacing, baseline);
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            if let Ok(sign) = factory.CreateEllipsisTrimmingSign(format) {
                let _ = layout.SetTrimming(&trimming, &sign);
            }
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: COM getter with a writable structure.
        let _ = unsafe { layout.GetMetrics(&mut metrics) };
        if metrics.lineCount == 1 {
            // SAFETY: COM setter on a live layout.
            let _ = unsafe { layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER) };
        }

        self.ensure_brush_cache(context);
        let theme = if light_theme {
            &K_QUICK_NAV_LIGHT
        } else {
            &K_QUICK_NAV_DARK
        };
        let Some(text_brush) = self.cached_brush(context, to_d2d_color(theme.item_text, 1.0)) else {
            return;
        };
        let origin = windows_numerics::Vector2 {
            X: text_rect.left as f32,
            Y: text_rect.top as f32,
        };
        if !light_theme {
            if let Some(shadow) = self.cached_brush(context, color(0.0, 0.0, 0.0, 0.38)) {
                // SAFETY: drawing on the render target that owns the brush.
                unsafe {
                    context.DrawTextLayout(
                        windows_numerics::Vector2 {
                            X: origin.X + 1.0,
                            Y: origin.Y + 1.0,
                        },
                        &layout,
                        &shadow,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
            }
        }
        // SAFETY: drawing on the render target that owns the brush.
        unsafe {
            context.DrawTextLayout(origin, &layout, &text_brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    }
}
