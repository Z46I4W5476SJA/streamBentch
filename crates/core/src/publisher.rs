use crate::config::StreamTarget;
use crate::error::Result;
use crate::event::PublisherEvent;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 单路推流控制句柄（用于优雅取消或停止推流）
#[derive(Debug, Clone)]
pub struct PublishHandle {
    cancel_flag: Arc<AtomicBool>,
}

impl PublishHandle {
    pub fn new() -> Self {
        Self {
            cancel_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::SeqCst)
    }
}

impl Default for PublishHandle {
    fn default() -> Self {
        Self::new()
    }
}

/// 推流引擎统一抽象：方便在 FFmpeg SDK、定制补丁或纯 Rust 协议层之间切换
pub trait Publisher: Send + Sync {
    /// 启动单路推流（在独立阻塞线程中执行，通过 callback 上报指标事件）
    fn run(
        &self,
        target: StreamTarget,
        handle: PublishHandle,
        on_event: Box<dyn Fn(PublisherEvent) + Send>,
    ) -> Result<()>;
}

/// 推流器工厂 Trait
pub trait PublisherFactory: Send + Sync {
    fn create(&self) -> Result<Box<dyn Publisher>>;
}
