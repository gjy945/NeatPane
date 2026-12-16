//! 组件管理、备份与迁移、关于页动作。

use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};

use super::super::ui::{MainWindow, UiContext};
use super::super::{BackupEntry, WidgetEntry, WidgetTab};
use super::{jbool, jnum, jstr, request, toast};
use crate::json_value::JsonValue;

// ── 组件管理 ─────────────────────────────────────────────────────────────

pub(crate) fn refresh_widgets(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "widgets.list", "{}", |ui, ctx, result| {
        let Ok(data) = result else {
            toast(ui, "⚠ 加载组件失败");
            return;
        };
        let mut items = Vec::new();
        if let Some(list) = data.find("items") {
            items.extend(list.array.iter().cloned());
        }
        let mut legacy = Vec::new();
        if let Some(list) = data.find("legacy") {
            for item in &list.array {
                legacy.push(jstr(item, "name"));
            }
        }
        {
            let mut state = ctx.state.borrow_mut();
            state.widget_items = items;
            state.legacy_widgets = legacy;
        }
        rebuild_widgets(ui, ctx);
    });
}

fn rebuild_widgets(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let state = ctx.state.borrow();
    let active: Vec<&JsonValue> = state
        .widget_items
        .iter()
        .filter(|item| jbool(item, "active"))
        .collect();
    let total = active.len() as i32;
    let builtin_count = active.iter().filter(|item| jbool(item, "builtin")).count() as i32;
    let installed_count = active
        .iter()
        .filter(|item| !jbool(item, "builtin") && !jbool(item, "development"))
        .count() as i32;
    let development_count = active
        .iter()
        .filter(|item| jbool(item, "development"))
        .count() as i32;

    let mut filter = state.widget_filter;
    let filter_available = match filter {
        1 => builtin_count > 0,
        2 => installed_count > 0,
        3 => development_count > 0,
        _ => true,
    };
    if !filter_available {
        filter = 0;
    }

    let mut tabs = vec![WidgetTab {
        name: SharedString::from("全部"),
        count: total,
        filter: 0,
    }];
    if builtin_count > 0 {
        tabs.push(WidgetTab {
            name: SharedString::from("内置"),
            count: builtin_count,
            filter: 1,
        });
    }
    if installed_count > 0 {
        tabs.push(WidgetTab {
            name: SharedString::from("已安装"),
            count: installed_count,
            filter: 2,
        });
    }
    if development_count > 0 {
        tabs.push(WidgetTab {
            name: SharedString::from("开发中"),
            count: development_count,
            filter: 3,
        });
    }

    let entries: Vec<WidgetEntry> = active
        .iter()
        .filter(|item| match filter {
            1 => jbool(item, "builtin"),
            2 => !jbool(item, "builtin") && !jbool(item, "development"),
            3 => jbool(item, "development"),
            _ => true,
        })
        .copied()
        .map(make_entry)
        .collect();

    let old_entries: Vec<WidgetEntry> = state
        .widget_items
        .iter()
        .filter(|item| {
            !jbool(item, "active") && !jbool(item, "builtin") && !jbool(item, "development")
        })
        .map(make_entry)
        .collect();

    let legacy = state.legacy_widgets.clone();
    drop(state);

    ui.set_widget_entries(ModelRc::new(VecModel::from(entries)));
    ui.set_widget_old_entries(ModelRc::new(VecModel::from(old_entries)));
    ui.set_legacy_widgets(ModelRc::new(VecModel::from(
        legacy
            .iter()
            .map(|name| SharedString::from(name.clone()))
            .collect::<Vec<_>>(),
    )));
    ui.set_widget_tabs(ModelRc::new(VecModel::from(tabs)));
    ui.set_widget_filter(filter);
}

