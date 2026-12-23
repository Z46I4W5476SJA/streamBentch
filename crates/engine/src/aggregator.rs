use crate::sys_monitor::SystemSnapshot;
use sb_core::{
    BenchLogEntry, BenchMode, ConnectionTiming, DashboardSnapshot, LogLevel, MediaMetrics,
    ProtocolStage, PublisherEvent, StreamMetrics, StreamState,
};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BITRATE_WINDOW: Duration = Duration::from_secs(2);
const MAX_LATENCY_SAMPLES: usize = 256;
const MAX_RECENT_LOGS: usize = 120;
const WARMUP_SECS: f64 = 2.0;

/// 生成精确到毫秒的本地时间字符串（HH:MM:SS.mmm）
pub fn format_now_hms_ms() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();

    #[cfg(unix)]
    {
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const i8,
        }
        unsafe extern "C" {
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        let secs_i64 = total_secs as i64;
        let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
        let ptr = unsafe { localtime_r(&secs_i64, tm.as_mut_ptr()) };
        if !ptr.is_null() {
            let tm = unsafe { tm.assume_init() };
            return format!(
                "{:02}:{:02}:{:02}.{:03}",
                tm.tm_hour, tm.tm_min, tm.tm_sec, millis
            );
        }
    }

    let secs_in_day = total_secs % 86_400;
    let h = secs_in_day / 3600;
    let m = (secs_in_day % 3600) / 60;
    let s = secs_in_day % 60;
    format!("{h:02}:{m:02}:{s:02}.{millis:03}")
}

#[derive(Debug)]
struct StreamTracker {
    metrics: StreamMetrics,
    started_at: Option<Instant>,
    /// 本轮连续推流发出的有效载荷字节数（重连成功后归零，确保平均码率分子分母口径一致）
    session_bytes_sent: u64,
    /// 当前这一轮连续推流的起点（断流/停止时置 None 冻结时长，重连成功时重置）
    session_started_instant: Option<Instant>,
    /// (墙钟采样点, 载荷字节数, 当前累计媒体时间 us)
    recent_samples: VecDeque<(Instant, u64, u64)>,
    /// 最近 256 帧写入/读取耗时（微秒）
    recent_write_us: VecDeque<u64>,
    /// 拉流：最近 256 个相邻视频包到达间隔（微秒）
    recent_video_gap_us: VecDeque<u64>,
    /// 拉流：最近 2 秒内收到的视频帧时间戳（计算 FPS）
    recent_video_frames: VecDeque<Instant>,
    /// 拉流：最近一次收到任意音视频包的墙钟时间（用于无包死等实时阻塞检测）
    last_packet_at: Option<Instant>,
    /// 拉流：历史最大媒体时间（微秒，单调不减，避免 B 帧 PTS 乱序导致倍速倒退抖动）
    pull_max_media_time_us: u64,
    /// 拉流：稳定期相对落后的参考基准
    pull_lag_ref: Option<(Instant, u64)>,
    /// 慢吐/落后条件连续成立的起点（防单批包到达瞬间 1ms 锯齿误报）
    slow_condition_since: Option<Instant>,
}

impl StreamTracker {
    fn new(stream_id: u32, url: String) -> Self {
        Self {
            metrics: StreamMetrics {
                stream_id,
                url,
                state: StreamState::Created,
                timing: ConnectionTiming::default(),
                media: MediaMetrics::default(),
                session_started_at: None,
                session_ended_at: None,
                continuous_duration_secs: 0.0,
                failure_count: 0,
                reconnect_count: 0,
                last_failed_at: None,
                last_error: None,
            },
            started_at: None,
            session_bytes_sent: 0,
            session_started_instant: None,
            recent_samples: VecDeque::with_capacity(256),
            recent_write_us: VecDeque::with_capacity(MAX_LATENCY_SAMPLES),
            recent_video_gap_us: VecDeque::with_capacity(MAX_LATENCY_SAMPLES),
            recent_video_frames: VecDeque::with_capacity(128),
            last_packet_at: None,
            pull_max_media_time_us: 0,
            pull_lag_ref: None,
            slow_condition_since: None,
        }
    }

    fn freeze_continuous_session(&mut self, now: Instant, end_ts: String) {
        if let Some(start) = self.session_started_instant.take() {
            self.metrics.continuous_duration_secs =
                now.saturating_duration_since(start).as_secs_f64();
            self.metrics.session_ended_at = Some(end_ts);
        }
        // 断流或停止时，同步冻结平均码率，避免停止后分母时间继续增长导致数值不断下滑
        if let Some(start) = self.started_at.take() {
            let elapsed = now.saturating_duration_since(start).as_secs_f64().max(0.1);
            self.metrics.media.average_bitrate_kbps =
                (self.session_bytes_sent as f64 * 8.0) / (elapsed * 1000.0);
        }
    }

