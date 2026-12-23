use serde::{Deserialize, Serialize};

/// 协议建连与发布的关键阶段
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProtocolStage {
    DnsResolve,
    TcpConnect,
    TlsHandshake,
    RtmpHandshake,
    RtmpConnect,
    RtmpCreateStream,
    RtmpPublish,
    FirstMediaPacket,
    FirstKeyframe,
}

/// 推流器向上层引擎上报的生命周期与观测事件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PublisherEvent {
    /// 某协议阶段完成及其耗时（微秒）
    StageCompleted {
        stream_id: u32,
        stage: ProtocolStage,
        elapsed_us: u64,
    },
    /// 推流建立成功（进入 Publishing 状态）
    PublishStarted {
        stream_id: u32,
        total_connect_us: u64,
    },
    /// 单次数据包写入统计
    PacketSent {
        stream_id: u32,
        is_video: bool,
        is_keyframe: bool,
        payload_bytes: u64,
        write_elapsed_us: u64,
        /// 当前累计已推送的媒体时间（微秒）
        media_time_us: u64,
        /// 发送前相对理论节拍的滞后量（微秒）
        pacing_lag_us: u64,
    },
    /// 严重积压后平滑重置节拍时钟基准，避免二次洪峰冲击服务端
    PacingReset {
        stream_id: u32,
        lag_ms: f64,
    },
    /// 拉流单次数据包接收统计（零解码）
    PacketReceived {
        stream_id: u32,
        is_video: bool,
        is_keyframe: bool,
        payload_bytes: u64,
        /// 本次 av_read_frame 阻塞耗时（微秒）
        read_elapsed_us: u64,
        /// 相对首帧的累计媒体时间（微秒）
        media_time_us: Option<u64>,
        /// 相邻视频包到达的墙钟时间间隔（微秒）
        video_gap_us: Option<u64>,
        /// 是否检测到视频 PTS 回退或大跳变（服务端丢帧/跳 GOP）
        pts_jumped: bool,
        /// 最新音视频 PTS 差值绝对值（微秒）
        av_sync_drift_us: Option<u64>,
    },
    /// 断流或错误事件
    Disconnected {
        stream_id: u32,
        reason: String,
    },
    /// 正常停止
    Stopped {
        stream_id: u32,
    },
}
