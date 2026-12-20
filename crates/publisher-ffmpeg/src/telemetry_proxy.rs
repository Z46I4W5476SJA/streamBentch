use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore};
use sb_core::{ProtocolStage, PublishHandle, PublisherEvent};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tracing::{debug, warn};
use url::Url;

/// 事件上报器（线程安全共享给代理线程与推流线程）
pub type EventSink = Arc<Mutex<Box<dyn Fn(PublisherEvent) + Send>>>;

fn emit(sink: &EventSink, event: PublisherEvent) {
    if let Ok(cb) = sink.lock() {
        cb(event);
    }
}

/// 解析后的 RTMP / RTMPS 远端目标
#[derive(Debug, Clone)]
pub struct ParsedRtmpTarget {
    pub is_tls: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

impl ParsedRtmpTarget {
    pub fn parse(raw_url: &str) -> Option<Self> {
        let parsed = Url::parse(raw_url).ok()?;
        let scheme = parsed.scheme();
        let is_tls = match scheme {
            "rtmp" => false,
            "rtmps" => true,
            _ => return None,
        };
        let host = parsed.host_str()?.to_string();
        let port = parsed.port().unwrap_or(if is_tls { 443 } else { 1935 });
        let mut path_and_query = parsed.path().to_string();
        if path_and_query.is_empty() {
            path_and_query.push('/');
        }
        if let Some(q) = parsed.query() {
            path_and_query.push('?');
            path_and_query.push_str(q);
        }
        Some(Self {
            is_tls,
            host,
            port,
            path_and_query,
        })
    }
}

fn shared_tls_config() -> Arc<ClientConfig> {
    static TLS_CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    TLS_CFG
        .get_or_init(|| {
            let mut root_store = RootCertStore::empty();
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            #[allow(deprecated)]
            let provider = rustls::crypto::ring::default_provider().into();
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("valid default TLS versions")
                .with_root_certificates(root_store)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

/// 轻量级 RTMP 握手与命令阶段嗅探器
/// 仅在建连前几 KB 生效，一旦收到 `NetStream.Publish.Start` 立即关闭扫描，推流热路径零开销
pub struct RtmpSniffer {
    stream_id: u32,
    c2s_bytes: usize,
    s2c_bytes: usize,
    c2s_tail: Vec<u8>,
    s2c_tail: Vec<u8>,
    handshake_start: Option<Instant>,
    handshake_done: bool,
    connect_sent_at: Option<Instant>,
    connect_done: bool,
    create_stream_sent_at: Option<Instant>,
    create_stream_done: bool,
    publish_sent_at: Option<Instant>,
    publish_done: bool,
    done_flag: Arc<AtomicBool>,
}

const RTMP_C0C1_LEN: usize = 1 + 1536;
const RTMP_S0S1S2_LEN: usize = 1 + 1536 + 1536;
const RTMP_C0C1C2_LEN: usize = 1 + 1536 + 1536;
const TAIL_KEEP_BYTES: usize = 64;

impl RtmpSniffer {
    pub fn new(stream_id: u32, done_flag: Arc<AtomicBool>) -> Self {
        Self {
            stream_id,
            c2s_bytes: 0,
            s2c_bytes: 0,
            c2s_tail: Vec::with_capacity(TAIL_KEEP_BYTES),
            s2c_tail: Vec::with_capacity(TAIL_KEEP_BYTES),
            handshake_start: None,
            handshake_done: false,
            connect_sent_at: None,
            connect_done: false,
            create_stream_sent_at: None,
            create_stream_done: false,
            publish_sent_at: None,
            publish_done: false,
            done_flag,
        }
    }

    pub fn on_c2s(&mut self, data: &[u8]) {
        if self.publish_done {
            return;
        }
        let prev = self.c2s_bytes;
        self.c2s_bytes += data.len();

        // 1. 记录 C0+C1 发出的时刻作为 RTMP 握手起点
        if self.handshake_start.is_none() && self.c2s_bytes >= RTMP_C0C1_LEN {
            self.handshake_start = Some(Instant::now());
        }

        // 2. C0+C1+C2 之后开始扫描 RTMP AMF0 命令
        if self.c2s_bytes <= RTMP_C0C1C2_LEN {
            return;
        }
        let cmd_slice = if prev < RTMP_C0C1C2_LEN {
            &data[(RTMP_C0C1C2_LEN - prev)..]
        } else {
            data
        };

        let mut buf = Vec::with_capacity(self.c2s_tail.len() + cmd_slice.len());
        buf.extend_from_slice(&self.c2s_tail);
        buf.extend_from_slice(cmd_slice);

        let now = Instant::now();
        if self.connect_sent_at.is_none() && contains_bytes(&buf, b"connect") {
            self.connect_sent_at = Some(now);
        }
        if self.create_stream_sent_at.is_none() && contains_bytes(&buf, b"createStream") {
            self.create_stream_sent_at = Some(now);
        }
        if self.publish_sent_at.is_none() && contains_bytes(&buf, b"publish") {
            self.publish_sent_at = Some(now);
        }

        keep_tail(&mut self.c2s_tail, &buf);

        // 防御性熔断：超过 64KB 仍未完成则停止扫描，避免影响长推流性能
        if self.c2s_bytes > 65_536 {
            self.done_flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn on_s2c(&mut self, data: &[u8], sink: &EventSink) {
        if self.publish_done {
            return;
        }
        let prev = self.s2c_bytes;
        self.s2c_bytes += data.len();

        // 1. 收到完整 S0+S1+S2（3073 字节），RTMP 握手完成
        if !self.handshake_done && self.s2c_bytes >= RTMP_S0S1S2_LEN {
            self.handshake_done = true;
            if let Some(start) = self.handshake_start {
                emit(
                    sink,
                    PublisherEvent::StageCompleted {
                        stream_id: self.stream_id,
                        stage: ProtocolStage::RtmpHandshake,
                        elapsed_us: start.elapsed().as_micros() as u64,
                    },
                );
            }
        }

        // 2. S0+S1+S2 之后扫描服务端命令响应
        if self.s2c_bytes <= RTMP_S0S1S2_LEN {
            return;
        }
        let cmd_slice = if prev < RTMP_S0S1S2_LEN {
            &data[(RTMP_S0S1S2_LEN - prev)..]
        } else {
            data
        };

        let mut buf = Vec::with_capacity(self.s2c_tail.len() + cmd_slice.len());
        buf.extend_from_slice(&self.s2c_tail);
        buf.extend_from_slice(cmd_slice);

        if !self.connect_done && contains_bytes(&buf, b"NetConnection.Connect.Success") {
            self.connect_done = true;
            if let Some(t) = self.connect_sent_at {
                emit(
                    sink,
                    PublisherEvent::StageCompleted {
                        stream_id: self.stream_id,
                        stage: ProtocolStage::RtmpConnect,
                        elapsed_us: t.elapsed().as_micros() as u64,
                    },
                );
            }
        }

        if !self.create_stream_done
            && self.create_stream_sent_at.is_some()
            && contains_bytes(&buf, b"_result")
        {
            // 避免把 connect 的 _result 误判为 createStream（connect 响应通常早于 createStream 发出）
            if self.connect_done {
                self.create_stream_done = true;
                if let Some(t) = self.create_stream_sent_at {
                    emit(
                        sink,
                        PublisherEvent::StageCompleted {
                            stream_id: self.stream_id,
                            stage: ProtocolStage::RtmpCreateStream,
                            elapsed_us: t.elapsed().as_micros() as u64,
                        },
                    );
                }
            }
        }

        if !self.publish_done && contains_bytes(&buf, b"NetStream.Publish.Start") {
            self.publish_done = true;
            if let Some(t) = self.publish_sent_at {
                emit(
                    sink,
                    PublisherEvent::StageCompleted {
                        stream_id: self.stream_id,
                        stage: ProtocolStage::RtmpPublish,
                        elapsed_us: t.elapsed().as_micros() as u64,
                    },
                );
            }
            self.done_flag.store(true, Ordering::Relaxed);
        }

        keep_tail(&mut self.s2c_tail, &buf);
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn keep_tail(tail: &mut Vec<u8>, buf: &[u8]) {
    tail.clear();
    let keep = buf.len().min(TAIL_KEEP_BYTES);
    tail.extend_from_slice(&buf[buf.len() - keep..]);
}

/// 进程内透明协议观测代理句柄
pub struct TelemetryProxyGuard {
    local_url: String,
    stop_flag: Arc<AtomicBool>,
}

impl TelemetryProxyGuard {
    /// 若目标为 `rtmp://` 或 `rtmps://`，启动本地一次性透明观测代理并返回本地代理 URL；
    /// 其他协议返回 `None`，调用方直接走 FFmpeg 原生连接。
    pub fn try_start(
        stream_id: u32,
        target_url: &str,
        io_timeout_ms: u64,
        handle: PublishHandle,
        sink: EventSink,
    ) -> Option<Self> {
        let parsed = ParsedRtmpTarget::parse(target_url)?;
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let local_port = listener.local_addr().ok()?.port();
        // FFmpeg 连接本地明文回环（< 0.05ms），TLS 由代理统一对接远端以精确测量 TLS 握手耗时
        let local_url = format!("rtmp://127.0.0.1:{local_port}{}", parsed.path_and_query);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = stop_flag.clone();
        let timeout = Duration::from_millis(io_timeout_ms.max(1000));

        let spawn_res = std::thread::Builder::new()
            .name(format!("sb-proxy-{stream_id:03}"))
            .spawn(move || {
                if let Err(err) = run_proxy(
                    stream_id,
                    listener,
                    parsed,
                    timeout,
                    handle,
                    stop_clone,
                    sink,
                ) {
                    debug!(stream_id, error = %err, "协议观测代理结束");
                }
            });

        if spawn_res.is_err() {
            return None;
        }

        Some(Self {
            local_url,
            stop_flag,
        })
    }

    pub fn local_url(&self) -> &str {
        &self.local_url
    }
}

impl Drop for TelemetryProxyGuard {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

fn run_proxy(
    stream_id: u32,
    listener: TcpListener,
    target: ParsedRtmpTarget,
    timeout: Duration,
    handle: PublishHandle,
    stop_flag: Arc<AtomicBool>,
    sink: EventSink,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let accept_deadline = Instant::now() + timeout;

    let local_stream = loop {
        if handle.is_cancelled() || stop_flag.load(Ordering::SeqCst) {
            return Ok(());
        }
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= accept_deadline {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "等待 FFmpeg 本地连接超时"));
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => return Err(e),
        }
    };
    local_stream.set_nonblocking(false)?;
    let _ = local_stream.set_nodelay(true);

    // 阶段 1: DNS 解析耗时
    let t_dns = Instant::now();
    let addrs: Vec<_> = (target.host.as_str(), target.port)
        .to_socket_addrs()?
        .collect();
    let remote_addr = addrs
        .into_iter()
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "DNS 解析未返回地址"))?;
    emit(
        &sink,
        PublisherEvent::StageCompleted {
            stream_id,
            stage: ProtocolStage::DnsResolve,
            elapsed_us: t_dns.elapsed().as_micros() as u64,
        },
    );

    // 阶段 2: TCP 建连耗时
    let t_tcp = Instant::now();
    let remote_tcp = TcpStream::connect_timeout(&remote_addr, timeout)?;
    let _ = remote_tcp.set_nodelay(true);
    emit(
        &sink,
        PublisherEvent::StageCompleted {
            stream_id,
            stage: ProtocolStage::TcpConnect,
            elapsed_us: t_tcp.elapsed().as_micros() as u64,
        },
    );

    let done_flag = Arc::new(AtomicBool::new(false));
    let sniffer = Arc::new(Mutex::new(RtmpSniffer::new(stream_id, done_flag.clone())));

    if target.is_tls {
        // 阶段 3: TLS 握手耗时
        let server_name = ServerName::try_from(target.host.clone())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "无效的 TLS SNI 主机名"))?;
        let mut tls_conn = ClientConnection::new(shared_tls_config(), server_name)
            .map_err(|e| io::Error::other(format!("创建 TLS 连接失败: {e}")))?;

        let mut remote_tcp = remote_tcp;
        remote_tcp.set_read_timeout(Some(timeout))?;
        remote_tcp.set_write_timeout(Some(timeout))?;

        let t_tls = Instant::now();
        while tls_conn.is_handshaking() {
            tls_conn.complete_io(&mut remote_tcp)?;
        }
        emit(
            &sink,
            PublisherEvent::StageCompleted {
                stream_id,
                stage: ProtocolStage::TlsHandshake,
                elapsed_us: t_tls.elapsed().as_micros() as u64,
            },
        );

        relay_tls(
            local_stream,
            remote_tcp,
            tls_conn,
            sniffer,
            done_flag,
            handle,
            stop_flag,
            sink,
        )?;
    } else {
        relay_plain(
            local_stream,
            remote_tcp,
            sniffer,
            done_flag,
            handle,
            stop_flag,
            sink,
        )?;
    }

    Ok(())
}

/// 明文 RTMP 双向转发（建连完成后热路径零锁透传）
fn relay_plain(
    mut local_r: TcpStream,
    mut remote_w: TcpStream,
    sniffer: Arc<Mutex<RtmpSniffer>>,
    done_flag: Arc<AtomicBool>,
    handle: PublishHandle,
    stop_flag: Arc<AtomicBool>,
    sink: EventSink,
) -> io::Result<()> {
    let mut local_w = local_r.try_clone()?;
    let mut remote_r = remote_w.try_clone()?;

    let _ = local_r.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = remote_r.set_read_timeout(Some(Duration::from_millis(200)));

    let sniffer_s2c = sniffer.clone();
    let done_s2c = done_flag.clone();
    let handle_s2c = handle.clone();
    let stop_s2c = stop_flag.clone();
    let sink_s2c = sink.clone();

    let s2c_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            if handle_s2c.is_cancelled() || stop_s2c.load(Ordering::Relaxed) {
                break;
            }
            match remote_r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if !done_s2c.load(Ordering::Relaxed) {
                        if let Ok(mut s) = sniffer_s2c.lock() {
                            s.on_s2c(&buf[..n], &sink_s2c);
                        }
                    }
                    if local_w.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {
                    continue;
                }
                Err(_) => break,
            }
        }
        // 远端一旦断开，立刻通知 C->S 退出并双向关闭本地连接，使 FFmpeg 毫秒级感知断流
        stop_s2c.store(true, Ordering::SeqCst);
        let _ = local_w.shutdown(Shutdown::Both);
    });

    let mut buf = [0u8; 32 * 1024];
    loop {
        if handle.is_cancelled() || stop_flag.load(Ordering::Relaxed) {
            break;
        }
        match local_r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if !done_flag.load(Ordering::Relaxed) {
                    if let Ok(mut s) = sniffer.lock() {
                        s.on_c2s(&buf[..n]);
                    }
                }
                if remote_w.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {
                continue;
            }
            Err(_) => break,
        }
    }

    stop_flag.store(true, Ordering::SeqCst);
    let _ = remote_w.shutdown(Shutdown::Both);
    let _ = local_r.shutdown(Shutdown::Both);
    let _ = s2c_thread.join();
    Ok(())
}

