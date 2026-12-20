use sb_core::RampUpConfig;
use std::time::Duration;

/// 阶梯加压调度器：计算每一路任务的启动延迟，避免瞬间起 100 路造成毛刺
pub struct RampUpScheduler {
    config: RampUpConfig,
}

impl RampUpScheduler {
    pub fn new(config: RampUpConfig) -> Self {
        Self { config }
    }

    pub fn start_delay_for(&self, zero_based_index: usize) -> Duration {
        let batch = self.config.batch_size.max(1);
        let batch_index = zero_based_index / batch;
        Duration::from_millis((batch_index as u64) * self.config.interval_ms)
    }
}
