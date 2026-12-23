use crate::theme::palette;
use egui_extras::{Column, TableBuilder};
use sb_core::{DashboardSnapshot, StreamMetrics, StreamState};

/// 表格所有列保底总宽度：窗体更宽时自动铺满全屏，窗体更窄时自动触发横向滚动条
const MIN_TABLE_WIDTH: f32 = 1580.0;

#[derive(Debug, Default)]
pub struct TaskFilter {
    pub state: Option<StreamState>,
}

pub fn show(
    ui: &mut egui::Ui,
    snapshot: &DashboardSnapshot,
    filter: &mut TaskFilter,
    stall_threshold_ms: f64,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("推流任务明细")
                .size(20.0)
                .strong()
                .color(palette::FG0),
        );
        ui.separator();

        ui.selectable_value(&mut filter.state, None, "全部");
        ui.selectable_value(&mut filter.state, Some(StreamState::Publishing), "推流中");
        ui.selectable_value(&mut filter.state, Some(StreamState::Stalled), "推流卡顿");
        ui.selectable_value(&mut filter.state, Some(StreamState::Connecting), "建连中");
        ui.selectable_value(
            &mut filter.state,
            Some(StreamState::Reconnecting),
            "重连中",
        );
        ui.selectable_value(&mut filter.state, Some(StreamState::Failed), "失败");
        ui.selectable_value(&mut filter.state, Some(StreamState::Stopped), "已停止");
    });

    ui.add_space(8.0);
    ui.separator();

    if snapshot.streams.is_empty() {
        ui.add_space(24.0);
        ui.centered_and_justified(|ui| {
            ui.label(
                egui::RichText::new("暂无推流任务，请在左侧配置栏点击「▶ 开始压测」启动。")
                    .color(palette::FG4),
            );
        });
        return;
    }

    let filtered: Vec<&StreamMetrics> = snapshot
        .streams
        .iter()
        .filter(|s| {
            if let Some(target_state) = filter.state {
                if s.state != target_state {
                    return false;
                }
            }
            true
        })
        .collect();

    let available_w = ui.available_width();
    let available_h = ui.available_height().max(120.0);
    let table_width = available_w.max(MIN_TABLE_WIDTH);

    egui::ScrollArea::horizontal()
        .id_salt("stream_task_hscroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(table_width);
            ui.set_max_width(table_width);

            TableBuilder::new(ui)
                .id_salt("stream_task_table")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .min_scrolled_height(0.0)
                .max_scroll_height(available_h)
                // 固定基础列 + 自动吃满剩余宽度的弹性列（全屏自动撑满）
                .column(Column::initial(52.0).at_least(44.0)) // ID
                .column(Column::initial(84.0).at_least(72.0)) // 状态
                .column(Column::remainder().at_least(220.0)) // 目标地址（弹性）
                .column(Column::initial(92.0).at_least(80.0)) // 连续推流时长
                .column(Column::initial(96.0).at_least(86.0)) // 起始时间
                .column(Column::initial(96.0).at_least(86.0)) // 结束时间
                .column(Column::initial(84.0).at_least(74.0)) // 总建连耗时
                .column(Column::initial(72.0).at_least(64.0)) // 推流倍速
                .column(Column::initial(76.0).at_least(66.0)) // 推流积压
                .column(Column::initial(155.0).at_least(130.0)) // 单帧发送最大耗时 (近256帧)
                .column(Column::initial(70.0).at_least(60.0)) // 阻塞帧数
                .column(Column::initial(88.0).at_least(76.0)) // 实时码率
                .column(Column::initial(88.0).at_least(76.0)) // 平均码率
                .column(Column::initial(64.0).at_least(54.0)) // 视频帧
                .column(Column::initial(64.0).at_least(54.0)) // 音频帧
                .column(Column::initial(74.0).at_least(64.0)) // 失败/重连
                .column(Column::initial(96.0).at_least(86.0)) // 最近失败时间
                .column(Column::remainder().at_least(160.0)) // 最近错误（弹性）
                .header(26.0, |mut header| {
                    for title in [
                        "ID",
                        "状态",
                        "目标地址",
                        "连续推流时长",
                        "起始时间",
                        "结束时间",
                        "总建连耗时",
                        "推流倍速",
                        "推流积压",
                        "单帧发送最大耗时(近256帧)",
                        "阻塞帧数",
                        "实时码率",
                        "平均码率",
                        "视频帧",
                        "音频帧",
                        "失败/重连",
                        "最近失败时间",
                        "最近错误",
                    ] {
                        header.col(|ui| {
                            ui.label(egui::RichText::new(title).strong().color(palette::YELLOW));
                        });
                    }
                })
                .body(|body| {
                    // 虚拟滚动：即使几百上千路任务也只渲染当前可视行，零卡顿
                    body.rows(24.0, filtered.len(), |mut row| {
                        let s = filtered[row.index()];

                        let state_color = match s.state {
                            StreamState::Publishing => palette::GREEN,
                            StreamState::Stalled => palette::YELLOW,
                            StreamState::Connecting | StreamState::Preparing => palette::BLUE,
                            StreamState::Reconnecting => palette::ORANGE,
                            StreamState::Failed => palette::RED,
                            _ => palette::FG4,
                        };

                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!("#{:03}", s.stream_id))
                                    .monospace()
                                    .color(palette::FG0),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!("● {}", s.state.label()))
                                    .color(state_color),
                            );
                        });
                        row.col(|ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&s.url).monospace().color(palette::BLUE),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&s.url);
                        });
                        row.col(|ui| {
                            let dur_text = if s.session_started_at.is_some() {
                                format_duration_hms(s.continuous_duration_secs)
                            } else {
                                "-".to_string()
                            };
                            let dur_color = match s.state {
                                StreamState::Publishing => palette::GREEN,
                                StreamState::Stalled => palette::YELLOW,
                                StreamState::Failed | StreamState::Reconnecting => palette::ORANGE,
                                _ => palette::FG3,
                            };
                            ui.label(egui::RichText::new(dur_text).monospace().color(dur_color));
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(s.session_started_at.as_deref().unwrap_or("-"))
                                    .monospace()
                                    .small()
                                    .color(palette::FG3),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(s.session_ended_at.as_deref().unwrap_or("-"))
                                    .monospace()
                                    .small()
                                    .color(if s.session_ended_at.is_some() {
                                        palette::ORANGE
                                    } else {
                                        palette::FG4
                                    }),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(
                                    s.timing
                                        .total_connect_ms
                                        .map(|ms| format!("{ms:.1} ms"))
                                        .unwrap_or_else(|| "-".to_string()),
                                )
                                .monospace()
                                .color(palette::FG1),
                            );
                        });
                        row.col(|ui| {
                            let speed = s.media.push_speed;
                            let speed_color = if speed == 0.0 {
                                palette::FG4
                            } else if speed < 0.92 {
                                palette::YELLOW
                            } else {
                                palette::GREEN
                            };
                            ui.label(
                                egui::RichText::new(format!("{speed:.2}x"))
                                    .monospace()
                                    .color(speed_color),
                            );
                        });
                        row.col(|ui| {
                            let lag = s.media.pacing_lag_ms;
                            let lag_color = if lag >= 500.0 {
                                palette::RED
                            } else if lag >= 150.0 {
                                palette::YELLOW
                            } else {
                                palette::FG3
                            };
                            ui.label(
                                egui::RichText::new(format!("{lag:.0} ms"))
                                    .monospace()
                                    .color(lag_color),
                            );
                        });
                        row.col(|ui| {
                            let wmax = s.media.write_max_ms;
                            let wmax_color = if wmax >= stall_threshold_ms {
                                palette::RED
                            } else if wmax >= stall_threshold_ms * 0.85 {
                                palette::YELLOW
                            } else {
                                palette::FG1
                            };
                            ui.label(
                                egui::RichText::new(format!("{wmax:.2} ms"))
                                    .monospace()
                                    .color(wmax_color),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{}", s.media.write_stall_count))
                                    .monospace()
                                    .color(if s.media.write_stall_count > 0 {
                                        palette::ORANGE
                                    } else {
                                        palette::FG4
                                    }),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:.1} kbps",
                                    s.media.current_bitrate_kbps
                                ))
                                .monospace()
                                .color(palette::AQUA),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:.1} kbps",
                                    s.media.average_bitrate_kbps
                                ))
                                .monospace()
                                .color(palette::BLUE),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{}", s.media.video_frames_sent))
                                    .monospace()
                                    .color(palette::FG3),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{}", s.media.audio_frames_sent))
                                    .monospace()
                                    .color(palette::FG3),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} / {}",
                                    s.failure_count, s.reconnect_count
                                ))
                                .monospace()
                                .color(if s.failure_count > 0 {
                                    palette::ORANGE
                                } else {
                                    palette::FG3
                                }),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(s.last_failed_at.as_deref().unwrap_or("-"))
                                    .monospace()
                                    .small()
                                    .color(if s.last_failed_at.is_some() {
                                        palette::RED
                                    } else {
                                        palette::FG4
                                    }),
                            );
                        });
                        row.col(|ui| {
                            let err_full = s.last_error.as_deref().unwrap_or("-");
                            let resp = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(err_full)
                                        .small()
                                        .color(if s.last_error.is_some() {
                                            palette::RED
                                        } else {
                                            palette::FG4
                                        }),
                                )
                                .truncate(),
                            );
                            if s.last_error.is_some() {
                                resp.on_hover_text(err_full);
                            }
                        });
                    });
                });
        });
}

fn format_duration_hms(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    format!("{h:02}:{m:02}:{s:02}")
}
