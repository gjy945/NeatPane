//! 设置页卡片的构建与设置项交互（对齐 bridge.js 的各分组渲染）。

use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::super::ui::{MainWindow, UiContext};
use super::super::{CategoryRule, SettingCard, SettingItem};
use super::{
    bool_str, jnum, jstr, push_setting_card, request, strings, update_item_view, CardModels,
    Registry, FPS_LIMIT_LABELS, FPS_LIMIT_VALUES, ROTATION_INTERVALS, ROTATION_INTERVAL_LABELS,
    RULE_KEYS, TASKBAR_DYNAMIC_RULES,
    UiState,
};
use crate::json_value::JsonValue;

// ── 卡片构建 ─────────────────────────────────────────────────────────────

pub(crate) fn rebuild_settings(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let (wallpaper, general, personalization, category, about, registry, version, debug) = {
        let state = ctx.state.borrow();
        let Some(settings) = state.settings.as_ref() else {
            return;
        };
        let mut registry = Registry::default();
        let wallpaper = build_wallpaper(&state, &mut registry);
        let general = build_general(settings, &state, &mut registry);
        let personalization = build_personalization(settings, &state, &mut registry);
        let category = build_category(settings, &mut registry);
        let about = build_about(settings, &mut registry);
        let version = settings
            .find("about")
            .and_then(|about| about.find("version"))
            .map(|v| v.string.clone())
            .unwrap_or_default();
        let debug = settings
            .find("debug")
            .and_then(|debug| debug.find("unlocked"))
            .is_some_and(|v| v.boolean);
        (
            wallpaper,
            general,
            personalization,
            category,
            about,
            registry,
            version,
            debug,
        )
    };

    let wallpaper_model = Rc::new(VecModel::from(wallpaper));
    let general_model = Rc::new(VecModel::from(general));
    let personalization_model = Rc::new(VecModel::from(personalization));
    let category_model = Rc::new(VecModel::from(category));
    let about_model = Rc::new(VecModel::from(about));

    ui.set_wallpaper_setting_cards(ModelRc::from(wallpaper_model.clone()));
    ui.set_general_cards(ModelRc::from(general_model.clone()));
    ui.set_personalization_cards(ModelRc::from(personalization_model.clone()));
    ui.set_category_cards(ModelRc::from(category_model.clone()));
    ui.set_about_cards(ModelRc::from(about_model.clone()));
    ui.set_version_text(SharedString::from(format!("NeatPane v{version}")));
    ui.set_debug_unlocked(debug);

    ctx.state.borrow_mut().cards = Some(CardModels {
        wallpaper: Some(wallpaper_model),
        general: Some(general_model),
        personalization: Some(personalization_model),
        category: Some(category_model),
        about: Some(about_model),
        locs: registry.locs,
    });
}

fn build_general(
    settings: &JsonValue,
    state: &UiState,
    registry: &mut Registry,
) -> Vec<SettingCard> {
    let general = settings.find("general");
    let dock = settings.find("dock");
    let gb = |key: &str| general.and_then(|g| g.find(key)).is_some_and(|v| v.boolean);
    let gn = |key: &str| general.and_then(|g| g.find(key)).map(|v| v.number).unwrap_or(0.0);
    let gs = |key: &str| {
        general
            .and_then(|g| g.find(key))
            .map(|v| v.string.clone())
            .unwrap_or_default()
    };

    let mut language_options = vec![SharedString::from("跟随系统")];
    let mut language_codes = vec!["system".to_owned()];
    for (code, name) in &state.host_languages {
        language_options.push(SharedString::from(name.clone()));
        language_codes.push(code.clone());
    }
    let current_language = gs("language");
    let language_index = language_codes
        .iter()
        .position(|code| code == &current_language)
        .unwrap_or(0) as f32;

    let mut cards = vec![
        push_setting_card(
            registry,
            "基础",
            "",
            vec![
                switch("g.autoStart", "开机自启", gb("autoStart")),
                switch(
                    "g.softwareDesktopEnabled",
                    "软件桌面(替代系统图标)",
                    gb("softwareDesktopEnabled"),
                ),
                select_owned(
                    "g.language",
                    "界面语言",
                    language_index,
                    &language_options,
                ),
            ],
        ),
        push_setting_card(
            registry,
            "快捷导航",
            "",
            vec![
                switch(
                    "g.quickNavEnabled",
                    "启用全局快捷导航",
                    gb("quickNavEnabled"),
                ),
                hotkey(
                    "g.quicknav.hotkey",
                    "呼出快捷键",
                    &format_hotkey(gn("quickNavModifiers") as u32, gn("quickNavVirtualKey") as u32),
                ),
            ],
        ),
        push_setting_card(
            registry,
            "桌面交互",
            "",
            {
                let mut rows = vec![
                    switch(
                        "g.desktopPassthroughEnabled",
                        "桌面穿透快捷键",
                        gb("desktopPassthroughEnabled"),
                    ),
                ];
                if gb("desktopPassthroughEnabled") {
                    rows.push(hotkey(
                        "g.passthrough.hotkey",
                        "穿透快捷键",
                        &format_hotkey(
                            gn("desktopPassthroughModifiers") as u32,
                            gn("desktopPassthroughVirtualKey") as u32,
                        ),
                    ));
                }
                rows.push(switch(
                    "g.doubleClickHide",
                    "双击空白处隐藏桌面",
                    gb("doubleClickHide"),
                ));
                rows
            },
        ),
    ];

    if let Some(dock) = dock {
        let db = |key: &str| dock.find(key).is_some_and(|v| v.boolean);
        let dn = |key: &str| dock.find(key).map(|v| v.number).unwrap_or(0.0);
        let dock_enabled = db("enabled");
        let mut rows = vec![switch("dock.enabled", "启用 Dock", dock_enabled)];
        if dock_enabled {
            let personalization = settings.find("personalization");
            let pn = |key: &str| {
                personalization
                    .and_then(|p| p.find(key))
                    .map(|v| v.number)
                    .unwrap_or(1.0)
            };
            let quick_mods = dn("floatingModifiers") as u32;
            let quick_vk = dn("floatingVirtualKey") as u32;
            rows.extend([
                switch(
                    "dock.floatingShortcutMode",
                    "快捷键唤出模式",
                    db("floatingShortcutMode"),
                ),
                hotkey(
                    "dock.floating.hotkey",
                    "Dock 快捷键",
                    &format_hotkey(quick_mods, quick_vk),
                ),
                switch(
                    "dock.floatingEdgeSwipe",
                    "屏幕边缘手势唤出",
                    db("floatingEdgeSwipe"),
                ),
                select(
                    "dock.position",
                    "位置",
                    dn("position") as f32,
                    &["底部", "顶部", "左侧", "右侧"],
                ),
                select(
                    "dock.monitorScope",
                    "显示范围",
                    dn("monitorScope") as f32,
                    &["第一屏", "末屏", "所有屏幕"],
                ),
                select(
                    "dock.layout",
                    "布局",
                    if db("edgeAttached") { 1.0 } else { 0.0 },
                    &["岛式", "贴边"],
                ),
                slider(
                    "dock.thickness",
                    "Dock 厚度",
                    (dn("thicknessScale") * 100.0).round() as f32,
                    50.0,
                    100.0,
                    1.0,
                    &format!("{:.0}%", dn("thicknessScale") * 100.0),
                ),
                button(
                    "dock.reset.thickness",
                    "厚度恢复默认",
                    "恢复默认",
                    false,
                ),
                slider(
                    "p.dockIconOpacity",
                    "Dock 图标透明度",
                    (pn("dockIconOpacity") * 100.0).round() as f32,
                    0.0,
                    100.0,
                    1.0,
                    &format!("{:.0}%", pn("dockIconOpacity") * 100.0),
                ),
                button(
                    "p.reset.dockIconOpacity",
                    "Dock 图标透明度恢复默认",
                    "恢复默认",
                    false,
                ),
                slider(
                    "p.dockTitleOpacity",
                    "Dock 标题透明度",
                    (pn("dockTitleOpacity") * 100.0).round() as f32,
                    0.0,
                    100.0,
                    1.0,
                    &format!("{:.0}%", pn("dockTitleOpacity") * 100.0),
                ),
                button(
                    "p.reset.dockTitleOpacity",
                    "Dock 标题透明度恢复默认",
                    "恢复默认",
                    false,
                ),
                switch(
                    "dock.showWindowsButton",
                    "显示 Windows 按钮",
                    db("showWindowsButton"),
                ),
                switch(
                    "dock.showFrequentItems",
                    "显示常用项目",
                    db("showFrequentItems"),
                ),
            ]);
            if db("showFrequentItems") {
                rows.push(slider(
                    "dock.frequentItemCount",
                    "项目数量",
                    dn("frequentItemCount").max(1.0) as f32,
                    1.0,
                    8.0,
                    1.0,
                    &format!("{:.0}", dn("frequentItemCount").max(1.0)),
                ));
            }
        }
        cards.push(push_setting_card(registry, "Dock 栏", "", rows));
    }
    cards
}

