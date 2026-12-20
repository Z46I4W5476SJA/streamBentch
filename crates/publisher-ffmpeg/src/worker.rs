use crate::context::OutputContextGuard;
use crate::telemetry_proxy::{EventSink, TelemetryProxyGuard};
use sb_core::{PublishHandle, Publisher, PublisherEvent, Result, StreamTarget};
use sb_media_source::{SharedMediaSource, TimestampPacer};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, warn};

/// 严重滞后阈值（3000ms）：超过后平滑重置节拍时钟基准，防止服务端恢复后产生二次补发洪峰
const PACING_REBASE_THRESHOLD_US: u64 = 3_000_000;

/// 基于 FFmpeg SDK (`rsmpeg`) 的单路推流实现
pub struct FfmpegPublisher {
    source: Arc<SharedMediaSource>,
    loop_media: bool,
    io_timeout_ms: u64,
}

impl FfmpegPublisher {
    pub fn new(source: Arc<SharedMediaSource>, loop_media: bool, io_timeout_ms: u64) -> Self {
        Self {
            source,
            loop_media,
            io_timeout_ms,
        }
    }
}

/// 可中断的节拍休眠：每 20ms 检查一次取消标志，保证停止响应干脆利落
fn interruptible_sleep(total: Duration, handle: &PublishHandle) -> bool {
    let deadline = Instant::now() + total;
    loop {
        if handle.is_cancelled() {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let slice = (deadline - now).min(Duration::from_millis(20));
        std::thread::sleep(slice);
    }
}

impl Publisher for FfmpegPublisher {
    fn run(
        &self,
        target: StreamTarget,
        handle: PublishHandle,
        on_event: Box<dyn Fn(PublisherEvent) + Send>,
    ) -> Result<()> {
        let sink: EventSink = Arc::new(Mutex::new(on_event));
        let emit_ev = |ev: PublisherEvent| {
            if let Ok(cb) = sink.lock() {
                cb(ev);
            }
        };

        // 若目标为 rtmp:// 或 rtmps://，自动挂接进程内透明协议观测代理以采集全阶段耗时
        let proxy_guard = TelemetryProxyGuard::try_start(
            target.id,
            &target.url,
            self.io_timeout_ms,
            handle.clone(),
            sink.clone(),
        );
        let effective_url = proxy_guard
            .as_ref()
            .map(|p| p.local_url().to_string())
            .unwrap_or_else(|| target.url.clone());

        let connect_start = Instant::now();
        debug!(
            stream_id = target.id,
            url = %target.url,
            proxied = proxy_guard.is_some(),
            cached_packets = self.source.packet_count(),
            "开始建连并启动 FFmpeg SDK 推流"
        );

        let mut ctx = match OutputContextGuard::open(
            &effective_url,
            target.format.as_deref(),
            &self.source,
            handle.clone(),
            self.io_timeout_ms,
        ) {
            Ok(c) => c,
            Err(err) => {
                emit_ev(PublisherEvent::Disconnected {
                    stream_id: target.id,
                    reason: err.to_string(),
                });
                return Err(err);
            }
        };

        if let Err(err) = ctx.write_header() {
            emit_ev(PublisherEvent::Disconnected {
                stream_id: target.id,
                reason: err.to_string(),
            });
            return Err(err);
        }

        let total_connect_us = connect_start.elapsed().as_micros() as u64;
        emit_ev(PublisherEvent::PublishStarted {
            stream_id: target.id,
            total_connect_us,
        });

        let mut pacer = TimestampPacer::new(self.source.loop_duration_us);
        pacer.reset_clock();

        'outer: loop {
            for pkt in &self.source.packets {
                if handle.is_cancelled() {
                    break 'outer;
                }

                if let Some(wait) = pacer.sleep_duration_for(pkt.pts_us) {
                    if !interruptible_sleep(wait, &handle) {
                        break 'outer;
                    }
                }

                let media_time_us = pacer.media_time_us(pkt.pts_us);
                let pre_write_lag_us = pacer.pacing_lag_us(pkt.pts_us);
                if pre_write_lag_us >= PACING_REBASE_THRESHOLD_US {
                    pacer.rebase_clock_to(pkt.pts_us);
                    emit_ev(PublisherEvent::PacingReset {
                        stream_id: target.id,
                        lag_ms: pre_write_lag_us as f64 / 1000.0,
                    });
                }

                let src_tb = self
                    .source
                    .streams
                    .get(pkt.stream_index as usize)
                    .map(|s| s.time_base)
                    .unwrap_or(rsmpeg::ffi::AVRational { num: 1, den: 1000 });

                let write_start = Instant::now();
                if let Err(err) = ctx.write_cached_packet(pkt, &pacer, src_tb) {
                    if handle.is_cancelled() {
                        break 'outer;
                    }
                    warn!(stream_id = target.id, error = %err, "推流写入失败");
                    emit_ev(PublisherEvent::Disconnected {
                        stream_id: target.id,
                        reason: err.to_string(),
                    });
                    return Err(err);
                }
                let write_elapsed_us = write_start.elapsed().as_micros() as u64;
                // 在写入完成后采样积压，确保当前帧发生的写阻塞毫秒级体现在 pacing_lag_ms 上
                let pacing_lag_us = pacer.pacing_lag_us(pkt.pts_us);

                emit_ev(PublisherEvent::PacketSent {
                    stream_id: target.id,
                    is_video: pkt.is_video,
                    is_keyframe: pkt.is_keyframe,
                    payload_bytes: pkt.data.len() as u64,
                    write_elapsed_us,
                    media_time_us,
                    pacing_lag_us,
                });
            }

            if !self.loop_media {
                break;
            }
            pacer.next_loop();
        }

        ctx.write_trailer();
        drop(proxy_guard);
        emit_ev(PublisherEvent::Stopped {
            stream_id: target.id,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb_media_source::SharedMediaSource;
    use std::net::TcpListener;
    use std::process::Command;

    #[test]
    fn unreachable_rtmp_returns_error_without_segfault() {
        // 申请一个空闲端口后立刻释放，确保该端口无 SRS 监听
        let unused_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };

        let test_path = std::env::temp_dir().join("streambench_pub_err_test.flv");
        let status = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=10:duration=1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "flv",
                test_path.to_str().unwrap(),
            ])
            .status()
            .expect("需要系统 ffmpeg 生成测试素材");
        assert!(status.success());

        let src = SharedMediaSource::load(&test_path).unwrap();
        let publisher = FfmpegPublisher::new(src, false, 2000);
        let handle = PublishHandle::new();
        let got_disconnected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let got_cb = got_disconnected.clone();

        let target = StreamTarget {
            id: 1,
            url: format!("rtmp://127.0.0.1:{unused_port}/live/test"),
            format: None,
        };
        let res = publisher.run(
            target,
            handle,
            Box::new(move |ev| {
                if matches!(ev, PublisherEvent::Disconnected { .. }) {
                    got_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }),
        );

        let _ = std::fs::remove_file(&test_path);
        assert!(res.is_err(), "连向未启动端口应返回 Err");
        assert!(
            got_disconnected.load(std::sync::atomic::Ordering::SeqCst),
            "应正常上报 Disconnected 事件"
        );
    }
}
