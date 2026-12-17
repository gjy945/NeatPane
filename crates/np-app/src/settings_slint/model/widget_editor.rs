//! 组件编辑器页的模型构建与交互（设置窗口 Slint UI 线程）。

use std::rc::Rc;

use slint::{Color, Model, ModelRc, SharedString, VecModel};

use super::super::ui::{MainWindow, UiContext};
use super::super::WidgetEditorRow;
use super::{jbool, jnum, jstr, refresh_widgets, request, toast};
use crate::json_value::JsonValue;
use crate::settings::web_settings_commands::format_g6;

fn base_row(index: i32, kind: i32, key: &str, label: &str) -> WidgetEditorRow {
    WidgetEditorRow {
        index,
        kind,
        key: SharedString::from(key),
        source: SharedString::from(if !key.is_empty() {
            format!("we.set.{key}")
        } else {
            String::new()
        }),
        label: SharedString::from(label),
        text: SharedString::default(),
        value: 0.0,
        min: 0.0,
        max: 1.0,
        options: ModelRc::new(VecModel::from(Vec::<SharedString>::new())),
        selected: 0,
        active: false,
        disabled: false,
        color: Color::from_rgb_u8(0, 0, 0),
    }
}

fn color_from_hex(hex: i64) -> Color {
    Color::from_rgb_u8(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

fn parse_color(text: &str) -> i64 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return i64::from_str_radix(hex, 16).unwrap_or(0) & 0xFF_FFFF;
    }
    if let Some(hex) = trimmed.strip_prefix('#') {
        return i64::from_str_radix(hex, 16).unwrap_or(0) & 0xFF_FFFF;
    }
    if let Ok(value) = trimmed.parse::<i64>() {
        return value & 0xFF_FFFF;
    }
    i64::from_str_radix(trimmed, 16).unwrap_or(0) & 0xFF_FFFF
}