    fn reset_active_window(&mut self) {
        self.recent_samples.clear();
        self.recent_video_frames.clear();
        self.last_packet_at = None;
        self.pull_max_media_time_us = 0;
        self.pull_lag_ref = None;
        self.slow_condition_since = None;
        self.metrics.media.current_bitrate_kbps = 0.0;
        self.metrics.media.push_speed = 0.0;
        self.metrics.media.pacing_lag_ms = 0.0;
        self.metrics.media.video_fps = 0.0;
    }

    fn record_packet(
        &mut self,
        now: Instant,
        is_video: bool,
        is_keyframe: bool,
        bytes: u64,
        write_us: u64,
        media_time_us: u64,
        pacing_lag_us: u64,
        stall_threshold_us: u64,
    ) {
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }

        if is_video {
            self.metrics.media.video_frames_sent += 1;
        } else {
            self.metrics.media.audio_frames_sent += 1;
        }
        if is_keyframe {
            self.metrics.media.keyframes_sent += 1;
        }
        self.metrics.media.media_bytes_sent += bytes;
        self.session_bytes_sent += bytes;
        self.metrics.media.pacing_lag_ms = pacing_lag_us as f64 / 1000.0;

        if write_us > stall_threshold_us {
            self.metrics.media.write_stall_count += 1;
        }

        self.recent_samples.push_back((now, bytes, media_time_us));
        self.prune_window(now);

