use crate::aggregator::MetricsAggregator;
use crate::scheduler::RampUpScheduler;
use crate::sys_monitor::SystemMonitor;
use crossbeam_channel::{RecvTimeoutError, unbounded};
use sb_core::{
    BenchConfig, BenchError, BenchMode, DashboardSnapshot, PublishHandle, Publisher,
    PublisherEvent, Result, StreamTarget,
};
use sb_media_source::SharedMediaSource;
use sb_publisher_ffmpeg::FfmpegPublisher;
use sb_puller_ffmpeg::FfmpegPuller;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// 压测核心引擎：统一管理最多 100 路推流任务的生命周期、阶梯加压与实时指标聚合
pub struct BenchEngine {
    aggregator: Arc<RwLock<MetricsAggregator>>,
    handles: Vec<PublishHandle>,
    global_cancel: Arc<AtomicBool>,
}

impl BenchEngine {
    pub fn new() -> Self {
        Self {
            aggregator: Arc::new(RwLock::new(MetricsAggregator::new())),
            handles: Vec::new(),
            global_cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_active(&self) -> bool {
        !self.handles.is_empty() && !self.global_cancel.load(Ordering::SeqCst)
    }

    pub fn start(&mut self, config: &BenchConfig) -> Result<()> {
        let max_concurrency = match config.mode {
            BenchMode::Push => 100,
            BenchMode::Pull => 300,
        };
        if config.concurrency == 0 || config.concurrency > max_concurrency {
            return Err(BenchError::InvalidConfig(format!(
                "并发路数需在 1..={max_concurrency} 之间，当前为 {}",
                config.concurrency
            )));
        }

        // 先停止旧会话
        self.stop_all();

        // 1. 推流模式：一次性解封装测试素材到共享只读内存；拉流模式无需本地素材
        let source = match config.mode {
            BenchMode::Push => Some(SharedMediaSource::load(&config.media_path)?),
            BenchMode::Pull => None,
        };

        let global_cancel = Arc::new(AtomicBool::new(false));
        self.global_cancel = global_cancel.clone();

        {
            let mut agg = self.aggregator.write().expect("aggregator lock poisoned");
            agg.clear();
            agg.set_mode(config.mode);
            agg.set_stall_threshold_ms(config.stall_threshold_ms);
            for i in 1..=config.concurrency {
                let url = config.url_template.replace("{index}", &format!("{i:03}"));
                agg.register_stream(i as u32, url);
            }
        }

        // 2. 启动事件聚合 + 本机资源监控线程
        let (event_tx, event_rx) = unbounded::<PublisherEvent>();
        let agg_for_loop = self.aggregator.clone();
        let cancel_for_loop = global_cancel.clone();

        std::thread::Builder::new()
            .name("sb-metrics-agg".to_string())
            .spawn(move || {
                let mut sys_monitor = SystemMonitor::new();
                let mut last_sys_sample = Instant::now();
                loop {
                    match event_rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(ev) => {
                            let mut agg = agg_for_loop.write().expect("aggregator lock poisoned");
                            agg.apply_event(ev);
                            // 批量把队列中剩余事件一次性排空，降低锁竞争
                            while let Ok(more) = event_rx.try_recv() {
                                agg.apply_event(more);
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            if cancel_for_loop.load(Ordering::SeqCst) {
                                break;
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }

                    if last_sys_sample.elapsed() >= Duration::from_millis(500) {
                        last_sys_sample = Instant::now();
                        let snap = sys_monitor.sample();
                        let mut agg = agg_for_loop.write().expect("aggregator lock poisoned");
                        agg.update_system(snap);
                    }
                }
            })
            .map_err(|e| BenchError::Publisher(format!("创建聚合线程失败: {e}")))?;

        // 3. 按阶梯加压策略为每路启动独立推流/拉流线程
        let scheduler = RampUpScheduler::new(config.ramp_up.clone());
        let mode = config.mode;
        let loop_media = config.loop_media;
        let rtsp_transport = config.rtsp_transport;
        let auto_reconnect = config.auto_reconnect;
        let reconnect_base_ms = config.reconnect_interval_ms.max(200);
        let max_reconnects = config.max_reconnects;
        let io_timeout_ms = config.io_timeout_ms;

        for idx in 0..config.concurrency {
            let stream_id = (idx + 1) as u32;
            let url = config
                .url_template
                .replace("{index}", &format!("{stream_id:03}"));
            let start_delay = scheduler.start_delay_for(idx);

            let handle = PublishHandle::new();
            self.handles.push(handle.clone());

            let source_clone = source.clone();
            let tx_clone = event_tx.clone();
            let agg_clone = self.aggregator.clone();
            let global_cancel_clone = global_cancel.clone();
            let thread_name = match mode {
                BenchMode::Push => format!("sb-pub-{stream_id:03}"),
                BenchMode::Pull => format!("sb-pull-{stream_id:03}"),
            };

            std::thread::Builder::new()
                .name(thread_name)
                .spawn(move || {
                    // 阶梯延迟等待（可随时中断）
                    if !wait_interruptible(start_delay, &handle, &global_cancel_clone) {
                        return;
                    }

                    let worker: Box<dyn Publisher> = match mode {
                        BenchMode::Push => Box::new(FfmpegPublisher::new(
                            source_clone.expect("push mode requires media source"),
                            loop_media,
                            io_timeout_ms,
                        )),
                        BenchMode::Pull => {
                            Box::new(FfmpegPuller::new(io_timeout_ms, rtsp_transport))
                        }
                    };
                    let mut consecutive_failures: u32 = 0;

                    loop {
                        if handle.is_cancelled() || global_cancel_clone.load(Ordering::SeqCst) {
                            break;
                        }

                        {
                            let mut agg = agg_clone.write().expect("aggregator lock poisoned");
                            agg.mark_connecting(stream_id);
                        }

                        let target = StreamTarget {
                            id: stream_id,
                            url: url.clone(),
                            format: None,
                        };
                        let tx_cb = tx_clone.clone();
                        let started_ok = Arc::new(AtomicBool::new(false));
                        let started_ok_cb = started_ok.clone();
                        let run_res = worker.run(
                            target,
                            handle.clone(),
                            Box::new(move |ev| {
                                if matches!(ev, PublisherEvent::PublishStarted { .. }) {
                                    started_ok_cb.store(true, Ordering::Relaxed);
                                }
                                let _ = tx_cb.send(ev);
                            }),
                        );

                        if handle.is_cancelled() || global_cancel_clone.load(Ordering::SeqCst) {
                            break;
                        }

                        match run_res {
                            Ok(()) => break,
                            Err(err) => {
                                warn!(stream_id, ?mode, error = %err, "单路任务异常退出");
                                if !auto_reconnect {
                                    break;
                                }

                                // 若本次曾成功推流后再断流，重置退避计数；否则累计连续失败次数
                                if started_ok.load(Ordering::Relaxed) {
                                    consecutive_failures = 1;
                                } else {
                                    consecutive_failures = consecutive_failures.saturating_add(1);
                                }

                                if max_reconnects > 0 && consecutive_failures > max_reconnects {
                                    let mut agg =
                                        agg_clone.write().expect("aggregator lock poisoned");
                                    agg.mark_reconnect_exhausted(stream_id, max_reconnects);
                                    break;
                                }

                                // 指数退避：base * 2^(attempt-1)，上限 10s
                                let shift = (consecutive_failures - 1).min(4);
                                let delay_ms = (reconnect_base_ms << shift).min(10_000);

                                {
                                    let mut agg =
                                        agg_clone.write().expect("aggregator lock poisoned");
                                    agg.mark_reconnecting(stream_id, consecutive_failures, delay_ms);
                                }
                                if !wait_interruptible(
                                    Duration::from_millis(delay_ms),
                                    &handle,
                                    &global_cancel_clone,
                                ) {
                                    break;
                                }
                            }
                        }
                    }
                })
                .map_err(|e| BenchError::Publisher(format!("创建推流线程失败: {e}")))?;
        }

        // 4. 如设置了定时停止，启动倒计时看门狗线程
        if let Some(duration) = config.duration {
            let handles_clone = self.handles.clone();
            let cancel_clone = global_cancel.clone();
            std::thread::Builder::new()
                .name("sb-duration-guard".to_string())
                .spawn(move || {
                    let deadline = Instant::now() + duration;
                    while Instant::now() < deadline {
                        if cancel_clone.load(Ordering::SeqCst) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    info!(?duration, "达到预定压测时长，自动停止全部推流");
                    cancel_clone.store(true, Ordering::SeqCst);
                    for h in &handles_clone {
                        h.cancel();
                    }
                })
                .ok();
        }

        info!(
            concurrency = config.concurrency,
            media = %config.media_path.display(),
            "压测任务已启动"
        );
        Ok(())
    }

    pub fn stop_all(&mut self) {
        self.global_cancel.store(true, Ordering::SeqCst);
        for handle in &self.handles {
            handle.cancel();
        }
        self.handles.clear();
    }

    pub fn snapshot(&self) -> DashboardSnapshot {
        self.aggregator
            .write()
            .expect("aggregator lock poisoned")
            .snapshot()
    }
}

impl Default for BenchEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BenchEngine {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn wait_interruptible(
    duration: Duration,
    handle: &PublishHandle,
    global_cancel: &AtomicBool,
) -> bool {
    if duration.is_zero() {
        return !handle.is_cancelled() && !global_cancel.load(Ordering::SeqCst);
    }
    let deadline = Instant::now() + duration;
    loop {
        if handle.is_cancelled() || global_cancel.load(Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(25)));
    }
}
