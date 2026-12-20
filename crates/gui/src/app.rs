use crate::bridge::EngineBridge;
use crate::theme::palette;
use crate::views;
use sb_core::{BenchConfig, RampUpConfig};
use sb_media_source::SharedMediaSource;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MAX_HISTORY_POINTS: usize = 60;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    #[default]
    Dashboard,
    Tasks,
    Waterfall,
    MediaLib,
}

/// 压测配置表单状态（双向绑定 UI 输入控件）
pub struct ConfigForm {
    pub media_path: String,
    pub url_template: String,
    pub concurrency: usize,
    pub batch_size: usize,
    pub ramp_interval_ms: u64,
    pub loop_media: bool,
    pub auto_reconnect: bool,
    pub reconnect_interval_ms: u64,
    pub max_reconnects: u32,
    pub enable_duration: bool,
    pub duration_secs: u64,
    pub stall_threshold_ms: u64,
    pub io_timeout_ms: u64,
}

impl Default for ConfigForm {
    fn default() -> Self {
        Self {
            media_path: String::new(),
            url_template: "rtmp://127.0.0.1:1935/live/stream_{index}".to_string(),
            concurrency: 20,
            batch_size: 5,
            ramp_interval_ms: 500,
            loop_media: true,
            auto_reconnect: true,
            reconnect_interval_ms: 1_000,
            max_reconnects: 0,
            enable_duration: false,
            duration_secs: 300,
            stall_threshold_ms: 50,
            io_timeout_ms: 5_000,
        }
    }
}

impl ConfigForm {
    fn to_bench_config(&self) -> BenchConfig {
        BenchConfig {
            media_path: PathBuf::from(self.media_path.trim()),
            concurrency: self.concurrency.clamp(1, 100),
            url_template: self.url_template.trim().to_string(),
            loop_media: self.loop_media,
            duration: if self.enable_duration {
                Some(Duration::from_secs(self.duration_secs.max(1)))
            } else {
                None
            },
            ramp_up: RampUpConfig {
                batch_size: self.batch_size.max(1),
                interval_ms: self.ramp_interval_ms,
            },
            auto_reconnect: self.auto_reconnect,
            reconnect_interval_ms: self.reconnect_interval_ms.max(200),
            max_reconnects: self.max_reconnects,
            stall_threshold_ms: self.stall_threshold_ms.max(5),
            io_timeout_ms: self.io_timeout_ms.max(500),
        }
    }

    fn estimated_ramp_secs(&self) -> f64 {
        let batch = self.batch_size.max(1);
        let batches = self.concurrency.saturating_sub(1) / batch;
        (batches as u64 * self.ramp_interval_ms) as f64 / 1000.0
    }
}

pub struct StreamBenchApp {
    bridge: EngineBridge,
    active_tab: ActiveTab,
    form: ConfigForm,
    show_config_panel: bool,
    status_notice: Option<(String, bool)>,
    bitrate_history: VecDeque<f64>,
    concurrency_history: VecDeque<f64>,
    last_sample_at: Instant,
    task_filter: views::task_list::TaskFilter,
    media_inspect: views::media_lib::MediaInspectState,
}

impl StreamBenchApp {
    pub fn new() -> Self {
        let mut bitrate_history = VecDeque::with_capacity(MAX_HISTORY_POINTS);
        let mut concurrency_history = VecDeque::with_capacity(MAX_HISTORY_POINTS);
        for _ in 0..MAX_HISTORY_POINTS {
            bitrate_history.push_back(0.0);
            concurrency_history.push_back(0.0);
        }

        Self {
            bridge: EngineBridge::new(),
            active_tab: ActiveTab::Dashboard,
            form: ConfigForm::default(),
            show_config_panel: true,
            status_notice: None,
            bitrate_history,
            concurrency_history,
            last_sample_at: Instant::now(),
            task_filter: views::task_list::TaskFilter::default(),
            media_inspect: views::media_lib::MediaInspectState::default(),
        }
    }

