//! 组件编辑器命令（`widgets.editor` / `widgets.editorAction`）。
//!
//! 对齐旧版 `WidgetEngine::RenderWidgetEditor`：脚本设置、预设、
//! customStyle 外观设置，以及 `imguiRender` 回调回放。

use std::fmt::Write as _;

use crate::json_value::JsonValue;
use crate::settings::web_settings_commands::{format_g6, json_str};
use crate::settings_window::SettingsWindow;
use crate::widget_engine::{
    LuaEditorControl, LuaEditorControlKind, LuaEditorInteraction, LuaEditorInteractionKind,
    WidgetEngine,
};
use crate::widget_package::{
    is_host_appearance_setting_key, is_host_structure_setting_key, ManifestSetting,
};

fn error_json(message: &str) -> String {
    format!("{{\"ok\":false,\"error\":{}}}", json_str(message))
}

fn json_number(value: f64) -> String {
    if value.is_finite() {
        format_g6(value)
    } else {
        "0".to_owned()
    }
}

fn json_scalar_text(value: &JsonValue) -> String {
    if value.is_string() {
        value.string.clone()
    } else if value.is_boolean() {
        if value.boolean {
            "1".to_owned()
        } else {
            "0".to_owned()
        }
    } else if value.is_number() {
        let number = value.number;
        if number.fract() == 0.0 && number.abs() < 9.0e15 {
            format!("{}", number as i64)
        } else {
            format_g6(number)
        }
    } else {
        String::new()
    }
}

fn json_f64(value: &JsonValue) -> Option<f64> {
    value.is_number().then_some(value.number)
}

fn engine_mut(settings: &mut SettingsWindow) -> Option<&mut WidgetEngine> {
    let pointer = settings.widget_engine_?;
    // SAFETY: the app installs a pointer to its boxed WidgetEngine and the
    // settings commands execute on the same UI thread.
    Some(unsafe { &mut *pointer })
}

fn string_field<'a>(args: &'a JsonValue, key: &str) -> Option<&'a str> {
    args.find(key)
        .filter(|value| value.is_string())
        .map(|value| value.string.as_str())
}

fn write_options(out: &mut String, options: &[String]) {
    out.push('[');
    for (index, option) in options.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&json_str(option));
    }
    out.push(']');
}

#[allow(clippy::too_many_arguments)]
fn write_setting(
    out: &mut String,
    key: &str,
    label: &str,
    setting_type: &str,
    default_value: &str,
    min_value: f64,
    max_value: f64,
    options: &[String],
    value: &str,
) {
    let _ = write!(
        out,
        "{{\"key\":{},\"label\":{},\"type\":{},\"default\":{},\"min\":{},\"max\":{},\"options\":",
        json_str(key),
        json_str(label),
        json_str(setting_type),
        json_str(default_value),
        json_number(min_value),
        json_number(max_value),
    );
    write_options(out, options);
    let _ = write!(out, ",\"value\":{}}}", json_str(value));
}

fn setting_is_visible(setting: &ManifestSetting) -> bool {
    !setting.key.is_empty()
        && !is_host_structure_setting_key(&setting.key)
        && !is_host_appearance_setting_key(&setting.key)
}

