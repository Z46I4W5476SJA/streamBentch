use sb_core::ProtocolStage;

/// 预留：用于对接自定义 FFmpeg Metrics Patch 的协议阶段回调桥接
/// 当后续为 FFmpeg 添加 TCP/TLS/RTMP 握手事件钩子时，在此将 C 回调转为 Rust `PublisherEvent`
pub struct ProtocolHookBridge;

impl ProtocolHookBridge {
    pub fn supported_stages() -> &'static [ProtocolStage] {
        &[
            ProtocolStage::DnsResolve,
            ProtocolStage::TcpConnect,
            ProtocolStage::TlsHandshake,
            ProtocolStage::RtmpHandshake,
            ProtocolStage::RtmpConnect,
            ProtocolStage::RtmpCreateStream,
            ProtocolStage::RtmpPublish,
        ]
    }
}