fn make_entry(item: &JsonValue) -> WidgetEntry {
    let builtin = jbool(item, "builtin");
    let development = jbool(item, "development");
    let enabled = jbool(item, "enabled");
    let active = jbool(item, "active");
    let state_text = if builtin {
        "内置"
    } else if development {
        "开发中"
    } else if enabled {
        "启用"
    } else {
        "已禁用"
    };
    let permissions = item
        .find("permissions")
        .map(|list| {
            list.array
                .iter()
                .map(|value| permission_label(&value.string))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    WidgetEntry {
        id: SharedString::from(jstr(item, "id")),
        name: SharedString::from(jstr(item, "name")),
        version: SharedString::from(jstr(item, "version")),
        state: SharedString::from(if active {
            state_text.to_owned()
        } else {
            format!("{state_text} · 未加载")
        }),
        desc: SharedString::from(jstr(item, "description")),
        perms: SharedString::from(if permissions.is_empty() {
            String::new()
        } else {
            format!("权限: {permissions}")
        }),
        manage: !builtin && !development,
        enabled,
        outdated: false,
    }
}

fn permission_label(permission: &str) -> String {
    match permission {
        "desktop.action" => "桌面操作",
        "desktop.read" => "读取桌面",
        "everything.search" => "Everything 搜索",
        "media.action" => "媒体控制",
        "media.read" => "读取媒体",
        "network.http" => "网络访问",
        "system.read" => "读取系统",
        "ui.contextMenu" => "右键菜单",
        "ui.input" => "输入",
        "ui.notify" => "通知",
        _ => permission,
    }
    .to_owned()
}

pub(crate) fn handle_widget_filter(ui: &MainWindow, ctx: &Rc<UiContext>, filter: i32) {
    ctx.state.borrow_mut().widget_filter = filter;
    rebuild_widgets(ui, ctx);
}

pub(crate) fn handle_widget_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    action: SharedString,
    id: SharedString,
    version: SharedString,
) {
    let action = action.to_string();
    let id = id.to_string();
    match action.as_str() {
        "installLocal" => {
            request(ui, ctx, "widgets.action", "{\"action\":\"installLocal\"}", |ui, ctx, result| {
                let Ok(data) = result else {
                    toast(ui, "⚠ 安装失败");
                    return;
                };
                if jbool(&data, "confirm") {
                    let path = jstr(&data, "path");
                    let error = jstr(&data, "error");
                    let short: String = error.chars().take(80).collect();
                    ctx.state.borrow_mut().install_pending = Some((path, error.clone()));
                    ui.set_install_confirm_text(SharedString::from(format!(
                        "该组件请求新的权限或来源变更:\n{short}"
                    )));
                    ui.set_install_confirm_visible(true);
                    return;
                }
                if jbool(&data, "ok") {
                    toast(ui, "✅ 安装成功");
                    refresh_widgets(ui, ctx);
                    return;
                }
                let error = jstr(&data, "error");
                if error != "cancelled" {
                    toast(ui, &format!("⚠ {error}"));
                }
            });
        }
        "toggle" => {
            let enabled = ctx
                .state
                .borrow()
                .widget_items
                .iter()
                .find(|item| jstr(item, "id") == id)
                .map(|item| jbool(item, "enabled"))
                .unwrap_or(false);
            let args = format!(
                "{{\"action\":\"setEnabled\",\"id\":\"{}\",\"enabled\":{}}}",
                crate::utils::json_escape_utf8(&id),
                if enabled { "false" } else { "true" }
            );
            send_widget_action(ui, ctx, &args, "失败", None);
        }
        "uninstall" => {
            let args = format!(
                "{{\"action\":\"uninstall\",\"id\":\"{}\"}}",
                crate::utils::json_escape_utf8(&id)
            );
            send_widget_action(ui, ctx, &args, "卸载失败", None);
        }
        "rollback" => {
            let args = format!(
                "{{\"action\":\"rollback\",\"id\":\"{}\",\"version\":\"{}\"}}",
                crate::utils::json_escape_utf8(&id),
                crate::utils::json_escape_utf8(&version)
            );
            send_widget_action(ui, ctx, &args, "失败", None);
        }
        "openDevFolder" => {
            request(
                ui,
                ctx,
                "widgets.action",
                "{\"action\":\"openDevFolder\"}",
                |_ui, _ctx, _| {},
            );
        }
        "openBuildSkill" => {
            request(
                ui,
                ctx,
                "widgets.action",
                "{\"action\":\"openBuildSkill\"}",
                |_ui, _ctx, _| {},
            );
        }
        _ => {}
    }
}

fn send_widget_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    args: &str,
    fallback: &str,
    success: Option<&str>,
) {
    let fallback = fallback.to_owned();
    let success = success.map(str::to_owned);
    request(ui, ctx, "widgets.action", args, move |ui, ctx, result| {
        match result {
            Ok(data) => {
                if jbool(&data, "ok") {
                    if let Some(message) = success.as_deref() {
                        toast(ui, message);
                    }
                } else {
                    let error = jstr(&data, "error");
                    toast(
                        ui,
                        &format!("⚠ {}", if error.is_empty() { fallback.clone() } else { error }),
                    );
                }
                refresh_widgets(ui, ctx);
            }
            Err(error) => {
                toast(ui, &format!("⚠ {error}"));
                refresh_widgets(ui, ctx);
            }
        }
    });
}