fn write_control(out: &mut String, control: &LuaEditorControl) {
    let _ = write!(
        out,
        "{{\"index\":{},\"label\":{},\"disabled\":{},\"sameLine\":{},\"kind\":",
        control.index,
        json_str(&control.label),
        if control.disabled { "true" } else { "false" },
        if control.same_line { "true" } else { "false" },
    );
    match &control.kind {
        LuaEditorControlKind::Text { text } => {
            let _ = write!(out, "\"text\",\"text\":{}", json_str(text));
        }
        LuaEditorControlKind::TextWrapped { text } => {
            let _ = write!(out, "\"textWrapped\",\"text\":{}", json_str(text));
        }
        LuaEditorControlKind::Separator => out.push_str("\"separator\""),
        LuaEditorControlKind::Spacing => out.push_str("\"spacing\""),
        LuaEditorControlKind::Button { label } => {
            let _ = write!(out, "\"button\",\"text\":{}", json_str(label));
        }
        LuaEditorControlKind::Input {
            label: _label,
            text,
            multiline,
        } => {
            let _ = write!(
                out,
                "{},\"text\":{},\"multiline\":{}",
                if *multiline {
                    "\"input\""
                } else {
                    "\"inputText\""
                },
                json_str(text),
                if *multiline { "true" } else { "false" },
            );
        }
        LuaEditorControlKind::Checkbox {
            label: _label,
            value,
        } => {
            let _ = write!(
                out,
                "\"checkbox\",\"active\":{}",
                if *value { "true" } else { "false" },
            );
        }
        LuaEditorControlKind::Color {
            label: _label,
            color,
        } => {
            let _ = write!(out, "\"color\",\"value\":{}", color);
        }
        LuaEditorControlKind::SliderFloat {
            label: _label,
            value,
            min,
            max,
        } => {
            let _ = write!(
                out,
                "\"sliderFloat\",\"value\":{},\"min\":{},\"max\":{}",
                json_number(f64::from(*value)),
                json_number(f64::from(*min)),
                json_number(f64::from(*max)),
            );
        }
        LuaEditorControlKind::SliderInt {
            label: _label,
            value,
            min,
            max,
        } => {
            let _ = write!(
                out,
                "\"sliderInt\",\"value\":{},\"min\":{},\"max\":{}",
                value, min, max,
            );
        }
        LuaEditorControlKind::Combo {
            label: _label,
            selected,
            items,
        } => {
            let _ = write!(
                out,
                "\"combo\",\"selected\":{},\"options\":",
                selected.saturating_sub(1).max(0),
            );
            write_options(out, items);
        }
        LuaEditorControlKind::Selectable {
            label: _label,
            selected,
        } => {
            let _ = write!(
                out,
                "\"selectable\",\"active\":{}",
                if *selected { "true" } else { "false" },
            );
        }
        LuaEditorControlKind::Radio {
            label: _label,
            active,
        } => {
            let _ = write!(
                out,
                "\"radio\",\"active\":{}",
                if *active { "true" } else { "false" },
            );
        }
        LuaEditorControlKind::CollapsingHeader {
            label: _label,
            open,
        } => {
            let _ = write!(
                out,
                "\"collapsingHeader\",\"active\":{}",
                if *open { "true" } else { "false" },
            );
        }
        LuaEditorControlKind::TreeNode {
            label: _label,
            open,
        } => {
            let _ = write!(
                out,
                "\"treeNode\",\"active\":{}",
                if *open { "true" } else { "false" },
            );
        }
    }
    out.push('}');
}

fn appearance_defaults(
    follow_personalization_default: bool,
) -> Vec<(&'static str, &'static str, &'static str, f64, f64)> {
    vec![
        (
            "followPersonalization",
            "engine.editor.follow_global",
            "bool",
            0.0,
            1.0,
        ),
        ("bg", "app.settings.bg_color", "color", 0.0, 16_777_215.0),
        ("alpha", "app.settings.bg_opacity", "float", 0.0, 1.0),
        (
            "border",
            "app.settings.border_color",
            "color",
            0.0,
            16_777_215.0,
        ),
        (
            "borderAlpha",
            "app.settings.border_opacity",
            "float",
            0.0,
            1.0,
        ),
        (
            "gradientEndA",
            "app.settings.gradient_end_alpha",
            "float",
            0.0,
            1.0,
        ),
        ("glassEnabled", "app.settings.glass_bg", "bool", 0.0, 1.0),
        (
            "acrylicEnabled",
            "app.settings.acrylic_enable",
            "bool",
            0.0,
            1.0,
        ),
    ]
    .into_iter()
    .map(|(key, label, ty, min, max)| {
        let _ = follow_personalization_default;
        (key, label, ty, min, max)
    })
    .collect()
}

