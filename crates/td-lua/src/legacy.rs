//! Compatibility runtime for the original TidyDesktop Lua widgets.
//!
//! Legacy widgets draw through globals (`draw.rect`, `draw.circle`, ...) and
//! read `layout`, `sys`, `storage`, `widget` and `l10n`. The runtime records
//! those drawing calls as a display list so the renderer can replay them with
//! Direct2D, which keeps the widget scripts unchanged.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use mlua::{Lua, MultiValue, Table, Value};

use crate::sandbox::{LuaSandbox, LuaSandboxError, SandboxLimits, WidgetHost};
use thiserror::Error;

/// One recorded drawing primitive.
#[derive(Debug, Clone, PartialEq)]
pub enum LegacyDraw {
    /// Filled rectangle with an optional corner radius.
    Rect {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        width: f32,
        /// Height.
        height: f32,
        /// Corner radius.
        radius: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Rectangle outline.
    StrokeRect {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        width: f32,
        /// Height.
        height: f32,
        /// Corner radius.
        radius: f32,
        /// Stroke thickness.
        thickness: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Filled circle.
    Circle {
        /// Center x.
        x: f32,
        /// Center y.
        y: f32,
        /// Radius.
        radius: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Straight line.
    Line {
        /// Start x.
        x1: f32,
        /// Start y.
        y1: f32,
        /// End x.
        x2: f32,
        /// End y.
        y2: f32,
        /// Line width.
        width: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Opacity in `[0, 1]`.
        alpha: f32,
    },
    /// Text run anchored at its top-left corner.
    Text {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Text content.
        text: String,
        /// Font size in widget pixels.
        size: f32,
        /// `0xRRGGBB` color.
        color: u32,
        /// Whether to use a bold face.
        bold: bool,
        /// Opacity in `[0, 1]`.
        alpha: f32,
        /// Wrapping width; `0` means a single unlimited line.
        max_width: f32,
    },
}

/// Geometry passed to legacy `layout.*` calls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LegacyLayout {
    /// Widget width in pixels.
    pub width: f32,
    /// Widget height in pixels.
    pub height: f32,
    /// Grid columns covered by the widget.
    pub columns: u32,
    /// Grid rows covered by the widget.
    pub rows: u32,
    /// Width of one grid cell in pixels.
    pub cell_width: f32,
    /// Height of one grid cell in pixels.
    pub cell_height: f32,
}

impl LegacyLayout {
    /// Scale used by `layout.cu`, matching the legacy 92 x 116 cell unit.
    #[must_use]
    pub fn cell_scale(&self) -> f32 {
        (self.cell_width.max(1.0) / 92.0)
            .min(self.cell_height.max(1.0) / 116.0)
            .max(0.1)
    }
}

/// Source of the local time exposed as `sys.getTime()`.
pub type TimeSource = Arc<dyn Fn() -> [u32; 7] + Send + Sync>;

/// Errors raised while loading or rendering a legacy widget.
#[derive(Debug, Error)]
pub enum LegacyWidgetError {
    /// The package could not be read.
    #[error("legacy widget io error: {0}")]
    Io(#[from] std::io::Error),
    /// `widget.json` could not be parsed.
    #[error("legacy widget metadata error: {0}")]
    Metadata(#[from] serde_json::Error),
    /// The sandbox rejected the script.
    #[error("legacy widget sandbox error: {0}")]
    Sandbox(#[from] LuaSandboxError),
    /// The package has no entry script.
    #[error("legacy widget has no main.lua")]
    MissingEntry,
}

/// A legacy widget instance backed by its own Lua state.
pub struct LegacyWidgetRuntime {
    sandbox: LuaSandbox,
    draws: Arc<Mutex<Vec<LegacyDraw>>>,
    title: String,
}

impl LegacyWidgetRuntime {
    /// Loads a legacy package directory (`widget.json` + `main.lua`).
    pub fn open(
        directory: &Path,
        host: Arc<dyn WidgetHost>,
        limits: SandboxLimits,
        layout: LegacyLayout,
        time: TimeSource,
    ) -> Result<Self, LegacyWidgetError> {
        let metadata: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(directory.join("widget.json"))?)?;
        let script = std::fs::read_to_string(directory.join("main.lua"))
            .map_err(|_| LegacyWidgetError::MissingEntry)?;
        let locales: HashMap<String, String> = metadata["locales"]["zh-CN"]
            .as_object()
            .map(|map| {
                map.iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|text| (key.clone(), text.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let title = metadata["nameKey"]
            .as_str()
            .and_then(|key| locales.get(key))
            .map_or_else(
                || metadata["name"].as_str().unwrap_or("Widget").to_owned(),
                |value: &String| value.clone(),
            );

        let sandbox = LuaSandbox::new(limits, host.clone())?;
        let draws = Arc::new(Mutex::new(Vec::new()));
        install_api(&sandbox, &layout, &locales, host, &draws, time)?;
        sandbox.run(&script)?;

        Ok(Self {
            sandbox,
            draws,
            title,
        })
    }

    /// Returns the localized widget title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Calls the global `render()` and returns the recorded drawing commands.
    pub fn render(&self) -> Result<Vec<LegacyDraw>, LegacyWidgetError> {
        if let Ok(mut draws) = self.draws.lock() {
            draws.clear();
        }
        self.sandbox.call::<mlua::Value, ()>("render", ())?;
        Ok(self
            .draws
            .lock()
            .map(|draws| draws.clone())
            .unwrap_or_default())
    }
}

fn install_api(
    sandbox: &LuaSandbox,
    layout: &LegacyLayout,
    locales: &HashMap<String, String>,
    host: Arc<dyn WidgetHost>,
    draws: &Arc<Mutex<Vec<LegacyDraw>>>,
    time: TimeSource,
) -> Result<(), LuaSandboxError> {
    let lua: &Lua = sandbox.lua();
    let init = |error: mlua::Error| LuaSandboxError::Init(error.to_string());
    let globals = lua.globals();

    let draw = lua.create_table().map_err(init)?;
    push_draw_api(lua, &draw, draws).map_err(init)?;
    globals.set("draw", draw).map_err(init)?;

    let layout_table = lua.create_table().map_err(init)?;
    push_layout_api(lua, &layout_table, *layout).map_err(init)?;
    globals.set("layout", layout_table).map_err(init)?;

    let sys = lua.create_table().map_err(init)?;
    let clock = time.clone();
    let get_time = lua
        .create_function(move |lua, ()| {
            let [year, month, day, weekday, hour, minute, second] = (clock)();
            let table = lua.create_table()?;
            table.set("year", year)?;
            table.set("month", month)?;
            table.set("day", day)?;
            table.set("wday", weekday)?;
            table.set("hour", hour)?;
            table.set("min", minute)?;
            table.set("sec", second)?;
            Ok(table)
        })
        .map_err(init)?;
    sys.set("getTime", get_time).map_err(init)?;
    for name in ["cpu", "gpu", "memory", "battery", "network"] {
        let stub = lua
            .create_function(|lua, ()| lua.create_table())
            .map_err(init)?;
        sys.set(name, stub).map_err(init)?;
    }
    let notify = lua
        .create_function(|_, _args: MultiValue| Ok(()))
        .map_err(init)?;
    sys.set("notify", notify).map_err(init)?;
    globals.set("sys", sys).map_err(init)?;

    let storage = lua.create_table().map_err(init)?;
    let get_host = host.clone();
    let get = lua
        .create_function(move |_, key: String| Ok(get_host.storage_get(&key)))
        .map_err(init)?;
    storage.set("get", get).map_err(init)?;
    let set_host = host.clone();
    let set = lua
        .create_function(move |_, (key, value): (String, String)| {
            set_host.storage_set(&key, &value);
            Ok(())
        })
        .map_err(init)?;
    storage.set("set", set).map_err(init)?;
    globals.set("storage", storage).map_err(init)?;

    let l10n = lua.create_table().map_err(init)?;
    let locale_map = Arc::new(locales.clone());
    let tr = lua
        .create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let key = match values.next() {
                Some(Value::String(text)) => text.to_str()?.to_string(),
                _ => return Ok(String::new()),
            };
            let mut text = locale_map.get(&key).cloned().unwrap_or(key);
            for (index, value) in values.enumerate() {
                let replacement = match value {
                    Value::String(text) => text.to_str()?.to_string(),
                    Value::Integer(number) => number.to_string(),
                    Value::Number(number) => number.to_string(),
                    Value::Boolean(flag) => flag.to_string(),
                    _ => String::new(),
                };
                text = text.replace(&format!("{{{index}}}"), &replacement);
            }
            Ok(text)
        })
        .map_err(init)?;
    l10n.set("tr", tr).map_err(init)?;
    globals.set("l10n", l10n).map_err(init)?;

    let widget = lua.create_table().map_err(init)?;
    let theme = lua
        .create_function(|lua, ()| {
            let table = lua.create_table()?;
            table.set("contentTheme", 0)?;
            table.set("glassEnabled", false)?;
            Ok(table)
        })
        .map_err(init)?;
    widget.set("theme", theme).map_err(init)?;
    globals.set("widget", widget).map_err(init)?;

    Ok(())
}

fn push_layout_api(lua: &Lua, table: &Table, layout: LegacyLayout) -> mlua::Result<()> {
    let width = layout.width;
    let height = layout.height;
    table.set("width", lua.create_function(move |_, ()| Ok(width))?)?;
    table.set("height", lua.create_function(move |_, ()| Ok(height))?)?;
    let columns = layout.columns;
    let rows = layout.rows;
    table.set("columns", lua.create_function(move |_, ()| Ok(columns))?)?;
    table.set("rows", lua.create_function(move |_, ()| Ok(rows))?)?;
    let scale = layout.cell_scale();
    table.set(
        "cu",
        lua.create_function(move |_, value: f64| Ok((value * scale as f64).round().max(1.0)))?,
    )?;
    table.set(
        "fontCu",
        lua.create_function(move |_, value: f64| Ok((value * scale as f64).max(9.0)))?,
    )?;
    table.set("cellWidth", layout.cell_width)?;
    table.set("cellHeight", layout.cell_height)?;
    table.set("cellGap", 4.0f32)?;
    table.set("cellScale", scale)?;
    table.set("barHeight", (24.0 * scale).round())?;
    table.set("sizeClass", if scale >= 1.4 { 2 } else { 1 })?;
    Ok(())
}

fn push_draw_api(
    lua: &Lua,
    table: &Table,
    draws: &Arc<Mutex<Vec<LegacyDraw>>>,
) -> mlua::Result<()> {
    let sink = draws.clone();
    table.set(
        "rect",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = take_number(&mut values, 0.0);
            let y = take_number(&mut values, 0.0);
            let width = take_number(&mut values, 0.0);
            let height = take_number(&mut values, 0.0);
            let color = take_color(&mut values);
            let radius = take_number(&mut values, 0.0);
            let alpha = take_number(&mut values, 1.0);
            push(
                &sink,
                LegacyDraw::Rect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    color,
                    alpha,
                },
            );
            Ok(())
        })?,
    )?;

    let sink = draws.clone();
    table.set(
        "strokeRect",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = take_number(&mut values, 0.0);
            let y = take_number(&mut values, 0.0);
            let width = take_number(&mut values, 0.0);
            let height = take_number(&mut values, 0.0);
            let color = take_color(&mut values);
            let radius = take_number(&mut values, 0.0);
            let thickness = take_number(&mut values, 1.0);
            let alpha = take_number(&mut values, 1.0);
            push(
                &sink,
                LegacyDraw::StrokeRect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    thickness,
                    color,
                    alpha,
                },
            );
            Ok(())
        })?,
    )?;

    let sink = draws.clone();
    table.set(
        "circle",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = take_number(&mut values, 0.0);
            let y = take_number(&mut values, 0.0);
            let radius = take_number(&mut values, 0.0);
            let color = take_color(&mut values);
            let alpha = take_number(&mut values, 1.0);
            push(
                &sink,
                LegacyDraw::Circle {
                    x,
                    y,
                    radius,
                    color,
                    alpha,
                },
            );
            Ok(())
        })?,
    )?;

    let sink = draws.clone();
    table.set(
        "line",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x1 = take_number(&mut values, 0.0);
            let y1 = take_number(&mut values, 0.0);
            let x2 = take_number(&mut values, 0.0);
            let y2 = take_number(&mut values, 0.0);
            let width = take_number(&mut values, 1.0);
            let color = take_color(&mut values);
            let alpha = take_number(&mut values, 1.0);
            push(
                &sink,
                LegacyDraw::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    width,
                    color,
                    alpha,
                },
            );
            Ok(())
        })?,
    )?;

    let sink = draws.clone();
    table.set(
        "text",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = take_number(&mut values, 0.0);
            let y = take_number(&mut values, 0.0);
            let text = take_text(&mut values).unwrap_or_default();
            let size = take_number(&mut values, 12.0);
            let color = take_color(&mut values);
            let max_width = take_number(&mut values, 0.0);
            let bold = take_bool(&mut values, false);
            let alpha = take_number(&mut values, 1.0);
            push(
                &sink,
                LegacyDraw::Text {
                    x,
                    y,
                    text,
                    size,
                    color,
                    bold,
                    alpha,
                    max_width,
                },
            );
            Ok(())
        })?,
    )?;

    table.set(
        "measureText",
        lua.create_function(|lua, args: MultiValue| {
            let mut values = args.into_iter();
            let text = take_text(&mut values).unwrap_or_default();
            let size = take_number(&mut values, 12.0);
            let bold = take_bool(&mut values, false);
            let table = lua.create_table()?;
            table.set("width", measure_text(&text, size, bold))?;
            table.set("height", f64::from(size * 1.32))?;
            Ok(table)
        })?,
    )?;

    for name in ["pushClip", "popClip", "icon", "fa", "fluent", "image"] {
        table.set(name, lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    }
    Ok(())
}