        if self.recent_write_us.len() >= MAX_LATENCY_SAMPLES {
            self.recent_write_us.pop_front();
        }
        self.recent_write_us.push_back(write_us);
    }

    #[allow(clippy::too_many_arguments)]
    fn record_pull_packet(
        &mut self,
        now: Instant,
        is_video: bool,
        is_keyframe: bool,
        bytes: u64,
        read_us: u64,
        media_time_us: Option<u64>,
        video_gap_us: Option<u64>,
        pts_jumped: bool,
        av_sync_drift_us: Option<u64>,
        stall_threshold_us: u64,
    ) {
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        self.last_packet_at = Some(now);

        if is_video {
            self.metrics.media.video_frames_sent += 1;
            self.recent_video_frames.push_back(now);
        } else {
            self.metrics.media.audio_frames_sent += 1;
        }
        if is_keyframe {
            self.metrics.media.keyframes_sent += 1;
        }
        if pts_jumped {
            self.metrics.media.pts_jump_count += 1;
        }
        if let Some(drift) = av_sync_drift_us {
            self.metrics.media.av_sync_drift_ms = drift as f64 / 1000.0;
        }

        self.metrics.media.media_bytes_sent += bytes;
        self.session_bytes_sent += bytes;

        let effective_stall_us = video_gap_us.unwrap_or(0).max(read_us);
        if effective_stall_us > stall_threshold_us {
            self.metrics.media.write_stall_count += 1;
            self.metrics.media.read_stall_total_ms += effective_stall_us as f64 / 1000.0;
        }

        // 使用单调不减的媒体进度，避免 B 帧 PTS 乱序导致 push_speed 在同一毫秒内来回抖动
        let mt = match media_time_us {
            Some(v) => {
                if v > self.pull_max_media_time_us {
                    self.pull_max_media_time_us = v;
                }
                self.pull_max_media_time_us
            }
            None => self.pull_max_media_time_us,
        };

        // 起播预热 1.5s 后建立稳定期基准，避免 GOP Cache 瞬间追帧干扰接收落后计算
        if let Some(start) = self.started_at {
            if now.saturating_duration_since(start).as_secs_f64() >= 1.5 {
                let (ref_wall, ref_media) = *self.pull_lag_ref.get_or_insert((now, mt));
                let wall_delta = now.saturating_duration_since(ref_wall).as_micros() as u64;
                let media_delta = mt.saturating_sub(ref_media);
                let lag_us = wall_delta.saturating_sub(media_delta);
                self.metrics.media.pacing_lag_ms = lag_us as f64 / 1000.0;
                // 若拉流追平或超前实时进度，前移基准点
                if media_delta > wall_delta {
                    self.pull_lag_ref = Some((now, mt));
                    self.metrics.media.pacing_lag_ms = 0.0;
                }
            }
        }

        self.recent_samples.push_back((now, bytes, mt));
        self.prune_window(now);

        if self.recent_write_us.len() >= MAX_LATENCY_SAMPLES {
            self.recent_write_us.pop_front();
        }
        self.recent_write_us.push_back(read_us);

        if let Some(gap) = video_gap_us {
            if self.recent_video_gap_us.len() >= MAX_LATENCY_SAMPLES {
                self.recent_video_gap_us.pop_front();
            }
            self.recent_video_gap_us.push_back(gap);
        }
    }

    fn prune_window(&mut self, now: Instant) {
        while let Some(&(ts, _, _)) = self.recent_samples.front() {
            if now.saturating_duration_since(ts) > BITRATE_WINDOW {
                self.recent_samples.pop_front();
            } else {
                break;
            }
        }
        while let Some(&ts) = self.recent_video_frames.front() {
            if now.saturating_duration_since(ts) > BITRATE_WINDOW {
                self.recent_video_frames.pop_front();
            } else {
                break;
            }
        }
    }

    /// 计算瞬时指标并在状态发生边沿切换时返回提示信息
    fn evaluate_backpressure(
        &mut self,
        now: Instant,
        mode: BenchMode,
        stall_threshold_us: u64,
    ) -> Option<(LogLevel, String)> {
        self.prune_window(now);

        // 实时刷新当前连续推流时长（仅在连续推流进行中累加）
        if let Some(session_start) = self.session_started_instant {
            if matches!(
                self.metrics.state,
                StreamState::Publishing | StreamState::Stalled
            ) {
                self.metrics.continuous_duration_secs =
                    now.saturating_duration_since(session_start).as_secs_f64();
            }
        }

        let win_bytes: u64 = self.recent_samples.iter().map(|(_, b, _)| *b).sum();
        let win_wall_secs = self
            .recent_samples
            .front()
            .map(|(first, _, _)| now.saturating_duration_since(*first).as_secs_f64())
            .unwrap_or(0.0);

        // 1. 实时滑动窗口码率 (kbps)：分母采用 [now-2s, now] 窗口的真实物理宽度 min(session_elapsed, 2.0s)
        let session_elapsed = self
            .started_at
            .map(|s| now.saturating_duration_since(s).as_secs_f64())
            .unwrap_or(win_wall_secs);
        let denom_secs = session_elapsed
            .min(BITRATE_WINDOW.as_secs_f64())
            .max(0.5);
        self.metrics.media.current_bitrate_kbps = if win_bytes == 0 {
            0.0
        } else {
            (win_bytes as f64 * 8.0) / (denom_secs * 1000.0)
        };

        // 2. 推流倍速 (push_speed = Δmedia_time / Δwall_time，分子分母严格对齐首尾帧端点)
        if let (Some(first), Some(last)) = (
            self.recent_samples.front(),
            self.recent_samples.back(),
        ) {
            let span_wall_secs = last.0.saturating_duration_since(first.0).as_secs_f64();
            if self.recent_samples.len() >= 2 && span_wall_secs >= 0.25 {
                let delta_media_secs = last.2.saturating_sub(first.2) as f64 / 1_000_000.0;
                self.metrics.media.push_speed =
                    (delta_media_secs / span_wall_secs).clamp(0.0, 10.0);
            } else if matches!(
                self.metrics.state,
                StreamState::Publishing | StreamState::Stalled
            ) {
                self.metrics.media.push_speed = 1.0;
            } else {
                self.metrics.media.push_speed = 0.0;
            }
        } else if matches!(
            self.metrics.state,
            StreamState::Publishing | StreamState::Stalled
        ) {
            self.metrics.media.push_speed = 1.0;
        } else {
            self.metrics.media.push_speed = 0.0;
        }

        // 3. 平均码率 (kbps)：仅在活跃推流状态下实时更新，分子分母均为本轮连续推流口径
        if matches!(
            self.metrics.state,
            StreamState::Publishing | StreamState::Stalled
        ) {
            if let Some(start) = self.started_at {
                let elapsed = now.saturating_duration_since(start).as_secs_f64().max(0.1);
                self.metrics.media.average_bitrate_kbps =
                    (self.session_bytes_sent as f64 * 8.0) / (elapsed * 1000.0);
            }
        }

        // 4. 写入/读取耗时 P95 / P99 / Max（近 256 帧）
        if !self.recent_write_us.is_empty() {
            let mut sorted: Vec<u64> = self.recent_write_us.iter().copied().collect();
            sorted.sort_unstable();
            let p95_idx = ((sorted.len() as f64 * 0.95) as usize).min(sorted.len() - 1);
            let p99_idx = ((sorted.len() as f64 * 0.99) as usize).min(sorted.len() - 1);
            self.metrics.media.write_latency_p95_ms = sorted[p95_idx] as f64 / 1000.0;
            self.metrics.media.write_latency_p99_ms = sorted[p99_idx] as f64 / 1000.0;
            self.metrics.media.write_max_ms = *sorted.last().unwrap() as f64 / 1000.0;
        }

        if mode == BenchMode::Pull {
            self.metrics.media.video_fps = if self.recent_video_frames.is_empty() {
                0.0
            } else {
                self.recent_video_frames.len() as f64 / denom_secs
            };
            if let Some(&max_gap) = self.recent_video_gap_us.iter().max() {
                self.metrics.media.video_gap_max_ms = max_gap as f64 / 1000.0;
            }

            // 拉流无包死等实时检测：即使 av_read_frame 尚未触发超时，也能在超过阻塞阈值瞬间立刻标红
            let silent_us = self
                .last_packet_at
                .or(self.started_at)
                .map(|t| now.saturating_duration_since(t).as_micros() as u64)
                .unwrap_or(0);
            let silent_stalled = matches!(
                self.metrics.state,
                StreamState::Publishing | StreamState::Stalled
            ) && silent_us > stall_threshold_us;

            if silent_stalled {
                let silent_ms = silent_us as f64 / 1000.0;
                if self.metrics.media.write_max_ms < silent_ms {
                    self.metrics.media.write_max_ms = silent_ms;
                }
                if self.metrics.state == StreamState::Publishing {
                    self.metrics.state = StreamState::Stalled;
                    return Some((
                        LogLevel::Warn,
                        format!("检测到拉流无数据阻塞（已连续 {silent_ms:.0} ms 未收到新包）"),
                    ));
                }
                return None;
            }
        }

        // 5. 背压/阻塞状态机判定（2 秒冷启动预热期 + 滞回恢复）
        let warmed_up = self
            .started_at
            .map(|s| now.saturating_duration_since(s).as_secs_f64() >= WARMUP_SECS)
            .unwrap_or(false)
            && win_wall_secs >= 1.0;

        if !warmed_up {
            // 若拉流在预热期内曾因无包进入 Stalled，现已恢复来包则回切拉流中
            if mode == BenchMode::Pull && self.metrics.state == StreamState::Stalled {
                self.metrics.state = StreamState::Publishing;
                return Some((LogLevel::Info, "拉流恢复接收数据".to_string()));
            }
            return None;
        }

        let speed = self.metrics.media.push_speed;
        let lag = self.metrics.media.pacing_lag_ms;
        // 拉流模式下 SRS 合并写会产生周期性锯齿延迟（批次首包到尾包仅隔数毫秒），
        // 因此拉流落后告警阈值随 stall_threshold_ms 联动放宽，避免单批首包 3ms 瞬间误报
        let pull_lag_threshold_ms = ((stall_threshold_us as f64 / 1000.0) * 2.0).max(800.0);

        match self.metrics.state {
            StreamState::Publishing => {
                let is_slow = match mode {
                    BenchMode::Push => speed < 0.92 || lag >= 500.0,
                    BenchMode::Pull => speed < 0.92 || lag >= pull_lag_threshold_ms,
                };
                if is_slow {
                    let since = *self.slow_condition_since.get_or_insert(now);
                    // 拉流模式下要求慢吐/落后持续超过 800ms 才降级，过滤单批首包 1ms 瞬时抖动
                    let dwell_ok = match mode {
                        BenchMode::Push => true,
                        BenchMode::Pull => now.saturating_duration_since(since) >= Duration::from_millis(800),
                    };
                    if dwell_ok {
                        self.metrics.state = StreamState::Stalled;
                        self.slow_condition_since = None;
                        let msg = match mode {
                            BenchMode::Push => format!(
                                "检测到推流背压/卡顿（倍速 {speed:.2}x，积压 {lag:.0} ms，峰值 {:.1} ms）",
                                self.metrics.media.write_max_ms
                            ),
                            BenchMode::Pull => format!(
                                "检测到拉流慢吐/阻塞（倍速 {speed:.2}x，落后 {lag:.0} ms，峰值 {:.1} ms）",
                                self.metrics.media.write_max_ms
                            ),
                        };
                        return Some((LogLevel::Warn, msg));
                    }
                } else {
                    self.slow_condition_since = None;
                }
            }
            StreamState::Stalled => {
                let recovered = match mode {
                    BenchMode::Push => speed >= 0.95 && lag < 250.0,
                    BenchMode::Pull => speed >= 0.95 && lag < pull_lag_threshold_ms * 0.5,
                };
                if recovered {
                    self.metrics.state = StreamState::Publishing;
                    let msg = match mode {
                        BenchMode::Push => {
                            format!("推流恢复流畅（倍速 {speed:.2}x，积压 {lag:.0} ms）")
                        }
                        BenchMode::Pull => {
                            format!("拉流恢复流畅（倍速 {speed:.2}x，落后 {lag:.0} ms）")
                        }
                    };
                    return Some((LogLevel::Info, msg));
                }
            }
            _ => {}
        }

        None
    }
}