fn appearance_default_value(key: &str, follow_personalization_default: bool) -> String {
    match key {
        "followPersonalization" => {
            if follow_personalization_default {
                "1".to_owned()
            } else {
                "0".to_owned()
            }
        }
        "bg" => "0".to_owned(),
        "alpha" => "0.36".to_owned(),
        "border" => "16777215".to_owned(),
        "borderAlpha" => "0.40".to_owned(),
        "gradientEndA" => "0".to_owned(),
        "glassEnabled" | "acrylicEnabled" => "0".to_owned(),
        _ => String::new(),
    }
}

fn build_payload(
    engine: &mut WidgetEngine,
    widget_id: &str,
    interaction: Option<LuaEditorInteraction>,
) -> String {
    let Some(definition) = engine.editor_definition(widget_id) else {
        return error_json("Widget is not loaded");
    };
    let (controls, script_error) = match engine.render_widget_editor(widget_id, interaction) {
        Ok(Some(controls)) => (controls, String::new()),
        Ok(None) => (Vec::new(), String::new()),
        Err(error) => (Vec::new(), error),
    };

    let mut out = String::new();
    out.push_str("{\"ok\":true");
    let _ = write!(
        out,
        ",\"id\":{},\"name\":{}",
        json_str(widget_id),
        json_str(&definition.name)
    );
    let _ = write!(out, ",\"error\":{}", json_str(&script_error));
    let _ = write!(
        out,
        ",\"customStyle\":{},\"settings\":[",
        if definition.custom_style {
            "true"
        } else {
            "false"
        }
    );
    let mut first = true;
    for setting in &definition.settings {
        if !setting_is_visible(setting) {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        let value = engine.editor_storage_value(widget_id, &setting.key);
        write_setting(
            &mut out,
            &setting.key,
            &setting.label,
            &setting.setting_type,
            &setting.default_value,
            setting.min_value,
            setting.max_value,
            &setting.options,
            &value,
        );
    }
    out.push_str("],\"appearance\":[");
    if definition.custom_style {
        let mut first = true;
        for (key, label_key, ty, min, max) in
            appearance_defaults(definition.follow_personalization_default)
        {
            if !first {
                out.push(',');
            }
            first = false;
            let default_value =
                appearance_default_value(key, definition.follow_personalization_default);
            let mut value = engine.editor_storage_value(widget_id, key);
            if value.is_empty() {
                value = default_value.clone();
            }
            write_setting(
                &mut out,
                key,
                &crate::l10n::tr(label_key),
                ty,
                &default_value,
                min,
                max,
                &[],
                &value,
            );
        }
    }
    out.push_str("],\"presets\":[");
    for (index, preset) in definition.presets.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"id\":{},\"label\":{},\"default\":{}}}",
            json_str(&preset.id),
            json_str(&preset.label),
            if preset.is_default || preset.id == "default" {
                "true"
            } else {
                "false"
            },
        );
    }
    let mut current_preset = engine.editor_storage_value(widget_id, "__preset");
    if current_preset.is_empty() {
        if let Some(default) = definition
            .presets
            .iter()
            .find(|preset| preset.is_default || preset.id == "default")
        {
            current_preset = default.id.clone();
        }
    }
    let _ = write!(
        out,
        "],\"currentPreset\":{},\"imgui\":[",
        json_str(&current_preset)
    );
    for (index, control) in controls.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_control(&mut out, control);
    }
    out.push_str("]}");
    out
}

fn apply_preset(engine: &mut WidgetEngine, widget_id: &str, preset_index: usize) -> bool {
    let Some(definition) = engine.editor_definition(widget_id) else {
        return false;
    };
    let Some(preset) = definition.presets.get(preset_index) else {
        return false;
    };
    let values: Vec<(String, String)> = preset
        .values
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let preset_id = preset.id.clone();
    for (key, value) in values {
        if key != "__preset" {
            engine.editor_set_storage_value(widget_id, &key, &value);
        }
    }
    if !preset_id.is_empty() {
        engine.editor_set_storage_value(widget_id, "__preset", &preset_id);
    }
    true
}