fn build_personalization(
    settings: &JsonValue,
    _state: &UiState,
    registry: &mut Registry,
) -> Vec<SettingCard> {
    let p = settings.find("personalization");
    let display = settings.find("display");
    let taskbar = settings.find("taskbar");
    let dock = settings.find("dock");
    let pn = |key: &str| p.and_then(|v| v.find(key)).map(|v| v.number).unwrap_or(0.0);
    let pb = |key: &str| p.and_then(|v| v.find(key)).is_some_and(|v| v.boolean);
    let dn = |key: &str| display.and_then(|v| v.find(key)).map(|v| v.number).unwrap_or(0.0);
    let db = |key: &str| display.and_then(|v| v.find(key)).is_some_and(|v| v.boolean);
    let tn = |key: &str| taskbar.and_then(|v| v.find(key)).map(|v| v.number).unwrap_or(0.0);
    let tb = |key: &str| taskbar.and_then(|v| v.find(key)).is_some_and(|v| v.boolean);
    let _ = jnum;

    let preset = pn("backgroundPreset") as i32;
    let preset_ids = [0_i32, 1, 6, 7, 9, 10, 11];
    let preset_index = preset_ids
        .iter()
        .position(|id| *id == preset)
        .unwrap_or(4) as f32;
    let component_spacing_max = pn("componentSpacingMax").max(150.0);

    let mut cards = vec![push_setting_card(
        registry,
        "全局主题",
        "",
        vec![select(
            "p.backgroundPreset",
            "主题",
            preset_index,
            &[
                "深色",
                "浅色",
                "深色毛玻璃",
                "浅色毛玻璃",
                "自定义",
                "深色亚克力",
                "浅色亚克力",
            ],
        )],
    )];

    if preset == 9 {
        let gradient_enabled = pn("gradientEndA") > 0.001;
        let glass = pb("glassEnabled");
        let mut rows = vec![
            select(
                "g.quickNavTheme",
                "快捷导航主题",
                settings
                    .find("general")
                    .and_then(|g| g.find("quickNavTheme"))
                    .map(|v| v.number)
                    .unwrap_or(0.0) as f32,
                &["深色", "浅色", "深色亚克力", "浅色亚克力"],
            ),
            color(
                "p.color.widgetBg",
                "组件背景色",
                [pn("widgetBgR"), pn("widgetBgG"), pn("widgetBgB")],
            ),
            color(
                "p.color.widgetBorder",
                "组件边框色",
                [
                    pn("widgetBorderR"),
                    pn("widgetBorderG"),
                    pn("widgetBorderB"),
                ],
            ),
            slider(
                "p.widgetAlpha",
                "背景透明度",
                (pn("widgetAlpha") * 100.0).round() as f32,
                0.0,
                100.0,
                1.0,
                &format!("{:.0}%", pn("widgetAlpha") * 100.0),
            ),
            slider(
                "p.widgetBorderAlpha",
                "边框透明度",
                (pn("widgetBorderAlpha") * 100.0).round() as f32,
                0.0,
                100.0,
                1.0,
                &format!("{:.0}%", pn("widgetBorderAlpha") * 100.0),
            ),
            switch("p.gradientEnabled", "启用渐变", gradient_enabled),
        ];
        if gradient_enabled {
            rows.push(slider(
                "p.gradientEndA",
                "渐变末端透明度",
                (pn("gradientEndA") * 100.0).round() as f32,
                0.0,
                100.0,
                1.0,
                &format!("{:.0}%", pn("gradientEndA") * 100.0),
            ));
        }
        rows.push(switch("p.glassEnabled", "毛玻璃效果", glass));
        if glass {
            rows.push(slider(
                "p.glassBlurRadius",
                "模糊半径",
                pn("glassBlurRadius"),
                4.0,
                48.0,
                1.0,
                &format!("{:.0}px", pn("glassBlurRadius")),
            ));
            rows.push(switch("p.acrylicEnabled", "亚克力噪点", pb("acrylicEnabled")));
        }
        rows.push(select(
            "p.contentTheme",
            "文字颜色主题",
            pn("contentTheme") as f32,
            &["浅色（白字）", "深色（黑字）"],
        ));
        cards.push(push_setting_card(registry, "自定义颜色", "", rows));
    }

    cards.push(push_setting_card(
        registry,
        "右键菜单外观",
        "",
        vec![select(
            "p.contextMenuStyle",
            "右键菜单样式",
            pn("contextMenuStyle") as f32,
            &[
                "跟随系统",
                "浅色模糊",
                "深色模糊",
                "浅色不透明",
                "深色不透明",
            ],
        )],
    ));

    cards.push(push_setting_card(
        registry,
        "组件布局",
        "",
        vec![
            slider(
                "p.componentSpacingPct",
                "组件间距",
                pn("componentSpacingPct"),
                50.0,
                component_spacing_max,
                1.0,
                &format!("{:.0}%", pn("componentSpacingPct")),
            ),
            button("p.reset.spacing", "间距恢复默认", "恢复默认", false),
            slider(
                "p.cornerRadius",
                "圆角半径",
                pn("cornerRadius"),
                4.0,
                28.0,
                1.0,
                &format!("{:.0} cu", pn("cornerRadius")),
            ),
            button("p.reset.cornerRadius", "圆角恢复默认", "恢复默认", false),
            slider(
                "p.barHeight",
                "底栏高度",
                pn("barHeight"),
                16.0,
                48.0,
                1.0,
                &format!("{:.0} cu", pn("barHeight")),
            ),
            button("p.reset.barHeight", "底栏恢复默认", "恢复默认", false),
            slider(
                "p.categorizedTabFontSize",
                "分类标签字号",
                pn("categorizedTabFontSize"),
                10.0,
                22.0,
                1.0,
                &format!("{:.0} cu", pn("categorizedTabFontSize")),
            ),
            button("p.reset.tabFontSize", "标签字号恢复默认", "恢复默认", false),
        ],
    ));

    let beautify = db("iconBeautifyEnabled");
    let beautify_preset = dn("iconBeautifyBgPreset") as i32;
    let mut display_rows = vec![
        slider(
            "d.iconSpacingPct",
            "图标间距",
            dn("iconSpacingPct"),
            50.0,
            200.0,
            1.0,
            &format!("{:.0}%", dn("iconSpacingPct")),
        ),
        button("d.reset.iconSpacing", "图标间距恢复默认", "恢复默认", false),
        slider(
            "d.itemFontSize",
            "标题字号",
            dn("itemFontSize"),
            10.0,
            24.0,
            0.5,
            &format!("{:.1} pt", dn("itemFontSize")),
        ),
        button("d.reset.itemFontSize", "标题字号恢复默认", "恢复默认", false),
        slider(
            "d.itemFontWeight",
            "标题字重",
            dn("itemFontWeight"),
            100.0,
            900.0,
            10.0,
            &format!("{:.0}", dn("itemFontWeight")),
        ),
        button("d.reset.itemFontWeight", "标题字重恢复默认", "恢复默认", false),
        slider(
            "p.iconOpacity",
            "图标透明度",
            (pn("iconOpacity") * 100.0).round() as f32,
            0.0,
            100.0,
            1.0,
            &format!("{:.0}%", pn("iconOpacity") * 100.0),
        ),
        button("p.reset.iconOpacity", "图标透明度恢复默认", "恢复默认", false),
        slider(
            "p.titleOpacity",
            "标题透明度",
            (pn("titleOpacity") * 100.0).round() as f32,
            0.0,
            100.0,
            1.0,
            &format!("{:.0}%", pn("titleOpacity") * 100.0),
        ),
        button("p.reset.titleOpacity", "标题透明度恢复默认", "恢复默认", false),
        select(
            "d.shortcutArrowMode",
            "快捷方式小箭头",
            dn("shortcutArrowMode") as f32,
            &["默认", "全部隐藏", "全部显示"],
        ),
        switch("d.iconBeautifyEnabled", "图标美化", beautify),
    ];
    if beautify {
        display_rows.push(select(
            "d.iconBeautifyMode",
            "美化模式",
            dn("iconBeautifyMode") as f32,
            &["智能", "缩小加背景"],
        ));
        display_rows.push(select(
            "d.iconBeautifyBgPreset",
            "背景预设",
            beautify_preset as f32,
            &["自定义", "默认灰", "白色光晕", "蓝色渐变", "暖色渐变", "深色玻璃"],
        ));
        if beautify_preset == 0 {
            display_rows.push(color(
                "d.color.beautifyStart",
                "背景色",
                [
                    dn("iconBeautifyBgStartR"),
                    dn("iconBeautifyBgStartG"),
                    dn("iconBeautifyBgStartB"),
                ],
            ));
            display_rows.push(slider(
                "d.iconBeautifyBgOpacity",
                "背景不透明度",
                (dn("iconBeautifyBgOpacity") * 100.0).round() as f32,
                0.0,
                100.0,
                1.0,
                &format!("{:.0}%", dn("iconBeautifyBgOpacity") * 100.0),
            ));
            display_rows.push(switch(
                "d.iconBeautifyGradientEnabled",
                "启用渐变背景",
                db("iconBeautifyGradientEnabled"),
            ));
            if db("iconBeautifyGradientEnabled") {
                display_rows.push(color(
                    "d.color.beautifyEnd",
                    "渐变末端色",
                    [
                        dn("iconBeautifyBgEndR"),
                        dn("iconBeautifyBgEndG"),
                        dn("iconBeautifyBgEndB"),
                    ],
                ));
                display_rows.push(select(
                    "d.iconBeautifyGradientDirection",
                    "渐变方向",
                    dn("iconBeautifyGradientDirection") as f32,
                    &["上下", "左右", "左上→右下", "左下→右上"],
                ));
            }
        }
    }
    cards.push(push_setting_card(registry, "桌面图标", "", display_rows));

    if taskbar.is_some() {
        let backdrop = tb("backdropEnabled");
        let follow = tb("followPersonalization");
        let appearance_preset = tn("appearancePreset") as i32;
        let mode = if !backdrop {
            0
        } else if follow {
            1
        } else if appearance_preset == 9 {
            8
        } else {
            match appearance_preset {
                0 => 2,
                1 => 3,
                6 => 4,
                7 => 5,
                10 => 6,
                11 => 7,
                _ => 2,
            }
        };
        let mut rows = vec![select(
            "tb.themeMode",
            "任务栏主题",
            mode as f32,
            &TASKBAR_THEME_OPTIONS,
        )];
        if mode != 0 {
            let content_options: &[&str] = if mode == 8 {
                &["浅色", "深色"]
            } else {
                &["跟随主题", "浅色", "深色"]
            };
            let content_value = if mode == 8 {
                let value = tn("contentTheme");
                let value = if value < 0.0 {
                    tn("appearanceContentTheme")
                } else {
                    value
                };
                value as f32
            } else {
                (tn("contentTheme") + 1.0) as f32
            };
            rows.push(select(
                "tb.contentTheme",
                "内容颜色主题",
                content_value,
                content_options,
            ));
        }
        if mode == 8 {
            let glass = tb("appearanceGlassEnabled");
            rows.push(color(
                "tb.color.bg",
                "背景色",
                [
                    tn("appearanceBgR"),
                    tn("appearanceBgG"),
                    tn("appearanceBgB"),
                ],
            ));
            rows.push(color(
                "tb.color.border",
                "边框色",
                [
                    tn("appearanceBorderR"),
                    tn("appearanceBorderG"),
                    tn("appearanceBorderB"),
                ],
            ));
            rows.push(slider(
                "tb.appearanceAlpha",
                "背景透明度",
                (tn("appearanceAlpha") * 100.0).round() as f32,
                0.0,
                100.0,
                1.0,
                &format!("{:.0}%", tn("appearanceAlpha") * 100.0),
            ));
            rows.push(slider(
                "tb.appearanceBorderAlpha",
                "边框透明度",
                (tn("appearanceBorderAlpha") * 100.0).round() as f32,
                0.0,
                100.0,
                1.0,
                &format!("{:.0}%", tn("appearanceBorderAlpha") * 100.0),
            ));
            rows.push(switch("tb.appearanceGlass", "毛玻璃", glass));
            if glass {
                rows.push(slider(
                    "tb.appearanceBlur",
                    "模糊半径",
                    tn("appearanceGlassBlurRadius"),
                    4.0,
                    48.0,
                    1.0,
                    &format!("{:.0}px", tn("appearanceGlassBlurRadius")),
                ));
                rows.push(switch(
                    "tb.appearanceAcrylic",
                    "亚克力噪点",
                    tb("appearanceAcrylicEnabled"),
                ));
            }
        }
        cards.push(push_setting_card(registry, "系统任务栏", "", rows));

        for (key, label) in TASKBAR_DYNAMIC_RULES {
            let Some(rule) = taskbar.and_then(|t| t.find(key)) else {
                continue;
            };
            let enabled = rule.find("enabled").is_some_and(|v| v.boolean);
            let mut rule_rows = vec![switch(
                &format!("tb.dyn.{key}.enabled"),
                "启用规则",
                enabled,
            )];
            if enabled {
                rule_rows.push(select(
                    &format!("tb.dyn.{key}.mode"),
                    "切换主题",
                    rule.find("themeMode").map(|v| v.number).unwrap_or(0.0) as f32,
                    &TASKBAR_THEME_OPTIONS,
                ));
                rule_rows.push(select(
                    &format!("tb.dyn.{key}.ct"),
                    "内容颜色",
                    (rule.find("contentTheme").map(|v| v.number).unwrap_or(-1.0) + 1.0) as f32,
                    &["跟随主题", "浅色", "深色"],
                ));
            }
            cards.push(push_setting_card(registry, label, "", rule_rows));
        }

        let system_light = tb("windowsSystemLightTheme");
        cards.push(push_setting_card(
            registry,
            "Windows 系统外观",
            "",
            vec![
                select(
                    "tb.systemLight",
                    "系统面板",
                    if system_light { 0.0 } else { 1.0 },
                    &["浅色", "深色"],
                ),
                button(
                    "tb.restartExplorer",
                    "重启资源管理器",
                    "重启",
                    false,
                ),
            ],
        ));
    }

    if let Some(dock) = dock {
        let policy = dock
            .find("taskbarPolicy")
            .map(|v| v.string.clone())
            .unwrap_or_else(|| "keep".to_owned());
        cards.push(push_setting_card(
            registry,
            "任务栏行为",
            "",
            vec![
                select(
                    "dock.taskbarPolicy",
                    "系统任务栏处置",
                    if policy == "autoHide" { 1.0 } else { 0.0 },
                    &["保留（默认）", "自动隐藏"],
                ),
                select(
                    "dock.taskbarAlignment",
                    "任务栏对齐",
                    dock.find("taskbarAlignment")
                        .map(|v| v.number)
                        .unwrap_or(0.0) as f32,
                    &["靠左", "居中"],
                ),
            ],
        ));
    }

    cards
}