/// 指标聚合器：接收来自并发推流/拉流线程的事件，生成供 GUI/CLI 读取的只读快照
#[derive(Debug)]
pub struct MetricsAggregator {
    mode: BenchMode,
    streams: BTreeMap<u32, StreamTracker>,
    system: SystemSnapshot,
    recent_logs: VecDeque<BenchLogEntry>,
    stall_threshold_us: u64,
}

impl Default for MetricsAggregator {
    fn default() -> Self {
        Self {
            mode: BenchMode::Push,
            streams: BTreeMap::new(),
            system: SystemSnapshot::default(),
            recent_logs: VecDeque::new(),
            stall_threshold_us: 50_000,
        }
    }
}

impl MetricsAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_mode(&mut self, mode: BenchMode) {
        self.mode = mode;
    }

    pub fn set_stall_threshold_ms(&mut self, ms: u64) {
        self.stall_threshold_us = ms.max(1) * 1000;
    }

    pub fn clear(&mut self) {
        self.streams.clear();
        self.recent_logs.clear();
    }

    pub fn push_log(&mut self, stream_id: u32, level: LogLevel, message: impl Into<String>) {
        if self.recent_logs.len() >= MAX_RECENT_LOGS {
            self.recent_logs.pop_front();
        }
        self.recent_logs.push_back(BenchLogEntry {
            timestamp: format_now_hms_ms(),
            stream_id,
            level,
            message: message.into(),
        });
    }

    pub fn register_stream(&mut self, stream_id: u32, url: String) {
        self.streams
            .insert(stream_id, StreamTracker::new(stream_id, url));
    }

    /// 标记进入建连（保留历史 last_failed_at 和 last_error，便于观察重连前的断流原因）
    pub fn mark_connecting(&mut self, stream_id: u32) {
        if let Some(t) = self.streams.get_mut(&stream_id) {
            t.metrics.state = StreamState::Connecting;
            t.metrics.timing = ConnectionTiming::default();
            t.started_at = None;
            t.reset_active_window();
        }
    }

    pub fn mark_reconnecting(&mut self, stream_id: u32, attempt: u32, delay_ms: u64) {
        if let Some(t) = self.streams.get_mut(&stream_id) {
            t.metrics.state = StreamState::Reconnecting;
            t.metrics.reconnect_count += 1;
            t.reset_active_window();
        }
        self.push_log(
            stream_id,
            LogLevel::Warn,
            format!(
                "等待 {:.1}s 后发起第 {} 次重连",
                delay_ms as f64 / 1000.0,
                attempt
            ),
        );
    }

    pub fn mark_reconnect_exhausted(&mut self, stream_id: u32, max_reconnects: u32) {
        if let Some(t) = self.streams.get_mut(&stream_id) {
            t.metrics.state = StreamState::Failed;
            t.reset_active_window();
        }
        self.push_log(
            stream_id,
            LogLevel::Error,
            format!("已达到最大重连次数 ({max_reconnects})，停止重试"),
        );
    }

    pub fn update_system(&mut self, sys: SystemSnapshot) {
        self.system = sys;
    }

    pub fn apply_event(&mut self, event: PublisherEvent) {
        let now = Instant::now();
        match event {
            PublisherEvent::StageCompleted {
                stream_id,
                stage,
                elapsed_us,
            } => {
                if let Some(t) = self.streams.get_mut(&stream_id) {
                    let ms = elapsed_us as f64 / 1000.0;
                    match stage {
                        ProtocolStage::DnsResolve => t.metrics.timing.dns_ms = Some(ms),
                        ProtocolStage::TcpConnect => t.metrics.timing.tcp_connect_ms = Some(ms),
                        ProtocolStage::TlsHandshake => {
                            t.metrics.timing.tls_handshake_ms = Some(ms)
                        }
                        ProtocolStage::RtmpHandshake => {
                            t.metrics.timing.rtmp_handshake_ms = Some(ms)
                        }
                        ProtocolStage::RtmpConnect => t.metrics.timing.rtmp_connect_ms = Some(ms),
                        ProtocolStage::RtmpCreateStream => {
                            t.metrics.timing.rtmp_create_stream_ms = Some(ms)
                        }
                        ProtocolStage::RtmpPublish => t.metrics.timing.rtmp_publish_ms = Some(ms),
                        ProtocolStage::FirstMediaPacket => {
                            t.metrics.timing.first_packet_ms = Some(ms)
                        }
                        ProtocolStage::FirstKeyframe => {
                            t.metrics.timing.first_keyframe_ms = Some(ms)
                        }
                    }
                }
            }
            PublisherEvent::PublishStarted {
                stream_id,
                total_connect_us,
            } => {
                let mut recovered = false;
                let now_str = format_now_hms_ms();
                if let Some(t) = self.streams.get_mut(&stream_id) {
                    recovered = t.metrics.reconnect_count > 0;
                    t.metrics.state = StreamState::Publishing;
                    t.metrics.timing.total_connect_ms = Some(total_connect_us as f64 / 1000.0);
                    t.started_at = Some(now);
                    t.session_bytes_sent = 0;
                    t.session_started_instant = Some(now);
                    t.metrics.session_started_at = Some(now_str);
                    t.metrics.session_ended_at = None;
                    t.metrics.continuous_duration_secs = 0.0;
                    t.metrics.media.average_bitrate_kbps = 0.0;
                    t.reset_active_window();
                    t.metrics.media.push_speed = 1.0;
                }
                let ms = total_connect_us as f64 / 1000.0;
                let action_word = match self.mode {
                    BenchMode::Push => "推流",
                    BenchMode::Pull => "拉流",
                };
                if recovered {
                    self.push_log(
                        stream_id,
                        LogLevel::Info,
                        format!("重连恢复{action_word}（建连耗时 {ms:.1} ms）"),
                    );
                } else {
                    self.push_log(
                        stream_id,
                        LogLevel::Info,
                        format!("建连成功进入{action_word}（耗时 {ms:.1} ms）"),
                    );
                }
            }
            PublisherEvent::PacketSent {
                stream_id,
                is_video,
                is_keyframe,
                payload_bytes,
                write_elapsed_us,
                media_time_us,
                pacing_lag_us,
            } => {
                let threshold = self.stall_threshold_us;
                let mode = self.mode;
                let transition = if let Some(t) = self.streams.get_mut(&stream_id) {
                    t.record_packet(
                        now,
                        is_video,
                        is_keyframe,
                        payload_bytes,
                        write_elapsed_us,
                        media_time_us,
                        pacing_lag_us,
                        threshold,
                    );
                    t.evaluate_backpressure(now, mode, threshold)
                } else {
                    None
                };
                if let Some((lvl, msg)) = transition {
                    self.push_log(stream_id, lvl, msg);
                }
            }
            PublisherEvent::PacketReceived {
                stream_id,
                is_video,
                is_keyframe,
                payload_bytes,
                read_elapsed_us,
                media_time_us,
                video_gap_us,
                pts_jumped,
                av_sync_drift_us,
            } => {
                let threshold = self.stall_threshold_us;
                let mode = self.mode;
                let transition = if let Some(t) = self.streams.get_mut(&stream_id) {
                    t.record_pull_packet(
                        now,
                        is_video,
                        is_keyframe,
                        payload_bytes,
                        read_elapsed_us,
                        media_time_us,
                        video_gap_us,
                        pts_jumped,
                        av_sync_drift_us,
                        threshold,
                    );
                    t.evaluate_backpressure(now, mode, threshold)
                } else {
                    None
                };
                if let Some((lvl, msg)) = transition {
                    self.push_log(stream_id, lvl, msg);
                }
            }
            PublisherEvent::PacingReset { stream_id, lag_ms } => {
                self.push_log(
                    stream_id,
                    LogLevel::Warn,
                    format!(
                        "积压达到 {lag_ms:.0} ms，已平滑重置发包节拍基准以防二次洪峰"
                    ),
                );
            }
            PublisherEvent::Disconnected { stream_id, reason } => {
                let now_str = format_now_hms_ms();
                if let Some(t) = self.streams.get_mut(&stream_id) {
                    t.freeze_continuous_session(now, now_str.clone());
                    t.metrics.state = StreamState::Failed;
                    t.metrics.failure_count += 1;
                    t.metrics.last_failed_at = Some(now_str);
                    t.metrics.last_error = Some(reason.clone());
                    t.reset_active_window();
                }
                self.push_log(stream_id, LogLevel::Error, format!("断流/失败: {reason}"));
            }
            PublisherEvent::Stopped { stream_id } => {
                let now_str = format_now_hms_ms();
                if let Some(t) = self.streams.get_mut(&stream_id) {
                    t.freeze_continuous_session(now, now_str);
                    t.metrics.state = StreamState::Stopped;
                    t.reset_active_window();
                }
            }
        }
    }

    pub fn snapshot(&mut self) -> DashboardSnapshot {
        let now = Instant::now();
        let mode = self.mode;
        let threshold = self.stall_threshold_us;
        let mut publishing_count = 0;
        let mut stalled_count = 0;
        let mut connecting_count = 0;
        let mut reconnecting_count = 0;
        let mut failed_count = 0;
        let mut total_bytes_sent = 0;
        let mut total_bitrate_kbps = 0.0;
        let mut total_stall_count = 0u64;
        let mut total_pts_jump_count = 0u64;
        let mut global_latency_p99_ms = 0.0f64;
        let mut global_latency_max_ms = 0.0f64;
        let mut ttfk_values = Vec::new();
        let mut stream_list = Vec::with_capacity(self.streams.len());

        let mut pending_logs = Vec::new();

        for (&sid, tracker) in self.streams.iter_mut() {
            if let Some((lvl, msg)) = tracker.evaluate_backpressure(now, mode, threshold) {
                pending_logs.push((sid, lvl, msg));
            }
            let s = tracker.metrics.clone();
            match s.state {
                StreamState::Publishing => {
                    publishing_count += 1;
                    total_bitrate_kbps += s.media.current_bitrate_kbps;
                }
                StreamState::Stalled => {
                    stalled_count += 1;
                    total_bitrate_kbps += s.media.current_bitrate_kbps;
                }
                StreamState::Connecting | StreamState::Preparing => connecting_count += 1,
                StreamState::Reconnecting => reconnecting_count += 1,
                StreamState::Failed => failed_count += 1,
                _ => {}
            }
            total_bytes_sent += s.media.media_bytes_sent;
            total_stall_count += s.media.write_stall_count;
            total_pts_jump_count += s.media.pts_jump_count;
            if s.media.write_latency_p99_ms > global_latency_p99_ms {
                global_latency_p99_ms = s.media.write_latency_p99_ms;
            }
            if s.media.write_max_ms > global_latency_max_ms {
                global_latency_max_ms = s.media.write_max_ms;
            }
            if let Some(ttfk) = s.timing.first_keyframe_ms {
                ttfk_values.push(ttfk);
            }
            stream_list.push(s);
        }

        for (sid, lvl, msg) in pending_logs {
            self.push_log(sid, lvl, msg);
        }

        let ttfk_p95_ms = if ttfk_values.is_empty() {
            None
        } else {
            ttfk_values.sort_by(|a, b| a.total_cmp(b));
            let idx = ((ttfk_values.len() as f64 * 0.95) as usize).min(ttfk_values.len() - 1);
            Some(ttfk_values[idx])
        };

        DashboardSnapshot {
            mode,
            total_tasks: stream_list.len(),
            publishing_count,
            stalled_count,
            connecting_count,
            reconnecting_count,
            failed_count,
            total_bitrate_mbps: total_bitrate_kbps / 1000.0,
            total_bytes_sent,
            total_stall_count,
            total_pts_jump_count,
            global_latency_p99_ms,
            global_latency_max_ms,
            ttfk_p95_ms,
            cpu_usage_percent: self.system.cpu_usage_percent,
            memory_used_mb: self.system.memory_used_mb,
            streams: stream_list,
            recent_logs: self.recent_logs.iter().cloned().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backpressure_triggers_stalled_and_recovers() {
        let mut agg = MetricsAggregator::new();
        agg.set_stall_threshold_ms(50);
        agg.register_stream(1, "rtmp://127.0.0.1/live/1".to_string());
        agg.apply_event(PublisherEvent::PublishStarted {
            stream_id: 1,
            total_connect_us: 12_000,
        });

        let t0 = Instant::now() - Duration::from_secs(3);
        let tracker = agg.streams.get_mut(&1).unwrap();
        tracker.started_at = Some(t0);
        // 模拟 1.5s 窗口内，墙钟过了 1.5s，媒体只推进 0.8s（speed ~ 0.53x）且积压 700ms
        tracker.record_packet(
            t0 + Duration::from_millis(1500),
            true,
            true,
            4000,
            80_000, // 80ms > 50ms 阈值 -> write_stall_count = 1
            1_000_000,
            0,
            50_000,
        );
        tracker.record_packet(
            t0 + Duration::from_millis(3000),
            true,
            false,
            4000,
            120_000, // 120ms > 50ms 阈值 -> write_stall_count = 2
            1_800_000,
            700_000,
            50_000,
        );

        let ev = tracker.evaluate_backpressure(
            t0 + Duration::from_millis(3000),
            BenchMode::Push,
            50_000,
        );
        assert!(ev.is_some());
        assert_eq!(tracker.metrics.state, StreamState::Stalled);
        assert_eq!(tracker.metrics.media.write_stall_count, 2);
        assert!((tracker.metrics.media.write_max_ms - 120.0).abs() < 0.01);
        assert!(tracker.metrics.media.push_speed < 0.6);

        // 模拟恢复流畅：最近 1.5s 窗口内正常按 1.0x 推进且积压降到 50ms
        tracker.recent_samples.clear();
        tracker.record_packet(
            t0 + Duration::from_millis(3500),
            true,
            false,
            4000,
            300,
            2_500_000,
            100_000,
            50_000,
        );
        tracker.record_packet(
            t0 + Duration::from_millis(5000),
            true,
            false,
            4000,
            300,
            4_000_000,
            50_000,
            50_000,
        );

        let recover = tracker.evaluate_backpressure(
            t0 + Duration::from_millis(5000),
            BenchMode::Push,
            50_000,
        );
        assert!(recover.is_some());
        assert_eq!(tracker.metrics.state, StreamState::Publishing);
    }

    #[test]
    fn vfr_large_frame_gap_does_not_false_trigger_stalled() {
        let mut agg = MetricsAggregator::new();
        agg.register_stream(1, "rtmp://127.0.0.1/live/vfr".to_string());
        agg.apply_event(PublisherEvent::PublishStarted {
            stream_id: 1,
            total_connect_us: 10_000,
        });

        let t0 = Instant::now() - Duration::from_secs(4);
        let tracker = agg.streams.get_mut(&1).unwrap();
        tracker.started_at = Some(t0);

        // 模拟 VFR 录屏：t=2.0s 和 t=3.0s 正常按 1.0x 发包，随后 Pacer 正常等待 0.8s 才到下一帧
        tracker.record_packet(
            t0 + Duration::from_millis(2000),
            true,
            true,
            4000,
            200,
            2_000_000,
            0,
            50_000,
        );
        tracker.record_packet(
            t0 + Duration::from_millis(3000),
            true,
            false,
            4000,
            200,
            3_000_000,
            0,
            50_000,
        );

        // 在 t=3.8s 刷新快照（此时距离上一帧已过 800ms，处于正常节拍等待期）
        let ev = tracker.evaluate_backpressure(
            t0 + Duration::from_millis(3800),
            BenchMode::Push,
            50_000,
        );
        assert!(ev.is_none(), "VFR 正常等待下一帧不应误报卡顿");
        assert_eq!(tracker.metrics.state, StreamState::Publishing);
        assert!((tracker.metrics.media.push_speed - 1.0).abs() < 0.01);
    }

    #[test]
    fn continuous_session_freezes_on_disconnect_and_resets_on_reconnect() {
        let mut agg = MetricsAggregator::new();
        agg.register_stream(1, "rtmp://127.0.0.1/live/1".to_string());
        agg.apply_event(PublisherEvent::PublishStarted {
            stream_id: 1,
            total_connect_us: 8_000,
        });

        // 模拟已经连续推流 10 秒并发送了 1MB 数据
        {
            let t = agg.streams.get_mut(&1).unwrap();
            let start = Instant::now() - Duration::from_secs(10);
            t.started_at = Some(start);
            t.session_started_instant = Some(start);
            t.metrics.media.media_bytes_sent = 1_000_000;
            t.session_bytes_sent = 1_000_000;
        }
        let snap1 = agg.snapshot();
        let s1 = &snap1.streams[0];
        assert!(s1.session_started_at.is_some());
        assert!(s1.session_ended_at.is_none());
        assert!(s1.continuous_duration_secs >= 9.9);
        assert!(s1.media.average_bitrate_kbps > 700.0 && s1.media.average_bitrate_kbps < 900.0);

        // 断流：应冻结连续时长并记录结束时间
        agg.apply_event(PublisherEvent::Disconnected {
            stream_id: 1,
            reason: "SRS stopped".to_string(),
        });
        let snap2 = agg.snapshot();
        let s2 = &snap2.streams[0];
        assert!(s2.session_ended_at.is_some());
        let frozen_secs = s2.continuous_duration_secs;
        let frozen_avg_bitrate = s2.media.average_bitrate_kbps;
        assert!(frozen_secs >= 9.9);

        // 停流后再次刷新快照，平均码率与连续时长应保持冻结不变
        std::thread::sleep(Duration::from_millis(50));
        let snap2_after = agg.snapshot();
        let s2_after = &snap2_after.streams[0];
        assert!((s2_after.media.average_bitrate_kbps - frozen_avg_bitrate).abs() < 1e-6);
        assert!((s2_after.continuous_duration_secs - frozen_secs).abs() < 1e-6);

        // 重连成功：连续时长与本轮平均码率应归零重算，不被历史 1MB 污染，结束时间清空
        agg.mark_reconnecting(1, 1, 1000);
        agg.apply_event(PublisherEvent::PublishStarted {
            stream_id: 1,
            total_connect_us: 12_000,
        });
        let snap3 = agg.snapshot();
        let s3 = &snap3.streams[0];
        assert!(s3.session_started_at.is_some());
        assert!(s3.session_ended_at.is_none());
        assert!(s3.continuous_duration_secs < 1.0);
        assert!(s3.media.average_bitrate_kbps < 1.0);
        assert_eq!(s3.media.media_bytes_sent, 1_000_000);
    }
}
