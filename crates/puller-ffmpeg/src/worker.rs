use crate::interrupt::PullInterruptState;
use rsmpeg::ffi;
use sb_core::{
    BenchError, ProtocolStage, PublishHandle, Publisher, PublisherEvent, Result, RtspTransport,
    StreamTarget,
};
use std::ffi::{CStr, CString, c_char, c_int};
use std::ptr;
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// 判定视频相邻包 PTS 异常跳变的阈值（微秒，250ms）
const PTS_JUMP_THRESHOLD_US: i64 = 250_000;

/// 基于 FFmpeg SDK (`rsmpeg`) 的零解码直播拉流器
/// 支持 RTMP / HTTP-FLV / RTSP，仅解封装到 AVPacket 级并实时观测阻塞与时间戳连续性
pub struct FfmpegPuller {
    io_timeout_ms: u64,
    rtsp_transport: RtspTransport,
}

impl FfmpegPuller {
    pub fn new(io_timeout_ms: u64, rtsp_transport: RtspTransport) -> Self {
        Self {
            io_timeout_ms: io_timeout_ms.max(500),
            rtsp_transport,
        }
    }
}

/// RAII 封装原生 `AVFormatContext`，确保退出时先关闭上下文再释放中断回调状态
struct InputContextGuard {
    raw: *mut ffi::AVFormatContext,
    interrupt: Box<PullInterruptState>,
    io_timeout: Duration,
}

impl Drop for InputContextGuard {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                ffi::avformat_close_input(&mut self.raw);
            }
        }
    }
}

/// RAII 封装原生 `AVPacket`
struct PacketGuard {
    raw: *mut ffi::AVPacket,
}

impl PacketGuard {
    fn alloc() -> Result<Self> {
        let raw = unsafe { ffi::av_packet_alloc() };
        if raw.is_null() {
            return Err(BenchError::Publisher("分配 AVPacket 失败".to_string()));
        }
        Ok(Self { raw })
    }
}

impl Drop for PacketGuard {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                ffi::av_packet_free(&mut self.raw);
            }
        }
    }
}

fn ff_err_string(code: c_int) -> String {
    let mut buf = [0 as c_char; 128];
    unsafe {
        ffi::av_strerror(code, buf.as_mut_ptr(), buf.len());
        CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    }
}

fn dict_set(dict: &mut *mut ffi::AVDictionary, key: &str, val: &str) {
    if let (Ok(k), Ok(v)) = (CString::new(key), CString::new(val)) {
        unsafe {
            ffi::av_dict_set(dict, k.as_ptr(), v.as_ptr(), 0);
        }
    }
}

fn build_input_options(url: &str, io_timeout_ms: u64, rtsp_transport: RtspTransport) -> *mut ffi::AVDictionary {
    let mut dict: *mut ffi::AVDictionary = ptr::null_mut();
    let timeout_us = (io_timeout_ms.saturating_mul(1000)).to_string();

    // 压低探测与内部缓冲，让 av_read_frame 如实反映服务端吐流节奏，避免掩盖短时阻塞
    dict_set(&mut dict, "probesize", "65536");
    dict_set(&mut dict, "analyzeduration", "500000");
    dict_set(&mut dict, "fflags", "nobuffer");

    let lower = url.to_ascii_lowercase();
    if lower.starts_with("rtsp://") || lower.starts_with("rtsps://") {
        dict_set(&mut dict, "rtsp_transport", rtsp_transport.as_ffmpeg_str());
        dict_set(&mut dict, "stimeout", &timeout_us);
        dict_set(&mut dict, "rw_timeout", &timeout_us);
    } else if lower.starts_with("rtmp://") || lower.starts_with("rtmps://") {
        dict_set(&mut dict, "rtmp_live", "live");
        dict_set(&mut dict, "rw_timeout", &timeout_us);
    } else if lower.starts_with("http://") || lower.starts_with("https://") {
        // 关闭 FFmpeg 内置隐式重连，由 BenchEngine 统一接管统计断流与重连次数
        dict_set(&mut dict, "reconnect", "0");
        dict_set(&mut dict, "rw_timeout", &timeout_us);
    } else {
        dict_set(&mut dict, "rw_timeout", &timeout_us);
    }

    dict
}

fn pts_to_us(pts: i64, tb: ffi::AVRational) -> Option<i64> {
    if pts == ffi::AV_NOPTS_VALUE || tb.den <= 0 {
        return None;
    }
    let us_tb = ffi::AVRational {
        num: 1,
        den: 1_000_000,
    };
    Some(unsafe { ffi::av_rescale_q(pts, tb, us_tb) })
}

