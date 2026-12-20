use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// 阶梯加压配置（避免瞬间并发启动冲击本机与服务端）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RampUpConfig {
    /// 每批次启动的路数
    pub batch_size: usize,
    /// 批次间隔（毫秒）
    pub interval_ms: u64,
}

impl Default for RampUpConfig {
    fn default() -> Self {
        Self {
            batch_size: 5,
            interval_ms: 500,
        }
    }
}

/// 单路推流目标配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamTarget {
    pub id: u32,
    pub url: String,
    /// 输出封装格式（例如 "flv" / "mpegts" / "rtsp"），为空时由协议自动推断
    pub format: Option<String>,
}

/// 压测任务全局配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchConfig {
    /// 测试素材文件路径
    pub media_path: PathBuf,
    /// 并发路数（建议 <= 100）
    pub concurrency: usize,
    /// 推流地址模板，支持 `{index}` 占位符，如 `rtmp://127.0.0.1/live/stream_{index}`
    pub url_template: String,
    /// 是否无限循环素材
    pub loop_media: bool,
    /// 压测持续时间（None 表示手动停止）
    pub duration: Option<Duration>,
    /// 阶梯加压配置
    pub ramp_up: RampUpConfig,
    /// 断流后是否自动重连
    pub auto_reconnect: bool,
    /// 重连初始间隔（毫秒，采用指数退避，上限 10s）
    pub reconnect_interval_ms: u64,
    /// 最大连续重连次数（0 表示无限重连）
    pub max_reconnects: u32,
    /// 单帧发送阻塞判定阈值（毫秒，默认 50ms）
    pub stall_threshold_ms: u64,
    /// 单次网络操作超时（毫秒）
    pub io_timeout_ms: u64,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            media_path: PathBuf::new(),
            concurrency: 10,
            url_template: "rtmp://127.0.0.1/live/stream_{index}".to_string(),
            loop_media: true,
            duration: None,
            ramp_up: RampUpConfig::default(),
            auto_reconnect: true,
            reconnect_interval_ms: 1_000,
            max_reconnects: 0,
            stall_threshold_ms: 50,
            io_timeout_ms: 5_000,
        }
    }
}
