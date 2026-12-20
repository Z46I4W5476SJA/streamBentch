use serde::{Deserialize, Serialize};

/// 单路推流任务生命周期状态机
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StreamState {
    Created,
    Preparing,
    Connecting,
    Publishing,
    /// 连接未断，但检测到服务端或网络背压（push_speed < 0.92x 或 pacing_lag >= 500ms）
    Stalled,
    Reconnecting,
    Stopping,
    Stopped,
    Failed,
}

impl StreamState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Created => "已创建",
            Self::Preparing => "准备中",
            Self::Connecting => "建连中",
            Self::Publishing => "推流中",
            Self::Stalled => "推流卡顿",
            Self::Reconnecting => "重连中",
            Self::Stopping => "停止中",
            Self::Stopped => "已停止",
            Self::Failed => "失败",
        }
    }
}