fn reset_defaults(engine: &mut WidgetEngine, widget_id: &str) {
    let Some(definition) = engine.editor_definition(widget_id) else {
        return;
    };
    let default_preset = definition
        .presets
        .iter()
        .find(|preset| preset.is_default || preset.id == "default")
        .cloned();
    let settings: Vec<ManifestSetting> = definition
        .settings
        .into_iter()
        .filter(setting_is_visible)
        .collect();
    for setting in settings {
        let mut value = setting.default_value.clone();
        if value.is_empty() {
            if let Some(preset) = default_preset.as_ref() {
                if let Some(found) = preset.values.get(&setting.key) {
                    value = found.clone();
                }
            }
        }
        engine.editor_set_storage_value(widget_id, &setting.key, &value);
    }
    if let Some(preset) = default_preset {
        engine.editor_set_storage_value(widget_id, "__preset", &preset.id);
    }
}

pub(crate) fn handle_editor_command(settings: &mut SettingsWindow, args: &JsonValue) -> String {
    let Some(id) = string_field(args, "id").map(str::to_owned) else {
        return error_json("missing id");
    };
    let Some(engine) = engine_mut(settings) else {
        return error_json("widget engine unavailable");
    };
    if let Some(package_id) = string_field(args, "packageId") {
        if !package_id.is_empty() {
            engine.ensure_widget_loaded(&id, package_id);
        }
    }
    if engine.editor_definition(&id).is_none() {
        return error_json("Widget is not loaded");
    }
    build_payload(engine, &id, None)
}

pub(crate) fn handle_editor_action(settings: &mut SettingsWindow, args: &JsonValue) -> String {
    let Some(id) = string_field(args, "id").map(str::to_owned) else {
        return error_json("missing id");
    };
    let Some(action) = string_field(args, "action").map(str::to_owned) else {
        return error_json("missing action");
    };
    let Some(engine) = engine_mut(settings) else {
        return error_json("widget engine unavailable");
    };
    if engine.editor_definition(&id).is_none() {
        return error_json("Widget is not loaded");
    }
    match action.as_str() {
        "storage" => {
            let Some(key) = string_field(args, "key").map(str::to_owned) else {
                return error_json("missing key");
            };
            let value = args.find("value").map(json_scalar_text).unwrap_or_default();
            if !engine.editor_set_storage_value(&id, &key, &value) {
                return error_json("Unable to store widget setting");
            }
            build_payload(engine, &id, None)
        }
        "preset" => {
            let index = args
                .find("value")
                .and_then(|value| {
                    if let Some(number) = json_f64(value) {
                        Some(number as usize)
                    } else if value.is_string() {
                        engine.editor_definition(&id).and_then(|definition| {
                            definition
                                .presets
                                .iter()
                                .position(|preset| preset.id == value.string)
                        })
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            if !apply_preset(engine, &id, index) {
                return error_json("Unknown preset");
            }
            build_payload(engine, &id, None)
        }
        "resetDefaults" => {
            reset_defaults(engine, &id);
            build_payload(engine, &id, None)
        }
        "imgui" => {
            let Some(index) = args
                .find("index")
                .and_then(json_f64)
                .map(|value| value.max(0.0) as usize)
            else {
                return error_json("missing control index");
            };
            let interaction_kind = string_field(args, "interaction").unwrap_or("click");
            let value = args.find("value").cloned().unwrap_or_default();
            let kind = match interaction_kind {
                "click" | "toggle" => LuaEditorInteractionKind::Clicked,
                "bool" => LuaEditorInteractionKind::Bool(if value.is_boolean() {
                    value.boolean
                } else if value.is_number() {
                    value.number > 0.5
                } else {
                    string_field(args, "value") == Some("1")
                }),
                "text" => LuaEditorInteractionKind::Text(
                    args.find("value").map(json_scalar_text).unwrap_or_default(),
                ),
                "number" => LuaEditorInteractionKind::Number(
                    args.find("value").and_then(json_f64).unwrap_or(0.0),
                ),
                "int" | "index" => LuaEditorInteractionKind::Integer(
                    args.find("value").and_then(json_f64).unwrap_or(0.0).round() as i64,
                ),
                _ => LuaEditorInteractionKind::Clicked,
            };
            build_payload(engine, &id, Some(LuaEditorInteraction { index, kind }))
        }
        "refresh" => build_payload(engine, &id, None),
        _ => error_json("unknown action"),
    }
}