const TASKBAR_THEME_OPTIONS: [&str; 10] = [
    "Windows 原生",
    "跟随全局主题",
    "深色",
    "浅色",
    "深色毛玻璃",
    "浅色毛玻璃",
    "深色亚克力",
    "浅色亚克力",
    "自定义",
    "透明",
];

fn build_category(settings: &JsonValue, registry: &mut Registry) -> Vec<SettingCard> {
    let tab_font = settings
        .find("category")
        .and_then(|c| c.find("tabFontSize"))
        .map(|v| v.number)
        .unwrap_or(15.0);
    vec![push_setting_card(
        registry,
        "显示",
        "",
        vec![slider(
            "cat.tabFontSize",
            "标签字号",
            tab_font as f32,
            12.0,
            20.0,
            0.5,
            &format!("{tab_font:.1}px"),
        )],
    )]
}

fn build_wallpaper(state: &UiState, registry: &mut Registry) -> Vec<SettingCard> {
    let wall = &state.wall_state;
    let volume = wall.find("volume").map(|v| v.number).unwrap_or(0.5);
    let muted = wall.find("muted").is_some_and(|v| v.boolean);
    let fps_limit = wall.find("fpsLimit").map(|v| v.number).unwrap_or(30.0) as i32;
    let fps_index = FPS_LIMIT_VALUES
        .iter()
        .position(|value| *value == fps_limit)
        .unwrap_or(0) as f32;
    let quality = wall.find("quality").map(|v| v.number).unwrap_or(0.0) as i32;
    let power_saving = wall.find("powerSaving").is_some_and(|v| v.boolean);
    let active = wall.find("active").is_some_and(|v| v.boolean);
    let playing = wall.find("playing").is_some_and(|v| v.boolean);
    let rules = wall.find("rules");
    let rule_value = |key: &str| {
        rules
            .and_then(|r| r.find(key))
            .map(|v| v.number)
            .unwrap_or(0.0) as f32
    };
    let current = if active {
        if playing {
            "正在播放"
        } else {
            "已设置"
        }
    } else {
        "未设置"
    };

    let rotation = &state.rotation;
    let rotation_enabled = rotation.find("enabled").is_some_and(|v| v.boolean);
    let running = rotation.find("running").is_some_and(|v| v.boolean);
    let interval = rotation
        .find("intervalMinutes")
        .map(|v| v.number)
        .unwrap_or(30.0);
    let interval_index = ROTATION_INTERVALS
        .iter()
        .position(|value| (*value as f64 - interval).abs() < 0.5)
        .unwrap_or(3);
    let status = if !rotation_enabled {
        "未启用"
    } else if running {
        "轮换运行中"
    } else {
        "已启用"
    };
    let candidates = rotation
        .find("candidates")
        .map(|v| v.number)
        .unwrap_or(0.0);

    let rule_options_full = ["保持", "暂停", "停止", "仅静音"];
    let rule_options_short = ["保持", "暂停", "停止"];
    let mut rule_rows = Vec::new();
    for (key, label, full) in RULE_KEYS {
        rule_rows.push(select(
            &format!("wp.rule.{key}"),
            label,
            rule_value(key),
            if full {
                &rule_options_full
            } else {
                &rule_options_short
            },
        ));
    }
    rule_rows.push(note(
        "动作: 保持 = 继续播放 · 暂停 · 停止(释放资源) · 仅静音(视频继续, 音频规则专属)",
    ));

    vec![
        push_setting_card(
            registry,
            "播放",
            "",
            vec![
                slider(
                    "wp.volume",
                    "音量",
                    (volume * 100.0).round() as f32,
                    0.0,
                    100.0,
                    1.0,
                    &format!("{:.0}%", volume * 100.0),
                ),
                switch("wp.muted", "静音", muted),
                note(&format!("当前壁纸: {current}")),
                button("wp.stop", "停止动态壁纸", "停止", true),
            ],
        ),
        push_setting_card(
            registry,
            "播放性能",
            "4K 视频的 GPU 占用主要来自硬件解码",
            vec![
                select(
                    "wp.fps",
                    "帧率上限",
                    fps_index,
                    &FPS_LIMIT_LABELS,
                ),
                select(
                    "wp.quality",
                    "画质",
                    quality as f32,
                    &["流畅", "均衡", "高清"],
                ),
                switch("wp.powersave", "省电模式", power_saving),
                note("省电模式跳过低参考帧解码，GPU 解码占用约减半，动态画面帧率也随之降低；帧率上限只限制渲染刷新，不影响解码功耗。"),
            ],
        ),
        push_setting_card(
            registry,
            "播放规则",
            "触发时执行 · 停止 > 暂停 > 保持",
            rule_rows,
        ),
        push_setting_card(
            registry,
            "定时轮换",
            "按间隔自动切换壁纸",
            vec![
                switch("wp.rot.enabled", "启用轮换", rotation_enabled),
                note(&format!("轮换状态: {status}")),
                select(
                    "wp.rot.interval",
                    "切换间隔",
                    interval_index as f32,
                    &ROTATION_INTERVAL_LABELS,
                ),
                select(
                    "wp.rot.order",
                    "切换顺序",
                    rotation.find("order").map(|v| v.number).unwrap_or(0.0) as f32,
                    &["顺序切换", "随机切换"],
                ),
                switch(
                    "wp.rot.local",
                    "本地壁纸",
                    rotation.find("includeLocal").is_some_and(|v| v.boolean),
                ),
                switch(
                    "wp.rot.downloads",
                    "已下载",
                    rotation
                        .find("includeDownloads")
                        .is_some_and(|v| v.boolean),
                ),
                switch(
                    "wp.rot.workshop",
                    "Steam 工坊",
                    rotation
                        .find("includeWorkshop")
                        .is_some_and(|v| v.boolean),
                ),
                button("wp.rot.advance", "立即切下一张", "立即切换", false),
                note(&format!("参与轮换 {candidates:.0} 张")),
            ],
        ),
    ]
}

