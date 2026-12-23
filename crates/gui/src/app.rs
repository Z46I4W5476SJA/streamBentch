use crate::bridge::EngineBridge;
use crate::theme::palette;
use crate::views;
use sb_core::{BenchConfig, BenchMode, RampUpConfig, RtspTransport};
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum PullTab {
    #[default]
    Dashboard,
    Tasks,
    Waterfall,
}

/// 推流压测配置表单状态（双向绑定 UI 输入控件）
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
            mode: BenchMode::Push,
            media_path: PathBuf::from(self.media_path.trim()),
            concurrency: self.concurrency.clamp(1, 100),
            url_template: self.url_template.trim().to_string(),
            loop_media: self.loop_media,
            rtsp_transport: RtspTransport::Tcp,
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

/// 拉流压测专属配置表单状态
pub struct PullConfigForm {
    pub url_template: String,
    pub rtsp_transport: RtspTransport,
    pub concurrency: usize,
    pub batch_size: usize,
    pub ramp_interval_ms: u64,
    pub auto_reconnect: bool,
    pub reconnect_interval_ms: u64,
    pub max_reconnects: u32,
    pub enable_duration: bool,
    pub duration_secs: u64,
    pub stall_threshold_ms: u64,
    pub io_timeout_ms: u64,
}

impl Default for PullConfigForm {
    fn default() -> Self {
        Self {
            url_template: "http://127.0.0.1:8080/live/stream_001.flv".to_string(),
            rtsp_transport: RtspTransport::Tcp,
            concurrency: 20,
            batch_size: 5,
            ramp_interval_ms: 300,
            auto_reconnect: true,
            reconnect_interval_ms: 1_000,
            max_reconnects: 0,
            enable_duration: false,
            duration_secs: 300,
            stall_threshold_ms: 300,
            io_timeout_ms: 5_000,
        }
    }
}

