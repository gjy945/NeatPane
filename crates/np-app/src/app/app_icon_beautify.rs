//! Pixel pipeline behind the legacy icon beautification option.
//!
//! Ported from the `BeautifyIconPixels` half of `src/app/app_bitmap_cache.cpp`.

use crate::app::desktop_app::DesktopApp;
use crate::constants::{ICON_BEAUTIFY_CORNER_EXPONENT, ICON_BEAUTIFY_CORNER_RADIUS_RATIO};

#[derive(Clone, Copy, Default)]
struct IconColor {
    r: i32,
    g: i32,
    b: i32,
}

#[derive(Clone, Copy, Default)]
struct IconBackgroundPaint {
    start: IconColor,
    end: IconColor,
    border: IconColor,
    opacity: i32,
    gradient: bool,
    gradient_direction: i32,
}

#[derive(Default, Clone, Copy)]
struct VisibleBounds {
    has_visible_pixels: bool,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

fn pixel_alpha(pixel: u32) -> i32 {
    ((pixel >> 24) & 0xff) as i32
}

fn pack_bgra(b: i32, g: i32, r: i32, a: i32) -> u32 {
    ((a.clamp(0, 255) as u32) << 24)
        | ((r.clamp(0, 255) as u32) << 16)
        | ((g.clamp(0, 255) as u32) << 8)
        | b.clamp(0, 255) as u32
}

fn pack_premultiplied_rgb(r: i32, g: i32, b: i32, a: i32) -> u32 {
    pack_bgra((b * a + 127) / 255, (g * a + 127) / 255, (r * a + 127) / 255, a)
}

fn mix_color(start: IconColor, end: IconColor, amount: f32) -> IconColor {
    let amount = amount.clamp(0.0, 1.0);
    IconColor {
        r: (start.r as f32 + (end.r - start.r) as f32 * amount).round() as i32,
        g: (start.g as f32 + (end.g - start.g) as f32 * amount).round() as i32,
        b: (start.b as f32 + (end.b - start.b) as f32 * amount).round() as i32,
    }
}

fn color_luma(color: IconColor) -> i32 {
    (color.r * 299 + color.g * 587 + color.b * 114) / 1000
}

fn auto_icon_border_color(start: IconColor, end: IconColor) -> IconColor {
    let mid = mix_color(start, end, 0.5);
    let delta = if color_luma(mid) >= 128 { -34 } else { 34 };
    IconColor {
        r: (mid.r + delta).clamp(0, 255),
        g: (mid.g + delta).clamp(0, 255),
        b: (mid.b + delta).clamp(0, 255),
    }
}

fn icon_color_from_floats(r: f32, g: f32, b: f32) -> IconColor {
    IconColor {
        r: (r.clamp(0.0, 1.0) * 255.0).round() as i32,
        g: (g.clamp(0.0, 1.0) * 255.0).round() as i32,
        b: (b.clamp(0.0, 1.0) * 255.0).round() as i32,
    }
}

fn rounded_rect_mask_alpha(x: i32, y: i32, width: i32, height: i32, radius: f32) -> i32 {
    let px = x as f32 + 0.5;
    let py = y as f32 + 0.5;
    let left = radius;
    let top = radius;
    let right = width as f32 - radius;
    let bottom = height as f32 - radius;
    let dx = if px < left {
        left - px
    } else if px > right {
        px - right
    } else {
        0.0
    };
    let dy = if py < top {
        top - py
    } else if py > bottom {
        py - bottom
    } else {
        0.0
    };
    let distance = (dx.powf(ICON_BEAUTIFY_CORNER_EXPONENT)
        + dy.powf(ICON_BEAUTIFY_CORNER_EXPONENT))
    .powf(1.0 / ICON_BEAUTIFY_CORNER_EXPONENT);
    let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
    (coverage * 255.0).round() as i32
}

fn scale_premultiplied_pixel(pixel: u32, scale: i32) -> u32 {
    if scale <= 0 || pixel_alpha(pixel) == 0 {
        return 0;
    }
    if scale >= 255 {
        return pixel;
    }
    let b = (pixel & 0xff) as i32;
    let g = ((pixel >> 8) & 0xff) as i32;
    let r = ((pixel >> 16) & 0xff) as i32;
    let a = pixel_alpha(pixel);
    pack_bgra(
        (b * scale + 127) / 255,
        (g * scale + 127) / 255,
        (r * scale + 127) / 255,
        (a * scale + 127) / 255,
    )
}

fn source_over_premultiplied(src: u32, dst: u32) -> u32 {
    let sa = pixel_alpha(src);
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let sb = (src & 0xff) as i32;
    let sg = ((src >> 8) & 0xff) as i32;
    let sr = ((src >> 16) & 0xff) as i32;
    let db = (dst & 0xff) as i32;
    let dg = ((dst >> 8) & 0xff) as i32;
    let dr = ((dst >> 16) & 0xff) as i32;
    let da = pixel_alpha(dst);
    pack_bgra(
        sb + (db * inv + 127) / 255,
        sg + (dg * inv + 127) / 255,
        sr + (dr * inv + 127) / 255,
        sa + (da * inv + 127) / 255,
    )
}

fn sample_bgra_bilinear(pixels: &[u32], width: i32, height: i32, x: f32, y: f32) -> u32 {
    let x = x.clamp(0.0, (width.saturating_sub(1)).max(0) as f32);
    let y = y.clamp(0.0, (height.saturating_sub(1)).max(0) as f32);
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x0 + 1).min(width - 1).max(0);
    let y1 = (y0 + 1).min(height - 1).max(0);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let index = |ix: i32, iy: i32| pixels[(iy * width + ix) as usize];
    let p00 = index(x0, y0);
    let p10 = index(x1, y0);
    let p01 = index(x0, y1);
    let p11 = index(x1, y1);
    let channel = |shift: u32| -> i32 {
        let c00 = ((p00 >> shift) & 0xff) as f32;
        let c10 = ((p10 >> shift) & 0xff) as f32;
        let c01 = ((p01 >> shift) & 0xff) as f32;
        let c11 = ((p11 >> shift) & 0xff) as f32;
        let top = c00 + (c10 - c00) * fx;
        let bottom = c01 + (c11 - c01) * fx;
        (top + (bottom - top) * fy).round() as i32
    };
    pack_bgra(channel(0), channel(8), channel(16), channel(24))
}

