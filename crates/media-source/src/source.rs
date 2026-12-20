use crate::probe::{MediaInfo, extract_media_info, path_to_cstring};
use rsmpeg::avcodec::AVCodecParameters;
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::ffi;
use sb_core::{BenchError, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tracing::info;

/// 线程安全的只读 AVCodecParameters 包装
/// 创建后永不修改，仅对外提供深拷贝，供 100 路推流线程独立初始化输出流
pub struct SharedCodecParams {
    inner: AVCodecParameters,
}

// SAFETY: SharedCodecParams 构造后不再提供任何可变引用，多线程只读调用 avcodec_parameters_copy 是安全的
unsafe impl Send for SharedCodecParams {}
unsafe impl Sync for SharedCodecParams {}

impl std::fmt::Debug for SharedCodecParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedCodecParams")
            .field("codec_id", &self.inner.codec_id)
            .field("width", &self.inner.width)
            .field("height", &self.inner.height)
            .field("sample_rate", &self.inner.sample_rate)
            .finish()
    }
}

impl SharedCodecParams {
    pub fn from_ref(src: &rsmpeg::avcodec::AVCodecParametersRef<'_>) -> Self {
        let mut dst = AVCodecParameters::new();
        dst.copy(src);
        // 清空 codec_tag，交由目标封装器（如 flv/mpegts）自动选择兼容 tag
        unsafe {
            (*dst.as_mut_ptr()).codec_tag = 0;
        }
        Self { inner: dst }
    }

    /// 深拷贝一份独立的 AVCodecParameters 给单路输出流使用
    pub fn clone_params(&self) -> AVCodecParameters {
        let mut dst = AVCodecParameters::new();
        dst.copy(&self.inner);
        dst
    }
}

/// 轨道元数据（只保留选中的视频/音频流）
#[derive(Debug)]
pub struct StreamSpec {
    pub input_stream_index: i32,
    pub output_stream_index: i32,
    pub is_video: bool,
    pub time_base: ffi::AVRational,
    pub codec_params: SharedCodecParams,
}

/// 内存中缓存的单个编码数据包（供 100 路只读共享，避免重复解封装）
#[derive(Debug, Clone)]
pub struct CachedPacket {
    /// 映射后的输出流索引（0, 1...）
    pub stream_index: i32,
    pub is_video: bool,
    pub is_keyframe: bool,
    /// 原始流时间基下的 PTS / DTS / Duration
    pub pts: i64,
    pub dts: i64,
    pub duration: i64,
    /// 统一换算到微秒的展示/发送时间（相对素材起点，>= 0）
    pub pts_us: i64,
    pub data: Arc<[u8]>,
}

/// 一次性解封装后的只读共享媒体源
#[derive(Debug)]
pub struct SharedMediaSource {
    pub info: MediaInfo,
    pub streams: Vec<StreamSpec>,
    pub packets: Vec<CachedPacket>,
    pub video_packet_count: usize,
    pub audio_packet_count: usize,
    pub keyframe_count: usize,
    pub cached_bytes: usize,
    /// 单次循环总时长（微秒），用于循环推流时无缝衔接时间戳
    pub loop_duration_us: i64,
    /// 估算平均 GOP 间隔（秒）
    pub estimated_gop_secs: Option<f64>,
}

fn ts_to_us(ts: i64, tb: ffi::AVRational) -> Option<i64> {
    if ts == ffi::AV_NOPTS_VALUE || tb.den <= 0 || tb.num <= 0 {
        return None;
    }
    let us_tb = ffi::AVRational {
        num: 1,
        den: 1_000_000,
    };
    Some(unsafe { ffi::av_rescale_q(ts, tb, us_tb) })
}

