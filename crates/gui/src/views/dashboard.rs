use crate::theme::palette;
use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, Vec2};
use sb_core::{DashboardSnapshot, LogLevel};
use std::collections::VecDeque;

pub fn show(
    ui: &mut egui::Ui,
    snapshot: &DashboardSnapshot,
    bitrate_history: &VecDeque<f64>,
    concurrency_history: &VecDeque<f64>,
) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("实时监控大盘")
                    .size(20.0)
                    .strong()
                    .color(palette::FG0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("刷新节奏: 2 Hz · Gruvbox Dark")
                        .small()
                        .color(palette::FG4),
                );
            });
        });
        ui.add_space(10.0);

        // 1. 顶部 4 张 KPI 卡片
        let active_streams = snapshot.publishing_count + snapshot.stalled_count;
        let success_rate = if snapshot.total_tasks == 0 {
            0.0
        } else {
            (active_streams as f64 / snapshot.total_tasks as f64) * 100.0
        };

        ui.columns(4, |cols| {
            kpi_card(
                &mut cols[0],
                "在线推流路数",
                &format!("{} / {}", active_streams, snapshot.total_tasks),
                &format!(
                    "健康: {} | 卡顿: {} | 建连: {}",
                    snapshot.publishing_count, snapshot.stalled_count, snapshot.connecting_count
                ),
                if snapshot.stalled_count > 0 {
                    palette::YELLOW
                } else {
                    palette::GREEN
                },
            );
            kpi_card(
                &mut cols[1],
                "总媒体输出码率",
                &format!("{:.2} Mbps", snapshot.total_bitrate_mbps),
                &format!(
                    "单路均值: {:.1} kbps",
                    if active_streams == 0 {
                        0.0
                    } else {
                        snapshot.total_bitrate_mbps * 1000.0 / active_streams as f64
                    }
                ),
                palette::BLUE,
            );
            kpi_card(
                &mut cols[2],
                "累计媒体输出量",
                &format_bytes(snapshot.total_bytes_sent),
                "口径: AVPacket.size 累计",
                palette::AQUA,
            );
            kpi_card(
                &mut cols[3],
                "推流在线率 / 异常",
                &format!("{:.1}%", success_rate),
                &format!(
                    "卡顿: {} | 重连: {} | 失败: {}",
                    snapshot.stalled_count, snapshot.reconnecting_count, snapshot.failed_count
                ),
                if snapshot.failed_count > 0 {
                    palette::RED
                } else if snapshot.stalled_count > 0 || snapshot.reconnecting_count > 0 {
                    palette::ORANGE
                } else {
                    palette::YELLOW
                },
            );
        });

        ui.add_space(14.0);

        // 2. 双实时趋势曲线图（自绘，轻量零卡顿）
        ui.columns(2, |cols| {
            chart_card(
                &mut cols[0],
                "实时总媒体码率趋势 (Mbps)",
                bitrate_history,
                "Mbps",
                palette::BLUE,
                10.0,
            );
            chart_card(
                &mut cols[1],
                "在线并发路数趋势 (Streams)",
                concurrency_history,
                "路",
                palette::GREEN,
                10.0,
            );
        });

        ui.add_space(14.0);

        // 3. 本机压测资源监控面板
        egui::Frame::new()
            .fill(palette::BG1)
            .stroke(Stroke::new(1.0, palette::BG2))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("压测机本机资源监控")
                        .strong()
                        .color(palette::FG0),
                );
                ui.add_space(6.0);
                ui.columns(3, |cols| {
                    resource_bar(
                        &mut cols[0],
                        "CPU 使用率",
                        (snapshot.cpu_usage_percent / 100.0).clamp(0.0, 1.0),
                        &format!("{:.1}%", snapshot.cpu_usage_percent),
                        palette::ORANGE,
                    );
                    resource_bar(
                        &mut cols[1],
                        "进程内存占用",
                        (snapshot.memory_used_mb as f32 / 4096.0).clamp(0.0, 1.0),
                        &format!("{:.1} MB", snapshot.memory_used_mb),
                        palette::PURPLE,
                    );
                    cols[2].vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("实测总上行速率")
                                    .small()
                                    .color(palette::FG3),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{:.2} Mbps",
                                            snapshot.total_bitrate_mbps
                                        ))
                                        .monospace()
                                        .strong()
                                        .color(palette::AQUA),
                                    );
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("按各在线路近 2s 实发字节累加")
                                .small()
                                .color(palette::FG4),
                        );
                    });
                });
            });

        ui.add_space(14.0);

        // 4. 实时事件时间线日志（建连 / 断流 / 重连 / 恢复）
        egui::Frame::new()
            .fill(palette::BG1)
            .stroke(Stroke::new(1.0, palette::BG2))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("实时事件时间线（建连 / 断流 / 重连）")
                            .strong()
                            .color(palette::FG0),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("最近 {} 条", snapshot.recent_logs.len()))
                                .small()
                                .color(palette::FG4),
                        );
                    });
                });
                ui.add_space(6.0);

                egui::Frame::new()
                    .fill(palette::BG0_HARD)
                    .stroke(Stroke::new(1.0, palette::BG2))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if snapshot.recent_logs.is_empty() {
                            ui.label(
                                egui::RichText::new("暂无事件日志。")
                                    .small()
                                    .color(palette::FG4),
                            );
                        } else {
                            egui::ScrollArea::vertical()
                                .max_height(150.0)
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    for entry in snapshot.recent_logs.iter().rev() {
                                        let color = match entry.level {
                                            LogLevel::Info => palette::GREEN,
                                            LogLevel::Warn => palette::YELLOW,
                                            LogLevel::Error => palette::RED,
                                        };
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new(&entry.timestamp)
                                                    .monospace()
                                                    .small()
                                                    .color(palette::FG4),
                                            );
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "#{:03}",
                                                    entry.stream_id
                                                ))
                                                .monospace()
                                                .small()
                                                .color(palette::BLUE),
                                            );
                                            ui.label(
                                                egui::RichText::new(&entry.message)
                                                    .small()
                                                    .color(color),
                                            );
                                        });
                                    }
                                });
                        }
                    });
            });
    });
}

