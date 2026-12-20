use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};
use std::path::Path;
use tracing::{info, warn};

/// Gruvbox Dark 调色板
#[allow(dead_code)]
pub mod palette {
    use egui::Color32;

    pub const BG0_HARD: Color32 = Color32::from_rgb(0x1d, 0x20, 0x21);
    pub const BG0: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
    pub const BG1: Color32 = Color32::from_rgb(0x3c, 0x38, 0x36);
    pub const BG2: Color32 = Color32::from_rgb(0x50, 0x49, 0x45);
    pub const BG3: Color32 = Color32::from_rgb(0x66, 0x5c, 0x54);
    pub const BG4: Color32 = Color32::from_rgb(0x7c, 0x6f, 0x64);

    pub const FG0: Color32 = Color32::from_rgb(0xfb, 0xf1, 0xc7);
    pub const FG1: Color32 = Color32::from_rgb(0xeb, 0xdb, 0xb2);
    pub const FG3: Color32 = Color32::from_rgb(0xbd, 0xae, 0x93);
    pub const FG4: Color32 = Color32::from_rgb(0xa8, 0x99, 0x84);

    pub const RED: Color32 = Color32::from_rgb(0xfb, 0x49, 0x34);
    pub const RED_DIM: Color32 = Color32::from_rgb(0xcc, 0x24, 0x1d);
    pub const GREEN: Color32 = Color32::from_rgb(0xb8, 0xbb, 0x26);
    pub const GREEN_DIM: Color32 = Color32::from_rgb(0x98, 0x97, 0x1a);
    pub const YELLOW: Color32 = Color32::from_rgb(0xfa, 0xbd, 0x2f);
    pub const BLUE: Color32 = Color32::from_rgb(0x83, 0xa5, 0x98);
    pub const PURPLE: Color32 = Color32::from_rgb(0xd3, 0x86, 0x9b);
    pub const AQUA: Color32 = Color32::from_rgb(0x8e, 0xc0, 0x7c);
    pub const ORANGE: Color32 = Color32::from_rgb(0xfe, 0x80, 0x19);
}

/// 应用 Gruvbox Dark 主题到 egui
pub fn apply_gruvbox_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();

    visuals.override_text_color = Some(palette::FG1);
    visuals.panel_fill = palette::BG0;
    visuals.window_fill = palette::BG0;
    visuals.extreme_bg_color = palette::BG0_HARD;
    visuals.faint_bg_color = palette::BG1;
    visuals.hyperlink_color = palette::BLUE;
    visuals.warn_fg_color = palette::YELLOW;
    visuals.error_fg_color = palette::RED;

    visuals.window_stroke = Stroke::new(1.0, palette::BG2);
    visuals.window_corner_radius = CornerRadius::same(6);

    // 选中态（高对比度 Gruvbox 橙黄风格）
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(0xfe, 0x80, 0x19, 0x48);
    visuals.selection.stroke = Stroke::new(1.0, palette::ORANGE);

    // Non-interactive 控件（标签、分割线、卡片边框）
    visuals.widgets.noninteractive.bg_fill = palette::BG0;
    visuals.widgets.noninteractive.weak_bg_fill = palette::BG1;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette::BG2);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette::FG1);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);

    // Inactive 控件（按钮、输入框默认态）
    visuals.widgets.inactive.bg_fill = palette::BG1;
    visuals.widgets.inactive.weak_bg_fill = palette::BG1;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette::BG2);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette::FG1);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    // Hovered 控件
    visuals.widgets.hovered.bg_fill = palette::BG2;
    visuals.widgets.hovered.weak_bg_fill = palette::BG2;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette::ORANGE);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, palette::FG0);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);

    // Active / 按下态
    visuals.widgets.active.bg_fill = palette::BG3;
    visuals.widgets.active.weak_bg_fill = palette::BG3;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, palette::YELLOW);
    visuals.widgets.active.fg_stroke = Stroke::new(2.0, palette::FG0);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);

    // Open 下拉框等展开态
    visuals.widgets.open.bg_fill = palette::BG2;
    visuals.widgets.open.weak_bg_fill = palette::BG2;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, palette::ORANGE);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, palette::FG0);

    ctx.set_visuals(visuals);

    // 微调全局间距，提升监控面板紧凑度与可读性
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
    });
}

/// 加载系统中文字体，避免中文显示为方块
pub fn setup_cjk_fonts(ctx: &egui::Context) {
    // 候选字体列表：(路径, TTC 子字体索引)
    // NotoSansCJK-Regular.ttc 中 index 2 为简体中文 (SC)
    let candidates: &[(&str, u32)] = &[
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
        ("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc", 0),
        ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0),
        ("C:\\Windows\\Fonts\\msyh.ttc", 0),
        ("C:\\Windows\\Fonts\\simhei.ttf", 0),
        ("/System/Library/Fonts/PingFang.ttc", 0),
    ];

    let mut fonts = FontDefinitions::default();

    for (path_str, index) in candidates {
        let path = Path::new(path_str);
        if path.exists() {
            match std::fs::read(path) {
                Ok(bytes) => {
                    let mut data = FontData::from_owned(bytes);
                    data.index = *index;
                    fonts.font_data.insert("cjk_fallback".to_owned(), data.into());

                    // 放到 Proportional 与 Monospace 的 fallback 中，保留默认英文字体锐利度
                    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
                        family.push("cjk_fallback".to_owned());
                    }
                    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
                        family.push("cjk_fallback".to_owned());
                    }

                    ctx.set_fonts(fonts);
                    info!(font = %path_str, index, "已加载系统中文字体");
                    return;
                }
                Err(err) => {
                    warn!(font = %path_str, %err, "读取中文字体失败，尝试下一个候选");
                }
            }
        }
    }

    warn!("未在系统路径找到可用的中文字体，中文可能无法正常显示");
}
