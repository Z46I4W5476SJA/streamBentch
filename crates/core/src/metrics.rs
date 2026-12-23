use crate::config::BenchMode;
use crate::state::StreamState;
use serde::{Deserialize, Serialize};

/// 协议建连各阶段耗时（毫秒，None 表示该协议无此阶段或暂未采集）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConnectionTiming {
    pub dns_ms: Option<f64>,
    pub tcp_connect_ms: Option<f64>,
    pub tls_handshake_ms: Option<f64>,
    pub rtmp_handshake_ms: Option<f64>,
    pub rtmp_connect_ms: Option<f64>,
    pub rtmp_create_stream_ms: Option<f64>,
    pub rtmp_publish_ms: Option<f64>,
    pub total_connect_ms: Option<f64>,
    /// 拉流首包耗时 TTFP（开始拉流到收到首个音视频 Packet）
    pub first_packet_ms: Option<f64>,
    /// 拉流首视频关键帧耗时 TTFK（开始拉流到收到首个关键帧）
    pub first_keyframe_ms: Option<f64>,
}

/// 媒体级统计口径（推流/拉流对称复用）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaMetrics {
    pub video_frames_sent: u64,
    pub audio_frames_sent: u64,
    pub keyframes_sent: u64,
    /// 音视频有效载荷累计字节数
    pub media_bytes_sent: u64,
    /// 输出接口层累计写入字节数（如 AVIO bytes_written）
    pub output_bytes_written: u64,
    /// 实时媒体码率（kbps）
    pub current_bitrate_kbps: f64,
    /// 平均媒体码率（kbps）
    pub average_bitrate_kbps: f64,
    /// 写入/读取耗时 P95 / P99 / 近256帧最大耗时（毫秒）
    pub write_latency_p95_ms: f64,
    pub write_latency_p99_ms: f64,
    pub write_max_ms: f64,
    /// 单帧发送/接收耗时超过 stall_threshold_ms 的累计阻塞次数
    pub write_stall_count: u64,
    /// 推流/拉流倍速（最近 2 秒窗口内 Δmedia_time / Δwall_time，正常约 1.00x）
    pub push_speed: f64,
    /// 推流积压/拉流落后延迟（落后理论实时进度的毫秒数）
    pub pacing_lag_ms: f64,
    /// 拉流累计阻塞时长（毫秒）
    pub read_stall_total_ms: f64,
    /// 拉流近 256 帧最大相邻视频包到达间隔（毫秒）
    pub video_gap_max_ms: f64,
    /// 拉流检测到的视频 PTS 跳变/回退次数（服务端丢帧/跳 GOP 线索）
    pub pts_jump_count: u64,
    /// 拉流最新音视频 PTS 同步偏差（毫秒）
    pub av_sync_drift_ms: f64,
    /// 拉流最近 2 秒滑动窗口视频帧率（FPS）
    pub video_fps: f64,
}

/// 事件日志级别
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// 压测事件时间线日志（记录建连、断流、重连、恢复的精确时间）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchLogEntry {
    pub timestamp: String,
    pub stream_id: u32,
    pub level: LogLevel,
    pub message: String,
}

/// 单路推流指标快照
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamMetrics {
    pub stream_id: u32,
    pub url: String,
    pub state: StreamState,
    pub timing: ConnectionTiming,
    pub media: MediaMetrics,
    /// 本轮连续推流起始时间（HH:MM:SS.mmm，重连成功后重置为新一轮起始时间）
    pub session_started_at: Option<String>,
    /// 本轮推流结束/断流时间（HH:MM:SS.mmm，推流进行中为 None）
    pub session_ended_at: Option<String>,
    /// 本轮连续推流时长（秒，断流或停止时冻结，重连成功后重新归零计时）
    pub continuous_duration_secs: f64,
    pub failure_count: u32,
    pub reconnect_count: u32,
    pub last_failed_at: Option<String>,
    pub last_error: Option<String>,
}

/// 供 GUI / CLI 读取的全局只读聚合快照
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DashboardSnapshot {
    pub mode: BenchMode,
    pub total_tasks: usize,
    pub publishing_count: usize,
    pub stalled_count: usize,
    pub connecting_count: usize,
    pub reconnecting_count: usize,
    pub failed_count: usize,
    pub total_bitrate_mbps: f64,
    pub total_bytes_sent: u64,
    pub total_stall_count: u64,
    pub total_pts_jump_count: u64,
    pub global_latency_p99_ms: f64,
    pub global_latency_max_ms: f64,
    pub ttfk_p95_ms: Option<f64>,
    pub cpu_usage_percent: f32,
    pub memory_used_mb: f64,
    pub streams: Vec<StreamMetrics>,
    pub recent_logs: Vec<BenchLogEntry>,
}
