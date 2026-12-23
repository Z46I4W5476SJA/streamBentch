use sb_core::{BenchConfig, BenchMode, DashboardSnapshot, Result};
use sb_engine::BenchEngine;

/// GUI 与压测引擎的通信桥
/// 推流与拉流各自持有独立的 BenchEngine 实例，支持边推边拉、随时切换视图且互不干扰
pub struct EngineBridge {
    push_engine: BenchEngine,
    push_running: bool,
    pull_engine: BenchEngine,
    pull_running: bool,
}

impl EngineBridge {
    pub fn new() -> Self {
        Self {
            push_engine: BenchEngine::new(),
            push_running: false,
            pull_engine: BenchEngine::new(),
            pull_running: false,
        }
    }

    pub fn is_running(&self, mode: BenchMode) -> bool {
        match mode {
            BenchMode::Push => self.push_running && self.push_engine.is_active(),
            BenchMode::Pull => self.pull_running && self.pull_engine.is_active(),
        }
    }

    pub fn any_running(&self) -> bool {
        self.is_running(BenchMode::Push) || self.is_running(BenchMode::Pull)
    }

    pub fn start(&mut self, config: &BenchConfig) -> Result<()> {
        match config.mode {
            BenchMode::Push => {
                self.push_engine.start(config)?;
                self.push_running = true;
            }
            BenchMode::Pull => {
                self.pull_engine.start(config)?;
                self.pull_running = true;
            }
        }
        Ok(())
    }

    pub fn stop(&mut self, mode: BenchMode) {
        match mode {
            BenchMode::Push => {
                self.push_engine.stop_all();
                self.push_running = false;
            }
            BenchMode::Pull => {
                self.pull_engine.stop_all();
                self.pull_running = false;
            }
        }
    }

    pub fn snapshot(&self, mode: BenchMode) -> DashboardSnapshot {
        let mut snap = match mode {
            BenchMode::Push => self.push_engine.snapshot(),
            BenchMode::Pull => self.pull_engine.snapshot(),
        };
        snap.mode = mode;
        snap
    }
}

impl Default for EngineBridge {
    fn default() -> Self {
        Self::new()
    }
}
