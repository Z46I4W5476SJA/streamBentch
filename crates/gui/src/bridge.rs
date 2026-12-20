use sb_core::{BenchConfig, DashboardSnapshot, Result};
use sb_engine::BenchEngine;

/// GUI 与压测引擎的通信桥
/// 初期进程内直连 BenchEngine；后续需要进程级故障隔离时，仅需在此处切换为本地 IPC
pub struct EngineBridge {
    engine: BenchEngine,
    running: bool,
}

impl EngineBridge {
    pub fn new() -> Self {
        Self {
            engine: BenchEngine::new(),
            running: false,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running && self.engine.is_active()
    }

    pub fn start(&mut self, config: &BenchConfig) -> Result<()> {
        self.engine.start(config)?;
        self.running = true;
        Ok(())
    }

    pub fn stop_all(&mut self) {
        self.engine.stop_all();
        self.running = false;
    }

    pub fn snapshot(&self) -> DashboardSnapshot {
        self.engine.snapshot()
    }
}

impl Default for EngineBridge {
    fn default() -> Self {
        Self::new()
    }
}