fn push(sink: &Arc<Mutex<Vec<LegacyDraw>>>, draw: LegacyDraw) {
    if let Ok(mut draws) = sink.lock() {
        draws.push(draw);
    }
}

fn take_number(values: &mut impl Iterator<Item = Value>, default: f32) -> f32 {
    match values.next() {
        Some(Value::Integer(value)) => value as f32,
        Some(Value::Number(value)) => value as f32,
        _ => default,
    }
}

fn take_color(values: &mut impl Iterator<Item = Value>) -> u32 {
    match values.next() {
        Some(Value::Integer(value)) => value as u32,
        Some(Value::Number(value)) => value as u32,
        _ => 0xFFFFFF,
    }
}

fn take_bool(values: &mut impl Iterator<Item = Value>, default: bool) -> bool {
    match values.next() {
        Some(Value::Boolean(value)) => value,
        _ => default,
    }
}

fn take_text(values: &mut impl Iterator<Item = Value>) -> Option<String> {
    match values.next() {
        Some(Value::String(text)) => text.to_str().ok().map(|text| text.to_owned()),
        Some(Value::Integer(value)) => Some(value.to_string()),
        Some(Value::Number(value)) => Some(value.to_string()),
        _ => None,
    }
}

fn measure_text(text: &str, size: f32, bold: bool) -> f64 {
    let width: f32 = text
        .chars()
        .map(|character| {
            if character.is_ascii() {
                size * 0.54
            } else {
                size
            }
        })
        .sum();
    f64::from(width * if bold { 1.05 } else { 1.0 })
}