    fn pick_media_file(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("选择测试音视频资源")
            .add_filter("音视频文件", &["flv", "mp4", "ts", "mkv", "mov", "m4v", "webm"])
            .add_filter("所有文件", &["*"]);

        if !self.form.media_path.trim().is_empty() {
            if let Some(parent) = PathBuf::from(self.form.media_path.trim()).parent() {
                if parent.exists() {
                    dialog = dialog.set_directory(parent);
                }
            }
        }

        if let Some(path) = dialog.pick_file() {
            self.form.media_path = path.display().to_string();
            self.load_media_source();
        }
    }

    fn load_media_source(&mut self) {
        let path = PathBuf::from(self.form.media_path.trim());
        match SharedMediaSource::load(&path) {
            Ok(src) => {
                let msg = format!(
                    "资源已加载: {} ({} 包, {:.2} MB)",
                    src.info.format_name,
                    src.packet_count(),
                    src.cached_bytes as f64 / (1024.0 * 1024.0)
                );
                self.media_inspect.loaded = Some(src);
                self.media_inspect.last_error = None;
                self.status_notice = Some((msg, false));
            }
            Err(err) => {
                let err_str = err.to_string();
                self.media_inspect.last_error = Some(err_str.clone());
                self.status_notice = Some((err_str, true));
            }
        }
    }

    fn start_bench(&mut self) {
        let cfg = self.form.to_bench_config();
        if cfg.url_template.is_empty() {
            self.status_notice = Some(("请填写有效的推流地址模板".to_string(), true));
            return;
        }
        match self.bridge.start(&cfg) {
            Ok(()) => {
                self.status_notice = Some((
                    format!("已提交 {} 路推流压测任务", cfg.concurrency),
                    false,
                ));
            }
            Err(err) => {
                self.status_notice = Some((format!("启动失败: {err}"), true));
            }
        }
    }

    fn stop_bench(&mut self) {
        self.bridge.stop_all();
        self.status_notice = Some(("已停止全部推流任务".to_string(), false));
    }