impl InputContextGuard {
    fn open(
        url: &str,
        handle: PublishHandle,
        io_timeout_ms: u64,
        rtsp_transport: RtspTransport,
    ) -> Result<Self> {
        let io_timeout = Duration::from_millis(io_timeout_ms.max(500));
        let interrupt = PullInterruptState::new(handle, Some(io_timeout));

        let c_url = CString::new(url)
            .map_err(|_| BenchError::InvalidConfig("拉流地址包含非法空字节".to_string()))?;

        let mut raw = unsafe { ffi::avformat_alloc_context() };
        if raw.is_null() {
            return Err(BenchError::Publisher("分配 AVFormatContext 失败".to_string()));
        }

        unsafe {
            (*raw).interrupt_callback = interrupt.as_ffmpeg_cb();
            (*raw).flags |= ffi::AVFMT_FLAG_NOBUFFER as c_int;
        }

        let mut options = build_input_options(url, io_timeout_ms, rtsp_transport);
        let ret = unsafe {
            ffi::avformat_open_input(&mut raw, c_url.as_ptr(), ptr::null(), &mut options)
        };
        unsafe {
            if !options.is_null() {
                ffi::av_dict_free(&mut options);
            }
        }

        if ret < 0 {
            if !raw.is_null() {
                unsafe {
                    ffi::avformat_free_context(raw);
                }
            }
            let reason = if interrupt.is_timed_out() {
                format!("拉流建连超时 ({io_timeout_ms} ms)")
            } else {
                format!("打开拉流地址失败 ({url}): {}", ff_err_string(ret))
            };
            return Err(BenchError::Publisher(reason));
        }

        // 探测流信息（获取音视频流索引与 time_base，不初始化解码器）
        interrupt.refresh_deadline(Some(io_timeout));
        let info_ret = unsafe { ffi::avformat_find_stream_info(raw, ptr::null_mut()) };
        if info_ret < 0 {
            let reason = if interrupt.is_timed_out() {
                format!("探测流信息超时 ({io_timeout_ms} ms)")
            } else {
                format!("探测流信息失败 ({url}): {}", ff_err_string(info_ret))
            };
            unsafe {
                ffi::avformat_close_input(&mut raw);
            }
            return Err(BenchError::Publisher(reason));
        }

        Ok(Self {
            raw,
            interrupt,
            io_timeout,
        })
    }

    fn classify_streams(&self) -> (Vec<i32>, Vec<ffi::AVRational>) {
        let mut kinds = Vec::new();
        let mut tbs = Vec::new();
        unsafe {
            let nb = (*self.raw).nb_streams as usize;
            let streams = std::slice::from_raw_parts((*self.raw).streams, nb);
            for &st in streams {
                if st.is_null() || (*st).codecpar.is_null() {
                    kinds.push(ffi::AVMEDIA_TYPE_UNKNOWN);
                    tbs.push(ffi::AVRational { num: 1, den: 1000 });
                } else {
                    kinds.push((*(*st).codecpar).codec_type);
                    tbs.push((*st).time_base);
                }
            }
        }
        (kinds, tbs)
    }

    fn read_frame(&self, pkt: &PacketGuard) -> c_int {
        self.interrupt.refresh_deadline(Some(self.io_timeout));
        unsafe { ffi::av_read_frame(self.raw, pkt.raw) }
    }
}