fn kpi_card(ui: &mut egui::Ui, title: &str, value: &str, subtitle: &str, accent: Color32) {
    egui::Frame::new()
        .fill(palette::BG1)
        .stroke(Stroke::new(1.0, palette::BG2))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(4.0, 16.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 2.0, accent);
                ui.label(egui::RichText::new(title).color(palette::FG4));
            });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(value)
                    .size(26.0)
                    .strong()
                    .monospace()
                    .color(accent),
            );
            ui.add_space(4.0);
            ui.label(egui::RichText::new(subtitle).small().color(palette::FG3));
        });
}

fn chart_card(
    ui: &mut egui::Ui,
    title: &str,
    data: &VecDeque<f64>,
    unit: &str,
    color: Color32,
    min_y_max: f64,
) {
    egui::Frame::new()
        .fill(palette::BG1)
        .stroke(Stroke::new(1.0, palette::BG2))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            let latest = data.back().copied().unwrap_or(0.0);
            let peak = data.iter().copied().fold(0.0_f64, f64::max);
            let y_max = (peak * 1.2).max(min_y_max);

            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(title).strong().color(palette::FG0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("当前: {:.2} {unit}  峰值: {:.2} {unit}", latest, peak))
                            .monospace()
                            .small()
                            .color(color),
                    );
                });
            });
            ui.add_space(8.0);

            let desired = Vec2::new(ui.available_width(), 190.0);
            let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
            let painter = ui.painter_at(rect);

            // 背景与边框
            painter.rect_filled(rect, 4.0, palette::BG0_HARD);
            painter.rect_stroke(rect, 4.0, Stroke::new(1.0, palette::BG2), egui::StrokeKind::Inside);

            let pad_left = 42.0;
            let pad_right = 10.0;
            let pad_top = 12.0;
            let pad_bottom = 18.0;
            let plot_rect = Rect::from_min_max(
                Pos2::new(rect.left() + pad_left, rect.top() + pad_top),
                Pos2::new(rect.right() - pad_right, rect.bottom() - pad_bottom),
            );

            // 水平网格线 + Y 轴刻度
            let grid_lines = 4;
            for i in 0..=grid_lines {
                let t = i as f32 / grid_lines as f32;
                let y = plot_rect.bottom() - t * plot_rect.height();
                painter.line_segment(
                    [Pos2::new(plot_rect.left(), y), Pos2::new(plot_rect.right(), y)],
                    Stroke::new(1.0, palette::BG1),
                );
                let val = y_max * t as f64;
                painter.text(
                    Pos2::new(rect.left() + 4.0, y),
                    egui::Align2::LEFT_CENTER,
                    format!("{val:.1}"),
                    egui::FontId::monospace(10.0),
                    palette::FG4,
                );
            }

            // 折线绘制
            if data.len() >= 2 {
                let n = (data.len() - 1) as f32;
                let points: Vec<Pos2> = data
                    .iter()
                    .enumerate()
                    .map(|(idx, &v)| {
                        let x = plot_rect.left() + (idx as f32 / n) * plot_rect.width();
                        let ratio = (v / y_max).clamp(0.0, 1.0) as f32;
                        let y = plot_rect.bottom() - ratio * plot_rect.height();
                        Pos2::new(x, y)
                    })
                    .collect();

                // 半透明面积填充（按相邻段绘制竖直小梯形/矩形近似）
                let fill_color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 32);
                for win in points.windows(2) {
                    let p0 = win[0];
                    let p1 = win[1];
                    let quad = vec![
                        p0,
                        p1,
                        Pos2::new(p1.x, plot_rect.bottom()),
                        Pos2::new(p0.x, plot_rect.bottom()),
                    ];
                    painter.add(egui::Shape::convex_polygon(quad, fill_color, Stroke::NONE));
                }

                painter.add(egui::Shape::line(points, Stroke::new(2.0, color)));
            }
        });
}

fn resource_bar(
    ui: &mut egui::Ui,
    label: &str,
    progress: f32,
    value_text: &str,
    color: Color32,
) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(label).small().color(palette::FG3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(value_text)
                        .monospace()
                        .small()
                        .color(palette::FG0),
                );
            });
        });
        ui.add_space(4.0);
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), 8.0),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(rect, 4.0, palette::BG0_HARD);
        let fill_rect = Rect::from_min_size(
            rect.min,
            Vec2::new(rect.width() * progress.clamp(0.0, 1.0), rect.height()),
        );
        ui.painter().rect_filled(fill_rect, 4.0, color);
    });
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