    fn show_config_sidebar(&mut self, ui: &mut egui::Ui) {
        let running = self.bridge.is_running();

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("压测任务配置")
                        .size(16.0)
                        .strong()
                        .color(palette::FG0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let badge = if running {
                        egui::RichText::new("● 运行中").color(palette::GREEN)
                    } else {
                        egui::RichText::new("● 就绪").color(palette::FG4)
                    };
                    ui.label(badge);
                });
            });

            ui.separator();
            ui.add_space(4.0);

            // 1. 测试资源
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("1. 测试资源")
                        .strong()
                        .color(palette::YELLOW),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!running, egui::Button::new("🔍 探测").small())
                        .clicked()
                    {
                        self.load_media_source();
                    }
                    if ui
                        .add_enabled(!running, egui::Button::new("📂 选择").small())
                        .clicked()
                    {
                        self.pick_media_file();
                    }
                });
            });
            ui.add_enabled_ui(!running, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.form.media_path)
                        .desired_width(f32::INFINITY)
                        .hint_text("点击「📂 选择」选取任意本地视频..."),
                );
            });

            ui.add_space(10.0);

            // 2. 目标地址模板
            ui.label(
                egui::RichText::new("2. 推流地址模板")
                    .strong()
                    .color(palette::YELLOW),
            );
            ui.add_enabled_ui(!running, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.form.url_template)
                        .desired_width(f32::INFINITY)
                        .hint_text("rtmp://host/app/stream_{index}"),
                );
            });

            ui.add_space(10.0);

            // 3. 并发与阶梯加压
            ui.label(
                egui::RichText::new("3. 并发规模与阶梯加压")
                    .strong()
                    .color(palette::YELLOW),
            );
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal(|ui| {
                    ui.label("并发路数:");
                    ui.add(egui::Slider::new(&mut self.form.concurrency, 1..=100).suffix(" 路"));
                });

                ui.horizontal(|ui| {
                    ui.label("每批启动:");
                    ui.add(
                        egui::DragValue::new(&mut self.form.batch_size)
                            .range(1..=100)
                            .suffix(" 路"),
                    );
                    ui.label("间隔:");
                    ui.add(
                        egui::DragValue::new(&mut self.form.ramp_interval_ms)
                            .range(0..=10_000)
                            .speed(50)
                            .suffix(" ms"),
                    );
                });
            });
            ui.label(
                egui::RichText::new(format!(
                    "预计全部拉起耗时: {:.1} s（避免瞬时并发毛刺）",
                    self.form.estimated_ramp_secs()
                ))
                .small()
                .color(palette::FG4),
            );

            ui.add_space(10.0);

            // 4. 策略与超时
            ui.label(
                egui::RichText::new("4. 运行策略")
                    .strong()
                    .color(palette::YELLOW),
            );
            ui.add_enabled_ui(!running, |ui| {
                ui.checkbox(&mut self.form.loop_media, "无限循环资源（自动重写 PTS/DTS）");
                ui.checkbox(&mut self.form.auto_reconnect, "断流后自动重连（指数退避）");
                if self.form.auto_reconnect {
                    ui.horizontal(|ui| {
                        ui.label("初始间隔:");
                        ui.add(
                            egui::DragValue::new(&mut self.form.reconnect_interval_ms)
                                .range(200..=10_000)
                                .speed(100)
                                .suffix(" ms"),
                        );
                        ui.label("上限次数:");
                        ui.add(
                            egui::DragValue::new(&mut self.form.max_reconnects)
                                .range(0..=999),
                        );
                    });
                    ui.label(
                        egui::RichText::new("退避上限 10s，上限次数 0 表示无限重连")
                            .small()
                            .color(palette::FG4),
                    );
                }
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.form.enable_duration, "定时停止:");
                    ui.add_enabled(
                        self.form.enable_duration,
                        egui::DragValue::new(&mut self.form.duration_secs)
                            .range(5..=86_400)
                            .suffix(" 秒"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("阻塞判定阈值:");
                    ui.add(
                        egui::DragValue::new(&mut self.form.stall_threshold_ms)
                            .range(10..=2_000)
                            .speed(5)
                            .suffix(" ms"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("I/O 超时:");
                    ui.add(
                        egui::DragValue::new(&mut self.form.io_timeout_ms)
                            .range(500..=60_000)
                            .speed(100)
                            .suffix(" ms"),
                    );
                });
            });

            ui.add_space(14.0);
            ui.separator();
            ui.add_space(8.0);

            // 操作按钮区
            ui.columns(2, |cols| {
                let start_btn = egui::Button::new(
                    egui::RichText::new("▶ 开始压测")
                        .strong()
                        .color(palette::BG0_HARD),
                )
                .fill(if running {
                    palette::BG3
                } else {
                    palette::GREEN
                })
                .min_size(egui::vec2(cols[0].available_width(), 34.0));

                if cols[0].add_enabled(!running, start_btn).clicked() {
                    self.start_bench();
                }

                let stop_btn = egui::Button::new(
                    egui::RichText::new("■ 全部停止")
                        .strong()
                        .color(palette::FG0),
                )
                .fill(if running {
                    palette::RED_DIM
                } else {
                    palette::BG2
                })
                .min_size(egui::vec2(cols[1].available_width(), 34.0));

                if cols[1].add_enabled(running, stop_btn).clicked() {
                    self.stop_bench();
                }
            });

            if let Some((msg, is_err)) = &self.status_notice {
                ui.add_space(8.0);
                let color = if *is_err {
                    palette::RED
                } else {
                    palette::AQUA
                };
                ui.label(egui::RichText::new(msg).small().color(color));
            }
        });
    }
}

