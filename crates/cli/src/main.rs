use anyhow::Result;
use clap::Parser;
use sb_core::{BenchConfig, RampUpConfig};
use sb_engine::BenchEngine;
use std::path::PathBuf;
use std::time::Duration;
use tracing::info;

#[derive(Debug, Parser)]
#[command(name = "streambench-cli", about = "StreamBench 无界面流媒体推流压测工具")]
struct Args {
    /// 测试视频素材路径
    #[arg(short, long)]
    input: PathBuf,

    /// 推流地址模板，支持 {index} 占位符
    #[arg(short, long, default_value = "rtmp://127.0.0.1:1935/live/stream_{index}")]
    url: String,

    /// 并发推流路数（1..=100）
    #[arg(short = 'c', long, default_value_t = 1)]
    concurrency: usize,

    /// 阶梯加压每批路数
    #[arg(long, default_value_t = 5)]
    batch_size: usize,

    /// 阶梯加压批次间隔（毫秒）
    #[arg(long, default_value_t = 500)]
    ramp_ms: u64,

    /// 压测持续时长（秒，不传则按 Ctrl+C 手动停止）
    #[arg(short = 'd', long)]
    duration: Option<u64>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let args = Args::parse();
    let config = BenchConfig {
        media_path: args.input,
        concurrency: args.concurrency,
        url_template: args.url,
        duration: args.duration.map(Duration::from_secs),
        ramp_up: RampUpConfig {
            batch_size: args.batch_size,
            interval_ms: args.ramp_ms,
        },
        ..Default::default()
    };

    let mut engine = BenchEngine::new();
    engine.start(&config)?;

    info!("压测已启动，按 Ctrl+C 停止...");
    let mut ticker = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("收到 Ctrl+C，正在停止全部推流任务...");
                break;
            }
            _ = ticker.tick() => {
                let snap = engine.snapshot();
                info!(
                    publishing = snap.publishing_count,
                    stalled = snap.stalled_count,
                    connecting = snap.connecting_count,
                    failed = snap.failed_count,
                    total = snap.total_tasks,
                    bitrate_mbps = format_args!("{:.2}", snap.total_bitrate_mbps),
                    total_mb = format_args!("{:.2}", snap.total_bytes_sent as f64 / (1024.0 * 1024.0)),
                    cpu = format_args!("{:.1}%", snap.cpu_usage_percent),
                    mem_mb = format_args!("{:.1}", snap.memory_used_mb),
                    "实时压测状态"
                );
                if !engine.is_active() {
                    break;
                }
            }
        }
    }

    engine.stop_all();
    Ok(())
}