fn analyze_visible_bounds(pixels: &[u32], width: i32, height: i32) -> VisibleBounds {
    let mut bounds = VisibleBounds {
        has_visible_pixels: false,
        left: width,
        top: height,
        right: -1,
        bottom: -1,
    };
    for y in 0..height {
        for x in 0..width {
            if pixel_alpha(pixels[(y * width + x) as usize]) > 16 {
                bounds.has_visible_pixels = true;
                bounds.left = bounds.left.min(x);
                bounds.top = bounds.top.min(y);
                bounds.right = bounds.right.max(x);
                bounds.bottom = bounds.bottom.max(y);
            }
        }
    }
    bounds
}

fn fill_rounded_icon_background(
    output: &mut [u32],
    width: i32,
    height: i32,
    radius: f32,
    paint: &IconBackgroundPaint,
) {
    for y in 0..height {
        let y_t = if height > 1 {
            y as f32 / (height - 1) as f32
        } else {
            0.0
        };
        for x in 0..width {
            let x_t = if width > 1 {
                x as f32 / (width - 1) as f32
            } else {
                0.0
            };
            let gradient_t = if paint.gradient {
                match paint.gradient_direction {
                    1 => x_t,
                    2 => (x_t + y_t) * 0.5,
                    3 => (x_t + (1.0 - y_t)) * 0.5,
                    _ => y_t,
                }
            } else {
                0.0
            };
            let fill = mix_color(paint.start, paint.end, gradient_t);
            let mask = rounded_rect_mask_alpha(x, y, width, height, radius);
            let inner_width = (width - 2).max(1);
            let inner_height = (height - 2).max(1);
            let inner_mask = rounded_rect_mask_alpha(
                x - 1,
                y - 1,
                inner_width,
                inner_height,
                (radius - 1.0).max(1.0),
            );
            let border_mix = if mask > 0 {
                (mask - inner_mask).clamp(0, 255) as f32 / mask as f32
            } else {
                0.0
            };
            let red = (fill.r as f32 + (paint.border.r - fill.r) as f32 * border_mix).round() as i32;
            let green =
                (fill.g as f32 + (paint.border.g - fill.g) as f32 * border_mix).round() as i32;
            let blue =
                (fill.b as f32 + (paint.border.b - fill.b) as f32 * border_mix).round() as i32;
            let alpha = (mask * paint.opacity + 127) / 255;
            output[(y * width + x) as usize] = pack_premultiplied_rgb(red, green, blue, alpha);
        }
    }
}