pub(crate) fn handle_widget_migrate_all(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(
        ui,
        ctx,
        "widgets.action",
        "{\"action\":\"migrateLegacyAll\"}",
        |ui, ctx, result| {
            if let Ok(data) = result {
                let migrated = jnum(&data, "migrated") as i32;
                let total = jnum(&data, "total") as i32;
                let failures = jstr(&data, "failures");
                let mut message = format!("已迁移 {migrated}/{total}");
                if !failures.is_empty() {
                    message.push('\n');
                    message.push_str(&failures);
                }
                toast(ui, &message);
            }
            refresh_widgets(ui, ctx);
        },
    );
}

// ── 备份与迁移 ───────────────────────────────────────────────────────────

pub(crate) fn refresh_backups(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(
        ui,
        ctx,
        "settings.backup",
        "{\"action\":\"list\"}",
        |ui, ctx, result| {
            if let Ok(data) = result {
                let mut layout = Vec::new();
                if let Some(list) = data.find("items") {
                    layout.extend(list.array.iter().cloned());
                }
                let mut full = Vec::new();
                if let Some(list) = data.find("fullItems") {
                    full.extend(list.array.iter().cloned());
                }
                {
                    let mut state = ctx.state.borrow_mut();
                    state.layout_backups = layout;
                    state.full_backups = full;
                }
                rebuild_backups(ui, ctx);
            }
        },
    );
}

fn rebuild_backups(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let state = ctx.state.borrow();
    let mut entries = Vec::new();
    for backup in &state.layout_backups {
        entries.push(BackupEntry {
            id: SharedString::from(jstr(backup, "filename")),
            primary: SharedString::from(jstr(backup, "name")),
            secondary: SharedString::default(),
            kind: 0,
        });
    }
    for backup in &state.full_backups {
        let created = jstr(backup, "createdAt");
        let files = jnum(backup, "fileCount") as i64;
        let bytes = jnum(backup, "totalBytes");
        entries.push(BackupEntry {
            id: SharedString::from(jstr(backup, "id")),
            primary: SharedString::from(format!(
                "{created} ({files} 文件, {:.1}MB)",
                bytes / 1_048_576.0
            )),
            secondary: SharedString::default(),
            kind: 1,
        });
    }
    drop(state);
    ui.set_backup_entries(ModelRc::new(VecModel::from(entries)));
}

pub(crate) fn handle_backup_create(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    name: SharedString,
) {
    let name = name.trim().to_string();
    let args = if name.is_empty() {
        "{\"action\":\"create\"}".to_owned()
    } else {
        format!(
            "{{\"action\":\"create\",\"name\":\"{}\"}}",
            crate::utils::json_escape_utf8(&name)
        )
    };
    request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
        match result {
            Ok(_) => refresh_backups(ui, ctx),
            Err(error) => toast(ui, &format!("⚠ {error}")),
        }
    });
    ui.set_backup_name(SharedString::default());
}