/// UTC fallback used when the host does not provide local time.
#[must_use]
pub fn utc_now() -> [u32; 7] {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0) as i64;
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let weekday = (days + 4).rem_euclid(7) as u32;
    [
        year as u32,
        month as u32,
        day as u32,
        weekday,
        (seconds_of_day / 3600) as u32,
        ((seconds_of_day % 3600) / 60) as u32,
        (seconds_of_day % 60) as u32,
    ]
}

/// Howard Hinnant's `civil_from_days` algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::{utc_now, LegacyDraw, LegacyLayout, LegacyWidgetRuntime};
    use crate::sandbox::{NullHost, SandboxLimits};
    use std::sync::Arc;

    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn package(script: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "neatpane-legacy-widget-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        std::fs::write(
            root.join("widget.json"),
            r#"{"name":"Legacy","locales":{"zh-CN":{"t":"标题"}}}"#,
        )
        .expect("metadata");
        std::fs::write(root.join("main.lua"), script).expect("script");
        root
    }

    fn runtime(root: &std::path::Path) -> LegacyWidgetRuntime {
        LegacyWidgetRuntime::open(
            root,
            Arc::new(NullHost),
            SandboxLimits::default(),
            LegacyLayout {
                width: 276.0,
                height: 928.0,
                columns: 3,
                rows: 8,
                cell_width: 92.0,
                cell_height: 116.0,
            },
            Arc::new(|| [2026, 12, 14, 0, 9, 30, 0]),
        )
        .expect("runtime")
    }

    #[test]
    fn records_rect_circle_line_and_text() {
        let root = package(
            r#"
            function render()
              local w = layout.width()
              draw.rect(0, 0, w, 20, 0x112233, 4, 0.5)
              draw.circle(10, 10, 5, 0xFF0000, 1)
              draw.line(0, 0, 10, 10, 2, 0x00FF00, 0.8)
              draw.text(2, 3, "hi", 12, 0xFFFFFF, 0, true)
            end
            "#,
        );
        let draws = runtime(&root).render().expect("render");
        assert!(matches!(
            draws[0],
            LegacyDraw::Rect { color: 0x112233, alpha, .. } if (alpha - 0.5).abs() < 0.001
        ));
        assert!(matches!(
            draws[1],
            LegacyDraw::Circle {
                color: 0xFF0000,
                ..
            }
        ));
        assert!(matches!(draws[2], LegacyDraw::Line { width: 2.0, .. }));
        assert!(matches!(
            &draws[3],
            LegacyDraw::Text { text, bold: true, .. } if text == "hi"
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn exposes_layout_time_and_locale_strings() {
        let root = package(
            r#"
            function render()
              local t = sys.getTime()
              local label = l10n.tr("t") .. ":" .. layout.columns() .. ":" .. tostring(t.hour)
              draw.text(0, 0, label, 10, 0xFFFFFF)
            end
            "#,
        );
        let draws = runtime(&root).render().expect("render");
        assert!(matches!(
            &draws[0],
            LegacyDraw::Text { text, .. } if text == "标题:3:9"
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn utc_clock_is_well_formed() {
        let [year, month, day, weekday, hour, minute, second] = utc_now();
        assert!((1970..=2200).contains(&year));
        assert!((1..=12).contains(&month));
        assert!((1..=31).contains(&day));
        assert!(weekday < 7);
        assert!(hour < 24 && minute < 60 && second < 60);
    }
}