impl eframe::App for StreamBenchApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let snapshot = self.bridge.snapshot();

        // 按 500ms 节奏采样趋势历史，避免空转耗 CPU
        if self.last_sample_at.elapsed() >= Duration::from_millis(500) {
            self.last_sample_at = Instant::now();
            if self.bitrate_history.len() >= MAX_HISTORY_POINTS {
                self.bitrate_history.pop_front();
            }
            if self.concurrency_history.len() >= MAX_HISTORY_POINTS {
                self.concurrency_history.pop_front();
            }
            self.bitrate_history.push_back(snapshot.total_bitrate_mbps);
            self.concurrency_history
                .push_back((snapshot.publishing_count + snapshot.stalled_count) as f64);
        }

        if self.bridge.is_running() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }

        // 顶部导航栏
        egui::Panel::top("top_nav")
            .frame(
                egui::Frame::new()
                    .fill(palette::BG0_HARD)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .stroke(egui::Stroke::new(1.0, palette::BG2)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("StreamBench")
                            .size(18.0)
                            .strong()
                            .color(palette::ORANGE),
                    );
                    ui.label(
                        egui::RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                            .small()
                            .color(palette::FG4),
                    );
                    ui.separator();

                    ui.toggle_value(&mut self.show_config_panel, "⚙ 配置栏");
                    ui.separator();

                    ui.selectable_value(&mut self.active_tab, ActiveTab::Dashboard, "总览大盘");
                    ui.selectable_value(
                        &mut self.active_tab,
                        ActiveTab::Tasks,
                        format!(
                            "推流任务 ({}/{})",
                            snapshot.publishing_count + snapshot.stalled_count,
                            snapshot.total_tasks
                        ),
                    );
                    ui.selectable_value(&mut self.active_tab, ActiveTab::Waterfall, "建连瀑布图");
                    ui.selectable_value(&mut self.active_tab, ActiveTab::MediaLib, "测试资源");

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let running = self.bridge.is_running();
                        if running {
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("■ 停止")
                                            .strong()
                                            .color(palette::FG0),
                                    )
                                    .fill(palette::RED_DIM),
                                )
                                .clicked()
                            {
                                self.stop_bench();
                            }
                        } else if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("▶ 开始压测")
                                        .strong()
                                        .color(palette::BG0_HARD),
                                )
                                .fill(palette::GREEN),
                            )
                            .clicked()
                        {
                            self.start_bench();
                        }
                    });
                });
            });

        // 左侧可折叠压测配置表单
        if self.show_config_panel {
            egui::Panel::left("config_sidebar")
                .resizable(true)
                .default_size(310.0)
                .size_range(270.0..=420.0)
                .frame(
                    egui::Frame::new()
                        .fill(palette::BG0)
                        .inner_margin(egui::Margin::same(12))
                        .stroke(egui::Stroke::new(1.0, palette::BG2)),
                )
                .show(ui, |ui| {
                    self.show_config_sidebar(ui);
                });
        }

        // 中央主视图区
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette::BG0)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| match self.active_tab {
                ActiveTab::Dashboard => views::dashboard::show(
                    ui,
                    &snapshot,
                    &self.bitrate_history,
                    &self.concurrency_history,
                ),
                ActiveTab::Tasks => {
                    views::task_list::show(ui, &snapshot, &mut self.task_filter)
                }
                ActiveTab::Waterfall => views::waterfall::show(ui, &snapshot),
                ActiveTab::MediaLib => {
                    let mut pick_clicked = false;
                    let mut load_clicked = false;
                    views::media_lib::show(
                        ui,
                        &self.form.media_path,
                        &mut self.media_inspect,
                        &mut pick_clicked,
                        &mut load_clicked,
                    );
                    if pick_clicked {
                        self.pick_media_file();
                    } else if load_clicked {
                        self.load_media_source();
                    }
                }
            });
    }
}