fn make_icon_source_shadow(sampled: u32, mask: i32, opacity: i32) -> u32 {
    if mask <= 0 || opacity <= 0 {
        return 0;
    }
    let alpha = pixel_alpha(sampled);
    if alpha <= 0 {
        return 0;
    }
    let shadow_alpha = (alpha * mask * opacity + 255 * 255 / 2) / (255 * 255);
    pack_premultiplied_rgb(48, 58, 72, shadow_alpha)
}

/// Applies the legacy icon beautification plate to a BGRA icon buffer.
#[must_use]
pub(crate) fn beautify_icon_pixels(
    source: &[u32],
    width: i32,
    height: i32,
    app: &DesktopApp,
) -> Vec<u32> {
    let bounds = analyze_visible_bounds(source, width, height);
    if !bounds.has_visible_pixels {
        return source.to_vec();
    }
    let radius = (6.0f32).max((width.min(height) as f32) * ICON_BEAUTIFY_CORNER_RADIUS_RATIO);
    let mut paint = IconBackgroundPaint {
        start: icon_color_from_floats(
            app.icon_beautify_bg_start_r,
            app.icon_beautify_bg_start_g,
            app.icon_beautify_bg_start_b,
        ),
        end: icon_color_from_floats(
            app.icon_beautify_bg_end_r,
            app.icon_beautify_bg_end_g,
            app.icon_beautify_bg_end_b,
        ),
        opacity: (app.icon_beautify_bg_opacity * 255.0).round().clamp(0.0, 255.0) as i32,
        gradient: app.icon_beautify_gradient_enabled,
        gradient_direction: app.icon_beautify_gradient_direction,
        ..IconBackgroundPaint::default()
    };
    paint.border = auto_icon_border_color(paint.start, paint.end);
    if !paint.gradient {
        paint.end = paint.start;
    }

    let mut output = vec![0u32; source.len()];
    fill_rounded_icon_background(&mut output, width, height, radius, &paint);

    let source_width = (bounds.right - bounds.left + 1).max(1);
    let source_height = (bounds.bottom - bounds.top + 1).max(1);
    let padding = 5.max((width.min(height) as f32 * 0.16).round() as i32);
    let max_width = (width - padding * 2).max(1);
    let max_height = (height - padding * 2).max(1);
    let scale = (max_width as f32 / source_width as f32)
        .min(max_height as f32 / source_height as f32);
    let dest_width = (source_width as f32 * scale).round().max(1.0) as i32;
    let dest_height = (source_height as f32 * scale).round().max(1.0) as i32;
    let dest_left = (width - dest_width) / 2;
    let dest_top = (height - dest_height) / 2;

    const SHADOW_PASSES: [(i32, i32, i32); 7] = [
        (0, 1, 42),
        (-1, 1, 22),
        (1, 1, 22),
        (0, 2, 18),
        (-1, 0, 14),
        (1, 0, 14),
        (0, -1, 10),
    ];

    let sample_at = |x: i32, y: i32| {
        let sx = bounds.left as f32
            + ((x as f32 + 0.5) / dest_width as f32) * source_width as f32
            - 0.5;
        let sy = bounds.top as f32
            + ((y as f32 + 0.5) / dest_height as f32) * source_height as f32
            - 0.5;
        sample_bgra_bilinear(source, width, height, sx, sy)
    };

    for y in 0..dest_height {
        for x in 0..dest_width {
            let sampled = sample_at(x, y);
            if pixel_alpha(sampled) == 0 {
                continue;
            }
            let out_x = dest_left + x;
            let out_y = dest_top + y;
            for &(dx, dy, opacity) in &SHADOW_PASSES {
                let shadow_x = out_x + dx;
                let shadow_y = out_y + dy;
                if shadow_x < 0
                    || shadow_y < 0
                    || shadow_x >= width
                    || shadow_y >= height
                {
                    continue;
                }
                let mask =
                    rounded_rect_mask_alpha(shadow_x, shadow_y, width, height, radius);
                let shadow = make_icon_source_shadow(sampled, mask, opacity);
                let index = (shadow_y * width + shadow_x) as usize;
                output[index] = source_over_premultiplied(shadow, output[index]);
            }
        }
    }

    for y in 0..dest_height {
        for x in 0..dest_width {
            let mut sampled = sample_at(x, y);
            let out_x = dest_left + x;
            let out_y = dest_top + y;
            if out_x < 0 || out_y < 0 || out_x >= width || out_y >= height {
                continue;
            }
            let mask = rounded_rect_mask_alpha(out_x, out_y, width, height, radius);
            sampled = scale_premultiplied_pixel(sampled, mask);
            let index = (out_y * width + out_x) as usize;
            output[index] = source_over_premultiplied(sampled, output[index]);
        }
    }
    output
}