fn option_strings(item: &JsonValue, key: &str) -> Vec<SharedString> {
    item.find(key)
        .map(|list| {
            list.array
                .iter()
                .map(|value| SharedString::from(value.string.clone()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn setting_row(item: &JsonValue) -> Option<WidgetEditorRow> {
    let key = jstr(item, "key");
    if key.is_empty() {
        return None;
    }
    let setting_type = jstr(item, "type");
    let kind = match setting_type.as_str() {
        "bool" => 6,
        "int" => 9,
        "float" => 8,
        "color" => 7,
        "select" => 10,
        _ => 4,
    };
    let mut row = base_row(-1, kind, &key, &jstr(item, "label"));
    let mut value = jstr(item, "value");
    if value.is_empty() {
        value = jstr(item, "default");
    }
    match kind {
        6 => {
            row.active = value == "1" || value == "true";
        }
        9 => {
            row.value = value.parse::<f32>().unwrap_or(0.0).round();
            row.min = jnum(item, "min") as f32;
            row.max = jnum(item, "max") as f32;
            if row.max <= row.min {
                row.max = row.min + 1.0;
            }
            row.text = SharedString::from(format!("{}", row.value.round() as i64));
        }
        8 => {
            row.value = value.parse::<f32>().unwrap_or(0.0);
            row.min = jnum(item, "min") as f32;
            row.max = jnum(item, "max") as f32;
            if row.max <= row.min {
                row.max = row.min + 1.0;
            }
            row.text = SharedString::from(format_g6(f64::from(row.value)));
        }
        7 => {
            let hex = parse_color(&value);
            row.value = hex as f32;
            row.color = color_from_hex(hex);
            row.text = SharedString::from(format!("#{hex:06X}"));
        }
        10 => {
            let options = option_strings(item, "options");
            let mut selected = 0;
            for (index, option) in options.iter().enumerate() {
                if option.as_str() == value {
                    selected = index as i32;
                    break;
                }
            }
            row.options = ModelRc::new(VecModel::from(options));
            row.selected = selected;
        }
        _ => {
            row.text = SharedString::from(value);
        }
    }
    Some(row)
}

fn imgui_row(control: &JsonValue) -> Option<WidgetEditorRow> {
    let index = control
        .find("index")
        .map(|value| value.number as i32)
        .unwrap_or(0);
    let label = jstr(control, "label");
    let kind_name = jstr(control, "kind");
    let kind = match kind_name.as_str() {
        "text" => 0,
        "textWrapped" => 1,
        "separator" => 2,
        "spacing" => 14,
        "button" => 3,
        "inputText" => 4,
        "input" => 5,
        "checkbox" => 6,
        "color" => 7,
        "sliderFloat" => 8,
        "sliderInt" => 9,
        "combo" => 10,
        "selectable" => 11,
        "radio" => 12,
        "collapsingHeader" | "treeNode" => 13,
        _ => return None,
    };
    let mut row = base_row(index, kind, "", &label);
    row.disabled = jbool(control, "disabled");
    match kind {
        0 | 1 => {
            row.text = SharedString::from(jstr(control, "text"));
        }
        3 => {
            if row.label.is_empty() {
                row.label = SharedString::from(jstr(control, "text"));
            }
        }
        4 | 5 => {
            row.text = SharedString::from(jstr(control, "text"));
        }
        6 | 11 | 12 | 13 => {
            row.active = jbool(control, "active");
        }
        7 => {
            let hex = control
                .find("value")
                .map(|value| value.number as i64)
                .unwrap_or(0)
                & 0xFF_FFFF;
            row.value = hex as f32;
            row.color = color_from_hex(hex);
            row.text = SharedString::from(format!("#{hex:06X}"));
        }
        8 => {
            row.value = jnum(control, "value") as f32;
            row.min = jnum(control, "min") as f32;
            row.max = jnum(control, "max") as f32;
            if row.max <= row.min {
                row.max = row.min + 1.0;
            }
            row.text = SharedString::from(format_g6(f64::from(row.value)));
        }
        9 => {
            row.value = jnum(control, "value").round() as f32;
            row.min = jnum(control, "min").round() as f32;
            row.max = jnum(control, "max").round() as f32;
            if row.max <= row.min {
                row.max = row.min + 1.0;
            }
            row.text = SharedString::from(format!("{}", row.value.round() as i64));
        }
        10 => {
            let options = option_strings(control, "options");
            row.options = ModelRc::new(VecModel::from(options));
            row.selected = jnum(control, "selected") as i32;
            row.source = SharedString::from(format!("we.combo.{index}"));
        }
        _ => {}
    }
    Some(row)
}

fn build_rows(data: &JsonValue) -> Vec<WidgetEditorRow> {
    let mut rows = Vec::new();
    let presets = data
        .find("presets")
        .map(|value| value.array.clone())
        .unwrap_or_default();
    if !presets.is_empty() {
        let current = jstr(data, "currentPreset");
        let mut selected = 0;
        let mut options = Vec::with_capacity(presets.len());
        for (index, preset) in presets.iter().enumerate() {
            if jstr(preset, "id") == current {
                selected = index as i32;
            }
            options.push(SharedString::from(jstr(preset, "label")));
        }
        let mut row = base_row(-1, 10, "__preset", "样式预设");
        row.options = ModelRc::new(VecModel::from(options));
        row.selected = selected;
        rows.push(row);
    }
    if let Some(settings) = data.find("settings") {
        for item in &settings.array {
            if let Some(row) = setting_row(item) {
                rows.push(row);
            }
        }
    }
    let appearance = data
        .find("appearance")
        .map(|value| value.array.clone())
        .unwrap_or_default();
    if !appearance.is_empty() {
        let mut separator = base_row(-1, 2, "", "");
        separator.text = SharedString::from("外观");
        rows.push(separator);
        for item in &appearance {
            if let Some(row) = setting_row(item) {
                rows.push(row);
            }
        }
    }
    if let Some(imgui) = data.find("imgui") {
        for control in &imgui.array {
            if let Some(row) = imgui_row(control) {
                rows.push(row);
            }
        }
    }
    rows
}

fn apply_payload(ui: &MainWindow, ctx: &Rc<UiContext>, result: Result<JsonValue, String>) {
    match result {
        Ok(data) if jbool(&data, "ok") => {
            let rows = build_rows(&data);
            let name = jstr(&data, "name");
            let error = jstr(&data, "error");
            {
                let mut state = ctx.state.borrow_mut();
                state.widget_editor_name = name.clone();
                state.widget_editor_rows = rows.clone();
            }
            ui.set_widget_editor_name(SharedString::from(name));
            ui.set_widget_editor_error(SharedString::from(error));
            ui.set_widget_editor_rows(ModelRc::new(VecModel::from(rows)));
        }
        Ok(data) => {
            let error = jstr(&data, "error");
            ctx.state.borrow_mut().widget_editor_rows.clear();
            ui.set_widget_editor_rows(ModelRc::new(VecModel::from(Vec::<WidgetEditorRow>::new())));
            ui.set_widget_editor_error(SharedString::from(error));
        }
        Err(error) => {
            toast(ui, &format!("⚠ {error}"));
        }
    }
}

fn request_editor(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let (id, package_id) = {
        let state = ctx.state.borrow();
        (
            state.widget_editor_id.clone(),
            state.widget_editor_package_id.clone(),
        )
    };
    if id.is_empty() {
        return;
    }
    let args = format!(
        "{{\"id\":\"{}\",\"packageId\":\"{}\"}}",
        crate::utils::json_escape_utf8(&id),
        crate::utils::json_escape_utf8(&package_id),
    );
    request(ui, ctx, "widgets.editor", &args, |ui, ctx, result| {
        apply_payload(ui, ctx, result);
    });
}

fn send_action_fields(ui: &MainWindow, ctx: &Rc<UiContext>, fields: &str) {
    let id = ctx.state.borrow().widget_editor_id.clone();
    if id.is_empty() {
        return;
    }
    let args = format!(
        "{{\"id\":\"{}\",{}}}",
        crate::utils::json_escape_utf8(&id),
        fields
    );
    request(ui, ctx, "widgets.editorAction", &args, |ui, ctx, result| {
        apply_payload(ui, ctx, result);
    });
}

fn send_storage(ui: &MainWindow, ctx: &Rc<UiContext>, key: &str, value: &str) {
    let fields = format!(
        "\"action\":\"storage\",\"key\":\"{}\",\"value\":\"{}\"",
        crate::utils::json_escape_utf8(key),
        crate::utils::json_escape_utf8(value),
    );
    send_action_fields(ui, ctx, &fields);
}

fn send_imgui(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    index: i32,
    interaction: &str,
    value_json: &str,
) {
    let fields = format!(
        "\"action\":\"imgui\",\"index\":{},\"interaction\":\"{}\",\"value\":{}",
        index.max(0),
        interaction,
        value_json
    );
    send_action_fields(ui, ctx, &fields);
}

fn send_preset(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    let fields = format!("\"action\":\"preset\",\"value\":{}", index.max(0));
    send_action_fields(ui, ctx, &fields);
}

fn find_row(ctx: &Rc<UiContext>, key: &str, index: i32) -> Option<WidgetEditorRow> {
    let state = ctx.state.borrow();
    state
        .widget_editor_rows
        .iter()
        .find(|row| {
            if key.is_empty() {
                row.index == index && row.key.is_empty()
            } else {
                row.key.as_str() == key
            }
        })
        .cloned()
}

fn pick_editor_color(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    key: &str,
    index: i32,
    current_hex: i64,
) {
    let r = f32::from(((current_hex >> 16) & 0xFF) as u8) / 255.0;
    let g = f32::from(((current_hex >> 8) & 0xFF) as u8) / 255.0;
    let b = f32::from((current_hex & 0xFF) as u8) / 255.0;
    let args = format!("{{\"r\":{r},\"g\":{g},\"b\":{b}}}");
    let key = key.to_owned();
    request(ui, ctx, "ui.pickColor", &args, move |ui, ctx, result| {
        let Ok(data) = result else { return };
        if jbool(&data, "cancelled") {
            return;
        }
        let r = (jnum(&data, "r") * 255.0).round().clamp(0.0, 255.0) as i64;
        let g = (jnum(&data, "g") * 255.0).round().clamp(0.0, 255.0) as i64;
        let b = (jnum(&data, "b") * 255.0).round().clamp(0.0, 255.0) as i64;
        let hex = (r << 16) | (g << 8) | b;
        if !key.is_empty() {
            send_storage(ui, ctx, &key, &hex.to_string());
        } else {
            send_imgui(ui, ctx, index, "int", &hex.to_string());
        }
    });
}

pub(crate) fn open(ui: &MainWindow, ctx: &Rc<UiContext>, value: &JsonValue) {
    let id = jstr(value, "id");
    if id.is_empty() {
        return;
    }
    let package_id = jstr(value, "packageId");
    let name = jstr(value, "name");
    {
        let mut state = ctx.state.borrow_mut();
        state.widget_editor_open = true;
        state.widget_editor_id = id;
        state.widget_editor_package_id = package_id;
        state.widget_editor_name = name.clone();
        state.widget_editor_rows.clear();
    }
    ui.set_widget_editor_visible(true);
    ui.set_widget_editor_name(SharedString::from(name));
    ui.set_widget_editor_error(SharedString::default());
    ui.set_widget_editor_rows(ModelRc::new(VecModel::from(Vec::<WidgetEditorRow>::new())));
    request_editor(ui, ctx);
}

pub(crate) fn handle_back(ui: &MainWindow, ctx: &Rc<UiContext>) {
    {
        let mut state = ctx.state.borrow_mut();
        state.widget_editor_open = false;
        state.widget_editor_id.clear();
        state.widget_editor_package_id.clear();
        state.widget_editor_name.clear();
        state.widget_editor_rows.clear();
    }
    ui.set_widget_editor_visible(false);
    ui.set_widget_editor_error(SharedString::default());
    ui.set_widget_editor_rows(ModelRc::new(VecModel::from(Vec::<WidgetEditorRow>::new())));
    refresh_widgets(ui, ctx);
}

pub(crate) fn handle_reset_defaults(ui: &MainWindow, ctx: &Rc<UiContext>) {
    send_action_fields(ui, ctx, "\"action\":\"resetDefaults\"");
}

pub(crate) fn handle_row_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    key: &str,
    index: i32,
    action: &str,
    value: f32,
    text: &SharedString,
) {
    let is_setting = !key.is_empty();
    match action {
        "click" | "toggle" => {
            if !is_setting {
                send_imgui(ui, ctx, index, "click", "null");
            }
        }
        "bool" => {
            let enabled = value > 0.5;
            if is_setting {
                send_storage(ui, ctx, key, if enabled { "1" } else { "0" });
            } else {
                send_imgui(
                    ui,
                    ctx,
                    index,
                    "bool",
                    if enabled { "true" } else { "false" },
                );
            }
        }
        "text" => {
            if is_setting {
                send_storage(ui, ctx, key, text.as_str());
            } else {
                let escaped = crate::utils::json_escape_utf8(text.as_str());
                send_imgui(ui, ctx, index, "text", &format!("\"{escaped}\""));
            }
        }
        "number" => {
            if is_setting {
                let kind = find_row(ctx, key, index).map(|row| row.kind).unwrap_or(8);
                let value_text = if kind == 9 {
                    format!("{}", value.round() as i64)
                } else {
                    format_g6(f64::from(value))
                };
                send_storage(ui, ctx, key, &value_text);
            } else {
                send_imgui(ui, ctx, index, "number", &format_g6(f64::from(value)));
            }
        }
        "colorClicked" => {
            let hex = find_row(ctx, key, index)
                .map(|row| row.value as i64)
                .unwrap_or(0);
            pick_editor_color(ui, ctx, key, index, hex);
        }
        _ => {}
    }
}

pub(crate) fn handle_select(ui: &MainWindow, ctx: &Rc<UiContext>, source: &str, selected: i32) {
    if let Some(key) = source.strip_prefix("we.set.") {
        if key == "__preset" {
            send_preset(ui, ctx, selected);
            return;
        }
        let selected_option = find_row(ctx, key, -1).and_then(|row| {
            row.options
                .iter()
                .nth(selected.max(0) as usize)
                .map(|option| option.to_string())
        });
        if let Some(option) = selected_option {
            send_storage(ui, ctx, key, &option);
        }
    } else if let Some(rest) = source.strip_prefix("we.combo.") {
        let index = rest.parse::<i32>().unwrap_or(0);
        // Lua `imgui.combo` returns a 1-based index.
        send_imgui(ui, ctx, index, "index", &(selected.max(0) + 1).to_string());
    }
}
