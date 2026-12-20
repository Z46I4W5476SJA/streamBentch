use crate::theme::palette;
use egui::{Color32, CornerRadius, Rect, Stroke, Vec2};
use sb_core::DashboardSnapshot;

pub fn show(ui: &mut egui::Ui, snapshot: &DashboardSnapshot) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("建连与握手阶段瀑布图")
                .size(20.0)
                .strong()
                .color(palette::FG0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut totals: Vec<f64> = snapshot
                .streams
                .iter()
                .filter_map(|s| s.timing.total_connect_ms)
                .collect();
            if !totals.is_empty() {
                totals.sort_by(|a, b| a.total_cmp(b));
                let p50 = percentile(&totals, 0.50);
                let p95 = percentile(&totals, 0.95);
                let p99 = percentile(&totals, 0.99);
                ui.label(
                    egui::RichText::new(format!(
                        "样本: {}  |  P50: {:.1} ms  |  P95: {:.1} ms  |  P99: {:.1} ms",
                        totals.len(),
                        p50,
                        p95,
                        p99
                    ))
                    .monospace()
                    .color(palette::YELLOW),
                );
            }
        });
    });
    ui.add_space(6.0);

    // 阶段图例
    ui.horizontal_wrapped(|ui| {
        legend_dot(ui, "DNS", palette::FG4);
        legend_dot(ui, "TCP 建连", palette::BLUE);
        legend_dot(ui, "TLS 握手", palette::PURPLE);
        legend_dot(ui, "RTMP Handshake", palette::AQUA);
        legend_dot(ui, "RTMP Connect", palette::YELLOW);
        legend_dot(ui, "CreateStream", palette::GREEN);
        legend_dot(ui, "Publish 响应", palette::ORANGE);
    });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    if snapshot.streams.is_empty() {
        ui.label(
            egui::RichText::new(
                "暂无建连样本。启动 RTMP / RTMPS 压测后，透明协议观测代理将实时采集每路的 DNS / TCP / TLS / RTMP / Publish 毫秒级耗时。",
            )
            .color(palette::FG4),
        );
        return;
    }

    egui::ScrollArea::vertical().show(ui, |ui| {
        for s in &snapshot.streams {
            let t = &s.timing;
            let stages: &[(&str, Option<f64>, Color32)] = &[
                ("DNS", t.dns_ms, palette::FG4),
                ("TCP", t.tcp_connect_ms, palette::BLUE),
                ("TLS", t.tls_handshake_ms, palette::PURPLE),
                ("Handshake", t.rtmp_handshake_ms, palette::AQUA),
                ("Connect", t.rtmp_connect_ms, palette::YELLOW),
                ("Create", t.rtmp_create_stream_ms, palette::GREEN),
                ("Publish", t.rtmp_publish_ms, palette::ORANGE),
            ];

            let stage_sum: f64 = stages.iter().filter_map(|(_, ms, _)| *ms).sum();
            let denom = t.total_connect_ms.unwrap_or(stage_sum).max(stage_sum).max(0.5);

            egui::Frame::new()
                .fill(palette::BG1)
                .stroke(Stroke::new(1.0, palette::BG2))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{:03}", s.stream_id))
                                .monospace()
                                .strong()
                                .color(palette::FG0),
                        );
                        ui.label(
                            egui::RichText::new(&s.url)
                                .monospace()
                                .small()
                                .color(palette::FG3),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let total_str = t
                                .total_connect_ms
                                .map(|ms| format!("总计 {ms:.1} ms"))
                                .unwrap_or_else(|| "等待建连...".to_string());
                            ui.label(
                                egui::RichText::new(total_str)
                                    .monospace()
                                    .small()
                                    .color(palette::YELLOW),
                            );
                        });
                    });

                    ui.add_space(4.0);
                    let (rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 12.0),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(rect, 3.0, palette::BG0_HARD);

                    let mut cursor_x = rect.left();
                    for (_, ms_opt, color) in stages {
                        if let Some(ms) = ms_opt {
                            let w = ((*ms / denom) as f32 * rect.width()).max(3.0);
                            let clamped_w = w.min((rect.right() - cursor_x).max(0.0));
                            if clamped_w > 0.0 {
                                let seg = Rect::from_min_size(
                                    egui::pos2(cursor_x, rect.top()),
                                    Vec2::new(clamped_w, rect.height()),
                                );
                                ui.painter().rect_filled(seg, 2.0, *color);
                                cursor_x += clamped_w;
                            }
                        }
                    }

                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (name, ms_opt, color) in stages {
                            let text = match ms_opt {
                                Some(ms) => format!("{name}: {ms:.1}ms"),
                                None => format!("{name}: -"),
                            };
                            ui.label(
                                egui::RichText::new(text)
                                    .monospace()
                                    .small()
                                    .color(if ms_opt.is_some() {
                                        *color
                                    } else {
                                        palette::BG4
                                    }),
                            );
                            ui.add_space(6.0);
                        }
                    });
                });
            ui.add_space(4.0);
        }
    });
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 * p) as usize).min(sorted.len() - 1);
    sorted[idx]
}

fn legend_dot(ui: &mut egui::Ui, label: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2.0, color);
        ui.label(egui::RichText::new(label).small().color(palette::FG3));
        ui.add_space(8.0);
    });
}
