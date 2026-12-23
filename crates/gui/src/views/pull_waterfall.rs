use crate::theme::palette;
use egui::{Color32, CornerRadius, Rect, RichText, Stroke, Ui, pos2, vec2};
use sb_core::DashboardSnapshot;

pub fn show(ui: &mut Ui, snap: &DashboardSnapshot) {
    let mut open_vals = Vec::new();
    let mut ttfp_vals = Vec::new();
    let mut ttfk_vals = Vec::new();

    for s in &snap.streams {
        if let Some(v) = s.timing.total_connect_ms {
            open_vals.push(v);
        }
        if let Some(v) = s.timing.first_packet_ms {
            ttfp_vals.push(v);
        }
        if let Some(v) = s.timing.first_keyframe_ms {
            ttfk_vals.push(v);
        }
    }

    // 顶部起播阶段汇总
    ui.columns(3, |cols| {
        summary_card(&mut cols[0], "建连与探测耗时", &open_vals, palette::BLUE);
        summary_card(&mut cols[1], "首包耗时 (TTFP)", &ttfp_vals, palette::AQUA);
        summary_card(&mut cols[2], "首视频关键帧 (TTFK)", &ttfk_vals, palette::ORANGE);
    });

    ui.add_space(10.0);

    // 图例
    ui.horizontal(|ui| {
        legend_dot(ui, palette::BLUE, "建连 + 探测 (open_input + find_stream_info)");
        ui.add_space(12.0);
        legend_dot(ui, palette::AQUA, "等待首包 (TTFP - 建连)");
        ui.add_space(12.0);
        legend_dot(ui, palette::ORANGE, "等待首视频关键帧 (TTFK - TTFP，检验 GOP Cache)");
    });

    ui.add_space(6.0);
    ui.separator();

    if snap.streams.is_empty() {
        ui.add_space(16.0);
        ui.label(RichText::new("暂无起播耗时数据，启动拉流压测后自动展示。").color(palette::FG4));
        return;
    }

    let max_ms = snap
        .streams
        .iter()
        .filter_map(|s| {
            s.timing
                .first_keyframe_ms
                .or(s.timing.first_packet_ms)
                .or(s.timing.total_connect_ms)
        })
        .fold(200.0_f64, f64::max)
        * 1.1;

    egui::ScrollArea::vertical().show(ui, |ui| {
        for s in &snap.streams {
            let open_ms = s.timing.total_connect_ms.unwrap_or(0.0);
            let ttfp_ms = s.timing.first_packet_ms.unwrap_or(open_ms).max(open_ms);
            let ttfk_ms = s.timing.first_keyframe_ms.unwrap_or(ttfp_ms).max(ttfp_ms);

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("#{:03}", s.stream_id))
                        .monospace()
                        .color(palette::FG0),
                );

                let bar_w = (ui.available_width() - 230.0).max(120.0);
                let (rect, _) = ui.allocate_exact_size(vec2(bar_w, 18.0), egui::Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, CornerRadius::same(3), palette::BG0_HARD);

                let mut cursor_x = rect.left();
                let segs = [
                    (open_ms, palette::BLUE),
                    ((ttfp_ms - open_ms).max(0.0), palette::AQUA),
                    ((ttfk_ms - ttfp_ms).max(0.0), palette::ORANGE),
                ];
                for (dur, color) in segs {
                    if dur > 0.0 {
                        let w = ((dur / max_ms) as f32 * rect.width()).max(2.0);
                        let end_x = (cursor_x + w).min(rect.right());
                        painter.rect_filled(
                            Rect::from_min_max(pos2(cursor_x, rect.top() + 2.0), pos2(end_x, rect.bottom() - 2.0)),
                            CornerRadius::same(2),
                            color,
                        );
                        cursor_x = end_x;
                    }
                }

                let ttfk_str = s
                    .timing
                    .first_keyframe_ms
                    .map(|v| format!("{v:.0}ms"))
                    .unwrap_or_else(|| "-".to_string());
                let open_str = s
                    .timing
                    .total_connect_ms
                    .map(|v| format!("{v:.0}ms"))
                    .unwrap_or_else(|| "-".to_string());
                ui.label(
                    RichText::new(format!("建连 {open_str} | TTFK {ttfk_str}"))
                        .monospace()
                        .small()
                        .color(palette::FG3),
                );
            });
            ui.add_space(2.0);
        }
    });
}

fn summary_card(ui: &mut Ui, title: &str, vals: &[f64], color: Color32) {
    let (avg, p95, max) = if vals.is_empty() {
        (None, None, None)
    } else {
        let mut sorted = vals.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let sum: f64 = sorted.iter().sum();
        let avg = sum / sorted.len() as f64;
        let p95_idx = ((sorted.len() as f64 * 0.95) as usize).min(sorted.len() - 1);
        (Some(avg), Some(sorted[p95_idx]), sorted.last().copied())
    };

    egui::Frame::new()
        .fill(palette::BG1)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, palette::BG2))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.label(RichText::new(title).small().color(palette::FG4));
            ui.add_space(4.0);
            let main_txt = p95
                .map(|v| format!("P95: {v:.0} ms"))
                .unwrap_or_else(|| "P95: -".to_string());
            ui.label(RichText::new(main_txt).size(18.0).strong().color(color));
            let sub_txt = match (avg, max) {
                (Some(a), Some(m)) => format!("均值 {a:.0} ms  |  最大 {m:.0} ms  (n={})", vals.len()),
                _ => "等待采样...".to_string(),
            };
            ui.label(RichText::new(sub_txt).small().color(palette::FG3));
        });
}

fn legend_dot(ui: &mut Ui, color: Color32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(2), color);
    ui.label(RichText::new(text).small().color(palette::FG3));
}
