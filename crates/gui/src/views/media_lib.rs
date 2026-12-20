use crate::theme::palette;
use egui::{CornerRadius, Stroke};
use sb_media_source::SharedMediaSource;
use std::sync::Arc;

pub struct MediaInspectState {
    pub loaded: Option<Arc<SharedMediaSource>>,
    pub last_error: Option<String>,
}

impl Default for MediaInspectState {
    fn default() -> Self {
        Self {
            loaded: None,
            last_error: None,
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    current_media_path: &str,
    state: &mut MediaInspectState,
    on_pick_clicked: &mut bool,
    on_load_clicked: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("测试资源详情")
                .size(20.0)
                .strong()
                .color(palette::FG0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let probe_btn = egui::Button::new(
                egui::RichText::new("🔍 重新探测")
                    .strong()
                    .color(palette::FG0),
            )
            .fill(palette::BG2);
            if ui.add(probe_btn).clicked() {
                *on_load_clicked = true;
            }

            let pick_btn = egui::Button::new(
                egui::RichText::new("📂 选择本地视频")
                    .strong()
                    .color(palette::BG0_HARD),
            )
            .fill(palette::YELLOW);
            if ui.add(pick_btn).clicked() {
                *on_pick_clicked = true;
            }
        });
    });
    ui.add_space(10.0);

    egui::Frame::new()
        .fill(palette::BG1)
        .stroke(Stroke::new(1.0, palette::BG2))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                egui::RichText::new("当前选定资源路径")
                    .strong()
                    .color(palette::YELLOW),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(if current_media_path.is_empty() {
                    "(未选择)"
                } else {
                    current_media_path
                })
                .monospace()
                .color(palette::BLUE),
            );

            if let Some(err) = &state.last_error {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(format!("✖ {err}")).color(palette::RED));
            }
        });

    ui.add_space(12.0);

    if let Some(src) = &state.loaded {
        let info = &src.info;
        egui::Frame::new()
            .fill(palette::BG1)
            .stroke(Stroke::new(1.0, palette::BG2))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    egui::RichText::new("FFmpeg SDK 探测与共享缓存详情")
                        .strong()
                        .color(palette::GREEN),
                );
                ui.add_space(8.0);

                egui::Grid::new("media_probe_grid")
                    .num_columns(4)
                    .spacing([24.0, 8.0])
                    .show(ui, |ui| {
                        kv(ui, "容器格式", &info.format_name);
                        kv(ui, "资源时长", &format!("{:.2} s", info.duration_secs));
                        ui.end_row();

                        kv(
                            ui,
                            "视频编码",
                            info.video_codec.as_deref().unwrap_or("无"),
                        );
                        kv(
                            ui,
                            "分辨率",
                            &match (info.width, info.height) {
                                (Some(w), Some(h)) => format!("{w} × {h}"),
                                _ => "-".to_string(),
                            },
                        );
                        ui.end_row();

                        kv(
                            ui,
                            "视频帧率",
                            &info
                                .fps
                                .map(|f| format!("{f:.2} fps"))
                                .unwrap_or_else(|| "-".to_string()),
                        );
                        kv(
                            ui,
                            "估算 GOP",
                            &src.estimated_gop_secs
                                .map(|g| format!("{g:.2} s ({} 个关键帧)", src.keyframe_count))
                                .unwrap_or_else(|| "-".to_string()),
                        );
                        ui.end_row();

                        kv(
                            ui,
                            "音频编码",
                            info.audio_codec.as_deref().unwrap_or("无"),
                        );
                        kv(
                            ui,
                            "音频参数",
                            &match (info.audio_sample_rate, info.audio_channels) {
                                (Some(sr), Some(ch)) => format!("{sr} Hz / {ch} ch"),
                                _ => "-".to_string(),
                            },
                        );
                        ui.end_row();

                        // 帧率模式（CFR / VFR）与最大帧间隔
                        ui.label(egui::RichText::new("帧率模式").color(palette::FG4));
                        match info.is_vfr {
                            Some(true) => {
                                let gap_str = info
                                    .max_video_gap_ms
                                    .map(|g| format!(" · 最大间隔 {g:.0} ms"))
                                    .unwrap_or_default();
                                ui.label(
                                    egui::RichText::new(format!("动态帧率 (VFR){gap_str}"))
                                        .monospace()
                                        .strong()
                                        .color(palette::YELLOW),
                                );
                            }
                            Some(false) => {
                                let gap_str = info
                                    .max_video_gap_ms
                                    .map(|g| format!(" · 最大间隔 {g:.1} ms"))
                                    .unwrap_or_default();
                                ui.label(
                                    egui::RichText::new(format!("固定帧率 (CFR){gap_str}"))
                                        .monospace()
                                        .strong()
                                        .color(palette::GREEN),
                                );
                            }
                            None => {
                                ui.label(egui::RichText::new("-").monospace().color(palette::FG4));
                            }
                        }
                        kv(
                            ui,
                            "总码率",
                            &format!("{:.1} kbps", info.bitrate_kbps),
                        );
                        ui.end_row();

                        kv(
                            ui,
                            "共享内存缓存",
                            &format!(
                                "{:.2} MB ({} 视频包 + {} 音频包)",
                                src.cached_bytes as f64 / (1024.0 * 1024.0),
                                src.video_packet_count,
                                src.audio_packet_count
                            ),
                        );
                        ui.end_row();
                    });

                if info.is_vfr == Some(true) {
                    ui.add_space(10.0);
                    egui::Frame::new()
                        .fill(palette::BG0_HARD)
                        .stroke(Stroke::new(1.0, palette::YELLOW))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(
                                    "⚠ 检测到动态帧率 (VFR) 资源：画面静止时帧率与码率会大幅波动，正式压测服务端极限吞吐建议使用固定帧率 (CFR) + 音视频双轨的标准视频。",
                                )
                                .small()
                                .color(palette::YELLOW),
                            );
                        });
                }
            });
    } else {
        ui.label(
            egui::RichText::new("点击右上角「📂 选择本地视频」选取文件，即可自动探测编码信息并预加载到共享内存。")
                .small()
                .color(palette::FG4),
        );
    }
}

fn kv(ui: &mut egui::Ui, key: &str, value: &str) {
    ui.label(egui::RichText::new(key).color(palette::FG4));
    ui.label(egui::RichText::new(value).monospace().color(palette::FG0));
}
