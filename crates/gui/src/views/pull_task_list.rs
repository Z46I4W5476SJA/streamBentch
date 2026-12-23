use crate::theme::palette;
use egui::{Color32, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use sb_core::{BenchMode, DashboardSnapshot, StreamMetrics, StreamState};

/// 表格所有列保底总宽度：窗体更宽时自动铺满全屏，窗体更窄时自动触发横向滚动条
const MIN_PULL_TABLE_WIDTH: f32 = 1520.0;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PullStateFilter {
    #[default]
    All,
    StalledOnly,
    HasAnomaly,
    FailedOrReconnecting,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PullSortBy {
    #[default]
    StreamId,
    StallCountDesc,
    MaxReadDesc,
    PtsJumpDesc,
}

#[derive(Debug, Default)]
pub struct PullTaskFilter {
    pub state: PullStateFilter,
    pub sort_by: PullSortBy,
    pub keyword: String,
}

pub fn show(
    ui: &mut Ui,
    snap: &DashboardSnapshot,
    filter: &mut PullTaskFilter,
    stall_threshold_ms: f64,
) {
    // 顶部筛选与排序栏
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(
            &mut filter.state,
            PullStateFilter::All,
            format!("全部 ({})", snap.total_tasks),
        );
        ui.selectable_value(
            &mut filter.state,
            PullStateFilter::StalledOnly,
            format!("当前阻塞 ({})", snap.stalled_count),
        );
        let anomaly_cnt = snap
            .streams
            .iter()
            .filter(|s| s.media.write_stall_count > 0 || s.media.pts_jump_count > 0)
            .count();
        ui.selectable_value(
            &mut filter.state,
            PullStateFilter::HasAnomaly,
            format!("有阻塞/跳帧记录 ({anomaly_cnt})"),
        );
        ui.selectable_value(
            &mut filter.state,
            PullStateFilter::FailedOrReconnecting,
            format!("失败/重连 ({})", snap.failed_count + snap.reconnecting_count),
        );

        ui.separator();
        ui.label(RichText::new("排序:").small().color(palette::FG4));
        ui.selectable_value(&mut filter.sort_by, PullSortBy::StreamId, "编号");
        ui.selectable_value(&mut filter.sort_by, PullSortBy::StallCountDesc, "阻塞次数↓");
        ui.selectable_value(&mut filter.sort_by, PullSortBy::MaxReadDesc, "最大读耗时↓");
        ui.selectable_value(&mut filter.sort_by, PullSortBy::PtsJumpDesc, "PTS跳变↓");

        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut filter.keyword)
                .desired_width(180.0)
                .hint_text("按 URL / 错误筛选..."),
        );
    });

    ui.add_space(6.0);
    ui.separator();

    let kw = filter.keyword.trim().to_ascii_lowercase();
    let mut rows: Vec<&StreamMetrics> = snap
        .streams
        .iter()
        .filter(|s| match filter.state {
            PullStateFilter::All => true,
            PullStateFilter::StalledOnly => s.state == StreamState::Stalled,
            PullStateFilter::HasAnomaly => {
                s.media.write_stall_count > 0 || s.media.pts_jump_count > 0
            }
            PullStateFilter::FailedOrReconnecting => {
                matches!(s.state, StreamState::Failed | StreamState::Reconnecting)
            }
        })
        .filter(|s| {
            if kw.is_empty() {
                true
            } else {
                s.url.to_ascii_lowercase().contains(&kw)
                    || s.last_error
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&kw)
            }
        })
        .collect();

    match filter.sort_by {
        PullSortBy::StreamId => rows.sort_by_key(|s| s.stream_id),
        PullSortBy::StallCountDesc => rows.sort_by(|a, b| {
            b.media
                .write_stall_count
                .cmp(&a.media.write_stall_count)
                .then_with(|| b.media.write_max_ms.total_cmp(&a.media.write_max_ms))
        }),
        PullSortBy::MaxReadDesc => {
            rows.sort_by(|a, b| b.media.write_max_ms.total_cmp(&a.media.write_max_ms))
        }
        PullSortBy::PtsJumpDesc => rows.sort_by(|a, b| {
            b.media
                .pts_jump_count
                .cmp(&a.media.pts_jump_count)
                .then_with(|| a.stream_id.cmp(&b.stream_id))
        }),
    }

    if rows.is_empty() {
        ui.add_space(20.0);
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("当前筛选条件下无拉流任务。").color(palette::FG4));
        });
        return;
    }

    let available_w = ui.available_width();
    let available_h = ui.available_height().max(120.0);
    let table_width = available_w.max(MIN_PULL_TABLE_WIDTH);
    let pull_lag_threshold_ms = (stall_threshold_ms * 2.0).max(800.0);

    egui::ScrollArea::horizontal()
        .id_salt("pull_task_hscroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(table_width);
            ui.set_max_width(table_width);

            TableBuilder::new(ui)
                .id_salt("pull_tasks_table")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .min_scrolled_height(0.0)
                .max_scroll_height(available_h)
                .column(Column::initial(52.0).at_least(44.0)) // 路数
                .column(Column::initial(76.0).at_least(68.0)) // 状态
                .column(Column::initial(76.0).at_least(66.0)) // 首关键帧
                .column(Column::initial(118.0).at_least(100.0)) // 实时码率 / FPS
                .column(Column::initial(155.0).at_least(135.0)) // 读耗时 P95 / P99 / Max
                .column(Column::initial(165.0).at_least(140.0)) // 最大视频收包间隔(近256帧)
                .column(Column::initial(126.0).at_least(110.0)) // 阻塞次数 / 累计时长
                .column(Column::initial(72.0).at_least(64.0)) // 拉流倍速
                .column(Column::initial(76.0).at_least(66.0)) // 接收落后
                .column(Column::initial(64.0).at_least(54.0)) // PTS跳变
                .column(Column::initial(68.0).at_least(58.0)) // AV偏差
                .column(Column::initial(74.0).at_least(64.0)) // 连续时长
                .column(Column::initial(52.0).at_least(44.0)) // 重连
                .column(Column::remainder().at_least(260.0)) // 目标地址 / 最近错误（弹性吃满剩余宽度）
                .header(26.0, |mut header| {
                    for title in [
                        "路数",
                        "状态",
                        "首关键帧",
                        "实时码率 / FPS",
                        "读耗时 P95 / P99 / Max",
                        "最大视频收包间隔(近256帧)",
                        "阻塞次数 / 累计时长",
                        "拉流倍速",
                        "接收落后",
                        "PTS跳变",
                        "AV偏差",
                        "连续时长",
                        "重连",
                        "目标地址 / 最近错误",
                    ] {
                        header.col(|ui| {
                            ui.label(RichText::new(title).strong().small().color(palette::YELLOW));
                        });
                    }
                })
                .body(|body| {
                    body.rows(24.0, rows.len(), |mut row| {
                        let s = rows[row.index()];
                        let st_color = state_color(s.state);

                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("#{:03}", s.stream_id))
                                    .monospace()
                                    .color(palette::FG0),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(s.state.label_for_mode(BenchMode::Pull))
                                    .strong()
                                    .color(st_color),
                            );
                        });
                        row.col(|ui| {
                            let ttfk = s
                                .timing
                                .first_keyframe_ms
                                .map(|v| format!("{v:.0} ms"))
                                .unwrap_or_else(|| "-".to_string());
                            ui.label(RichText::new(ttfk).monospace().color(palette::AQUA));
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{:.0} kbps / {:.1}",
                                    s.media.current_bitrate_kbps, s.media.video_fps
                                ))
                                .monospace(),
                            );
                        });
                        row.col(|ui| {
                            let max_lat_color = if s.media.write_max_ms >= stall_threshold_ms {
                                palette::RED
                            } else if s.media.write_max_ms >= stall_threshold_ms * 0.85 {
                                palette::YELLOW
                            } else {
                                palette::FG1
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{:.1} / {:.1} / {:.1} ms",
                                    s.media.write_latency_p95_ms,
                                    s.media.write_latency_p99_ms,
                                    s.media.write_max_ms
                                ))
                                .monospace()
                                .color(max_lat_color),
                            );
                        });
                        row.col(|ui| {
                            let gap_color = if s.media.video_gap_max_ms >= stall_threshold_ms {
                                palette::ORANGE
                            } else {
                                palette::FG1
                            };
                            ui.label(
                                RichText::new(format!("{:.1} ms", s.media.video_gap_max_ms))
                                    .monospace()
                                    .color(gap_color),
                            );
                        });
                        row.col(|ui| {
                            let stall_color = if s.media.write_stall_count > 0 {
                                palette::RED
                            } else {
                                palette::FG3
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{} 次 / {:.0} ms",
                                    s.media.write_stall_count, s.media.read_stall_total_ms
                                ))
                                .monospace()
                                .color(stall_color),
                            );
                        });
                        row.col(|ui| {
                            let speed_color =
                                if s.media.push_speed > 0.0 && s.media.push_speed < 0.92 {
                                    palette::RED
                                } else if s.media.push_speed > 1.3 {
                                    palette::YELLOW
                                } else {
                                    palette::GREEN
                                };
                            ui.label(
                                RichText::new(format!("{:.2}x", s.media.push_speed))
                                    .monospace()
                                    .color(speed_color),
                            );
                        });
                        row.col(|ui| {
                            let lag_color = if s.media.pacing_lag_ms >= pull_lag_threshold_ms {
                                palette::RED
                            } else if s.media.pacing_lag_ms >= pull_lag_threshold_ms * 0.5 {
                                palette::YELLOW
                            } else {
                                palette::FG3
                            };
                            ui.label(
                                RichText::new(format!("{:.0} ms", s.media.pacing_lag_ms))
                                    .monospace()
                                    .color(lag_color),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{}", s.media.pts_jump_count))
                                    .monospace()
                                    .color(if s.media.pts_jump_count > 0 {
                                        palette::ORANGE
                                    } else {
                                        palette::FG3
                                    }),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{:.0} ms", s.media.av_sync_drift_ms))
                                    .monospace()
                                    .color(if s.media.av_sync_drift_ms > 200.0 {
                                        palette::YELLOW
                                    } else {
                                        palette::FG3
                                    }),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format_duration(s.continuous_duration_secs))
                                    .monospace()
                                    .color(palette::FG1),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{}", s.reconnect_count))
                                    .monospace()
                                    .color(if s.reconnect_count > 0 {
                                        palette::YELLOW
                                    } else {
                                        palette::FG4
                                    }),
                            );
                        });
                        row.col(|ui| {
                            if let Some(err) = &s.last_error {
                                let text = format!("{} | {}", s.url, err);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&text).small().color(palette::RED),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&text);
                            } else {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&s.url).small().color(palette::FG3),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&s.url);
                            }
                        });
                    });
                });
        });
}

fn state_color(state: StreamState) -> Color32 {
    match state {
        StreamState::Publishing => palette::GREEN,
        StreamState::Stalled => palette::RED,
        StreamState::Connecting | StreamState::Preparing => palette::BLUE,
        StreamState::Reconnecting => palette::YELLOW,
        StreamState::Failed => palette::RED_DIM,
        StreamState::Stopped | StreamState::Stopping | StreamState::Created => palette::FG4,
    }
}

fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}
