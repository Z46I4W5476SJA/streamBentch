use rsmpeg::ffi;
use std::time::{Duration, Instant};

/// 循环推流时间戳重写与发包节拍器
/// 负责在循环播放测试素材时保持 PTS/DTS 单调连续，并按原帧率控制发包节奏
#[derive(Debug)]
pub struct TimestampPacer {
    loop_count: u64,
    loop_duration_us: i64,
    started_at: Instant,
}

impl TimestampPacer {
    pub fn new(loop_duration_us: i64) -> Self {
        Self {
            loop_count: 0,
            loop_duration_us: loop_duration_us.max(1),
            started_at: Instant::now(),
        }
    }

    pub fn reset_clock(&mut self) {
        self.started_at = Instant::now();
    }

    pub fn next_loop(&mut self) {
        self.loop_count += 1;
    }

    pub fn loop_count(&self) -> u64 {
        self.loop_count
    }

    /// 当前帧对应的累计媒体时间（微秒）
    pub fn media_time_us(&self, packet_pts_us: i64) -> u64 {
        let total = (self.loop_count as i64)
            .saturating_mul(self.loop_duration_us)
            .saturating_add(packet_pts_us.max(0));
        total.max(0) as u64
    }

    /// 计算当前帧相对理论发包时刻的滞后量（微秒；未落后则返回 0）
    pub fn pacing_lag_us(&self, packet_pts_us: i64) -> u64 {
        let target_us = self.media_time_us(packet_pts_us);
        let elapsed_us = self.started_at.elapsed().as_micros() as u64;
        elapsed_us.saturating_sub(target_us)
    }

    /// 严重卡顿恢复后的平滑时钟基准重置：
    /// 保持媒体包 PTS/DTS 严格单调连续不变，仅将墙钟基准对齐到当前最新媒体时间，
    /// 避免服务端恢复瞬间触发数倍码率补发导致二次洪峰冲击。
    pub fn rebase_clock_to(&mut self, packet_pts_us: i64) {
        let media_us = self.media_time_us(packet_pts_us);
        let now = Instant::now();
        self.started_at = now
            .checked_sub(Duration::from_micros(media_us))
            .unwrap_or(now);
    }

    /// 计算当前循环轮次下，给定流时间基应该累加的 tick 偏移量
    pub fn loop_offset_in_tb(&self, stream_tb: ffi::AVRational) -> i64 {
        if self.loop_count == 0 || stream_tb.num <= 0 || stream_tb.den <= 0 {
            return 0;
        }
        let total_us = (self.loop_count as i64).saturating_mul(self.loop_duration_us);
        let us_tb = ffi::AVRational {
            num: 1,
            den: 1_000_000,
        };
        unsafe { ffi::av_rescale_q(total_us, us_tb, stream_tb) }
    }

    /// 重写单个 PTS/DTS（保留 AV_NOPTS_VALUE 不变）
    pub fn rewrite_ts(&self, original_ts: i64, stream_tb: ffi::AVRational) -> i64 {
        if original_ts == ffi::AV_NOPTS_VALUE {
            return ffi::AV_NOPTS_VALUE;
        }
        original_ts.saturating_add(self.loop_offset_in_tb(stream_tb))
    }

    /// 计算该数据包距离推流起点的目标发送时刻，并返回需要等待的时长
    pub fn sleep_duration_for(&self, packet_pts_us: i64) -> Option<Duration> {
        let target_us = self.media_time_us(packet_pts_us);
        let elapsed_us = self.started_at.elapsed().as_micros() as u64;
        if target_us > elapsed_us {
            Some(Duration::from_micros(target_us - elapsed_us))
        } else {
            None
        }
    }
}
