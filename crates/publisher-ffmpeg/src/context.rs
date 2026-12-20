use crate::interrupt::InterruptState;
use rsmpeg::avcodec::AVPacket;
use rsmpeg::avformat::AVFormatContextOutput;
use rsmpeg::ffi;
use sb_core::{BenchError, PublishHandle, Result};
use sb_media_source::{CachedPacket, SharedMediaSource, TimestampPacer};
use std::ffi::CString;
use std::time::Duration;

/// 根据推流 URL 协议推断 FFmpeg 输出封装格式
pub fn infer_output_format<'a>(url: &str, explicit: Option<&'a str>) -> &'a str {
    if let Some(fmt) = explicit.filter(|s| !s.trim().is_empty()) {
        return fmt;
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("rtmp://") || lower.starts_with("rtmps://") || lower.ends_with(".flv") {
        "flv"
    } else if lower.starts_with("rtsp://") || lower.starts_with("rtsps://") {
        "rtsp"
    } else if lower.starts_with("srt://") || lower.starts_with("udp://") || lower.ends_with(".ts") {
        "mpegts"
    } else if lower.ends_with(".mp4") {
        "mp4"
    } else {
        "flv"
    }
}

/// 输出 AVFormatContext 的安全 RAII 封装
/// 注意字段声明顺序：`output_ctx` 在 `_interrupt` 之前，确保 Drop 时先释放 FFmpeg 上下文，再释放回调状态
pub struct OutputContextGuard {
    output_ctx: AVFormatContextOutput,
    _interrupt: Box<InterruptState>,
    io_timeout: Duration,
    header_written: bool,
}

impl OutputContextGuard {
    pub fn open(
        url: &str,
        explicit_format: Option<&str>,
        source: &SharedMediaSource,
        handle: PublishHandle,
        io_timeout_ms: u64,
    ) -> Result<Self> {
        let io_timeout = Duration::from_millis(io_timeout_ms.max(500));
        let interrupt = InterruptState::new(handle, Some(io_timeout));

        let c_url = CString::new(url)
            .map_err(|_| BenchError::InvalidConfig("推流地址包含非法空字节".to_string()))?;
        let fmt_name = infer_output_format(url, explicit_format);
        let c_fmt = CString::new(fmt_name)
            .map_err(|_| BenchError::InvalidConfig("输出格式包含非法空字节".to_string()))?;

        // 注意：rsmpeg 0.18 的 AVIOContextURL::open 在 avio_open2 失败时会提前返回，
        // 若传入 AVDictionary options 会导致 Rust Drop 对已被 FFmpeg 释放的字典 Double Free（段错误）。
        // 因此此处不传 options，建连与读写超时由 TelemetryProxyGuard + AVIOInterruptCB 负责。
        let mut output_ctx = AVFormatContextOutput::builder()
            .filename(&c_url)
            .format_name(&c_fmt)
            .build()
            .map_err(|e| BenchError::Publisher(format!("打开推流目标失败 ({url}): {e}")))?;

        // 绑定中断回调，保证阻塞读写时可被取消或超时打断
        unsafe {
            let raw = output_ctx.as_mut_ptr();
            (*raw).interrupt_callback = interrupt.as_ffmpeg_cb();
            if !(*raw).pb.is_null() {
                (*(*raw).pb).max_packet_size = 0;
            }
        }

        // 按共享素材轨道创建输出流，并复制编解码参数（零转码 -c copy）
        for spec in &source.streams {
            let mut out_stream = output_ctx.new_stream();
            out_stream.set_time_base(spec.time_base);
            out_stream.set_codecpar(spec.codec_params.clone_params());
        }

        Ok(Self {
            output_ctx,
            _interrupt: interrupt,
            io_timeout,
            header_written: false,
        })
    }

    /// 执行网络建连、协议握手并写入封装头
    pub fn write_header(&mut self) -> Result<()> {
        self._interrupt.refresh_deadline(Some(self.io_timeout));
        let mut opts = None;
        self.output_ctx
            .write_header(&mut opts)
            .map_err(|e| BenchError::Publisher(format!("写入推流头/发布流失败: {e}")))?;
        self.header_written = true;
        Ok(())
    }

    /// 将共享缓存数据包重写时间戳并写入输出上下文
    pub fn write_cached_packet(
        &mut self,
        cached: &CachedPacket,
        pacer: &TimestampPacer,
        src_time_base: ffi::AVRational,
    ) -> Result<()> {
        self._interrupt.refresh_deadline(Some(self.io_timeout));

        let out_stream_tb = self
            .output_ctx
            .streams()
            .get(cached.stream_index as usize)
            .map(|s| s.time_base)
            .unwrap_or(src_time_base);

        let mut pkt = AVPacket::new();
        let data_len = cached.data.len();
        unsafe {
            let ret = ffi::av_new_packet(pkt.as_mut_ptr(), data_len as i32);
            if ret < 0 {
                return Err(BenchError::Publisher(format!(
                    "分配 AVPacket 失败: code={ret}"
                )));
            }
            let raw = pkt.as_mut_ptr();
            std::ptr::copy_nonoverlapping(cached.data.as_ptr(), (*raw).data, data_len);

            let rewritten_pts = pacer.rewrite_ts(cached.pts, src_time_base);
            let rewritten_dts = pacer.rewrite_ts(cached.dts, src_time_base);

            (*raw).stream_index = cached.stream_index;
            (*raw).pts = if rewritten_pts == ffi::AV_NOPTS_VALUE {
                ffi::AV_NOPTS_VALUE
            } else {
                ffi::av_rescale_q(rewritten_pts, src_time_base, out_stream_tb)
            };
            (*raw).dts = if rewritten_dts == ffi::AV_NOPTS_VALUE {
                ffi::AV_NOPTS_VALUE
            } else {
                ffi::av_rescale_q(rewritten_dts, src_time_base, out_stream_tb)
            };
            (*raw).duration = if cached.duration > 0 {
                ffi::av_rescale_q(cached.duration, src_time_base, out_stream_tb)
            } else {
                0
            };
            (*raw).pos = -1;
            if cached.is_keyframe {
                (*raw).flags |= ffi::AV_PKT_FLAG_KEY as i32;
            }
        }

        self.output_ctx
            .interleaved_write_frame(&mut pkt)
            .map_err(|e| BenchError::Publisher(format!("写入媒体包失败: {e}")))?;

        Ok(())
    }

    /// 读取 AVIO 层累计输出字节数
    pub fn bytes_written(&self) -> u64 {
        unsafe {
            let pb = (*self.output_ctx.as_ptr()).pb;
            if pb.is_null() {
                0
            } else {
                (*pb).bytes_written.max(0) as u64
            }
        }
    }

    pub fn write_trailer(&mut self) {
        if self.header_written {
            self._interrupt.refresh_deadline(Some(Duration::from_secs(2)));
            let _ = self.output_ctx.write_trailer();
            self.header_written = false;
        }
    }
}