fn build_about(settings: &JsonValue, registry: &mut Registry) -> Vec<SettingCard> {
    let mut cards = vec![
        push_setting_card(
            registry,
            "关于 NeatPane",
            "",
            vec![note(
                "简洁、高效的 Windows 桌面整理工具: 自动分类、Dock 栏、动态壁纸与小组件。",
            )],
        ),
        push_setting_card(
            registry,
            "作者与版权",
            "",
            vec![note("作者: gjy945"), note("版权所有 © gjy945 · 保留所有权利")],
        ),
        push_setting_card(
            registry,
            "相关链接",
            "",
            vec![
                button("about.open.github", "GitHub 主页", "打开", false),
                button("about.open.releases", "项目发布页 (Releases)", "打开", false),
                button("about.open.source", "项目源码", "打开", false),
            ],
        ),
    ];
    let unlocked = settings
        .find("debug")
        .and_then(|debug| debug.find("unlocked"))
        .is_some_and(|v| v.boolean);
    if unlocked {
        cards.push(push_setting_card(
            registry,
            "调试 (实验性)",
            "",
            vec![
                switch(
                    "debug.anim",
                    "动画诊断",
                    settings
                        .find("debug")
                        .and_then(|debug| debug.find("animationDiagnosticsEnabled"))
                        .is_some_and(|v| v.boolean),
                ),
                button("debug.crash", "触发崩溃测试", "触发", true),
            ],
        ));
    }
    cards
}

// ── 卡片行构造辅助 ───────────────────────────────────────────────────────

fn base(id: &str, kind: i32, label: &str) -> SettingItem {
    SettingItem {
        id: SharedString::from(id),
        kind,
        label: SharedString::from(label),
        hint: SharedString::default(),
        num: 0.0,
        min: 0.0,
        max: 1.0,
        step: 1.0,
        text: SharedString::default(),
        options: ModelRc::new(VecModel::from(Vec::<SharedString>::new())),
        values: ModelRc::new(VecModel::from(Vec::<SharedString>::new())),
        suffix: SharedString::default(),
        enabled: true,
        danger: false,
        secondary: false,
    }
}

pub(crate) fn switch(id: &str, label: &str, on: bool) -> SettingItem {
    let mut item = base(id, 0, label);
    item.num = if on { 1.0 } else { 0.0 };
    item
}

pub(crate) fn slider(
    id: &str,
    label: &str,
    value: impl Into<f64>,
    min: impl Into<f64>,
    max: impl Into<f64>,
    step: impl Into<f64>,
    text: &str,
) -> SettingItem {
    let mut item = base(id, 1, label);
    item.num = value.into() as f32;
    item.min = min.into() as f32;
    item.max = max.into() as f32;
    item.step = step.into() as f32;
    item.text = SharedString::from(text);
    item
}

pub(crate) fn select_owned(id: &str, label: &str, index: f32, options: &[SharedString]) -> SettingItem {
    let mut item = base(id, 2, label);
    item.num = index.max(0.0);
    item.options = ModelRc::new(VecModel::from(options.to_vec()));
    item
}

pub(crate) fn select(id: &str, label: &str, index: f32, options: &[&str]) -> SettingItem {
    let mut item = base(id, 2, label);
    item.num = index.max(0.0);
    item.options = strings(options);
    item
}

pub(crate) fn button(id: &str, label: &str, text: &str, danger: bool) -> SettingItem {
    let mut item = base(id, 3, label);
    item.text = SharedString::from(text);
    item.danger = danger;
    item.secondary = !danger;
    item
}

