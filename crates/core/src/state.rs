use crate::config::BenchMode;
use serde::{Deserialize, Serialize};

/// 单路推流/拉流任务生命周期状态机
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StreamState {
    Created,
    Preparing,
    Connecting,
    Publishing,
    /// 连接未断，但检测到服务端或网络背压/拉流阻塞
    Stalled,
    Reconnecting,
    Stopping,
    Stopped,
    Failed,
}

impl StreamState {
    pub fn label(&self) -> &'static str {
        self.label_for_mode(BenchMode::Push)
    }

    pub fn label_for_mode(&self, mode: BenchMode) -> &'static str {
        match (self, mode) {
            (Self::Created, _) => "已创建",
            (Self::Preparing, _) => "准备中",
            (Self::Connecting, _) => "建连中",
            (Self::Publishing, BenchMode::Push) => "推流中",
            (Self::Publishing, BenchMode::Pull) => "拉流中",
            (Self::Stalled, BenchMode::Push) => "推流卡顿",
            (Self::Stalled, BenchMode::Pull) => "拉流阻塞",
            (Self::Reconnecting, _) => "重连中",
            (Self::Stopping, _) => "停止中",
            (Self::Stopped, _) => "已停止",
            (Self::Failed, _) => "失败",
        }
    }
}
