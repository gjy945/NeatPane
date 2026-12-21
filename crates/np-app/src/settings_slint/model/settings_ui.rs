//! 设置页卡片的构建与设置项交互（对齐 bridge.js 的各分组渲染）。

use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::super::ui::{MainWindow, UiContext};
use super::super::{CategoryRule, SettingCard, SettingItem};
use super::{
    bool_str, jnum, jstr, push_setting_card, request, strings, update_item_view, CardModels,
    Registry, UiState, FPS_LIMIT_LABELS, FPS_LIMIT_VALUES, RULE_KEYS,
};
use crate::json_value::JsonValue;
use crate::personalization::{
    normalize_appearance_preset_id, APPEARANCE_PRESET_ACRYLIC_DARK,
    APPEARANCE_PRESET_ACRYLIC_LIGHT, APPEARANCE_PRESET_CUSTOM, APPEARANCE_PRESET_DARK,
    APPEARANCE_PRESET_GLASS_DARK, APPEARANCE_PRESET_GLASS_LIGHT, APPEARANCE_PRESET_LIGHT,
    APPEARANCE_PRESET_TRANSPARENT,
};

const APPEARANCE_PRESET_ORDER: [i32; 8] = [
    APPEARANCE_PRESET_DARK,
    APPEARANCE_PRESET_LIGHT,
    APPEARANCE_PRESET_TRANSPARENT,
    APPEARANCE_PRESET_GLASS_DARK,
    APPEARANCE_PRESET_GLASS_LIGHT,
    APPEARANCE_PRESET_ACRYLIC_DARK,
    APPEARANCE_PRESET_ACRYLIC_LIGHT,
    APPEARANCE_PRESET_CUSTOM,
];
const APPEARANCE_PRESET_LABELS: [&str; 8] = [
    "深色",
    "浅色",
    "透明（无背景）",
    "深色毛玻璃",
    "浅色毛玻璃",
    "深色亚克力",
    "浅色亚克力",
    "自定义",
];

fn appearance_preset_index(preset: i32) -> usize {
    let normalized = normalize_appearance_preset_id(preset);
    APPEARANCE_PRESET_ORDER
        .iter()
        .position(|id| *id == normalized)
        .unwrap_or(0)
}

fn hex_color(r: f64, g: f64, b: f64) -> String {
    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", channel(r), channel(g), channel(b))
}

fn percent_text(value: f64) -> String {
    format!("{:.0}%", (value * 100.0).clamp(0.0, 100.0))
}

// ── 卡片构建 ─────────────────────────────────────────────────────────────

pub(crate) fn rebuild_settings(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let (
        wallpaper,
        general,
        personalization,
        category,
        about,
        registry,
        version,
        debug,
        category_rules,
    ) = {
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
        let category_rules: Vec<CategoryRule> = settings
            .find("category")
            .and_then(|category| category.find("rules"))
            .map(|rules| {
                rules
                    .array
                    .iter()
                    .filter_map(|rule| {
                        let id = jstr(rule, "id");
                        if id.is_empty() {
                            return None;
                        }
                        let extensions = jstr(rule, "extensions");
                        Some(CategoryRule {
                            id: SharedString::from(id),
                            label: SharedString::from(jstr(rule, "label")),
                            tags: super::category_tags(&extensions),
                            extensions: SharedString::from(extensions),
                        })
                    })
                    .collect()
            })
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
            category_rules,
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
    ui.set_category_rules(ModelRc::new(VecModel::from(category_rules)));

    ctx.state.borrow_mut().cards = Some(CardModels {
        wallpaper: Some(wallpaper_model),
        general: Some(general_model),
        personalization: Some(personalization_model),
        category: Some(category_model),
        about: Some(about_model),
        locs: registry.locs,
    });

    let focus_dock = std::mem::take(&mut ctx.state.borrow_mut().focus_dock_pending);
    if focus_dock {
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(40), move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_general_scroll_y(-320.0);
            }
        });
    }
}

