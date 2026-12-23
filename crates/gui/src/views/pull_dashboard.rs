use crate::theme::palette;
use egui::{Color32, CornerRadius, Rect, RichText, Stroke, Ui, pos2, vec2};
use sb_core::{DashboardSnapshot, LogLevel};
use std::collections::VecDeque;

pub fn show(
    ui: &mut Ui,
    snap: &DashboardSnapshot,
    bitrate_history: &VecDeque<f64>,
    max_read_history: &VecDeque<f64>,
    stall_threshold_ms: f64,
) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        // 1. 顶部阻塞诊断横幅
        render_health_banner(ui, snap);
        ui.add_space(10.0);

        // 2. 四张拉流核心 KPI 卡片
        ui.columns(4, |cols| {
            let active = snap.publishing_count + snap.stalled_count;
            kpi_card(
                &mut cols[0],
                "活跃拉流路数",
                &format!("{active} / {}", snap.total_tasks),
                &format!(
                    "流畅 {}  建连 {}  重连 {}  失败 {}",
                    snap.publishing_count,
                    snap.connecting_count,
                    snap.reconnecting_count,
                    snap.failed_count
                ),
                if active > 0 { palette::GREEN } else { palette::FG3 },
            );

            let stall_color = if snap.stalled_count > 0 {
                palette::RED
            } else if snap.total_stall_count > 0 {
                palette::ORANGE
            } else {
                palette::GREEN
            };
            kpi_card(
                &mut cols[1],
                "当前阻塞 / 累计阻塞",
                &format!("{} 路 / {} 次", snap.stalled_count, snap.total_stall_count),
                &format!("视频 PTS 跳变累计 {} 次", snap.total_pts_jump_count),
                stall_color,
            );

            let lat_color = if snap.global_latency_max_ms >= stall_threshold_ms {
                palette::RED
            } else if snap.global_latency_max_ms >= stall_threshold_ms * 0.85 {
                palette::YELLOW
            } else {
                palette::AQUA
            };
            kpi_card(
                &mut cols[2],
                "读取耗时 P99 / 峰值",
                &format!(
                    "{:.1} / {:.1} ms",
                    snap.global_latency_p99_ms, snap.global_latency_max_ms
                ),
                "全局最慢路 av_read_frame 耗时",
                lat_color,
            );

            let ttfk_text = snap
                .ttfk_p95_ms
                .map(|v| format!("{v:.0} ms"))
                .unwrap_or_else(|| "-".to_string());
            kpi_card(
                &mut cols[3],
                "下行总码率 / TTFK P95",
                &format!("{:.2} Mbps", snap.total_bitrate_mbps),
                &format!(
                    "首关键帧 P95: {ttfk_text}  累计 {:.1} MB",
                    snap.total_bytes_sent as f64 / (1024.0 * 1024.0)
                ),
                palette::BLUE,
            );
        });

        ui.add_space(12.0);

        // 3. 双实时曲线：总下行码率 + 全局最大读耗时（抓阻塞尖刺）
        ui.columns(2, |cols| {
            render_sparkline_card(
                &mut cols[0],
                "总下行接收码率趋势 (Mbps)",
                bitrate_history,
                palette::BLUE,
                "Mbps",
            );
            render_sparkline_card(
                &mut cols[1],
                "全局最大读取耗时趋势 (ms) — 检测阻塞尖刺",
                max_read_history,
                palette::ORANGE,
                "ms",
            );
        });

        ui.add_space(12.0);

        // 4. 压测机自身资源条（防止客户端先成瓶颈）
        egui::Frame::new()
            .fill(palette::BG1)
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0, palette::BG2))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("压测端本机水位").strong().color(palette::YELLOW));
                    ui.separator();
                    ui.label(
                        RichText::new(format!("CPU: {:.1}%", snap.cpu_usage_percent))
                            .color(if snap.cpu_usage_percent > 80.0 {
                                palette::RED
                            } else {
                                palette::FG1
                            }),
                    );
                    ui.separator();
                    ui.label(RichText::new(format!("内存: {:.1} MB", snap.memory_used_mb)).color(palette::FG1));
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "累计接收: {:.2} MB",
                            snap.total_bytes_sent as f64 / (1024.0 * 1024.0)
                        ))
                        .color(palette::AQUA),
                    );
                });
            });

        ui.add_space(12.0);

        // 5. 实时阻塞与连接事件时间线
        egui::Frame::new()
            .fill(palette::BG0_HARD)
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0, palette::BG2))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("拉流阻塞与连接事件日志")
                            .strong()
                            .color(palette::FG0),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("最近 {} 条", snap.recent_logs.len()))
                                .small()
                                .color(palette::FG4),
                        );
                    });
                });
                ui.separator();

                if snap.recent_logs.is_empty() {
                    ui.label(
                        RichText::new("暂无事件。配置直播流地址（RTMP / HTTP-FLV / RTSP）后点击「开始拉流压测」。")
                            .color(palette::FG4),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for entry in &snap.recent_logs {
                                let (badge, color) = match entry.level {
                                    LogLevel::Info => ("INFO", palette::AQUA),
                                    LogLevel::Warn => ("WARN", palette::YELLOW),
                                    LogLevel::Error => ("ERR ", palette::RED),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&entry.timestamp)
                                            .monospace()
                                            .small()
                                            .color(palette::FG4),
                                    );
                                    ui.label(
                                        RichText::new(format!("[{badge}]"))
                                            .monospace()
                                            .small()
                                            .strong()
                                            .color(color),
                                    );
                                    ui.label(
                                        RichText::new(format!("#{:03}", entry.stream_id))
                                            .monospace()
                                            .small()
                                            .color(palette::BLUE),
                                    );
                                    ui.label(RichText::new(&entry.message).small().color(palette::FG1));
                                });
                            }
                        });
                }
            });
    });
}

