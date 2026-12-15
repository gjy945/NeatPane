//! Port of legacy `src/app/app_glass_render.cpp`.
//!
//! Native glass border rendering. The backend status text needs the desktop
//! backdrop compositor and lands with that suite.

use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1DeviceContext, ID2D1GradientStopCollection, ID2D1RenderTarget,
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT,
};
use windows_numerics::Vector2;

use crate::app::desktop_app::DesktopApp;
use crate::utils::is_rect_empty_rect;

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn mix_white(value: f32, amount: f32) -> f32 {
    (value + (1.0 - value) * amount).clamp(0.0, 1.0)
}

fn corner_brush(
    target: &ID2D1RenderTarget,
    bounds: &windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F,
    use_lower_right: bool,
    stops: &ID2D1GradientStopCollection,
) -> Option<ID2D1Brush> {
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    let center = if use_lower_right {
        Vector2 {
            X: bounds.right,
            Y: bounds.bottom,
        }
    } else {
        Vector2 {
            X: bounds.left,
            Y: bounds.top,
        }
    };
    let properties = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
        center,
        gradientOriginOffset: Vector2 { X: 0.0, Y: 0.0 },
        radiusX: width,
        radiusY: height,
    };
    // SAFETY: plain D2D radial gradient brush creation.
    let brush = unsafe { target.CreateRadialGradientBrush(&properties, None, stops) }.ok()?;
    brush.cast::<ID2D1Brush>().ok()
}

impl DesktopApp {
    /// Legacy `DrawGlassBorder`.
    /// Legacy `GetGlassBackendStatusText`.
    #[must_use]
    pub(crate) fn get_glass_backend_status_text(&self) -> String {
        let compositor = self.desktop_backdrop_compositor.borrow();
        if compositor.is_available() {
            let mut status = crate::l10n::tr("glass.dwm_enabled");
            status.push_str(&crate::l10n::tr("glass.glass_panel"));
            status.push_str(&compositor.panel_count().to_string());
            status.push_str(&crate::l10n::tr("glass.syncing"));
            return status;
        }

        let mut status = crate::l10n::tr("glass.dwm_unavailable");
        if !compositor.last_error().is_empty() {
            status.push('：');
            status.push_str(compositor.last_error());
        }
        status
    }

    pub(crate) fn draw_glass_border_impl(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        border_color: D2D1_COLOR_F,
        stroke_width: f32,
    ) -> bool {
        if border_color.a <= 0.0 || is_rect_empty_rect(&frame) {
            return false;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return false;
        };
        let bright = color(
            mix_white(border_color.r, 0.58),
            mix_white(border_color.g, 0.58),
            mix_white(border_color.b, 0.58),
            (border_color.a * 0.91).clamp(0.0, 1.0),
        );
        let lower_right = color(
            mix_white(border_color.r, 0.18),
            mix_white(border_color.g, 0.18),
            mix_white(border_color.b, 0.18),
            (border_color.a * 0.82).clamp(0.0, 1.0),
        );
        let upper_left_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: bright,
            },
            D2D1_GRADIENT_STOP {
                position: 0.46,
                color: color(bright.r, bright.g, bright.b, bright.a * 0.55),
            },
            D2D1_GRADIENT_STOP {
                position: 0.82,
                color: color(bright.r, bright.g, bright.b, bright.a * 0.20),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: color(bright.r, bright.g, bright.b, bright.a * 0.12),
            },
        ];
        let lower_right_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: lower_right,
            },
            D2D1_GRADIENT_STOP {
                position: 0.46,
                color: color(
                    lower_right.r,
                    lower_right.g,
                    lower_right.b,
                    lower_right.a * 0.55,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 0.82,
                color: color(
                    lower_right.r,
                    lower_right.g,
                    lower_right.b,
                    lower_right.a * 0.20,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: color(
                    lower_right.r,
                    lower_right.g,
                    lower_right.b,
                    lower_right.a * 0.12,
                ),
            },
        ];
        // SAFETY: plain D2D gradient stop creation.
        let Ok(upper_left_collection) = (unsafe {
            target.CreateGradientStopCollection(
                &upper_left_stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )
        }) else {
            return false;
        };
        // SAFETY: plain D2D gradient stop creation.
        let Ok(lower_right_collection) = (unsafe {
            target.CreateGradientStopCollection(
                &lower_right_stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )
        }) else {
            return false;
        };

        let outer_rect = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
            left: frame.left as f32,
            top: frame.top as f32,
            right: frame.right as f32,
            bottom: frame.bottom as f32,
        };
        let Some(upper_left_brush) =
            corner_brush(&target, &outer_rect, false, &upper_left_collection)
        else {
            return false;
        };
        let Some(lower_right_brush) =
            corner_brush(&target, &outer_rect, true, &lower_right_collection)
        else {
            return false;
        };

        let outer = D2D1_ROUNDED_RECT {
            rect: outer_rect,
            radiusX: radius,
            radiusY: radius,
        };
        for brush in [&upper_left_brush, &lower_right_brush] {
            // SAFETY: the brush and geometry are live.
            unsafe {
                brush.SetOpacity(0.24);
                context.DrawRoundedRectangle(
                    &outer,
                    brush,
                    stroke_width + 1.35,
                    None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
                );
                brush.SetOpacity(1.0);
                context.DrawRoundedRectangle(
                    &outer,
                    brush,
                    stroke_width,
                    None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
                );
            }
        }

        let inset = 0.85f32.max(stroke_width * 0.85);
        let inner_rect = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
            left: frame.left as f32 + inset,
            top: frame.top as f32 + inset,
            right: frame.right as f32 - inset,
            bottom: frame.bottom as f32 - inset,
        };
        if inner_rect.right > inner_rect.left && inner_rect.bottom > inner_rect.top {
            let dark_alpha = (border_color.a * 0.30).clamp(0.015, 0.14);
            let inner_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: color(0.0, 0.0, 0.0, dark_alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.46,
                    color: color(0.0, 0.0, 0.0, dark_alpha * 0.32),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.82,
                    color: color(0.0, 0.0, 0.0, dark_alpha * 0.10),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: color(0.0, 0.0, 0.0, 0.0),
                },
            ];
            // SAFETY: plain D2D resources.
            if let Ok(inner_collection) = unsafe {
                target.CreateGradientStopCollection(
                    &inner_stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                )
            } {
                let inner_upper = corner_brush(&target, &inner_rect, false, &inner_collection);
                let inner_lower = corner_brush(&target, &inner_rect, true, &inner_collection);
                if let (Some(inner_upper), Some(inner_lower)) = (inner_upper, inner_lower) {
                    let corner = (radius - inset).max(0.0);
                    let inner = D2D1_ROUNDED_RECT {
                        rect: inner_rect,
                        radiusX: corner,
                        radiusY: corner,
                    };
                    let inner_stroke = 0.65f32.max(stroke_width * 0.65);
                    // SAFETY: the brushes and geometry are live.
                    unsafe {
                        context.DrawRoundedRectangle(
                            &inner,
                            &inner_upper,
                            inner_stroke,
                            None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
                        );
                        context.DrawRoundedRectangle(
                            &inner,
                            &inner_lower,
                            inner_stroke,
                            None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
                        );
                    }
                }
            }
        }
        true
    }
}