impl PullConfigForm {
    fn to_bench_config(&self) -> BenchConfig {
        BenchConfig {
            mode: BenchMode::Pull,
            media_path: PathBuf::new(),
            concurrency: self.concurrency.clamp(1, 300),
            url_template: self.url_template.trim().to_string(),
            loop_media: false,
            rtsp_transport: self.rtsp_transport,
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
            stall_threshold_ms: self.stall_threshold_ms.max(50),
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
    active_mode: BenchMode,
    active_tab: ActiveTab,
    pull_tab: PullTab,
    form: ConfigForm,
    pull_form: PullConfigForm,
    show_config_panel: bool,
    push_notice: Option<(String, bool)>,
    pull_notice: Option<(String, bool)>,
    bitrate_history: VecDeque<f64>,
    concurrency_history: VecDeque<f64>,
    pull_bitrate_history: VecDeque<f64>,
    pull_concurrency_history: VecDeque<f64>,
    pull_max_read_history: VecDeque<f64>,
    last_sample_at: Instant,
    task_filter: views::task_list::TaskFilter,
    pull_task_filter: views::pull_task_list::PullTaskFilter,
    media_inspect: views::media_lib::MediaInspectState,
}

impl StreamBenchApp {
    pub fn new() -> Self {
        let mut bitrate_history = VecDeque::with_capacity(MAX_HISTORY_POINTS);
        let mut concurrency_history = VecDeque::with_capacity(MAX_HISTORY_POINTS);
        let mut pull_bitrate_history = VecDeque::with_capacity(MAX_HISTORY_POINTS);
        let mut pull_concurrency_history = VecDeque::with_capacity(MAX_HISTORY_POINTS);
        let mut pull_max_read_history = VecDeque::with_capacity(MAX_HISTORY_POINTS);
        for _ in 0..MAX_HISTORY_POINTS {
            bitrate_history.push_back(0.0);
            concurrency_history.push_back(0.0);
            pull_bitrate_history.push_back(0.0);
            pull_concurrency_history.push_back(0.0);
            pull_max_read_history.push_back(0.0);
        }

        Self {
            bridge: EngineBridge::new(),
            active_mode: BenchMode::Push,
            active_tab: ActiveTab::Dashboard,
            pull_tab: PullTab::Dashboard,
            form: ConfigForm::default(),
            pull_form: PullConfigForm::default(),
            show_config_panel: true,
            push_notice: None,
            pull_notice: None,
            bitrate_history,
            concurrency_history,
            pull_bitrate_history,
            pull_concurrency_history,
            pull_max_read_history,
            last_sample_at: Instant::now(),
            task_filter: views::task_list::TaskFilter::default(),
            pull_task_filter: views::pull_task_list::PullTaskFilter::default(),
            media_inspect: views::media_lib::MediaInspectState::default(),
        }
    }

    fn reset_histories_for(&mut self, mode: BenchMode) {
        match mode {
            BenchMode::Push => {
                for v in &mut self.bitrate_history {
                    *v = 0.0;
                }
                for v in &mut self.concurrency_history {
                    *v = 0.0;
                }
            }
            BenchMode::Pull => {
                for v in &mut self.pull_bitrate_history {
                    *v = 0.0;
                }
                for v in &mut self.pull_concurrency_history {
                    *v = 0.0;
                }
                for v in &mut self.pull_max_read_history {
                    *v = 0.0;
                }
            }
        }
    }

    fn set_notice(&mut self, mode: BenchMode, msg: String, is_err: bool) {
        match mode {
            BenchMode::Push => self.push_notice = Some((msg, is_err)),
            BenchMode::Pull => self.pull_notice = Some((msg, is_err)),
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
                self.set_notice(BenchMode::Push, msg, false);
            }
            Err(err) => {
                let err_str = err.to_string();
                self.media_inspect.last_error = Some(err_str.clone());
                self.set_notice(BenchMode::Push, err_str, true);
            }
        }
    }

    fn start_bench(&mut self) {
        let mode = self.active_mode;
        let (cfg, label) = match mode {
            BenchMode::Push => (self.form.to_bench_config(), "推流"),
            BenchMode::Pull => (self.pull_form.to_bench_config(), "拉流"),
        };
        if cfg.url_template.is_empty() {
            self.set_notice(mode, format!("请填写有效的{label}地址模板"), true);
            return;
        }
        self.reset_histories_for(mode);
        match self.bridge.start(&cfg) {
            Ok(()) => {
                self.set_notice(
                    mode,
                    format!("已提交 {} 路{label}压测任务", cfg.concurrency),
                    false,
                );
            }
            Err(err) => {
                self.set_notice(mode, format!("启动失败: {err}"), true);
            }
        }
    }

    fn stop_bench(&mut self) {
        let mode = self.active_mode;
        self.bridge.stop(mode);
        let label = match mode {
            BenchMode::Push => "推流",
            BenchMode::Pull => "拉流",
        };
        self.set_notice(mode, format!("已停止全部{label}任务"), false);
    }

    fn show_pull_config_sidebar(&mut self, ui: &mut egui::Ui) {
        let running = self.bridge.is_running(BenchMode::Pull);

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("拉流压测配置")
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

            // 1. 直播拉流地址模板
            ui.label(
                egui::RichText::new("1. 直播拉流地址 (RTMP / HTTP-FLV / RTSP)")
                    .strong()
                    .color(palette::YELLOW),
            );
            ui.add_enabled_ui(!running, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.pull_form.url_template)
                        .desired_width(f32::INFINITY)
                        .hint_text("固定地址(1推N拉) 或含 {index} 模板"),
                );
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("模板:").small().color(palette::FG4));
                    if ui.small_button("HTTP-FLV").clicked() {
                        self.pull_form.url_template =
                            "http://127.0.0.1:8080/live/stream_001.flv".to_string();
                    }
                    if ui.small_button("RTMP").clicked() {
                        self.pull_form.url_template =
                            "rtmp://127.0.0.1:1935/live/stream_001".to_string();
                    }
                    if ui.small_button("RTSP").clicked() {
                        self.pull_form.url_template =
                            "rtsp://127.0.0.1:554/live/stream_001".to_string();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("RTSP 传输:");
                    ui.selectable_value(
                        &mut self.pull_form.rtsp_transport,
                        RtspTransport::Tcp,
                        "TCP (推荐)",
                    );
                    ui.selectable_value(
                        &mut self.pull_form.rtsp_transport,
                        RtspTransport::Udp,
                        "UDP",
                    );
                });
            });
            ui.label(
                egui::RichText::new("支持 {index} 占位符；不含占位符则全部路数并发拉同一条流（1推N拉）")
                    .small()
                    .color(palette::FG4),
            );

            ui.add_space(10.0);

            // 2. 并发规模与阶梯加压
            ui.label(
                egui::RichText::new("2. 并发规模与阶梯加压")
                    .strong()
                    .color(palette::YELLOW),
            );
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal(|ui| {
                    ui.label("并发路数:");
                    ui.add(
                        egui::Slider::new(&mut self.pull_form.concurrency, 1..=300).suffix(" 路"),
                    );
                });

                ui.horizontal(|ui| {
                    ui.label("每批启动:");
                    ui.add(
                        egui::DragValue::new(&mut self.pull_form.batch_size)
                            .range(1..=100)
                            .suffix(" 路"),
                    );
                    ui.label("间隔:");
                    ui.add(
                        egui::DragValue::new(&mut self.pull_form.ramp_interval_ms)
                            .range(0..=10_000)
                            .speed(50)
                            .suffix(" ms"),
                    );
                });
            });
            ui.label(
                egui::RichText::new(format!(
                    "预计全部拉起耗时: {:.1} s（零解码模式，不占解码 CPU）",
                    self.pull_form.estimated_ramp_secs()
                ))
                .small()
                .color(palette::FG4),
            );

            ui.add_space(10.0);

            // 3. 阻塞检测与重连策略
            ui.label(
                egui::RichText::new("3. 阻塞检测与运行策略")
                    .strong()
                    .color(palette::YELLOW),
            );
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal(|ui| {
                    ui.label("阻塞判定阈值:");
                    ui.add(
                        egui::DragValue::new(&mut self.pull_form.stall_threshold_ms)
                            .range(50..=5_000)
                            .speed(10)
                            .suffix(" ms"),
                    );
                });
                ui.label(
                    egui::RichText::new("单次读包或视频帧间隔超过此阈值即记为阻塞")
                        .small()
                        .color(palette::FG4),
                );
                ui.horizontal(|ui| {
                    ui.label("读流超时:");
                    ui.add(
                        egui::DragValue::new(&mut self.pull_form.io_timeout_ms)
                            .range(500..=60_000)
                            .speed(100)
                            .suffix(" ms"),
                    );
                });
                ui.checkbox(&mut self.pull_form.auto_reconnect, "断流后自动重连（指数退避）");
                if self.pull_form.auto_reconnect {
                    ui.horizontal(|ui| {
                        ui.label("初始间隔:");
                        ui.add(
                            egui::DragValue::new(&mut self.pull_form.reconnect_interval_ms)
                                .range(200..=10_000)
                                .speed(100)
                                .suffix(" ms"),
                        );
                        ui.label("上限次数:");
                        ui.add(
                            egui::DragValue::new(&mut self.pull_form.max_reconnects)
                                .range(0..=999),
                        );
                    });
                }
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.pull_form.enable_duration, "定时停止:");
                    ui.add_enabled(
                        self.pull_form.enable_duration,
                        egui::DragValue::new(&mut self.pull_form.duration_secs)
                            .range(5..=86_400)
                            .suffix(" 秒"),
                    );
                });
            });

            ui.add_space(14.0);
            ui.separator();
            ui.add_space(8.0);

            ui.columns(2, |cols| {
                let start_btn = egui::Button::new(
                    egui::RichText::new("▶ 开始拉流")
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

            if let Some((msg, is_err)) = &self.pull_notice {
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

    fn show_config_sidebar(&mut self, ui: &mut egui::Ui) {
        let running = self.bridge.is_running(BenchMode::Push);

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

            if let Some((msg, is_err)) = &self.push_notice {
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
        let push_running = self.bridge.is_running(BenchMode::Push);
        let pull_running = self.bridge.is_running(BenchMode::Pull);

        let push_snapshot = self.bridge.snapshot(BenchMode::Push);
        let pull_snapshot = self.bridge.snapshot(BenchMode::Pull);

        // 按 500ms 节奏分别为推流与拉流采样趋势历史，切换模式不丢失曲线
        if self.last_sample_at.elapsed() >= Duration::from_millis(500) {
            self.last_sample_at = Instant::now();
            if push_running || self.active_mode == BenchMode::Push {
                if self.bitrate_history.len() >= MAX_HISTORY_POINTS {
                    self.bitrate_history.pop_front();
                }
                if self.concurrency_history.len() >= MAX_HISTORY_POINTS {
                    self.concurrency_history.pop_front();
                }
                self.bitrate_history
                    .push_back(push_snapshot.total_bitrate_mbps);
                self.concurrency_history.push_back(
                    (push_snapshot.publishing_count + push_snapshot.stalled_count) as f64,
                );
            }
            if pull_running || self.active_mode == BenchMode::Pull {
                if self.pull_bitrate_history.len() >= MAX_HISTORY_POINTS {
                    self.pull_bitrate_history.pop_front();
                }
                if self.pull_concurrency_history.len() >= MAX_HISTORY_POINTS {
                    self.pull_concurrency_history.pop_front();
                }
                if self.pull_max_read_history.len() >= MAX_HISTORY_POINTS {
                    self.pull_max_read_history.pop_front();
                }
                self.pull_bitrate_history
                    .push_back(pull_snapshot.total_bitrate_mbps);
                self.pull_concurrency_history.push_back(
                    (pull_snapshot.publishing_count + pull_snapshot.stalled_count) as f64,
                );
                self.pull_max_read_history
                    .push_back(pull_snapshot.global_latency_max_ms);
            }
        }

        if self.bridge.any_running() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }

        let running = match self.active_mode {
            BenchMode::Push => push_running,
            BenchMode::Pull => pull_running,
        };
        let snapshot = match self.active_mode {
            BenchMode::Push => &push_snapshot,
            BenchMode::Pull => &pull_snapshot,
        };

        // 顶部导航栏（一级模式切换 + 各自独立的菜单 Tab）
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

                    // 一级模式切换：推流与拉流引擎完全独立，支持边推边拉、随时自由切换
                    let push_label = if push_running {
                        format!(
                            "📤 推流压测 ({}/{})",
                            push_snapshot.publishing_count + push_snapshot.stalled_count,
                            push_snapshot.total_tasks
                        )
                    } else {
                        "📤 推流压测".to_string()
                    };
                    let pull_label = if pull_running {
                        format!(
                            "📥 拉流压测 ({}/{})",
                            pull_snapshot.publishing_count + pull_snapshot.stalled_count,
                            pull_snapshot.total_tasks
                        )
                    } else {
                        "📥 拉流压测".to_string()
                    };
                    ui.selectable_value(
                        &mut self.active_mode,
                        BenchMode::Push,
                        egui::RichText::new(push_label).strong().color(if push_running {
                            palette::GREEN
                        } else {
                            palette::FG1
                        }),
                    );
                    ui.selectable_value(
                        &mut self.active_mode,
                        BenchMode::Pull,
                        egui::RichText::new(pull_label).strong().color(if pull_running {
                            palette::AQUA
                        } else {
                            palette::FG1
                        }),
                    );
                    ui.separator();

                    ui.toggle_value(&mut self.show_config_panel, "⚙ 配置栏");
                    ui.separator();

                    // 推流与拉流各自拥有独立菜单 Tab
                    match self.active_mode {
                        BenchMode::Push => {
                            ui.selectable_value(
                                &mut self.active_tab,
                                ActiveTab::Dashboard,
                                "总览大盘",
                            );
                            ui.selectable_value(
                                &mut self.active_tab,
                                ActiveTab::Tasks,
                                format!(
                                    "推流任务 ({}/{})",
                                    snapshot.publishing_count + snapshot.stalled_count,
                                    snapshot.total_tasks
                                ),
                            );
                            ui.selectable_value(
                                &mut self.active_tab,
                                ActiveTab::Waterfall,
                                "建连瀑布图",
                            );
                            ui.selectable_value(
                                &mut self.active_tab,
                                ActiveTab::MediaLib,
                                "测试资源",
                            );
                        }
                        BenchMode::Pull => {
                            ui.selectable_value(
                                &mut self.pull_tab,
                                PullTab::Dashboard,
                                "总览大盘",
                            );
                            ui.selectable_value(
                                &mut self.pull_tab,
                                PullTab::Tasks,
                                format!(
                                    "拉流任务 ({}/{})",
                                    snapshot.publishing_count + snapshot.stalled_count,
                                    snapshot.total_tasks
                                ),
                            );
                            ui.selectable_value(
                                &mut self.pull_tab,
                                PullTab::Waterfall,
                                "起播瀑布图",
                            );
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                        } else {
                            let start_label = match self.active_mode {
                                BenchMode::Push => "▶ 开始推流",
                                BenchMode::Pull => "▶ 开始拉流",
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(start_label)
                                            .strong()
                                            .color(palette::BG0_HARD),
                                    )
                                    .fill(palette::GREEN),
                                )
                                .clicked()
                            {
                                self.start_bench();
                            }
                        }
                    });
                });
            });

        // 左侧可折叠压测配置表单（推流 / 拉流各自独立）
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
                .show(ui, |ui| match self.active_mode {
                    BenchMode::Push => self.show_config_sidebar(ui),
                    BenchMode::Pull => self.show_pull_config_sidebar(ui),
                });
        }

        // 中央主视图区（推流视图与拉流视图完全独立）
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette::BG0)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| match self.active_mode {
                BenchMode::Push => match self.active_tab {
                    ActiveTab::Dashboard => views::dashboard::show(
                        ui,
                        snapshot,
                        &self.bitrate_history,
                        &self.concurrency_history,
                    ),
                    ActiveTab::Tasks => views::task_list::show(
                        ui,
                        snapshot,
                        &mut self.task_filter,
                        self.form.stall_threshold_ms as f64,
                    ),
                    ActiveTab::Waterfall => views::waterfall::show(ui, snapshot),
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
                },
                BenchMode::Pull => match self.pull_tab {
                    PullTab::Dashboard => views::pull_dashboard::show(
                        ui,
                        snapshot,
                        &self.pull_bitrate_history,
                        &self.pull_max_read_history,
                        self.pull_form.stall_threshold_ms as f64,
                    ),
                    PullTab::Tasks => views::pull_task_list::show(
                        ui,
                        snapshot,
                        &mut self.pull_task_filter,
                        self.pull_form.stall_threshold_ms as f64,
                    ),
                    PullTab::Waterfall => views::pull_waterfall::show(ui, snapshot),
                },
            });
    }
}