pub(crate) fn hotkey(id: &str, label: &str, text: &str) -> SettingItem {
    let mut item = base(id, 4, label);
    item.text = SharedString::from(text);
    item
}

pub(crate) fn note(text: &str) -> SettingItem {
    let mut item = base("", 5, "");
    item.text = SharedString::from(text);
    item
}

pub(crate) fn color(id: &str, label: &str, rgb: [f64; 3]) -> SettingItem {
    let mut item = base(id, 6, label);
    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as f32;
    item.min = channel(rgb[0]);
    item.max = channel(rgb[1]);
    item.num = channel(rgb[2]);
    item
}

pub(crate) fn format_hotkey(modifiers: u32, vk: u32) -> String {
    if vk == 0 {
        return "?".to_owned();
    }
    let mut text = String::new();
    if modifiers & 0x0002 != 0 {
        text.push_str("Ctrl+");
    }
    if modifiers & 0x0001 != 0 {
        text.push_str("Alt+");
    }
    if modifiers & 0x0004 != 0 {
        text.push_str("Shift+");
    }
    if modifiers & 0x0008 != 0 {
        text.push_str("Win+");
    }
    text.push_str(&virtual_key_name(vk));
    text
}

fn virtual_key_name(vk: u32) -> String {
    match vk {
        0x20 => "Space".to_owned(),
        0x0D => "Enter".to_owned(),
        0x09 => "Tab".to_owned(),
        0x1B => "Esc".to_owned(),
        192 => "`".to_owned(),
        189 => "-".to_owned(),
        187 => "=".to_owned(),
        219 => "[".to_owned(),
        221 => "]".to_owned(),
        186 => ";".to_owned(),
        222 => "'".to_owned(),
        188 => ",".to_owned(),
        190 => ".".to_owned(),
        191 => "/".to_owned(),
        _ if (b'0' as u32..=b'9' as u32).contains(&vk) => char::from(vk as u8).to_string(),
        _ if (b'A' as u32..=b'Z' as u32).contains(&vk) => char::from(vk as u8).to_string(),
        _ if (0x70..=0x87).contains(&vk) => format!("F{}", vk - 0x6F),
        _ => "?".to_owned(),
    }
}

// ── 设置刷新 ─────────────────────────────────────────────────────────────

pub(crate) fn refresh_settings(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "settings.read", "{}", |ui, ctx, result| {
        if let Ok(data) = result {
            ctx.state.borrow_mut().settings = Some(data);
            rebuild_settings(ui, ctx);
        }
    });
}

pub(crate) fn refresh_wallpaper_state(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "wallpaper.state", "{}", |ui, ctx, result| {
        if let Ok(data) = result {
            ctx.state.borrow_mut().wall_state = data;
            rebuild_wallpaper_cards(ui, ctx);
        }
    });
}

pub(crate) fn refresh_rotation(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "rotation.read", "{}", |ui, ctx, result| {
        if let Ok(data) = result {
            ctx.state.borrow_mut().rotation = data;
            rebuild_wallpaper_cards(ui, ctx);
        }
    });
}

fn rebuild_wallpaper_cards(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let (cards, locs) = {
        let state = ctx.state.borrow();
        let mut registry = Registry::default();
        let cards = build_wallpaper(&state, &mut registry);
        (cards, registry.locs)
    };
    let model = Rc::new(VecModel::from(cards));
    ui.set_wallpaper_setting_cards(ModelRc::from(model.clone()));
    if let Some(cards) = ctx.state.borrow_mut().cards.as_mut() {
        cards.wallpaper = Some(model);
        cards.locs.extend(locs);
    }
}

// ── 设置项事件 ───────────────────────────────────────────────────────────

/// 开关控件（kind 0）的勾选状态直接绑定在设置项模型的 num 上，
/// 点击后必须回写模型，否则滑块会保持原位、看起来「点不动」。
fn is_switch_item(ctx: &Rc<UiContext>, id: &str) -> bool {
    let state = ctx.state.borrow();
    state
        .cards
        .as_ref()
        .and_then(|cards| cards.locs.get(id))
        .and_then(|loc| loc.items.row_data(loc.index))
        .is_some_and(|item| item.kind == 0)
}