fn build_general(
    settings: &JsonValue,
    state: &UiState,
    registry: &mut Registry,
) -> Vec<SettingCard> {
    let general = settings.find("general");
    let dock = settings.find("dock");
    let gb = |key: &str| general.and_then(|g| g.find(key)).is_some_and(|v| v.boolean);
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

    let mut software_desktop = switch(
        "g.softwareDesktopEnabled",
        "软件桌面",
        gb("softwareDesktopEnabled"),
    );
    software_desktop.hint = SharedString::from("接管桌面并替代系统图标层");

    let mut cards = vec![
        push_setting_card(
            registry,
            "基础设置",
            "",
            vec![
                switch("g.autoStart", "开机自启", gb("autoStart")),
                software_desktop,
                select_owned("g.language", "界面语言", language_index, &language_options),
            ],
        ),
        push_setting_card(
            registry,
            "桌面交互",
            "",
            vec![switch(
                "g.doubleClickHide",
                "双击空白处隐藏桌面",
                gb("doubleClickHide"),
            )],
        ),
    ];

    if let Some(dock) = dock {
        let dnum = |key: &str| dock.find(key).map(|v| v.number).unwrap_or(0.0);
        let dbool = |key: &str| dock.find(key).is_some_and(|v| v.boolean);
        let p = settings.find("personalization");
        let pnum = |key: &str| p.and_then(|p| p.find(key)).map(|v| v.number).unwrap_or(1.0);
        let dock_enabled = dbool("enabled");
        let thickness = dnum("thicknessScale").clamp(0.5, 1.0);
        let thickness_pct = (thickness * 100.0).round() as f32;
        let dock_icon_opacity = (pnum("dockIconOpacity") * 100.0).round() as f32;
        let dock_title_opacity = (pnum("dockTitleOpacity") * 100.0).round() as f32;
        let frequent_count = dnum("frequentItemCount").clamp(1.0, 8.0).round() as f32;
        let mut items = vec![
            switch("dock.enabled", "启用 Dock 栏", dock_enabled),
            switch(
                "dock.floatingEdgeSwipe",
                "屏幕边缘手势唤出",
                dbool("floatingEdgeSwipe"),
            ),
            select(
                "dock.position",
                "位置",
                dnum("position").round() as f32,
                &["底部", "顶部", "左侧", "右侧"],
            ),
            select(
                "dock.monitorScope",
                "显示范围",
                dnum("monitorScope").round() as f32,
                &["第一屏", "末屏", "所有屏幕"],
            ),
            select(
                "dock.layout",
                "布局",
                if dbool("edgeAttached") { 1.0 } else { 0.0 },
                &["岛式", "贴边"],
            ),
            slider_with_reset(
                "dock.thickness",
                "Dock 厚度",
                thickness_pct,
                50.0,
                100.0,
                1.0,
                &format!("{thickness_pct:.0}%"),
                "dock.reset.thickness",
            ),
            slider_with_reset(
                "p.dockIconOpacity",
                "Dock 图标透明度",
                dock_icon_opacity,
                0.0,
                100.0,
                1.0,
                &format!("{dock_icon_opacity:.0}%"),
                "p.reset.dockIconOpacity",
            ),
            slider_with_reset(
                "p.dockTitleOpacity",
                "Dock 标题透明度",
                dock_title_opacity,
                0.0,
                100.0,
                1.0,
                &format!("{dock_title_opacity:.0}%"),
                "p.reset.dockTitleOpacity",
            ),
            switch(
                "dock.showWindowsButton",
                "显示 Windows 按钮",
                dbool("showWindowsButton"),
            ),
            switch(
                "dock.showFrequentItems",
                "显示常用项目",
                dbool("showFrequentItems"),
            ),
        ];
        if dbool("showFrequentItems") {
            let mut count = slider(
                "dock.frequentItemCount",
                "常用项目数量",
                frequent_count,
                1.0,
                8.0,
                1.0,
                &format!("{frequent_count:.0} 项"),
            );
            count.enabled = dock_enabled;
            items.push(count);
        }
        let mut keep_hidden = switch(
            "dock.keepWhenDesktopHidden",
            "隐藏桌面时保留",
            dbool("keepWhenDesktopHidden"),
        );
        keep_hidden.hint = SharedString::from("隐藏桌面图标时仍保留 Dock 栏");
        keep_hidden.enabled = dock_enabled;
        items.push(keep_hidden);

        for item in items.iter_mut().skip(1) {
            if item.id != "dock.frequentItemCount" {
                item.enabled = dock_enabled;
            }
        }
        cards.push(push_setting_card(registry, "Dock 栏", "", items));
    }

    if let Some(topbar) = settings.find("topbar") {
        let tbool = |key: &str| topbar.find(key).is_some_and(|v| v.boolean);
        let tstr = |key: &str| {
            topbar
                .find(key)
                .map(|v| v.string.clone())
                .unwrap_or_default()
        };
        let enabled = tbool("enabled");
        let theme_index = match tstr("theme").as_str() {
            "system" => 1.0,
            "light" => 2.0,
            "dark" => 3.0,
            _ => 0.0,
        };
        let material_index = match tstr("material").as_str() {
            "frosted" => 1.0,
            "solid" => 2.0,
            _ => 0.0,
        };
        let monitor_index = match tstr("monitor").as_str() {
            "primary" => 1.0,
            "cursor" => 2.0,
            _ => 0.0,
        };
        let widget_options: Vec<SharedString> = crate::island::widgets::COMPACT_WIDGETS
            .iter()
            .map(|(_, label)| SharedString::from(*label))
            .collect();
        let widget_index = |id: &str| {
            crate::island::widgets::COMPACT_WIDGETS
                .iter()
                .position(|(canonical, _)| *canonical == id)
                .unwrap_or(0) as f32
        };
        let left_widget_index = widget_index(crate::island::widgets::normalize_widget_id(&tstr(
            "leftCompactWidget",
        )));
        let right_widget_index = widget_index(crate::island::widgets::normalize_widget_id(&tstr(
            "rightCompactWidget",
        )));
        let mut topbar_items = vec![
            switch(
                "topbar.enabled",
                "启用灵动岛（独立悬浮，不替换原生任务栏）",
                enabled,
            ),
            select(
                "topbar.theme",
                "灵动岛明暗主题",
                theme_index,
                &["自动（壁纸 + 系统）", "跟随系统", "浅色", "深色"],
            ),
            select(
                "topbar.material",
                "灵动岛表面材质",
                material_index,
                &["液态玻璃", "磨砂玻璃", "纯黑"],
            ),
            select(
                "topbar.monitor",
                "锚定显示器",
                monitor_index,
                &["活动窗口所在屏", "主屏", "鼠标所在屏"],
            ),
            select_owned(
                "topbar.leftCompactWidget",
                "空载左侧小组件（眼部左侧）",
                left_widget_index,
                &widget_options,
            ),
            select_owned(
                "topbar.rightCompactWidget",
                "空载右侧小组件（眼部右侧）",
                right_widget_index,
                &widget_options,
            ),
            switch(
                "topbar.showMediaCenter",
                "媒体卡片（切歌 / 频谱 / 快捷控制）",
                tbool("showMediaCenter"),
            ),
            switch(
                "topbar.showClipboard",
                "剪贴板复制提示",
                tbool("showClipboard"),
            ),
            switch(
                "topbar.showScreenshot",
                "截图保存提示",
                tbool("showScreenshot"),
            ),
            switch(
                "topbar.hoverExpand",
                "空载悬停微扩与视线跟随（不展开大卡片）",
                tbool("hoverExpand"),
            ),
            switch("topbar.edgeEcho", "触发瞬间边缘回波高光", tbool("edgeEcho")),
            switch(
                "topbar.autoHideIdle",
                "空闲收拢为贴边细条（向外拖拽可强制收拢）",
                tbool("autoHideIdle"),
            ),
            switch(
                "topbar.hiddenHoverWake",
                "收起后悬浮细条自动展开（关闭时仅点击或事件唤醒）",
                tbool("hiddenHoverWake"),
            ),
            switch(
                "topbar.showWeather",
                "空载右侧显示天气（快捷同步 Windows 任务栏天气）",
                tbool("showWeather"),
            ),
            switch("topbar.mute", "免打扰（收拢为低亮度微光）", tbool("mute")),
            switch(
                "topbar.easterEggs",
                "性格彩蛋（Peek / Dizzy / Smug / Pocket）",
                tbool("easterEggs"),
            ),
            switch(
                "topbar.dodgePointer",
                "空载微闪避（默认关闭，光标逼近时侧滑让路）",
                tbool("dodgePointer"),
            ),
            switch(
                "topbar.lowPowerMode",
                "低功耗 / 无模糊降级模式",
                tbool("lowPowerMode"),
            ),
            switch(
                "topbar.reducedMotion",
                "减少动态效果（立即切换，关闭弹性/回波/视线跟随）",
                tbool("reducedMotion"),
            ),
            switch(
                "topbar.autoPopup",
                "新通知自动弹出卡片（关闭时仅在胶囊驻留并记录历史）",
                tbool("autoPopup"),
            ),
            switch(
                "topbar.gameMode",
                "游戏模式（识别到全屏游戏时显示 CPU / GPU / 内存 / 帧率）",
                tbool("gameMode"),
            ),
        ];
        for item in topbar_items.iter_mut().skip(1) {
            item.enabled = enabled;
        }
        cards.push(push_setting_card(
            registry,
            "顶部灵动岛（Dynamic Island）",
            "",
            topbar_items,
        ));
    }

    if let Some(history) = settings.find("islandHistory") {
        let mut items: Vec<SettingItem> = history
            .array
            .iter()
            .rev()
            .take(8)
            .enumerate()
            .map(|(index, entry)| {
                let title = entry
                    .find("title")
                    .map(|value| value.string.clone())
                    .unwrap_or_default();
                let detail = entry
                    .find("detail")
                    .map(|value| value.string.clone())
                    .unwrap_or_default();
                let read = entry.find("read").is_some_and(|value| value.boolean);
                let kind = entry
                    .find("kind")
                    .map(|value| value.string.clone())
                    .unwrap_or_default();
                let marker = if read { "  " } else { "● " };
                value(
                    &format!("topbar.history.{index}"),
                    &format!("{marker}{title}"),
                    &format!("{kind} · {detail}"),
                )
            })
            .collect();
        if items.is_empty() {
            items.push(note("暂无灵动岛通知历史。"));
        }
        cards.push(push_setting_card(
            registry,
            "灵动岛通知历史（最近 8 条）",
            "",
            items,
        ));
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
    let pn = |key: &str| p.and_then(|v| v.find(key)).map(|v| v.number).unwrap_or(0.0);
    let dn = |key: &str| {
        display
            .and_then(|v| v.find(key))
            .map(|v| v.number)
            .unwrap_or(0.0)
    };
    let theme_mode = settings
        .find("general")
        .and_then(|general| general.find("themeMode"))
        .map(|mode| mode.number as i32)
        .unwrap_or(0)
        .clamp(0, 2);
    // 右键菜单 5 种底层样式折叠为「跟随系统 / 现代圆角 / 经典样式」三档。
    let menu_style = pn("contextMenuStyle") as i32;
    let menu_index = match menu_style {
        1 | 2 => 1,
        3 | 4 => 2,
        _ => 0,
    };
    let component_spacing_max = pn("componentSpacingMax").max(150.0);
    let pb = |key: &str| {
        p.and_then(|v| v.find(key))
            .is_some_and(|value| value.boolean)
    };
    let glass_enabled = pb("glassEnabled");
    let alpha_pct = |value: f64| (value * 100.0).clamp(0.0, 100.0) as f32;
    let icon_alpha = pn("iconOpacity").clamp(0.0, 1.0);
    let title_alpha = pn("titleOpacity").clamp(0.0, 1.0);
    let show_icon_titles = pb("showIconTitles");

    let mut background_items = vec![
        select(
            "p.backgroundPreset",
            "背景样式",
            appearance_preset_index(pn("backgroundPreset") as i32) as f32,
            &APPEARANCE_PRESET_LABELS,
        ),
        slider_with_reset(
            "p.widgetAlpha",
            "背景不透明度",
            alpha_pct(pn("widgetAlpha")),
            0.0,
            100.0,
            1.0,
            &percent_text(pn("widgetAlpha")),
            "p.reset.widgetAlpha",
        ),
        slider_with_reset(
            "p.widgetBorderAlpha",
            "边框不透明度",
            alpha_pct(pn("widgetBorderAlpha")),
            0.0,
            100.0,
            1.0,
            &percent_text(pn("widgetBorderAlpha")),
            "p.reset.widgetBorderAlpha",
        ),
        slider_with_reset(
            "p.gradientEndA",
            "底栏渐变强度",
            alpha_pct(pn("gradientEndA")),
            0.0,
            100.0,
            1.0,
            &percent_text(pn("gradientEndA")),
            "p.reset.gradientEndA",
        ),
        button(
            "p.color.widgetBg",
            "组件背景色",
            &hex_color(pn("widgetBgR"), pn("widgetBgG"), pn("widgetBgB")),
            false,
        ),
        button(
            "p.color.widgetBorder",
            "组件边框色",
            &hex_color(
                pn("widgetBorderR"),
                pn("widgetBorderG"),
                pn("widgetBorderB"),
            ),
            false,
        ),
        switch("p.glassEnabled", "毛玻璃模糊背景", glass_enabled),
    ];
    if glass_enabled {
        background_items.push(slider_with_reset(
            "p.glassBlurRadius",
            "毛玻璃模糊半径",
            pn("glassBlurRadius"),
            4.0,
            48.0,
            1.0,
            &px_text(pn("glassBlurRadius") as f32),
            "p.reset.glassBlurRadius",
        ));
        background_items.push(switch(
            "p.acrylicEnabled",
            "亚克力噪点（需毛玻璃）",
            pb("acrylicEnabled"),
        ));
    }
    background_items.push(select(
        "p.contentTheme",
        "图标与文字配色",
        pn("contentTheme").round() as f32,
        &["浅色文字", "深色文字"],
    ));
    background_items.push(note(
        "背景样式作用于全部桌面卡片（集合、文件组、分类、文件夹映射、集合分组及跟随全局的组件）。修改颜色、透明度等会自动切换为「自定义」；将不透明度与渐变设为 0，或选择「透明（无背景）」，即可完全透出壁纸。",
    ));

    vec![
        push_setting_card(
            registry,
            "主题与外观",
            "",
            vec![
                select(
                    "p.themeMode",
                    "全局主题",
                    theme_mode as f32,
                    &["跟随系统", "浅色", "深色"],
                ),
                select(
                    "p.contextMenuStyle",
                    "右键菜单样式",
                    menu_index as f32,
                    &["跟随系统", "现代圆角", "经典样式"],
                ),
            ],
        ),
        push_setting_card(registry, "桌面卡片背景", "", background_items),
        push_setting_card(
            registry,
            "组件布局",
            "",
            vec![
                slider_with_reset(
                    "p.componentSpacingPct",
                    "组件间距",
                    pn("componentSpacingPct"),
                    50.0,
                    component_spacing_max,
                    1.0,
                    &format!("{:.0}%", pn("componentSpacingPct")),
                    "p.reset.spacing",
                ),
                slider_with_reset(
                    "p.cornerRadius",
                    "圆角半径",
                    pn("cornerRadius"),
                    4.0,
                    28.0,
                    1.0,
                    &px_text(pn("cornerRadius") as f32),
                    "p.reset.cornerRadius",
                ),
                slider_with_reset(
                    "p.barHeight",
                    "底栏高度",
                    pn("barHeight"),
                    16.0,
                    48.0,
                    1.0,
                    &px_text(pn("barHeight") as f32),
                    "p.reset.barHeight",
                ),
                slider_with_reset(
                    "d.itemFontSize",
                    "标题字号",
                    dn("itemFontSize"),
                    10.0,
                    22.0,
                    1.0,
                    &px_text(dn("itemFontSize") as f32),
                    "d.reset.itemFontSize",
                ),
            ],
        ),
        push_setting_card(
            registry,
            "桌面图标与卡片内容",
            "",
            vec![
                switch("p.showIconTitles", "显示图标名称", show_icon_titles),
                slider_with_reset(
                    "d.iconSpacingPct",
                    "图标间距",
                    dn("iconSpacingPct"),
                    50.0,
                    200.0,
                    1.0,
                    &format!("{:.0}%", dn("iconSpacingPct")),
                    "d.reset.iconSpacing",
                ),
                slider_with_reset(
                    "p.iconOpacity",
                    "图标与名称不透明度",
                    alpha_pct(icon_alpha),
                    0.0,
                    100.0,
                    1.0,
                    &percent_text(icon_alpha),
                    "p.reset.iconOpacity",
                ),
                slider_with_reset(
                    "p.titleOpacity",
                    "名称额外不透明度",
                    alpha_pct(title_alpha),
                    0.0,
                    100.0,
                    1.0,
                    &percent_text(title_alpha),
                    "p.reset.titleOpacity",
                ),
                note("图标与名称不透明度同时作用于桌面图标及所有桌面卡片（集合、文件组、分类、文件夹映射、集合分组）内的图标与名称；名称额外不透明度在图标不透明度基础上叠加（100% 表示随图标同步）。关闭「显示图标名称」后，桌面图标与卡片内名称会隐藏，桌面图标纵向排列也会自动收紧。Dock 可在「Dock 栏」中单独调整。"),
            ],
        ),
    ]
}

fn build_category(settings: &JsonValue, registry: &mut Registry) -> Vec<SettingCard> {
    let tab_font = settings
        .find("category")
        .and_then(|c| c.find("tabFontSize"))
        .map(|v| v.number)
        .unwrap_or(15.0);
    vec![push_setting_card(
        registry,
        "显示设置",
        "",
        vec![slider_with_reset(
            "cat.tabFontSize",
            "分类标签字号",
            tab_font,
            12.0,
            20.0,
            0.5,
            &px_text(tab_font as f32),
            "cat.reset.tabFontSize",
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
    let current_kind = wall
        .find("currentKind")
        .map(|v| v.string.clone())
        .unwrap_or_default();
    let current_path = wall
        .find("currentPath")
        .map(|v| v.string.clone())
        .unwrap_or_default();
    let playing = wall.find("playing").is_some_and(|v| v.boolean) || current_kind == "web";
    let paused = wall.find("paused").is_some_and(|v| v.boolean);
    let rules = wall.find("rules");
    let rule_value = |key: &str| {
        (rules
            .and_then(|r| r.find(key))
            .map(|v| v.number)
            .unwrap_or(0.0) as i32)
            .clamp(0, 2) as f32
    };

    let wallpaper_name = std::path::Path::new(&current_path)
        .file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (badge, badge_tone) = if playing && paused {
        ("已暂停", 3)
    } else if playing {
        ("播放中", 2)
    } else {
        ("已停止", 0)
    };
    let current_text = if current_kind == "none" || current_path.is_empty() {
        "未启用动态壁纸".to_owned()
    } else if playing && paused {
        format!("已暂停 · {wallpaper_name}")
    } else if playing {
        format!("正在播放 · {wallpaper_name}")
    } else {
        format!("已停止 · {wallpaper_name}")
    };

    let mut control = push_setting_card(
        registry,
        "播放控制",
        badge,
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
            value("wp.current", "当前壁纸", &current_text),
            button("wp.stop", "停止动态壁纸", "停止", true),
        ],
    );
    control.hint_tone = badge_tone;

    let performance = push_setting_card(
        registry,
        "播放性能",
        "4K 视频 GPU 占用主要来自硬件解码",
        vec![
            select("wp.fps", "帧率上限", fps_index, &FPS_LIMIT_LABELS),
            select(
                "wp.quality",
                "画质",
                quality as f32,
                &["流畅", "均衡", "高清"],
            ),
            switch("wp.powersave", "省电模式", power_saving),
            note(
                "省电模式跳过低参考帧解码，GPU 解码占用约减半，动态画面帧率也随之降低；帧率上限只限制渲染刷新，不影响解码功耗。",
            ),
        ],
    );

    let mut rule_rows = Vec::new();
    for (key, label) in RULE_KEYS {
        let mut item = select(
            &format!("wp.rule.{key}"),
            label,
            rule_value(key),
            &["保持", "暂停", "停止"],
        );
        item.control_width = 120.0;
        rule_rows.push(item);
    }
    let mut rule_card = push_setting_card(
        registry,
        "播放规则",
        "优先级：停止 > 暂停 > 保持",
        rule_rows,
    );
    rule_card.hint_tone = 0;

    let online_card = push_setting_card(
        registry,
        "在线壁纸来源",
        "API Key 仅保存在本地",
        vec![
            note(
                "在线壁纸来源：Sucrose Store（Taiizor/Store，MIT）、Wallhaven、Unsplash、Wikimedia Commons。Wikimedia 请按卡片标注的作者与许可使用；Unsplash 请遵守其 API 条款与署名规范。",
            ),
            text_input(
                "online.key.wallhaven",
                "Wallhaven API Key",
                &state.online_wallhaven_key,
                "可选，不填也可使用（仅 SFW）；免费申请 wallhaven.cc/developers",
            ),
            text_input(
                "online.key.unsplash",
                "Unsplash Access Key",
                &state.online_unsplash_key,
                "使用 Unsplash 来源时必填；免费申请 unsplash.com/developers",
            ),
        ],
    );

    vec![control, performance, rule_card, online_card]
}

fn build_about(settings: &JsonValue, registry: &mut Registry) -> Vec<SettingCard> {
    let unlocked = settings
        .find("debug")
        .and_then(|debug| debug.find("unlocked"))
        .is_some_and(|v| v.boolean);
    if !unlocked {
        return Vec::new();
    }
    vec![push_setting_card(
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
    )]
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
        reset_id: SharedString::default(),
        control_width: 0.0,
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn slider_with_reset(
    id: &str,
    label: &str,
    value: impl Into<f64>,
    min: impl Into<f64>,
    max: impl Into<f64>,
    step: impl Into<f64>,
    text: &str,
    reset_id: &str,
) -> SettingItem {
    let mut item = slider(id, label, value, min, max, step, text);
    item.reset_id = SharedString::from(reset_id);
    item
}

/// 只读键值行（kind 8）：右侧显示当前值/状态文案。
pub(crate) fn value(id: &str, label: &str, text: &str) -> SettingItem {
    let mut item = base(id, 8, label);
    item.text = SharedString::from(text);
    item
}

pub(crate) fn select_owned(
    id: &str,
    label: &str,
    index: f32,
    options: &[SharedString],
) -> SettingItem {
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

pub(crate) fn text_input(id: &str, label: &str, value: &str, hint: &str) -> SettingItem {
    let mut item = base(id, 9, label);
    item.text = SharedString::from(value);
    item.hint = SharedString::from(hint);
    item
}

pub(crate) fn note(text: &str) -> SettingItem {
    let mut item = base("", 5, "");
    item.text = SharedString::from(text);
    item
}

// ── 设置刷新 ─────────────────────────────────────────────────────────────

pub(crate) fn refresh_settings(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "settings.read", "{}", |ui, ctx, result| {
        if let Ok(data) = result {
            let theme_mode = data
                .find("general")
                .and_then(|general| general.find("themeMode"))
                .map(|mode| mode.number as i32)
                .unwrap_or(0)
                .clamp(0, 2);
            ui.set_theme_mode(theme_mode);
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

pub(crate) fn rebuild_wallpaper_cards(ui: &MainWindow, ctx: &Rc<UiContext>) {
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
fn item_kind(ctx: &Rc<UiContext>, id: &str) -> Option<i32> {
    let state = ctx.state.borrow();
    state
        .cards
        .as_ref()
        .and_then(|cards| cards.locs.get(id))
        .and_then(|loc| loc.items.row_data(loc.index))
        .map(|item| item.kind)
}

fn is_switch_item(ctx: &Rc<UiContext>, id: &str) -> bool {
    item_kind(ctx, id) == Some(0)
}

fn is_select_item(ctx: &Rc<UiContext>, id: &str) -> bool {
    item_kind(ctx, id) == Some(2)
}

/// 顶栏主题按钮：跟随系统 → 浅色 → 深色循环，持久化到 general.themeMode。
pub(crate) fn handle_theme_mode_changed(ui: &MainWindow, ctx: &Rc<UiContext>, mode: i32) {
    let mode = mode.clamp(0, 2);
    ui.set_theme_mode(mode);
    update_item_view(ctx, "p.themeMode", Some(mode as f32), "");
    write_group(
        ui,
        ctx,
        "general",
        &format!("{{\"themeMode\":{mode}}}"),
        false,
    );
    let label = match mode {
        0 => "跟随系统",
        1 => "浅色",
        _ => "深色",
    };
    super::toast(ui, &format!("主题已切换：{label}"));
}

pub(crate) fn handle_item_action(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    id: &str,
    value: f32,
    text: &SharedString,
) {
    if id.starts_with("we.set.") || id.starts_with("we.combo.") {
        super::handle_widget_editor_select(ui, ctx, id, value.round() as i32);
        return;
    }
    if is_switch_item(ctx, id) || is_select_item(ctx, id) {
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
        let volume = current_slider_value(ctx, "wp.volume")
            .map(|percent| percent / 100.0)
            .or_else(|| {
                ctx.state
                    .borrow()
                    .wall_state
                    .find("volume")
                    .map(|v| v.number as f32)
            })
            .unwrap_or(0.5);
        let args = format!(
            "{{\"volume\":{},\"muted\":{},\"persist\":true}}",
            volume,
            bool_str(value > 0.5)
        );
        request(ui, ctx, "wallpaper.volume", &args, |ui, _ctx, result| {
            if let Err(error) = result {
                super::toast(ui, &format!("⚠ {error}"));
            }
        });
        return;
    }
    if id == "dock.frequentItemCount" {
        update_item_view(ctx, id, Some(value), &format!("{value:.0} 项"));
        ctx.state
            .borrow_mut()
            .pending_slider
            .replace((id.to_owned(), value));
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
    if id == "cat.tabFontSize" {
        update_item_view(ctx, id, Some(value), &px_text(value));
        ctx.state
            .borrow_mut()
            .pending_slider
            .replace((id.to_owned(), value));
        return;
    }

    if let Some(key) = id.strip_prefix("online.key.") {
        let typed = text.to_string();
        {
            let mut state = ctx.state.borrow_mut();
            match key {
                "wallhaven" => state.online_wallhaven_key = typed.clone(),
                "unsplash" => state.online_unsplash_key = typed.clone(),
                _ => {}
            }
        }
        let args = format!(
            "{{\"key\":\"{}\",\"value\":\"{}\"}}",
            crate::utils::json_escape_utf8(key),
            crate::utils::json_escape_utf8(&typed)
        );
        request(
            ui,
            ctx,
            "online.config.save",
            &args,
            |ui, ctx, result| match result {
                Ok(data) => {
                    let mut state = ctx.state.borrow_mut();
                    state.online_wallhaven_key = jstr(&data, "wallhaven");
                    state.online_unsplash_key = jstr(&data, "unsplash");
                    drop(state);
                    super::load_online_meta(ui, ctx);
                }
                Err(error) => super::toast(ui, &format!("⚠ {error}")),
            },
        );
        return;
    }

    if let Some(rest) = id.strip_prefix("topbar.") {
        let (payload, reload) = match rest {
            "theme" => {
                let theme = match value.round() as i32 {
                    1 => "system",
                    2 => "light",
                    3 => "dark",
                    _ => "auto",
                };
                (format!("{{\"theme\":\"{theme}\"}}"), false)
            }
            "monitor" => {
                let monitor = match value.round() as i32 {
                    1 => "primary",
                    2 => "cursor",
                    _ => "activeWindow",
                };
                (format!("{{\"monitor\":\"{monitor}\"}}"), false)
            }
            "material" => {
                let material = match value.round() as i32 {
                    1 => "frosted",
                    2 => "solid",
                    _ => "glass",
                };
                (format!("{{\"material\":\"{material}\"}}"), false)
            }
            "enabled" => (format!("{{\"enabled\":{}}}", bool_str(value > 0.5)), true),
            "showMediaCenter" => (
                format!("{{\"showMediaCenter\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "showClipboard" => (
                format!("{{\"showClipboard\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "showScreenshot" => (
                format!("{{\"showScreenshot\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "hoverExpand" => (
                format!("{{\"hoverExpand\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "autoHideIdle" => (
                format!("{{\"autoHideIdle\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "hiddenHoverWake" => (
                format!("{{\"hiddenHoverWake\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "showWeather" => (
                format!("{{\"showWeather\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "edgeEcho" => (format!("{{\"edgeEcho\":{}}}", bool_str(value > 0.5)), false),
            "mute" => (format!("{{\"mute\":{}}}", bool_str(value > 0.5)), false),
            "easterEggs" => (
                format!("{{\"easterEggs\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "dodgePointer" => (
                format!("{{\"dodgePointer\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "lowPowerMode" => (
                format!("{{\"lowPowerMode\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "reducedMotion" => (
                format!("{{\"reducedMotion\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "autoPopup" => (
                format!("{{\"autoPopup\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            "gameMode" => (format!("{{\"gameMode\":{}}}", bool_str(value > 0.5)), false),
            "leftCompactWidget" | "rightCompactWidget" => {
                let index = value.round().max(0.0) as usize;
                let id = crate::island::widgets::COMPACT_WIDGETS
                    .get(index)
                    .map(|(canonical, _)| *canonical)
                    .unwrap_or("none");
                if rest == "leftCompactWidget" {
                    (format!("{{\"leftCompactWidget\":\"{id}\"}}"), false)
                } else {
                    (
                        format!(
                            "{{\"rightCompactWidget\":\"{id}\",\"showWeather\":{}}}",
                            bool_str(id == "weather")
                        ),
                        false,
                    )
                }
            }
            _ => return,
        };
        write_group(ui, ctx, "topbar", &payload, reload);
        return;
    }

    if let Some(rest) = id.strip_prefix("g.") {
        let (payload, reload) = match rest {
            "language" => {
                let state = ctx.state.borrow();
                let mut codes = vec!["system".to_owned()];
                codes.extend(state.host_languages.iter().map(|(code, _)| code.clone()));
                drop(state);
                let index = value.round().max(0.0) as usize;
                let code = codes.get(index).cloned().unwrap_or_default();
                (
                    format!(
                        "{{\"language\":\"{}\"}}",
                        crate::utils::json_escape_utf8(&code)
                    ),
                    false,
                )
            }
            other => (
                format!(
                    "{{\"{}\":{}}}",
                    crate::utils::json_escape_utf8(other),
                    bool_str(value > 0.5)
                ),
                matches!(other, "softwareDesktopEnabled"),
            ),
        };
        write_group(ui, ctx, "general", &payload, reload);
        return;
    }
    if id == "p.themeMode" {
        let mode = value.round().clamp(0.0, 2.0) as i32;
        ui.set_theme_mode(mode);
        write_group(
            ui,
            ctx,
            "general",
            &format!("{{\"themeMode\":{mode}}}"),
            false,
        );
        return;
    }
    if let Some(rest) = id.strip_prefix("p.") {
        let (payload, reload) = match rest {
            "contextMenuStyle" => {
                let dark = ctx.state.borrow().host_dark;
                let style = match value.round() as i32 {
                    0 => 0,
                    1 => {
                        if dark {
                            2
                        } else {
                            1
                        }
                    }
                    _ => {
                        if dark {
                            4
                        } else {
                            3
                        }
                    }
                };
                (format!("{{\"contextMenuStyle\":{style}}}"), false)
            }
            "backgroundPreset" => {
                let index =
                    (value.round().max(0.0) as usize).min(APPEARANCE_PRESET_ORDER.len() - 1);
                (
                    format!(
                        "{{\"backgroundPreset\":{}}}",
                        APPEARANCE_PRESET_ORDER[index]
                    ),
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
                true,
            ),
            "contentTheme" => (
                format!("{{\"contentTheme\":{}}}", value.round() as i32),
                true,
            ),
            "showIconTitles" => (
                format!("{{\"showIconTitles\":{}}}", bool_str(value > 0.5)),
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
                    if value.round() >= 1.0 {
                        "autoHide"
                    } else {
                        "keep"
                    }
                ),
                false,
            ),
            "enabled" => (format!("{{\"enabled\":{}}}", bool_str(value > 0.5)), true),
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
            "themeMode" => (format!("{{\"themeMode\":{}}}", value.round() as i32), true),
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
                format!("{{\"appearanceGlassEnabled\":{}}}", bool_str(value > 0.5)),
                true,
            ),
            "appearanceAcrylic" => (
                format!("{{\"appearanceAcrylicEnabled\":{}}}", bool_str(value > 0.5)),
                false,
            ),
            _ => return,
        };
        write_group(ui, ctx, "taskbar", &payload, reload);
        return;
    }
    if id == "debug.anim" {
        let payload = format!(
            "{{\"animationDiagnosticsEnabled\":{}}}",
            bool_str(value > 0.5)
        );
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
    let backdrop = taskbar.find("backdropEnabled").is_some_and(|v| v.boolean);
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
        "d.iconSpacingPct"
            | "p.componentSpacingPct"
            | "p.widgetAlpha"
            | "p.widgetBorderAlpha"
            | "p.gradientEndA"
            | "p.iconOpacity"
            | "p.titleOpacity"
            | "p.dockIconOpacity"
            | "p.dockTitleOpacity"
            | "dock.thickness"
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
    )
}

/// 统一像素文案：整数不带小数（15px），半像素保留一位（15.5px）。
fn px_text(value: f32) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{value:.0}px")
    } else {
        format!("{value:.1}px")
    }
}

fn slider_plain_text(_id: &str, value: f32) -> String {
    px_text(value)
}

fn current_slider_value(ctx: &Rc<UiContext>, id: &str) -> Option<f32> {
    let state = ctx.state.borrow();
    let cards = state.cards.as_ref()?;
    let loc = cards.locs.get(id)?;
    loc.items.row_data(loc.index).map(|item| item.num)
}

/// Slider release: persist the live volume once and stop rebuilding cards
/// during the drag.
pub(crate) fn handle_item_release(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str, value: f32) {
    if id == "wp.volume" {
        let muted = ctx
            .state
            .borrow()
            .wall_state
            .find("muted")
            .is_some_and(|v| v.boolean);
        let args = format!(
            "{{\"volume\":{},\"muted\":{},\"persist\":true}}",
            value / 100.0,
            bool_str(muted)
        );
        request(ui, ctx, "wallpaper.volume", &args, |_ui, _ctx, _| {});
        return;
    }
    if is_percent_slider(id)
        || is_plain_slider(id)
        || matches!(id, "dock.frequentItemCount" | "cat.tabFontSize")
    {
        // Re-apply the final value so the persisted state matches the slider,
        // then refresh cards once to sync preset labels and conditional rows.
        apply_slider_value(ui, ctx, id, value);
        refresh_settings(ui, ctx);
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
            // During a drag this fires every frame; the file is written once
            // on release by `handle_item_release`, and rebuilding all cards
            // here is what made dragging stutter.
            request(ui, ctx, "wallpaper.volume", &args, |_ui, _ctx, _| {});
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

fn write_group(ui: &MainWindow, ctx: &Rc<UiContext>, group: &str, payload: &str, reload: bool) {
    let args = format!("{{\"group\":\"{group}\",\"data\":{payload}}}");
    request(
        ui,
        ctx,
        "settings.write",
        &args,
        move |ui, ctx, result| match result {
            Ok(_) => {
                if reload {
                    refresh_settings(ui, ctx);
                }
            }
            Err(error) => super::toast(ui, &format!("⚠ {error}")),
        },
    );
}

// ── 按钮 / 颜色 ─────────────────────────────────────────────────────────

pub(crate) fn handle_item_click(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str) {
    match id {
        "wp.stop" => {
            request(ui, ctx, "wallpaper.stop", "{}", |ui, ctx, _| {
                refresh_wallpaper_state(ui, ctx);
            });
        }
        "p.color.widgetBg"
        | "p.color.widgetBorder"
        | "d.color.beautifyStart"
        | "d.color.beautifyEnd"
        | "tb.color.bg"
        | "tb.color.border" => {
            pick_color(ui, ctx, id);
        }
        "cat.reset.tabFontSize" => write_group(ui, ctx, "category", "{\"tabFontSize\":15}", true),
        "about.open.changelog" => open_url(ui, ctx, "https://github.com/gjy945/NeatPane/releases"),
        "p.reset.spacing" => write_group(
            ui,
            ctx,
            "personalization",
            "{\"componentSpacingPct\":100}",
            true,
        ),
        "p.reset.cornerRadius" => {
            write_group(ui, ctx, "personalization", "{\"cornerRadius\":12}", true)
        }
        "p.reset.barHeight" => write_group(ui, ctx, "personalization", "{\"barHeight\":24}", true),
        "p.reset.tabFontSize" => write_group(
            ui,
            ctx,
            "personalization",
            "{\"categorizedTabFontSize\":15}",
            true,
        ),
        "p.reset.widgetAlpha" => {
            write_group(ui, ctx, "personalization", "{\"widgetAlpha\":0.36}", true)
        }
        "p.reset.widgetBorderAlpha" => write_group(
            ui,
            ctx,
            "personalization",
            "{\"widgetBorderAlpha\":0.4}",
            true,
        ),
        "p.reset.gradientEndA" => {
            write_group(ui, ctx, "personalization", "{\"gradientEndA\":0.65}", true)
        }
        "p.reset.glassBlurRadius" => {
            write_group(ui, ctx, "personalization", "{\"glassBlurRadius\":24}", true)
        }
        "p.reset.iconOpacity" => {
            write_group(ui, ctx, "personalization", "{\"iconOpacity\":1}", true)
        }
        "p.reset.titleOpacity" => {
            write_group(ui, ctx, "personalization", "{\"titleOpacity\":1}", true)
        }
        "p.reset.dockIconOpacity" => {
            write_group(ui, ctx, "personalization", "{\"dockIconOpacity\":1}", true)
        }
        "p.reset.dockTitleOpacity" => {
            write_group(ui, ctx, "personalization", "{\"dockTitleOpacity\":1}", true)
        }
        "d.reset.iconSpacing" => write_group(ui, ctx, "display", "{\"iconSpacingPct\":100}", true),
        "d.reset.itemFontSize" => write_group(ui, ctx, "display", "{\"itemFontSize\":15}", true),
        "d.reset.itemFontWeight" => {
            write_group(ui, ctx, "display", "{\"itemFontWeight\":600}", true)
        }
        "dock.reset.thickness" => write_group(ui, ctx, "dock", "{\"thicknessScale\":1}", true),
        "about.open.github" => open_url(ui, ctx, "https://github.com/gjy945/"),
        "about.open.releases" => open_url(ui, ctx, "https://github.com/gjy945/NeatPane/releases"),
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

fn pick_color(ui: &MainWindow, ctx: &Rc<UiContext>, id: &str) {
    let (r, g, b) = {
        let state = ctx.state.borrow();
        let settings = state.settings.as_ref();
        let source = match id {
            "tb.color.bg" | "tb.color.border" => settings.and_then(|s| s.find("taskbar")).cloned(),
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
        let payload = format!("{{\"{prefix}R\":{r},\"{prefix}G\":{g},\"{prefix}B\":{b}}}");
        let reload = group == "personalization";
        write_group(ui, ctx, group, &payload, reload);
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
        rule.tags = crate::settings_slint::model::category_tags(extensions.as_str());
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
        tags: crate::settings_slint::model::category_tags(extensions_text),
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
    let args = format!("{{\"group\":\"category\",\"data\":{{\"rules\":[{rules_json}]}}}}");
    request(
        ui,
        ctx,
        "settings.write",
        &args,
        |ui, ctx, result| match result {
            Ok(_) => refresh_settings(ui, ctx),
            Err(error) => super::toast(ui, &format!("⚠ {error}")),
        },
    );
}

pub(crate) fn handle_category_reset(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let args = "{\"group\":\"category\",\"data\":{\"restoreDefaults\":true}}";
    request(
        ui,
        ctx,
        "settings.write",
        args,
        |ui, ctx, result| match result {
            Ok(_) => refresh_settings(ui, ctx),
            Err(error) => super::toast(ui, &format!("⚠ {error}")),
        },
    );
}

// 供其他模块使用
pub(crate) fn apply_refresh_settings(ui: &MainWindow, ctx: &Rc<UiContext>) {
    refresh_settings(ui, ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_preset_order_maps_every_select_index() {
        for (index, preset) in APPEARANCE_PRESET_ORDER.iter().enumerate() {
            assert_eq!(appearance_preset_index(*preset), index);
        }
        assert_eq!(
            appearance_preset_index(APPEARANCE_PRESET_TRANSPARENT),
            APPEARANCE_PRESET_ORDER
                .iter()
                .position(|id| *id == APPEARANCE_PRESET_TRANSPARENT)
                .unwrap()
        );
        // Legacy aliases resolve to their normalized preset row.
        assert_eq!(
            appearance_preset_index(3),
            appearance_preset_index(APPEARANCE_PRESET_LIGHT)
        );
    }

    #[test]
    fn appearance_percent_sliders_are_routed_as_percentages() {
        for id in [
            "p.widgetAlpha",
            "p.widgetBorderAlpha",
            "p.gradientEndA",
            "p.iconOpacity",
            "p.titleOpacity",
            "p.dockIconOpacity",
            "p.dockTitleOpacity",
        ] {
            assert!(is_percent_slider(id), "{id} should be a percent slider");
        }
        assert!(is_plain_slider("p.glassBlurRadius"));
    }

    #[test]
    fn appearance_color_hex_and_percent_labels() {
        assert_eq!(hex_color(0.08, 0.10, 0.13), "#141A21");
        assert_eq!(hex_color(1.0, 1.0, 1.0), "#FFFFFF");
        assert_eq!(percent_text(0.36), "36%");
        assert_eq!(percent_text(1.5), "100%");
    }
}