/// RTMPS 双向非阻塞轮询转发（单线程安全驱动 rustls，无锁竞争与死锁风险）
#[allow(clippy::too_many_arguments)]
fn relay_tls(
    mut local: TcpStream,
    mut remote: TcpStream,
    mut tls: ClientConnection,
    sniffer: Arc<Mutex<RtmpSniffer>>,
    done_flag: Arc<AtomicBool>,
    handle: PublishHandle,
    stop_flag: Arc<AtomicBool>,
    sink: EventSink,
) -> io::Result<()> {
    local.set_nonblocking(true)?;
    remote.set_nonblocking(true)?;

    let mut local_buf = [0u8; 32 * 1024];
    let mut plain_buf = [0u8; 16 * 1024];

    loop {
        if handle.is_cancelled() || stop_flag.load(Ordering::Relaxed) {
            break;
        }
        let mut progressed = false;

        // 1. C -> S: 读本地 FFmpeg 明文，加密写给远端
        match local.read(&mut local_buf) {
            Ok(0) => break,
            Ok(n) => {
                progressed = true;
                if !done_flag.load(Ordering::Relaxed) {
                    if let Ok(mut s) = sniffer.lock() {
                        s.on_c2s(&local_buf[..n]);
                    }
                }
                tls.writer().write_all(&local_buf[..n])?;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }

        // 将 TLS 加密缓冲刷入远端 Socket
        while tls.wants_write() {
            match tls.write_tls(&mut remote) {
                Ok(0) => break,
                Ok(_) => progressed = true,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }

        // 2. S -> C: 读远端密文，解密转发回本地 FFmpeg
        match tls.read_tls(&mut remote) {
            Ok(0) => break,
            Ok(_) => {
                progressed = true;
                if let Err(e) = tls.process_new_packets() {
                    warn!(error = %e, "TLS 解密失败");
                    break;
                }
                loop {
                    match tls.reader().read(&mut plain_buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if !done_flag.load(Ordering::Relaxed) {
                                if let Ok(mut s) = sniffer.lock() {
                                    s.on_s2c(&plain_buf[..n], &sink);
                                }
                            }
                            write_all_nonblocking(&mut local, &plain_buf[..n])?;
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(e) => return Err(e),
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }

        if !progressed {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    let _ = remote.shutdown(Shutdown::Both);
    let _ = local.shutdown(Shutdown::Both);
    Ok(())
}

fn write_all_nonblocking(stream: &mut TcpStream, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        match stream.write(data) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "本地写回失败")),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_micros(200));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rtmp_and_rtmps_urls() {
        let a = ParsedRtmpTarget::parse("rtmp://127.0.0.1/live/s1?k=v").unwrap();
        assert!(!a.is_tls);
        assert_eq!(a.host, "127.0.0.1");
        assert_eq!(a.port, 1935);
        assert_eq!(a.path_and_query, "/live/s1?k=v");

        let b = ParsedRtmpTarget::parse("rtmps://push.example.com/app/test").unwrap();
        assert!(b.is_tls);
        assert_eq!(b.port, 443);

        assert!(ParsedRtmpTarget::parse("srt://127.0.0.1:9000").is_none());
    }

    #[test]
    fn rtmp_sniffer_detects_all_stages() {
        let done = Arc::new(AtomicBool::new(false));
        let mut sniffer = RtmpSniffer::new(1, done.clone());
        let stages = Arc::new(Mutex::new(Vec::<ProtocolStage>::new()));
        let stages_cb = stages.clone();
        let sink: EventSink = Arc::new(Mutex::new(Box::new(move |ev| {
            if let PublisherEvent::StageCompleted { stage, .. } = ev {
                stages_cb.lock().unwrap().push(stage);
            }
        })));

        // C0+C1 (1537B) -> S0+S1+S2 (3073B) -> C2 (1536B)
        sniffer.on_c2s(&vec![0u8; RTMP_C0C1_LEN]);
        sniffer.on_s2c(&vec![0u8; RTMP_S0S1S2_LEN], &sink);
        sniffer.on_c2s(&vec![0u8; 1536]);

        // connect -> NetConnection.Connect.Success
        sniffer.on_c2s(b"\x02\x00\x07connect\x00");
        sniffer.on_s2c(b"_result NetConnection.Connect.Success", &sink);

        // createStream -> _result
        sniffer.on_c2s(b"\x02\x00\x0ccreateStream");
        sniffer.on_s2c(b"\x02\x00\x07_result", &sink);

        // publish -> NetStream.Publish.Start
        sniffer.on_c2s(b"\x02\x00\x07publish");
        sniffer.on_s2c(b"onStatus NetStream.Publish.Start", &sink);

        assert!(done.load(Ordering::Relaxed));
        let recorded = stages.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                ProtocolStage::RtmpHandshake,
                ProtocolStage::RtmpConnect,
                ProtocolStage::RtmpCreateStream,
                ProtocolStage::RtmpPublish,
            ]
        );
    }
}