pub(crate) fn handle_item_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    id: &str,
    value: f32,
    _text: &SharedString,
) {
    if is_switch_item(ctx, id) {
        update_item_view(ctx, id, Some(value), "");
    }
    if id == "wp.volume" {
        update_item_view(ctx, id, Some(value), &format!("{value:.0}%"));
        ctx.state
            .borrow_mut()
            .pending_slider
            .replace((id.to_owned(), value));
        return;
    }
    if id == "wp.muted" {
        let volume = ctx
            .state
            .borrow()
            .wall_state
            .find("volume")
            .map(|v| v.number)
            .unwrap_or(0.5);
        let args = format!(
            "{{\"volume\":{},\"muted\":{}}}",
            volume,
            bool_str(value > 0.5)
        );
        request(ui, ctx, "wallpaper.volume", &args, |ui, ctx, result| {
            if let Err(error) = result {
                super::toast(ui, &format!("⚠ {error}"));
            }
            refresh_wallpaper_state(ui, ctx);
        });
        return;
    }
    if is_percent_slider(id) {
        update_item_view(ctx, id, Some(value), &format!("{value:.0}%"));
        ctx.state
            .borrow_mut()
            .pending_slider
            .replace((id.to_owned(), value));
        return;
    }
    if is_plain_slider(id) {
        let text = slider_plain_text(id, value);
        update_item_view(ctx, id, Some(value), &text);
        ctx.state
            .borrow_mut()
            .pending_slider
            .replace((id.to_owned(), value));
        return;
    }
    if let Some(rest) = id.strip_prefix("wp.rule.") {
        let args = format!(
            "{{\"rules\":{{\"{}\":{}}}}}",
            crate::utils::json_escape_utf8(rest),
            value.round() as i32
        );
        request(ui, ctx, "wallpaper.rules", &args, |_ui, _ctx, _| {});
        return;
    }
    if id == "wp.fps" {
        let index = (value.round().max(0.0) as usize).min(FPS_LIMIT_VALUES.len() - 1);
        let args = format!("{{\"fpsLimit\":{}}}", FPS_LIMIT_VALUES[index]);
        request(ui, ctx, "wallpaper.rules", &args, |ui, ctx, result| {
            if let Err(error) = result {
                super::toast(ui, &format!("⚠ {error}"));
            }
            refresh_wallpaper_state(ui, ctx);
        });
        return;
    }
    if id == "wp.quality" {
        let args = format!("{{\"quality\":{}}}", value.round() as i32);
        request(ui, ctx, "wallpaper.rules", &args, |ui, ctx, result| {
            if let Err(error) = result {
                super::toast(ui, &format!("⚠ {error}"));
            }
            refresh_wallpaper_state(ui, ctx);
        });
        return;
    }
    if id == "wp.powersave" {
        let args = format!("{{\"powerSaving\":{}}}", value > 0.5);
        request(ui, ctx, "wallpaper.rules", &args, |ui, ctx, result| {
            if let Err(error) = result {
                super::toast(ui, &format!("⚠ {error}"));
            }
            refresh_wallpaper_state(ui, ctx);
        });
        return;
    }
    if id.starts_with("wp.rot.") {
        write_rotation(ui, ctx, id, value);
        return;
    }
    if id == "cat.tabFontSize" {
        update_item_view(ctx, id, Some(value), &format!("{value:.1}px"));
        ctx.state
            .borrow_mut()
            .pending_slider
            .replace((id.to_owned(), value));
        return;
    }

    if let Some(rest) = id.strip_prefix("g.") {
        let (payload, reload) = match rest {
            "quickNavTheme" => (
                format!("{{\"quickNavTheme\":{}}}", value.round() as i32),
                false,
            ),
            "language" => {
                let state = ctx.state.borrow();
                let mut codes = vec!["system".to_owned()];
                codes.extend(state.host_languages.iter().map(|(code, _)| code.clone()));
                drop(state);
                let index = value.round().max(0.0) as usize;
                let code = codes.get(index).cloned().unwrap_or_default();
                (
                    format!("{{\"language\":\"{}\"}}", crate::utils::json_escape_utf8(&code)),
                    false,
                )
            }
            other => (
                format!(
                    "{{\"{}\":{}}}",
                    crate::utils::json_escape_utf8(other),
                    bool_str(value > 0.5)
                ),
                matches!(other, "softwareDesktopEnabled" | "desktopPassthroughEnabled"),
            ),
        };
        write_group(ui, ctx, "general", &payload, reload);
        return;
    }
    if let Some(rest) = id.strip_prefix("p.") {
        let (payload, reload) = match rest {
            "backgroundPreset" => {
                let preset_ids = [0_i32, 1, 6, 7, 9, 10, 11];
                let index = (value.round().max(0.0) as usize).min(preset_ids.len() - 1);
                (
                    format!("{{\"backgroundPreset\":{}}}", preset_ids[index]),
                    true,
                )
            }
            "gradientEnabled" => (
                format!(
                    "{{\"gradientEndA\":{}}}",
                    if value > 0.5 { "0.65" } else { "0" }
                ),
                true,
            ),
            "glassEnabled" => (
                format!("{{\"glassEnabled\":{}}}", bool_str(value > 0.5)),
                true,
            ),
            "acrylicEnabled" => (
                format!("{{\"acrylicEnabled\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "contextMenuStyle" => (
                format!("{{\"contextMenuStyle\":{}}}", value.round() as i32),
                false,
            ),
            "contentTheme" => (
                format!("{{\"contentTheme\":{}}}", value.round() as i32),
                false,
            ),
            _ => return,
        };
        write_group(ui, ctx, "personalization", &payload, reload);
        return;
    }
    if let Some(rest) = id.strip_prefix("d.") {
        let (payload, reload) = match rest {
            "shortcutArrowMode" => (
                format!("{{\"shortcutArrowMode\":{}}}", value.round() as i32),
                false,
            ),
            "iconBeautifyEnabled" => (
                format!("{{\"iconBeautifyEnabled\":{}}}", bool_str(value > 0.5)),
                true,
            ),
            "iconBeautifyMode" => (
                format!("{{\"iconBeautifyMode\":{}}}", value.round() as i32),
                false,
            ),
            "iconBeautifyBgPreset" => (
                format!("{{\"iconBeautifyBgPreset\":{}}}", value.round() as i32),
                true,
            ),
            "iconBeautifyGradientEnabled" => (
                format!(
                    "{{\"iconBeautifyGradientEnabled\":{}}}",
                    bool_str(value > 0.5)
                ),
                true,
            ),
            "iconBeautifyGradientDirection" => (
                format!(
                    "{{\"iconBeautifyGradientDirection\":{}}}",
                    value.round() as i32
                ),
                false,
            ),
            _ => return,
        };
        write_group(ui, ctx, "display", &payload, reload);
        return;
    }
    if let Some(rest) = id.strip_prefix("dock.") {
        let (payload, reload) = match rest {
            "position" | "monitorScope" | "taskbarAlignment" | "frequentItemCount" => (
                format!(
                    "{{\"{}\":{}}}",
                    crate::utils::json_escape_utf8(rest),
                    value.round() as i32
                ),
                false,
            ),
            "layout" => (
                format!("{{\"edgeAttached\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "taskbarPolicy" => (
                format!(
                    "{{\"taskbarPolicy\":\"{}\"}}",
                    if value.round() >= 1.0 { "autoHide" } else { "keep" }
                ),
                false,
            ),
            "enabled" => (
                format!("{{\"enabled\":{}}}", bool_str(value > 0.5)),
                true,
            ),
            "showFrequentItems" => (
                format!("{{\"showFrequentItems\":{}}}", bool_str(value > 0.5)),
                true,
            ),
            other => (
                format!(
                    "{{\"{}\":{}}}",
                    crate::utils::json_escape_utf8(other),
                    bool_str(value > 0.5)
                ),
                false,
            ),
        };
        write_group(ui, ctx, "dock", &payload, reload);
        return;
    }
    if let Some(rest) = id.strip_prefix("tb.dyn.") {
        let mut parts = rest.splitn(2, '.');
        let key = parts.next().unwrap_or("");
        let field = parts.next().unwrap_or("");
        if key.is_empty() || field.is_empty() {
            return;
        }
        let value_json = match field {
            "enabled" => format!("{{\"enabled\":{}}}", bool_str(value > 0.5)),
            "mode" => format!("{{\"themeMode\":{}}}", value.round() as i32),
            "ct" => format!("{{\"contentTheme\":{}}}", value.round() as i32 - 1),
            _ => return,
        };
        let payload = format!("{{\"{key}\":{value_json}}}");
        write_group(ui, ctx, "taskbar", &payload, field == "enabled");
        return;
    }
    if let Some(rest) = id.strip_prefix("tb.") {
        let (payload, reload) = match rest {
            "themeMode" => (
                format!("{{\"themeMode\":{}}}", value.round() as i32),
                true,
            ),
            "contentTheme" => {
                let mode = taskbar_mode(ctx);
                let content = if mode == 8 {
                    value.round() as i32
                } else {
                    value.round() as i32 - 1
                };
                (format!("{{\"contentTheme\":{content}}}"), false)
            }
            "systemLight" => (
                format!(
                    "{{\"windowsSystemLightTheme\":{}}}",
                    bool_str(value.round() < 0.5)
                ),
                false,
            ),
            "appearanceGlass" => (
                format!(
                    "{{\"appearanceGlassEnabled\":{}}}",
                    bool_str(value > 0.5)
                ),
                true,
            ),
            "appearanceAcrylic" => (
                format!(
                    "{{\"appearanceAcrylicEnabled\":{}}}",
                    bool_str(value > 0.5)
                ),
                false,
            ),
            _ => return,
        };
        write_group(ui, ctx, "taskbar", &payload, reload);
        return;
    }
    if id == "debug.anim" {
        let payload = format!("{{\"animationDiagnosticsEnabled\":{}}}", bool_str(value > 0.5));
        let args = format!("{{\"group\":\"debug\",\"data\":{payload}}}");
        request(ui, ctx, "settings.write", &args, |ui, ctx, _| {
            request(
                ui,
                ctx,
                "settings.action",
                "{\"action\":\"debug.diagnostics\"}",
                |ui, _ctx, result| {
                    if let Ok(data) = result {
                        let status = jstr(&data, "status");
                        if !status.is_empty() {
                            super::toast(ui, &status);
                        }
                    }
                },
            );
        });
    }
}

fn taskbar_mode(ctx: &Rc<UiContext>) -> i32 {
    let state = ctx.state.borrow();
    let Some(taskbar) = state
        .settings
        .as_ref()
        .and_then(|settings| settings.find("taskbar"))
    else {
        return 0;
    };
    let backdrop = taskbar
        .find("backdropEnabled")
        .is_some_and(|v| v.boolean);
    let follow = taskbar
        .find("followPersonalization")
        .is_some_and(|v| v.boolean);
    let preset = taskbar
        .find("appearancePreset")
        .map(|v| v.number as i32)
        .unwrap_or(0);
    if !backdrop {
        0
    } else if follow {
        1
    } else if preset == 9 {
        8
    } else {
        match preset {
            0 => 2,
            1 => 3,
            6 => 4,
            7 => 5,
            10 => 6,
            11 => 7,
            _ => 2,
        }
    }
}

fn is_percent_slider(id: &str) -> bool {
    matches!(
        id,
        "p.widgetAlpha"
            | "p.widgetBorderAlpha"
            | "p.gradientEndA"
            | "p.iconOpacity"
            | "p.titleOpacity"
            | "p.dockIconOpacity"
            | "p.dockTitleOpacity"
            | "d.iconSpacingPct"
            | "d.iconBeautifyBgOpacity"
            | "p.componentSpacingPct"
            | "dock.thickness"
            | "tb.appearanceAlpha"
            | "tb.appearanceBorderAlpha"
    )
}

fn is_plain_slider(id: &str) -> bool {
    matches!(
        id,
        "p.cornerRadius"
            | "p.barHeight"
            | "p.categorizedTabFontSize"
            | "p.glassBlurRadius"
            | "d.itemFontSize"
            | "d.itemFontWeight"
            | "dock.frequentItemCount"
            | "tb.appearanceBlur"
    )
}

fn slider_plain_text(id: &str, value: f32) -> String {
    match id {
        "p.cornerRadius" | "p.barHeight" | "p.categorizedTabFontSize" => {
            format!("{value:.0} cu")
        }
        "p.glassBlurRadius" | "tb.appearanceBlur" => format!("{value:.0}px"),
        "d.itemFontSize" => format!("{value:.1} pt"),
        "d.itemFontWeight" => format!("{value:.0}"),
        "dock.frequentItemCount" => format!("{value:.0}"),
        _ => format!("{value:.0}"),
    }
}

pub(crate) fn apply_slider_value(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str, value: f32) {
    match id {
        "wp.volume" => {
            let muted = ctx
                .state
                .borrow()
                .wall_state
                .find("muted")
                .is_some_and(|v| v.boolean);
            let args = format!(
                "{{\"volume\":{},\"muted\":{}}}",
                value / 100.0,
                bool_str(muted)
            );
            request(ui, ctx, "wallpaper.volume", &args, |ui, ctx, _| {
                refresh_wallpaper_state(ui, ctx);
            });
        }
        _ if is_percent_slider(id) => {
            let fraction = value / 100.0;
            let (group, field) = match id {
                "p.widgetAlpha" => ("personalization", "widgetAlpha"),
                "p.widgetBorderAlpha" => ("personalization", "widgetBorderAlpha"),
                "p.gradientEndA" => ("personalization", "gradientEndA"),
                "p.iconOpacity" => ("personalization", "iconOpacity"),
                "p.titleOpacity" => ("personalization", "titleOpacity"),
                "p.dockIconOpacity" => ("personalization", "dockIconOpacity"),
                "p.dockTitleOpacity" => ("personalization", "dockTitleOpacity"),
                "p.componentSpacingPct" => ("personalization", "componentSpacingPct"),
                "d.iconSpacingPct" => ("display", "iconSpacingPct"),
                "d.iconBeautifyBgOpacity" => ("display", "iconBeautifyBgOpacity"),
                "dock.thickness" => ("dock", "thicknessScale"),
                "tb.appearanceAlpha" => ("taskbar", "appearanceAlpha"),
                "tb.appearanceBorderAlpha" => ("taskbar", "appearanceBorderAlpha"),
                _ => return,
            };
            let payload = if matches!(id, "p.componentSpacingPct" | "d.iconSpacingPct") {
                format!("{{\"{field}\":{}}}", value.round() as i32)
            } else {
                format!("{{\"{field}\":{fraction}}}")
            };
            write_group(ui, ctx, group, &payload, false);
        }
        "dock.frequentItemCount" => {
            write_group(
                ui,
                ctx,
                "dock",
                &format!("{{\"frequentItemCount\":{}}}", value.round() as i32),
                false,
            );
        }
        _ if is_plain_slider(id) => {
            let (group, field) = match id {
                "p.cornerRadius" => ("personalization", "cornerRadius"),
                "p.barHeight" => ("personalization", "barHeight"),
                "p.categorizedTabFontSize" => ("personalization", "categorizedTabFontSize"),
                "p.glassBlurRadius" => ("personalization", "glassBlurRadius"),
                "d.itemFontSize" => ("display", "itemFontSize"),
                "d.itemFontWeight" => ("display", "itemFontWeight"),
                "tb.appearanceBlur" => ("taskbar", "appearanceGlassBlurRadius"),
                _ => return,
            };
            let payload = if id == "d.itemFontWeight" {
                format!("{{\"{field}\":{}}}", value.round() as i32)
            } else {
                format!("{{\"{field}\":{value}}}")
            };
            write_group(ui, ctx, group, &payload, false);
        }
        "cat.tabFontSize" => {
            write_group(
                ui,
                ctx,
                "category",
                &format!("{{\"tabFontSize\":{value}}}"),
                false,
            );
        }
        _ => {}
    }
}

fn write_group(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    group: &str,
    payload: &str,
    reload: bool,
) {
    let args = format!("{{\"group\":\"{group}\",\"data\":{payload}}}");
    request(ui, ctx, "settings.write", &args, move |ui, ctx, result| {
        match result {
            Ok(_) => {
                if reload {
                    refresh_settings(ui, ctx);
                }
            }
            Err(error) => super::toast(ui, &format!("⚠ {error}")),
        }
    });
}

fn write_rotation(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str, value: f32) {
    let rotation = ctx.state.borrow().rotation.clone();
    let mut enabled = rotation.find("enabled").is_some_and(|v| v.boolean);
    let mut include_local = rotation
        .find("includeLocal")
        .is_some_and(|v| v.boolean);
    let mut include_downloads = rotation
        .find("includeDownloads")
        .is_some_and(|v| v.boolean);
    let mut include_workshop = rotation
        .find("includeWorkshop")
        .is_some_and(|v| v.boolean);
    let mut interval = rotation
        .find("intervalMinutes")
        .map(|v| v.number as i64)
        .unwrap_or(30);
    let mut order = rotation.find("order").map(|v| v.number as i32).unwrap_or(0);
    match id {
        "wp.rot.enabled" => enabled = value > 0.5,
        "wp.rot.local" => include_local = value > 0.5,
        "wp.rot.downloads" => include_downloads = value > 0.5,
        "wp.rot.workshop" => include_workshop = value > 0.5,
        "wp.rot.interval" => {
            let index = (value.round().max(0.0) as usize).min(ROTATION_INTERVALS.len() - 1);
            interval = ROTATION_INTERVALS[index];
        }
        "wp.rot.order" => order = value.round() as i32,
        _ => return,
    }
    let args = format!(
        "{{\"enabled\":{},\"includeLocal\":{},\"includeDownloads\":{},\"includeWorkshop\":{},\"intervalMinutes\":{interval},\"order\":{order}}}",
        bool_str(enabled),
        bool_str(include_local),
        bool_str(include_downloads),
        bool_str(include_workshop),
    );
    request(ui, ctx, "rotation.write", &args, |ui, ctx, result| {
        match result {
            Ok(_) => refresh_rotation(ui, ctx),
            Err(error) => super::toast(ui, &format!("⚠ {error}")),
        }
    });
}

// ── 按钮 / 热键 / 颜色 ───────────────────────────────────────────────────

pub(crate) fn handle_item_click(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str) {
    match id {
        "wp.stop" => {
            request(ui, ctx, "wallpaper.stop", "{}", |ui, ctx, _| {
                refresh_wallpaper_state(ui, ctx);
            });
        }
        "wp.rot.advance" => {
            request(ui, ctx, "rotation.advance", "{}", |ui, _ctx, result| {
                match result {
                    Ok(_) => super::toast(ui, "▶ 已切换到下一张壁纸"),
                    Err(error) => super::toast(ui, &format!("⚠ {error}")),
                }
            });
        }
        "g.quicknav.hotkey" => start_hotkey_capture(ui, ctx, id, "quicknav"),
        "g.passthrough.hotkey" => start_hotkey_capture(ui, ctx, id, "passthrough"),
        "dock.floating.hotkey" => start_hotkey_capture(ui, ctx, id, "dock"),
        "p.color.widgetBg" | "p.color.widgetBorder" | "d.color.beautifyStart"
        | "d.color.beautifyEnd" | "tb.color.bg" | "tb.color.border" => {
            pick_color(ui, ctx, id);
        }
        "p.reset.spacing" => {
            write_group(ui, ctx, "personalization", "{\"componentSpacingPct\":100}", true)
        }
        "p.reset.cornerRadius" => {
            write_group(ui, ctx, "personalization", "{\"cornerRadius\":12}", true)
        }
        "p.reset.barHeight" => {
            write_group(ui, ctx, "personalization", "{\"barHeight\":24}", true)
        }
        "p.reset.tabFontSize" => write_group(
            ui,
            ctx,
            "personalization",
            "{\"categorizedTabFontSize\":15}",
            true,
        ),
        "p.reset.iconOpacity" => {
            write_group(ui, ctx, "personalization", "{\"iconOpacity\":1}", true)
        }
        "p.reset.titleOpacity" => {
            write_group(ui, ctx, "personalization", "{\"titleOpacity\":1}", true)
        }
        "p.reset.dockIconOpacity" => write_group(
            ui,
            ctx,
            "personalization",
            "{\"dockIconOpacity\":1}",
            true,
        ),
        "p.reset.dockTitleOpacity" => write_group(
            ui,
            ctx,
            "personalization",
            "{\"dockTitleOpacity\":1}",
            true,
        ),
        "d.reset.iconSpacing" => {
            write_group(ui, ctx, "display", "{\"iconSpacingPct\":100}", true)
        }
        "d.reset.itemFontSize" => {
            write_group(ui, ctx, "display", "{\"itemFontSize\":15}", true)
        }
        "d.reset.itemFontWeight" => {
            write_group(ui, ctx, "display", "{\"itemFontWeight\":600}", true)
        }
        "dock.reset.thickness" => {
            write_group(ui, ctx, "dock", "{\"thicknessScale\":1}", true)
        }
        "about.open.github" => open_url(ui, ctx, "https://github.com/gjy945/"),
        "about.open.releases" => {
            open_url(ui, ctx, "https://github.com/gjy945/NeatPane/releases")
        }
        "about.open.source" => open_url(ui, ctx, "https://github.com/gjy945/NeatPane"),
        "tb.restartExplorer" => {
            request(
                ui,
                ctx,
                "settings.action",
                "{\"action\":\"restartExplorer\"}",
                |ui, _ctx, result| {
                    if result.is_err() {
                        super::toast(ui, "⚠ 重启资源管理器失败");
                    }
                },
            );
        }
        "debug.crash" => {
            request(
                ui,
                ctx,
                "settings.action",
                "{\"action\":\"debug.crashTest\"}",
                |_ui, _ctx, _| {},
            );
        }
        _ => {}
    }
}

fn open_url(ui: &MainWindow, ctx: &Rc<UiContext>, url: &str) {
    let args = format!(
        "{{\"action\":\"openUrl\",\"url\":\"{}\"}}",
        crate::utils::json_escape_utf8(url)
    );
    request(ui, ctx, "settings.action", &args, |_ui, _ctx, _| {});
}

fn start_hotkey_capture(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str, target: &str) {
    ui.set_recording_id(SharedString::from(id));
    let weak = ui.as_weak();
    let ctx = ctx.clone();
    let target = target.to_owned();
    let installed = super::super::hotkey::install(Box::new(move |outcome| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_recording_id(SharedString::default());
        let super::super::hotkey::CaptureOutcome::Key {
            modifiers,
            virtual_key,
        } = outcome;
        let args = format!(
            "{{\"target\":\"{target}\",\"modifiers\":{modifiers},\"vk\":{virtual_key}}}"
        );
        request(&ui, &ctx, "settings.hotkey", &args, |ui, ctx, result| {
            if result.is_err() {
                super::toast(ui, "⚠ 该快捷键组合已被占用，请换一个");
            }
            refresh_settings(ui, ctx);
        });
    }));
    if !installed {
        ui.set_recording_id(SharedString::default());
        super::toast(ui, "⚠ 无法开始录制快捷键");
    }
}

fn pick_color(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str) {
    let (r, g, b) = {
        let state = ctx.state.borrow();
        let settings = state.settings.as_ref();
        let source = match id {
            "tb.color.bg" | "tb.color.border" => {
                settings.and_then(|s| s.find("taskbar")).cloned()
            }
            "d.color.beautifyStart" | "d.color.beautifyEnd" => {
                settings.and_then(|s| s.find("display")).cloned()
            }
            _ => settings.and_then(|s| s.find("personalization")).cloned(),
        }
        .unwrap_or_default();
        let prefix = match id {
            "p.color.widgetBg" => "widgetBg",
            "p.color.widgetBorder" => "widgetBorder",
            "d.color.beautifyStart" => "iconBeautifyBgStart",
            "d.color.beautifyEnd" => "iconBeautifyBgEnd",
            "tb.color.bg" => "appearanceBg",
            "tb.color.border" => "appearanceBorder",
            _ => "",
        };
        (
            jnum(&source, &format!("{prefix}R")),
            jnum(&source, &format!("{prefix}G")),
            jnum(&source, &format!("{prefix}B")),
        )
    };
    let args = format!("{{\"r\":{r},\"g\":{g},\"b\":{b}}}");
    let id = id.to_owned();
    request(ui, ctx, "ui.pickColor", &args, move |ui, ctx, result| {
        let Ok(data) = result else { return };
        let r = jnum(&data, "r");
        let g = jnum(&data, "g");
        let b = jnum(&data, "b");
        let (group, prefix) = match id.as_str() {
            "p.color.widgetBg" => ("personalization", "widgetBg"),
            "p.color.widgetBorder" => ("personalization", "widgetBorder"),
            "d.color.beautifyStart" => ("display", "iconBeautifyBgStart"),
            "d.color.beautifyEnd" => ("display", "iconBeautifyBgEnd"),
            "tb.color.bg" => ("taskbar", "appearanceBg"),
            "tb.color.border" => ("taskbar", "appearanceBorder"),
            _ => return,
        };
        let payload = format!(
            "{{\"{prefix}R\":{r},\"{prefix}G\":{g},\"{prefix}B\":{b}}}"
        );
        write_group(ui, ctx, group, &payload, false);
    });
}

// ── 分类规则 ─────────────────────────────────────────────────────────────

pub(crate) fn handle_category_edit(
    ui: &MainWindow,
    _ctx: &Rc<UiContext>,
    index: i32,
    label: &SharedString,
    extensions: &SharedString,
) {
    let rules = ui.get_category_rules();
    let mut list: Vec<CategoryRule> = rules.iter().collect();
    if let Some(rule) = list.get_mut(index.max(0) as usize) {
        rule.label = label.clone();
        rule.extensions = extensions.clone();
    }
    ui.set_category_rules(ModelRc::new(VecModel::from(list)));
}

pub(crate) fn handle_category_add(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    label: &SharedString,
    extensions: &SharedString,
) {
    let extensions_text = extensions.trim();
    if extensions_text.is_empty() {
        super::toast(ui, "请输入扩展名");
        return;
    }
    let label_text = if label.trim().is_empty() {
        "新分类".to_owned()
    } else {
        label.trim().to_owned()
    };
    let rules = ui.get_category_rules();
    let mut list: Vec<CategoryRule> = rules.iter().collect();
    let id = format!(
        "custom-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0)
    );
    list.push(CategoryRule {
        id: SharedString::from(id),
        label: SharedString::from(label_text),
        extensions: SharedString::from(extensions_text),
    });
    ui.set_category_rules(ModelRc::new(VecModel::from(list.clone())));
    write_category_rules(ui, ctx, &list);
}

pub(crate) fn handle_category_delete(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    let rules = ui.get_category_rules();
    let list: Vec<CategoryRule> = rules
        .iter()
        .enumerate()
        .filter(|(position, _)| *position != index.max(0) as usize)
        .map(|(_, rule)| rule.clone())
        .collect();
    ui.set_category_rules(ModelRc::new(VecModel::from(list.clone())));
    write_category_rules(ui, ctx, &list);
}

pub(crate) fn handle_category_apply(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let rules = ui.get_category_rules();
    let list: Vec<CategoryRule> = rules.iter().collect();
    write_category_rules(ui, ctx, &list);
}

fn write_category_rules(ui: &MainWindow, ctx: &Rc<UiContext>, rules: &[CategoryRule]) {
    let mut rules_json = String::new();
    for rule in rules {
        if !rules_json.is_empty() {
            rules_json.push(',');
        }
        rules_json.push_str(&format!(
            "{{\"id\":\"{}\",\"label\":\"{}\",\"extensions\":\"{}\"}}",
            crate::utils::json_escape_utf8(&rule.id),
            crate::utils::json_escape_utf8(&rule.label),
            crate::utils::json_escape_utf8(&rule.extensions)
        ));
    }
    let args = format!(
        "{{\"group\":\"category\",\"data\":{{\"rules\":[{rules_json}]}}}}"
    );
    request(ui, ctx, "settings.write", &args, |ui, ctx, result| {
        match result {
            Ok(_) => refresh_settings(ui, ctx),
            Err(error) => super::toast(ui, &format!("⚠ {error}")),
        }
    });
}

pub(crate) fn handle_category_reset(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let args = "{\"group\":\"category\",\"data\":{\"restoreDefaults\":true}}";
    request(ui, ctx, "settings.write", args, |ui, ctx, result| {
        match result {
            Ok(_) => refresh_settings(ui, ctx),
            Err(error) => super::toast(ui, &format!("⚠ {error}")),
        }
    });
}

// 供其他模块使用
pub(crate) fn apply_refresh_settings(ui: &MainWindow, ctx: &Rc<UiContext>) {
    refresh_settings(ui, ctx);
}
