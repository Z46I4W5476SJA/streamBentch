/// 轻量本机资源监控（Linux 下直接读取 /proc/stat 与 /proc/self/status，零外部重依赖）
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemSnapshot {
    pub cpu_usage_percent: f32,
    pub memory_used_mb: f64,
}

#[derive(Debug, Default)]
pub struct SystemMonitor {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    prev_total: u64,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    prev_idle: u64,
}

impl SystemMonitor {
    pub fn new() -> Self {
        let mut monitor = Self::default();
        let _ = monitor.sample();
        monitor
    }

    pub fn sample(&mut self) -> SystemSnapshot {
        SystemSnapshot {
            cpu_usage_percent: self.sample_cpu(),
            memory_used_mb: read_process_rss_mb(),
        }
    }

    #[cfg(target_os = "linux")]
    fn sample_cpu(&mut self) -> f32 {
        let Ok(content) = std::fs::read_to_string("/proc/stat") else {
            return 0.0;
        };
        let Some(first_line) = content.lines().next() else {
            return 0.0;
        };
        let nums: Vec<u64> = first_line
            .split_whitespace()
            .skip(1)
            .filter_map(|s| s.parse::<u64>().ok())
            .collect();
        if nums.len() < 4 {
            return 0.0;
        }
        let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
        let total: u64 = nums.iter().sum();

        let delta_total = total.saturating_sub(self.prev_total);
        let delta_idle = idle.saturating_sub(self.prev_idle);
        self.prev_total = total;
        self.prev_idle = idle;

        if delta_total == 0 {
            0.0
        } else {
            ((delta_total.saturating_sub(delta_idle)) as f32 / delta_total as f32) * 100.0
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn sample_cpu(&mut self) -> f32 {
        0.0
    }
}

#[cfg(target_os = "linux")]
fn read_process_rss_mb() -> f64 {
    let Ok(content) = std::fs::read_to_string("/proc/self/status") else {
        return 0.0;
    };
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            if let Some(kb_str) = rest.split_whitespace().next() {
                if let Ok(kb) = kb_str.parse::<f64>() {
                    return kb / 1024.0;
                }
            }
        }
    }
    0.0
}

#[cfg(not(target_os = "linux"))]
fn read_process_rss_mb() -> f64 {
    0.0
}
