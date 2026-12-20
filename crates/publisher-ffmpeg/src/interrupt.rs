use rsmpeg::ffi;
use sb_core::PublishHandle;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// 对接 FFmpeg `AVIOInterruptCB` 的超时与取消状态
pub struct InterruptState {
    handle: PublishHandle,
    epoch: Instant,
    /// 距离 `epoch` 的截止毫秒数（0 表示无超时限制）
    deadline_ms: AtomicU64,
}

impl InterruptState {
    pub fn new(handle: PublishHandle, initial_timeout: Option<Duration>) -> Box<Self> {
        let state = Box::new(Self {
            handle,
            epoch: Instant::now(),
            deadline_ms: AtomicU64::new(0),
        });
        state.refresh_deadline(initial_timeout);
        state
    }

    pub fn refresh_deadline(&self, timeout: Option<Duration>) {
        match timeout {
            Some(dur) => {
                let target = self
                    .epoch
                    .elapsed()
                    .saturating_add(dur)
                    .as_millis()
                    .max(1) as u64;
                self.deadline_ms.store(target, Ordering::Relaxed);
            }
            None => {
                self.deadline_ms.store(0, Ordering::Relaxed);
            }
        }
    }

    #[inline]
    pub fn should_interrupt(&self) -> bool {
        if self.handle.is_cancelled() {
            return true;
        }
        let deadline = self.deadline_ms.load(Ordering::Relaxed);
        if deadline > 0 {
            let now = self.epoch.elapsed().as_millis() as u64;
            if now >= deadline {
                return true;
            }
        }
        false
    }

    /// 构造可传递给 FFmpeg 的 `AVIOInterruptCB`
    ///
    /// # Safety
    /// 调用者必须保证 `Box<InterruptState>` 的生命周期长于持有该回调的 `AVFormatContext`。
    pub fn as_ffmpeg_cb(&self) -> ffi::AVIOInterruptCB {
        ffi::AVIOInterruptCB {
            callback: Some(avio_interrupt_callback),
            opaque: (self as *const InterruptState) as *mut c_void,
        }
    }
}

unsafe extern "C" fn avio_interrupt_callback(opaque: *mut c_void) -> c_int {
    if opaque.is_null() {
        return 0;
    }
    let state = unsafe { &*(opaque as *const InterruptState) };
    if state.should_interrupt() { 1 } else { 0 }
}