impl SharedMediaSource {
    /// 加载并一次性解封装测试素材到共享内存（供最多 100 路并发只读复用）
    pub fn load(path: &Path) -> Result<Arc<Self>> {
        if !path.exists() {
            return Err(BenchError::Media(format!(
                "无法加载测试素材，文件不存在: {}",
                path.display()
            )));
        }

        let c_path = path_to_cstring(path)?;
        let mut input_ctx = AVFormatContextInput::open(&c_path)
            .map_err(|e| BenchError::Media(format!("FFmpeg 打开素材失败: {e}")))?;

        let mut info = extract_media_info(path, &input_ctx);

        // 选取最优视频流与最优音频流，过滤字幕/数据等不适合推流的轨道
        let mut streams = Vec::new();
        let mut index_map: HashMap<i32, usize> = HashMap::new();
        let mut has_video = false;
        let mut has_audio = false;

        for stream in input_ctx.streams() {
            let par = stream.codecpar();
            let ctype = par.codec_type;
            let is_video = ctype == ffi::AVMEDIA_TYPE_VIDEO;
            let is_audio = ctype == ffi::AVMEDIA_TYPE_AUDIO;

            if (is_video && !has_video) || (is_audio && !has_audio) {
                if is_video {
                    has_video = true;
                } else {
                    has_audio = true;
                }
                let out_idx = streams.len();
                let in_idx = stream.index;
                index_map.insert(in_idx, out_idx);
                streams.push(StreamSpec {
                    input_stream_index: in_idx,
                    output_stream_index: out_idx as i32,
                    is_video,
                    time_base: stream.time_base,
                    codec_params: SharedCodecParams::from_ref(&par),
                });
            }
        }

        if streams.is_empty() {
            return Err(BenchError::Media(
                "素材中未找到可用的视频或音频流".to_string(),
            ));
        }

        let mut packets = Vec::new();
        let mut video_packet_count = 0usize;
        let mut audio_packet_count = 0usize;
        let mut keyframe_count = 0usize;
        let mut cached_bytes = 0usize;
        let mut first_ts_us: Option<i64> = None;
        let mut max_end_us: i64 = 0;

        while let Some(pkt) = input_ctx
            .read_packet()
            .map_err(|e| BenchError::Media(format!("读取媒体包失败: {e}")))?
        {
            let Some(&spec_idx) = index_map.get(&pkt.stream_index) else {
                continue;
            };
            let spec = &streams[spec_idx];

            if pkt.data.is_null() || pkt.size <= 0 {
                continue;
            }

            // 将编码后的裸数据拷贝到只读 Arc<[u8]>，跨线程零锁共享
            let raw_bytes: Arc<[u8]> = unsafe {
                let slice = std::slice::from_raw_parts(pkt.data, pkt.size as usize);
                Arc::from(slice)
            };
            cached_bytes += raw_bytes.len();

            let is_keyframe = (pkt.flags & ffi::AV_PKT_FLAG_KEY as i32) != 0;
            if spec.is_video {
                video_packet_count += 1;
                if is_keyframe {
                    keyframe_count += 1;
                }
            } else {
                audio_packet_count += 1;
            }

            let base_ts = if pkt.dts != ffi::AV_NOPTS_VALUE {
                pkt.dts
            } else {
                pkt.pts
            };
            let raw_us = ts_to_us(base_ts, spec.time_base).unwrap_or(0);
            let origin = *first_ts_us.get_or_insert(raw_us);
            let rel_us = (raw_us - origin).max(0);
            let dur_us = ts_to_us(pkt.duration, spec.time_base).unwrap_or(0).max(0);
            if rel_us + dur_us > max_end_us {
                max_end_us = rel_us + dur_us;
            }

            packets.push(CachedPacket {
                stream_index: spec.output_stream_index,
                is_video: spec.is_video,
                is_keyframe,
                pts: pkt.pts,
                dts: pkt.dts,
                duration: pkt.duration,
                pts_us: rel_us,
                data: raw_bytes,
            });
        }

        if packets.is_empty() {
            return Err(BenchError::Media(
                "解封装后未读取到任何有效音视频包".to_string(),
            ));
        }

        let loop_duration_us = if max_end_us > 0 {
            max_end_us
        } else {
            (info.duration_secs * 1_000_000.0) as i64
        }
        .max(40_000);

        // 通过实测视频帧 PTS 间隔复核 CFR / VFR（排序后算相邻差，不受 B 帧编码乱序影响）
        let mut video_pts_us: Vec<i64> = packets
            .iter()
            .filter(|p| p.is_video)
            .map(|p| p.pts_us)
            .collect();
        if video_pts_us.len() >= 2 {
            video_pts_us.sort_unstable();
            let mut max_gap_us: i64 = 0;
            for w in video_pts_us.windows(2) {
                let gap = w[1].saturating_sub(w[0]);
                if gap > max_gap_us {
                    max_gap_us = gap;
                }
            }
            let max_gap_ms = max_gap_us as f64 / 1000.0;
            info.max_video_gap_ms = Some(max_gap_ms);
            if let Some(fps) = info.fps.filter(|f| *f > 0.0) {
                let nominal_gap_ms = 1000.0 / fps;
                if max_gap_ms > nominal_gap_ms * 1.8 && max_gap_ms > 80.0 {
                    info.is_vfr = Some(true);
                }
            }
        }

        let estimated_gop_secs = if keyframe_count > 0 && loop_duration_us > 0 {
            Some((loop_duration_us as f64 / 1_000_000.0) / keyframe_count as f64)
        } else {
            None
        };

        info!(
            path = %info.path,
            streams = streams.len(),
            packets = packets.len(),
            video_packets = video_packet_count,
            audio_packets = audio_packet_count,
            keyframes = keyframe_count,
            cached_mb = format_args!("{:.2}", cached_bytes as f64 / (1024.0 * 1024.0)),
            loop_secs = format_args!("{:.2}", loop_duration_us as f64 / 1_000_000.0),
            "素材一次性解封装完成，已加载至共享内存"
        );

        Ok(Arc::new(Self {
            info,
            streams,
            packets,
            video_packet_count,
            audio_packet_count,
            keyframe_count,
            cached_bytes,
            loop_duration_us,
            estimated_gop_secs,
        }))
    }

    pub fn packet_count(&self) -> usize {
        self.packets.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::probe_file;
    use std::process::Command;

    #[test]
    fn probe_and_load_generated_flv() {
        let test_path = std::env::temp_dir().join("streambench_test_sample.flv");
        let status = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=1280x720:rate=25:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=48000:duration=2",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-f",
                "flv",
                test_path.to_str().unwrap(),
            ])
            .status()
            .expect("需要系统安装 ffmpeg 生成测试素材");
        assert!(status.success(), "ffmpeg 生成测试视频失败");

        let info = probe_file(&test_path).expect("probe_file 失败");
        assert_eq!(info.video_codec.as_deref(), Some("h264"));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.width, Some(1280));
        assert_eq!(info.height, Some(720));

        let src = SharedMediaSource::load(&test_path).expect("SharedMediaSource::load 失败");
        assert_eq!(src.streams.len(), 2);
        assert!(src.video_packet_count >= 45, "视频帧数异常: {}", src.video_packet_count);
        assert!(src.audio_packet_count >= 80, "音频帧数异常: {}", src.audio_packet_count);
        assert!(src.keyframe_count >= 1);
        assert!(src.cached_bytes > 0);
        assert!(src.loop_duration_us >= 1_800_000);

        let _ = std::fs::remove_file(&test_path);
    }
}