pub(crate) fn handle_backup_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    kind: i32,
    id: &str,
    action: &str,
) {
    match (kind, action) {
        (0, "restore") => backup_call(
            ui,
            ctx,
            "settings.backup",
            &format!(
                "{{\"action\":\"restore\",\"filename\":\"{}\"}}",
                crate::utils::json_escape_utf8(id)
            ),
        ),
        (0, "delete") => backup_call(
            ui,
            ctx,
            "settings.backup",
            &format!(
                "{{\"action\":\"delete\",\"filename\":\"{}\"}}",
                crate::utils::json_escape_utf8(id)
            ),
        ),
        (1, action @ ("full.restore" | "full.export" | "full.open" | "full.delete")) => {
            backup_call(
                ui,
                ctx,
                "settings.backup",
                &format!(
                    "{{\"action\":\"{action}\",\"id\":\"{}\"}}",
                    crate::utils::json_escape_utf8(id)
                ),
            )
        }
        (1, "full.create") => {
            request(
                ui,
                ctx,
                "settings.backup",
                "{\"action\":\"full.create\"}",
                |ui, ctx, result| {
                    if result.is_ok() {
                        toast(ui, "✅ 完整备份已创建");
                        refresh_backups(ui, ctx);
                    } else {
                        toast(ui, "⚠ 完整备份创建失败");
                    }
                },
            );
        }
        (1, "full.import") => backup_call(
            ui,
            ctx,
            "settings.backup",
            "{\"action\":\"full.import\"}",
        ),
        (1, "full.openFolder") => {
            request(
                ui,
                ctx,
                "settings.backup",
                "{\"action\":\"full.openFolder\"}",
                |_ui, _ctx, _| {},
            );
        }
        (2, _) => {
            // 旧 Web 页的“迁移所有数据”按钮实际发送 full.create。
            request(
                ui,
                ctx,
                "settings.backup",
                "{\"action\":\"full.create\"}",
                |ui, ctx, result| {
                    if result.is_ok() {
                        toast(ui, "已开始迁移");
                        refresh_backups(ui, ctx);
                    }
                },
            );
        }
        _ => {}
    }
}

fn backup_call(ui: &MainWindow, ctx: &Rc<UiContext>, cmd: &str, args: &str) {
    request(ui, ctx, cmd, args, |ui, ctx, result| {
        if result.is_err() {
            toast(ui, "⚠ 操作失败");
        }
        refresh_backups(ui, ctx);
    });
}

// ── 通用动作 ─────────────────────────────────────────────────────────────

pub(crate) fn handle_open_data_folder(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(
        ui,
        ctx,
        "settings.action",
        "{\"action\":\"openDataFolder\"}",
        |_ui, _ctx, _| {},
    );
}

pub(crate) fn handle_restart_explorer(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(
        ui,
        ctx,
        "settings.action",
        "{\"action\":\"restartExplorer\"}",
        |_ui, _ctx, _| {},
    );
}

pub(crate) fn handle_check_update(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(
        ui,
        ctx,
        "settings.action",
        "{\"action\":\"checkUpdate\"}",
        |ui, _ctx, result| {
            if let Ok(data) = result {
                toast(ui, &format!("当前版本 v{}", jstr(&data, "version")));
            }
        },
    );
}

pub(crate) fn handle_unlock_debug(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(
        ui,
        ctx,
        "settings.action",
        "{\"action\":\"debug.unlock\"}",
        |ui, ctx, result| {
            if let Ok(data) = result {
                if jbool(&data, "unlocked") {
                    toast(ui, "调试页已解锁");
                    super::refresh_settings(ui, ctx);
                }
            }
        },
    );
}

pub(crate) fn handle_exit_confirmed(ui: &MainWindow, ctx: &Rc<UiContext>, confirmed: bool) {
    ui.set_exit_confirm_visible(false);
    if confirmed {
        request(ui, ctx, "app.exit", "{}", |ui, _ctx, result| {
            if let Err(error) = result {
                toast(ui, &format!("⚠ 退出失败: {error}"));
            }
        });
    }
}

pub(crate) fn handle_install_confirmed(ui: &MainWindow, ctx: &Rc<UiContext>, confirmed: bool) {
    ui.set_install_confirm_visible(false);
    if !confirmed {
        ctx.state.borrow_mut().install_pending = None;
        return;
    }
    let pending = ctx.state.borrow_mut().install_pending.take();
    let Some((path, _)) = pending else { return };
    let args = format!(
        "{{\"action\":\"installLocalConfirmed\",\"path\":\"{}\"}}",
        crate::utils::json_escape_utf8(&path)
    );
    request(ui, ctx, "widgets.action", &args, |ui, ctx, result| {
        match result {
            Ok(data) if jbool(&data, "ok") => toast(ui, "✅ 安装成功"),
            Ok(data) => {
                let error = jstr(&data, "error");
                toast(ui, &format!("⚠ {error}"));
            }
            Err(error) => toast(ui, &format!("⚠ {error}")),
        }
        refresh_widgets(ui, ctx);
    });
}
