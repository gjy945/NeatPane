//! 组件管理、备份与迁移、关于页动作。

use std::cell::RefCell;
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
    let enabled_count = state
        .widget_items
        .iter()
        .filter(|item| jbool(item, "enabled"))
        .count() as i32;
    let disabled_count = state
        .widget_items
        .iter()
        .filter(|item| !jbool(item, "enabled"))
        .count() as i32;
    let total = state.widget_items.len() as i32;

    let filter = ctx.state.borrow().widget_filter.clamp(0, 2);

    let tabs = vec![
        WidgetTab {
            name: SharedString::from("全部"),
            count: total,
            filter: 0,
        },
        WidgetTab {
            name: SharedString::from("已启用"),
            count: enabled_count,
            filter: 1,
        },
        WidgetTab {
            name: SharedString::from("已停用"),
            count: disabled_count,
            filter: 2,
        },
    ];

    let entries: Vec<WidgetEntry> = state
        .widget_items
        .iter()
        .filter(|item| match filter {
            1 => jbool(item, "enabled"),
            2 => !jbool(item, "enabled"),
            _ => true,
        })
        .map(make_entry)
        .collect();

    let legacy = state.legacy_widgets.clone();
    drop(state);

    ui.set_widget_entries(ModelRc::new(VecModel::from(entries)));
    ui.set_widget_old_entries(ModelRc::new(VecModel::from(Vec::<WidgetEntry>::new())));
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
        "已启用"
    } else {
        "已停用"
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
            request(
                ui,
                ctx,
                "widgets.action",
                "{\"action\":\"installLocal\"}",
                |ui, ctx, result| {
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
                },
            );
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
    request(
        ui,
        ctx,
        "widgets.action",
        args,
        move |ui, ctx, result| match result {
            Ok(data) => {
                if jbool(&data, "ok") {
                    if let Some(message) = success.as_deref() {
                        toast(ui, message);
                    }
                } else {
                    let error = jstr(&data, "error");
                    toast(
                        ui,
                        &format!(
                            "⚠ {}",
                            if error.is_empty() {
                                fallback.clone()
                            } else {
                                error
                            }
                        ),
                    );
                }
                refresh_widgets(ui, ctx);
            }
            Err(error) => {
                toast(ui, &format!("⚠ {error}"));
                refresh_widgets(ui, ctx);
            }
        },
    );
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
    let layout_entries: Vec<BackupEntry> = state
        .layout_backups
        .iter()
        .map(|backup| BackupEntry {
            id: SharedString::from(jstr(backup, "filename")),
            primary: SharedString::from(jstr(backup, "name")),
            secondary: SharedString::default(),
            kind: 0,
        })
        .collect();
    let full_entries: Vec<BackupEntry> = state
        .full_backups
        .iter()
        .map(|backup| {
            let created = jstr(backup, "createdAt");
            let files = jnum(backup, "fileCount") as i64;
            let bytes = jnum(backup, "totalBytes");
            let auto = jbool(backup, "migrationRollback");
            let label = if auto {
                format!(
                    "{created} (自动备份, {files} 文件, {:.1} MB)",
                    bytes / 1_048_576.0
                )
            } else {
                format!("{created} ({files} 文件, {:.1} MB)", bytes / 1_048_576.0)
            };
            BackupEntry {
                id: SharedString::from(jstr(backup, "id")),
                primary: SharedString::from(label),
                secondary: SharedString::default(),
                kind: 1,
            }
        })
        .collect();
    let mut combined = layout_entries.clone();
    combined.extend(full_entries.iter().cloned());
    drop(state);
    ui.set_layout_backups(ModelRc::new(VecModel::from(layout_entries)));
    ui.set_full_backups(ModelRc::new(VecModel::from(full_entries)));
    ui.set_backup_entries(ModelRc::new(VecModel::from(combined)));
}

#[derive(Clone)]
enum PendingBackupAction {
    Restore(String),
    Delete(String),
    Import(String),
    Migrate(String),
}

thread_local! {
    static PENDING_BACKUP_ACTION: RefCell<Option<PendingBackupAction>> = const { RefCell::new(None) };
}

