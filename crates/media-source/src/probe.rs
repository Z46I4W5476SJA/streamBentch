use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::ffi;
use sb_core::{BenchError, Result};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::path::Path;
use tracing::debug;

/// 素材基础探测信息（供 GUI 素材库和压测报告展示）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaInfo {
    pub path: String,
    pub format_name: String,
    pub duration_secs: f64,
    pub bitrate_kbps: f64,
    pub stream_count: usize,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    /// 是否为可变帧率（true = VFR，false = CFR，None = 无视频轨）
    pub is_vfr: Option<bool>,
    /// 实测相邻视频帧的最大时间间隔（毫秒，用于辅助识别 VFR）
    pub max_video_gap_ms: Option<f64>,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u32>,
}

pub(crate) fn path_to_cstring(path: &Path) -> Result<CString> {
    let s = path.to_str().ok_or_else(|| {
        BenchError::Media(format!("文件路径包含非 UTF-8 字符: {}", path.display()))
    })?;
    CString::new(s).map_err(|_| BenchError::Media("文件路径包含非法空字节".to_string()))
}

pub(crate) fn codec_id_name(codec_id: ffi::AVCodecID) -> String {
    unsafe {
        let ptr = ffi::avcodec_get_name(codec_id);
        if ptr.is_null() {
            "unknown".to_string()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

pub(crate) fn rational_to_f64(r: ffi::AVRational) -> Option<f64> {
    if r.den > 0 && r.num > 0 {
        Some(r.num as f64 / r.den as f64)
    } else {
        None
    }
}

pub(crate) fn extract_media_info(path: &Path, input_ctx: &AVFormatContextInput) -> MediaInfo {
    let format_name = input_ctx.iformat().name().to_string_lossy().into_owned();

    let duration_secs = if input_ctx.duration != ffi::AV_NOPTS_VALUE && input_ctx.duration > 0 {
        input_ctx.duration as f64 / ffi::AV_TIME_BASE as f64
    } else {
        0.0
    };

    let bitrate_kbps = if input_ctx.bit_rate > 0 {
        input_ctx.bit_rate as f64 / 1000.0
    } else {
        0.0
    };

    let streams = input_ctx.streams();
    let mut info = MediaInfo {
        path: path.display().to_string(),
        format_name,
        duration_secs,
        bitrate_kbps,
        stream_count: streams.len(),
        ..Default::default()
    };

    for stream in streams {
        let par = stream.codecpar();
        match par.codec_type {
            x if x == ffi::AVMEDIA_TYPE_VIDEO && info.video_codec.is_none() => {
                info.video_codec = Some(codec_id_name(par.codec_id));
                if par.width > 0 && par.height > 0 {
                    info.width = Some(par.width as u32);
                    info.height = Some(par.height as u32);
                }
                let avg_fps = rational_to_f64(stream.avg_frame_rate);
                let r_fps = rational_to_f64(stream.r_frame_rate);
                info.fps = avg_fps.or(r_fps);
                info.is_vfr = match (avg_fps, r_fps) {
                    (Some(a), Some(r)) if a > 0.0 && r > 0.0 => {
                        let ratio = (a - r).abs() / r.max(a);
                        Some(ratio > 0.05)
                    }
                    _ => Some(false),
                };
            }
            x if x == ffi::AVMEDIA_TYPE_AUDIO && info.audio_codec.is_none() => {
                info.audio_codec = Some(codec_id_name(par.codec_id));
                if par.sample_rate > 0 {
                    info.audio_sample_rate = Some(par.sample_rate as u32);
                }
                let channels = par.ch_layout.nb_channels;
                if channels > 0 {
                    info.audio_channels = Some(channels as u32);
                }
            }
            _ => {}
        }
    }

    info
}

/// 使用 FFmpeg SDK (`rsmpeg`) 探测本地视频文件元信息
pub fn probe_file(path: &Path) -> Result<MediaInfo> {
    if !path.exists() {
        return Err(BenchError::Media(format!(
            "测试素材文件不存在: {}",
            path.display()
        )));
    }

    let c_path = path_to_cstring(path)?;
    let input_ctx = AVFormatContextInput::open(&c_path)
        .map_err(|e| BenchError::Media(format!("FFmpeg 打开素材失败: {e}")))?;

    let info = extract_media_info(path, &input_ctx);
    debug!(
        path = %info.path,
        format = %info.format_name,
        duration_secs = info.duration_secs,
        video = ?info.video_codec,
        audio = ?info.audio_codec,
        "素材探测完成"
    );
    Ok(info)
}