fn render_health_banner(ui: &mut Ui, snap: &DashboardSnapshot) {
    let (bg, border, title, detail) = if snap.total_tasks == 0 {
        (
            palette::BG1,
            palette::BG2,
            "等待开始拉流压测",
            "零解码模式（RTMP / HTTP-FLV / RTSP）：重点监测服务端吐流阻塞、首关键帧耗时与 PTS 跳变".to_string(),
        )
    } else if snap.stalled_count > 0 || snap.failed_count > 0 {
        (
            Color32::from_rgba_unmultiplied(0xcc, 0x24, 0x1d, 0x35),
            palette::RED,
            "检测到拉流阻塞或断流异常",
            format!(
                "当前 {} 路正在阻塞，{} 路失败，累计触发阻塞 {} 次，PTS 跳变 {} 次",
                snap.stalled_count,
                snap.failed_count,
                snap.total_stall_count,
                snap.total_pts_jump_count
            ),
        )
    } else if snap.total_stall_count > 0 || snap.total_pts_jump_count > 0 {
        (
            Color32::from_rgba_unmultiplied(0xfe, 0x80, 0x19, 0x2a),
            palette::ORANGE,
            "当前流已恢复流畅（存在历史阻塞/跳帧记录）",
            format!(
                "历史累计阻塞 {} 次，PTS 跳变 {} 次，建议切换到「拉流任务」定位具体路数",
                snap.total_stall_count, snap.total_pts_jump_count
            ),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(0x98, 0x97, 0x1a, 0x30),
            palette::GREEN,
            "直播拉流流畅无阻塞",
            format!(
                "{} / {} 路稳定拉流中，当前读取 P99 {:.1} ms，无卡顿、无 PTS 跳变",
                snap.publishing_count, snap.total_tasks, snap.global_latency_p99_ms
            ),
        )
    };

    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, border))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(15.0).strong().color(palette::FG0));
                ui.separator();
                ui.label(RichText::new(detail).color(palette::FG1));
            });
        });
}

fn kpi_card(ui: &mut Ui, title: &str, value: &str, sub: &str, accent: Color32) {
    egui::Frame::new()
        .fill(palette::BG1)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, palette::BG2))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_height(78.0);
            ui.label(RichText::new(title).small().color(palette::FG4));
            ui.add_space(4.0);
            ui.label(RichText::new(value).size(20.0).strong().color(accent));
            ui.add_space(4.0);
            ui.label(RichText::new(sub).small().color(palette::FG3));
        });
}

fn render_sparkline_card(
    ui: &mut Ui,
    title: &str,
    data: &VecDeque<f64>,
    color: Color32,
    unit: &str,
) {
    egui::Frame::new()
        .fill(palette::BG1)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, palette::BG2))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            let latest = data.back().copied().unwrap_or(0.0);
            let peak = data.iter().copied().fold(0.0_f64, f64::max);
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).strong().color(palette::FG0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("当前 {latest:.1} {unit} / 峰值 {peak:.1} {unit}"))
                            .small()
                            .color(color),
                    );
                });
            });
            ui.add_space(6.0);

            let desired = vec2(ui.available_width(), 120.0);
            let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
            let painter = ui.painter_at(rect);

            painter.rect_filled(rect, CornerRadius::same(4), palette::BG0_HARD);
            painter.rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, palette::BG2),
                egui::StrokeKind::Inside,
            );

            // 背景横网格线
            for step in 1..4 {
                let y = rect.top() + rect.height() * (step as f32 / 4.0);
                painter.line_segment(
                    [pos2(rect.left() + 4.0, y), pos2(rect.right() - 4.0, y)],
                    Stroke::new(0.5, palette::BG2),
                );
            }

            if data.len() < 2 {
                return;
            }

            let max_val = peak.max(1.0) * 1.15;
            let plot_rect = Rect::from_min_max(
                pos2(rect.left() + 6.0, rect.top() + 8.0),
                pos2(rect.right() - 6.0, rect.bottom() - 8.0),
            );
            let n = data.len() - 1;
            let mut points = Vec::with_capacity(data.len());
            for (i, &v) in data.iter().enumerate() {
                let x = plot_rect.left() + plot_rect.width() * (i as f32 / n as f32);
                let norm = (v / max_val).clamp(0.0, 1.0) as f32;
                let y = plot_rect.bottom() - plot_rect.height() * norm;
                points.push(pos2(x, y));
            }
            painter.add(egui::Shape::line(points, Stroke::new(2.0, color)));
        });
}