/// 窗口关闭会话时清掉遗留的待确认备份动作。
pub(super) fn reset_pending_action() {
    PENDING_BACKUP_ACTION.with(|slot| *slot.borrow_mut() = None);
}

fn show_backup_confirm(
    ui: &MainWindow,
    pending: PendingBackupAction,
    title: &str,
    text: &str,
    ok_text: &str,
    danger: bool,
) {
    PENDING_BACKUP_ACTION.with(|slot| *slot.borrow_mut() = Some(pending));
    ui.set_backup_confirm_title(SharedString::from(title));
    ui.set_backup_confirm_text(SharedString::from(text));
    ui.set_backup_confirm_ok_text(SharedString::from(ok_text));
    ui.set_backup_confirm_danger(danger);
    ui.set_backup_confirm_visible(true);
}

fn action_result(result: Result<JsonValue, String>) -> Result<JsonValue, String> {
    match result {
        Ok(data) => {
            let error = jstr(&data, "error");
            if error.is_empty() {
                Ok(data)
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

fn finish_backup_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    result: Result<JsonValue, String>,
    success_message: &str,
    refresh: bool,
) {
    match action_result(result) {
        Ok(_) => toast(ui, success_message),
        Err(error) => {
            let message = if error.is_empty() {
                "操作失败".to_owned()
            } else {
                error
            };
            toast(ui, &format!("⚠ {message}"));
        }
    }
    if refresh {
        refresh_backups(ui, ctx);
    }
}

fn backup_op_initial_text(op: &str) -> &'static str {
    match op {
        "full.create" => "正在创建完整备份…",
        "full.export" => "正在导出备份…",
        "full.restore" => "正在恢复完整备份…",
        "full.importApply" => "正在导入备份…",
        "full.delete" => "正在删除完整备份…",
        _ => "正在处理备份任务…",
    }
}

fn backup_progress_text(op: &str, stage: &str, done: usize, total: usize) -> String {
    let base = match (op, stage) {
        ("full.create", "copy") => "正在复制数据文件",
        ("full.create", "hash") => "正在校验文件完整性",
        ("full.create", "manifest") => "正在写入备份清单",
        ("full.export", "validate") | ("full.export", "hash") => "正在校验备份",
        ("full.export", "pack") => "正在打包归档",
        ("full.export", "copy") => "正在准备导出数据",
        ("full.restore", "validate") | ("full.restore", "hash") => "正在校验完整备份",
        ("full.restore", "queue") => "正在排队应用恢复数据",
        ("full.importApply", "extract") => "正在解压导入备份",
        ("full.importApply", "validate") | ("full.importApply", "hash") => "正在校验导入备份",
        ("full.importApply", "queue") => "正在排队应用导入数据",
        ("full.delete", "delete") => "正在删除完整备份",
        _ => "正在处理备份任务",
    };
    if total > 0 {
        let done = done.min(total);
        format!("{base}… ({done}/{total})")
    } else {
        format!("{base}…")
    }
}

fn started_backup_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    result: Result<JsonValue, String>,
    op: &str,
) -> bool {
    match action_result(result) {
        Ok(data) => {
            if !jbool(&data, "started") {
                return false;
            }
            let op_id = jnum(&data, "opId").max(0.0) as u64;
            let already_finished = {
                let mut state = ctx.state.borrow_mut();
                if state.backup_last_done_op == op_id {
                    true
                } else {
                    state.backup_active_op = op_id;
                    false
                }
            };
            if !already_finished {
                ui.set_backup_busy(true);
                let current = ui.get_backup_status_text();
                if current.is_empty() {
                    ui.set_backup_status_text(SharedString::from(backup_op_initial_text(op)));
                }
                ui.set_backup_progress(-1);
            }
            true
        }
        Err(error) => {
            let message = if error.is_empty() {
                "操作失败".to_owned()
            } else {
                error
            };
            toast(ui, &format!("⚠ {message}"));
            false
        }
    }
}

/// Handles progress/completion events posted by the background backup worker.
pub(crate) fn on_backup_event(ui: &MainWindow, ctx: &Rc<UiContext>, name: &str, data: &JsonValue) {
    let op = jstr(data, "op");
    let op_id = jnum(data, "opId").max(0.0) as u64;
    if name == "backup.progress" {
        let stage = jstr(data, "stage");
        let done = jnum(data, "done").max(0.0) as usize;
        let total = jnum(data, "total").max(0.0) as usize;
        let text = backup_progress_text(&op, &stage, done, total);
        let percent = if total > 0 {
            ((done.min(total) as i64 * 100) / total as i64).clamp(0, 100) as i32
        } else {
            -1
        };
        let already_finished = ctx.state.borrow().backup_last_done_op == op_id;
        if !already_finished {
            ui.set_backup_busy(true);
            ui.set_backup_status_text(SharedString::from(text));
            ui.set_backup_progress(percent);
        }
        return;
    }
    if name != "backup.done" {
        return;
    }
    {
        let mut state = ctx.state.borrow_mut();
        state.backup_last_done_op = op_id;
        if state.backup_active_op == op_id {
            state.backup_active_op = 0;
        }
    }
    ui.set_backup_busy(false);
    ui.set_backup_status_text(SharedString::default());
    ui.set_backup_progress(-1);
    let ok = jbool(data, "ok");
    let restart = jbool(data, "restart");
    if !ok {
        let error = jstr(data, "error");
        let message = if error.is_empty() {
            "操作失败".to_owned()
        } else {
            error
        };
        toast(ui, &format!("⚠ {message}"));
        refresh_backups(ui, ctx);
        return;
    }
    let success = match op.as_str() {
        "full.create" => "✅ 完整备份已创建",
        "full.export" => "已导出备份文件",
        "full.restore" => "已恢复完整备份，正在重启…",
        "full.importApply" => "已导入备份，正在重启…",
        "full.delete" => "已删除完整数据备份",
        _ => "备份操作已完成",
    };
    toast(ui, success);
    if restart {
        request(
            ui,
            ctx,
            "settings.backup",
            "{\"action\":\"full.finishRestart\"}",
            |_ui, _ctx, _result| {},
        );
    } else {
        refresh_backups(ui, ctx);
    }
}

pub(crate) fn handle_backup_create(ui: &MainWindow, ctx: &Rc<UiContext>, name: SharedString) {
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
        finish_backup_action(ui, ctx, result, "已保存布局备份", true);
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
    let id_json = crate::utils::json_escape_utf8(id);
    match (kind, action) {
        (0, "restore") => {
            let args = format!("{{\"action\":\"restore\",\"filename\":\"{id_json}\"}}");
            request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
                finish_backup_action(ui, ctx, result, "已恢复布局备份", true);
            });
        }
        (0, "delete") => {
            let args = format!("{{\"action\":\"delete\",\"filename\":\"{id_json}\"}}");
            request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
                finish_backup_action(ui, ctx, result, "已删除布局备份", true);
            });
        }
        (1, "full.create") => {
            if ui.get_backup_busy() {
                toast(ui, "已有备份任务正在进行，请稍候…");
                return;
            }
            request(
                ui,
                ctx,
                "settings.backup",
                "{\"action\":\"full.create\"}",
                |ui, ctx, result| {
                    started_backup_action(ui, ctx, result, "full.create");
                },
            );
        }
        (1, "full.import") => {
            if ui.get_backup_busy() {
                toast(ui, "已有备份任务正在进行，请稍候…");
                return;
            }
            request(
                ui,
                ctx,
                "settings.backup",
                "{\"action\":\"full.pickImport\"}",
                |ui, _ctx, result| match action_result(result) {
                    Ok(data) => {
                        let path = jstr(&data, "path");
                        if !path.is_empty() {
                            show_backup_confirm(
                                ui,
                                PendingBackupAction::Import(path),
                                "从备份文件导入",
                                "导入将覆盖当前数据并重启应用，确定继续吗？",
                                "导入并重启",
                                true,
                            );
                        }
                    }
                    Err(error) => toast(ui, &format!("⚠ {error}")),
                },
            );
        }
        (1, "full.openFolder") => {
            request(
                ui,
                ctx,
                "settings.backup",
                "{\"action\":\"full.openFolder\"}",
                |ui, _ctx, result| {
                    if let Err(error) = action_result(result) {
                        toast(ui, &format!("⚠ {error}"));
                    }
                },
            );
        }
        (1, "full.restore") => {
            if ui.get_backup_busy() {
                toast(ui, "已有备份任务正在进行，请稍候…");
                return;
            }
            show_backup_confirm(
                ui,
                PendingBackupAction::Restore(id.to_owned()),
                "恢复完整备份",
                "恢复将覆盖当前数据并重启应用，确定继续吗？",
                "恢复并重启",
                true,
            );
        }
        (1, "full.export") => {
            if ui.get_backup_busy() {
                toast(ui, "已有备份任务正在进行，请稍候…");
                return;
            }
            let args = format!("{{\"action\":\"full.export\",\"id\":\"{id_json}\"}}");
            request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
                if let Ok(data) = &result {
                    if jbool(data, "started") {
                        started_backup_action(ui, ctx, Ok(data.clone()), "full.export");
                        return;
                    }
                }
                match action_result(result) {
                    Ok(data) => {
                        if !jbool(&data, "cancelled") {
                            toast(ui, "已导出备份文件");
                        }
                    }
                    Err(error) => toast(ui, &format!("⚠ {error}")),
                }
            });
        }
        (1, "full.open") => {
            let args = format!("{{\"action\":\"full.open\",\"id\":\"{id_json}\"}}");
            request(ui, ctx, "settings.backup", &args, |ui, _ctx, result| {
                if let Err(error) = action_result(result) {
                    toast(ui, &format!("⚠ {error}"));
                }
            });
        }
        (1, "full.delete") => {
            if ui.get_backup_busy() {
                toast(ui, "已有备份任务正在进行，请稍候…");
                return;
            }
            show_backup_confirm(
                ui,
                PendingBackupAction::Delete(id.to_owned()),
                "删除完整备份",
                "确定删除这个完整数据备份吗？此操作不可恢复。",
                "删除",
                true,
            );
        }
        (2, _) => {
            request(
                ui,
                ctx,
                "settings.backup",
                "{\"action\":\"migrate.pick\"}",
                |ui, _ctx, result| match action_result(result) {
                    Ok(data) => {
                        let path = jstr(&data, "path");
                        if !path.is_empty() {
                            show_backup_confirm(
                                ui,
                                PendingBackupAction::Migrate(path),
                                "数据迁移",
                                "将把所选目录的数据迁移到当前目录，完成后会重启应用，确定继续吗？",
                                "迁移并重启",
                                false,
                            );
                        }
                    }
                    Err(error) => toast(ui, &format!("⚠ {error}")),
                },
            );
        }
        _ => {}
    }
}