impl Publisher for FfmpegPuller {
    fn run(
        &self,
        target: StreamTarget,
        handle: PublishHandle,
        on_event: Box<dyn Fn(PublisherEvent) + Send>,
    ) -> Result<()> {
        let stream_id = target.id;
        let connect_start = Instant::now();

        let guard = match InputContextGuard::open(
            &target.url,
            handle.clone(),
            self.io_timeout_ms,
            self.rtsp_transport,
        ) {
            Ok(g) => g,
            Err(err) => {
                if !handle.is_cancelled() {
                    on_event(PublisherEvent::Disconnected {
                        stream_id,
                        reason: err.to_string(),
                    });
                }
                return Err(err);
            }
        };

        let connect_us = connect_start.elapsed().as_micros() as u64;
        on_event(PublisherEvent::PublishStarted {
            stream_id,
            total_connect_us: connect_us,
        });

        let (stream_kinds, stream_tbs) = guard.classify_streams();
        let pkt = PacketGuard::alloc()?;

        info!(
            stream_id,
            url = %target.url,
            connect_ms = format_args!("{:.1}", connect_us as f64 / 1000.0),
            streams = stream_kinds.len(),
            "拉流建连完成，进入零解码收包循环"
        );

        let mut got_first_packet = false;
        let mut got_first_keyframe = false;
        let mut base_media_us: Option<i64> = None;
        let mut last_video_dts_us: Option<i64> = None;
        let mut last_video_pts_us: Option<i64> = None;
        let mut last_audio_pts_us: Option<i64> = None;
        let mut last_video_wall: Option<Instant> = None;

        while !handle.is_cancelled() {
            let read_start = Instant::now();
            let ret = guard.read_frame(&pkt);
            let read_elapsed_us = read_start.elapsed().as_micros() as u64;

            if ret < 0 {
                if handle.is_cancelled() {
                    break;
                }
                let reason = if ret == ffi::AVERROR_EOF {
                    "服务端断开连接 (EOF)".to_string()
                } else if guard.interrupt.is_timed_out() {
                    format!("拉流读取阻塞超时 (>{} ms)", self.io_timeout_ms)
                } else {
                    format!("拉流读取异常: {}", ff_err_string(ret))
                };
                on_event(PublisherEvent::Disconnected {
                    stream_id,
                    reason: reason.clone(),
                });
                return Err(BenchError::Publisher(reason));
            }

            let now = Instant::now();
            let (s_idx, size, flags, raw_pts, raw_dts) = unsafe {
                let p = &*pkt.raw;
                (p.stream_index, p.size.max(0) as u64, p.flags, p.pts, p.dts)
            };

            // 立刻释放包载荷（零解码，不缓存帧数据）
            unsafe {
                ffi::av_packet_unref(pkt.raw);
            }

            let idx = s_idx as usize;
            if idx >= stream_kinds.len() {
                continue;
            }
            let kind = stream_kinds[idx];
            if kind != ffi::AVMEDIA_TYPE_VIDEO && kind != ffi::AVMEDIA_TYPE_AUDIO {
                continue;
            }

            let is_video = kind == ffi::AVMEDIA_TYPE_VIDEO;
            let is_keyframe = is_video && (flags & ffi::AV_PKT_FLAG_KEY as c_int) != 0;

            if !got_first_packet {
                got_first_packet = true;
                on_event(PublisherEvent::StageCompleted {
                    stream_id,
                    stage: ProtocolStage::FirstMediaPacket,
                    elapsed_us: connect_start.elapsed().as_micros() as u64,
                });
            }
            if is_keyframe && !got_first_keyframe {
                got_first_keyframe = true;
                on_event(PublisherEvent::StageCompleted {
                    stream_id,
                    stage: ProtocolStage::FirstKeyframe,
                    elapsed_us: connect_start.elapsed().as_micros() as u64,
                });
            }

            let ts_raw = if raw_pts != ffi::AV_NOPTS_VALUE {
                raw_pts
            } else {
                raw_dts
            };
            let pts_us = pts_to_us(ts_raw, stream_tbs[idx]);
            let dts_raw = if raw_dts != ffi::AV_NOPTS_VALUE {
                raw_dts
            } else {
                raw_pts
            };
            let dts_us = pts_to_us(dts_raw, stream_tbs[idx]);

            let mut pts_jumped = false;
            let mut video_gap_us = None;

            if is_video {
                if let Some(prev_wall) = last_video_wall {
                    video_gap_us = Some(now.saturating_duration_since(prev_wall).as_micros() as u64);
                }
                last_video_wall = Some(now);

                // 使用 DTS（解码序单调递增）检测丢帧/时间戳跳变，避免 H.264 B 帧导致 PTS 正常回退被误判为跳变
                if let Some(cur_dts) = dts_us {
                    if let Some(prev_dts) = last_video_dts_us {
                        let delta = cur_dts - prev_dts;
                        if delta < -50_000 || delta > PTS_JUMP_THRESHOLD_US {
                            pts_jumped = true;
                        }
                    }
                    last_video_dts_us = Some(cur_dts);
                }
                if let Some(cur_pts) = pts_us {
                    last_video_pts_us = Some(cur_pts);
                }
            } else if let Some(cur_pts) = pts_us {
                last_audio_pts_us = Some(cur_pts);
            }

            let media_time_us = pts_us.map(|p| {
                let base = *base_media_us.get_or_insert(p);
                p.saturating_sub(base).max(0) as u64
            });

            let av_sync_drift_us = match (last_video_pts_us, last_audio_pts_us) {
                (Some(v), Some(a)) => Some(v.abs_diff(a)),
                _ => None,
            };

            on_event(PublisherEvent::PacketReceived {
                stream_id,
                is_video,
                is_keyframe,
                payload_bytes: size,
                read_elapsed_us,
                media_time_us,
                video_gap_us,
                pts_jumped,
                av_sync_drift_us,
            });
        }

        debug!(stream_id, "拉流任务收到取消信号，优雅退出");
        on_event(PublisherEvent::Stopped { stream_id });
        Ok(())
    }
}