pub(crate) fn handle_backup_confirmed(ui: &MainWindow, ctx: &Rc<UiContext>, ok: bool) {
    ui.set_backup_confirm_visible(false);
    let pending = PENDING_BACKUP_ACTION.with(|slot| slot.borrow_mut().take());
    if !ok {
        return;
    }
    let Some(pending) = pending else { return };
    match pending {
        PendingBackupAction::Restore(id) => {
            let args = format!(
                "{{\"action\":\"full.restore\",\"id\":\"{}\"}}",
                crate::utils::json_escape_utf8(&id)
            );
            request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
                started_backup_action(ui, ctx, result, "full.restore");
            });
        }
        PendingBackupAction::Delete(id) => {
            let args = format!(
                "{{\"action\":\"full.delete\",\"id\":\"{}\"}}",
                crate::utils::json_escape_utf8(&id)
            );
            request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
                started_backup_action(ui, ctx, result, "full.delete");
            });
        }
        PendingBackupAction::Import(path) => {
            let args = format!(
                "{{\"action\":\"full.importApply\",\"path\":\"{}\"}}",
                crate::utils::json_escape_utf8(&path)
            );
            request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
                started_backup_action(ui, ctx, result, "full.importApply");
            });
        }
        PendingBackupAction::Migrate(path) => {
            let args = format!(
                "{{\"action\":\"migrate.apply\",\"path\":\"{}\"}}",
                crate::utils::json_escape_utf8(&path)
            );
            request(ui, ctx, "settings.backup", &args, |ui, ctx, result| {
                finish_backup_action(ui, ctx, result, "已开始迁移，正在重启…", true);
            });
        }
    }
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
