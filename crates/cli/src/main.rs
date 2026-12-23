use anyhow::{Result, bail};
use clap::Parser;
use sb_core::{BenchConfig, RampUpConfig};
use sb_engine::BenchEngine;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;
use tracing::info;

#[derive(Debug, Parser)]
#[command(name = "streambench-cli", about = "StreamBench 无界面流媒体推流压测工具（不传 -i 时进入交互引导模式）")]
struct Args {
    /// 测试视频素材路径（不传则进入交互式引导）
    #[arg(short, long)]
    input: Option<PathBuf>,

    /// 推流地址模板，支持 {index} 占位符
    #[arg(short, long, default_value = "rtmp://127.0.0.1:1935/live/stream_{index}")]
    url: String,

    /// 并发推流路数（1..=100）
    #[arg(short = 'c', long, default_value_t = 20)]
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

fn prompt_line(prompt: &str) -> Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut buf = String::new();
    let n = io::stdin().read_line(&mut buf)?;
    if n == 0 {
        bail!("输入已结束（EOF），取消启动");
    }
    Ok(buf.trim().to_string())
}

fn prompt_input_path() -> Result<PathBuf> {
    loop {
        let raw = prompt_line("1. 请输入测试视频素材路径 (-i): ")?;
        let cleaned = raw.trim_matches(|c| c == '"' || c == '\'').trim();
        if cleaned.is_empty() {
            println!("   路径不能为空，请重新输入。");
            continue;
        }
        let path = PathBuf::from(cleaned);
        if !path.is_file() {
            println!("   文件不存在或不是有效文件: {}，请重新输入。", path.display());
            continue;
        }
        return Ok(path);
    }
}

fn prompt_string(label: &str, default: &str) -> Result<String> {
    let raw = prompt_line(&format!("{label} [默认: {default}]: "))?;
    if raw.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(raw)
    }
}

fn prompt_usize(label: &str, default: usize, min: usize, max: usize) -> Result<usize> {
    loop {
        let raw = prompt_line(&format!("{label} [默认: {default}]: "))?;
        if raw.is_empty() {
            return Ok(default);
        }
        match raw.parse::<usize>() {
            Ok(v) if (min..=max).contains(&v) => return Ok(v),
            _ => println!("   请输入 {min} 到 {max} 之间的整数。"),
        }
    }
}

fn prompt_u64(label: &str, default: u64) -> Result<u64> {
    loop {
        let raw = prompt_line(&format!("{label} [默认: {default}]: "))?;
        if raw.is_empty() {
            return Ok(default);
        }
        match raw.parse::<u64>() {
            Ok(v) => return Ok(v),
            Err(_) => println!("   请输入有效的非负整数。"),
        }
    }
}

fn prompt_optional_duration(label: &str, default: Option<u64>) -> Result<Option<u64>> {
    let default_hint = match default {
        Some(d) => format!("{d} 秒"),
        None => "不限，按 Ctrl+C 停止".to_string(),
    };
    loop {
        let raw = prompt_line(&format!("{label} [默认: {default_hint}]: "))?;
        if raw.is_empty() {
            return Ok(default);
        }
        match raw.parse::<u64>() {
            Ok(0) => return Ok(None),
            Ok(v) => return Ok(Some(v)),
            Err(_) => println!("   请输入正整数秒数，或直接回车按 Ctrl+C 手动停止。"),
        }
    }
}

fn resolve_args_interactive(mut args: Args) -> Result<BenchConfig> {
    if let Some(input) = args.input {
        return Ok(BenchConfig {
            media_path: input,
            concurrency: args.concurrency,
            url_template: args.url,
            duration: args.duration.map(Duration::from_secs),
            ramp_up: RampUpConfig {
                batch_size: args.batch_size,
                interval_ms: args.ramp_ms,
            },
            ..Default::default()
        });
    }

    if !io::stdin().is_terminal() {
        bail!("未指定 --input (-i)，且当前非交互终端。请通过 -i <文件路径> 指定测试视频素材。");
    }

    println!("=== StreamBench CLI 交互配置引导（直接回车使用默认值）===");
    let media_path = prompt_input_path()?;
    args.url = prompt_string("2. 推流地址模板 (-u)", &args.url)?;
    args.concurrency = prompt_usize("3. 并发推流路数 (-c, 1..=100)", args.concurrency, 1, 100)?;
    args.batch_size = prompt_usize("4. 阶梯加压每批路数 (--batch-size)", args.batch_size, 1, 100)?;
    args.ramp_ms = prompt_u64("5. 阶梯加压批次间隔毫秒 (--ramp-ms)", args.ramp_ms)?;
    args.duration = prompt_optional_duration("6. 压测持续时长/秒 (-d)", args.duration)?;

    let duration_arg = args
        .duration
        .map(|d| format!(" -d {d}"))
        .unwrap_or_default();
    println!(
        "\n等效命令: streambench-cli -i {:?} -u {:?} -c {} --batch-size {} --ramp-ms {}{}\n",
        media_path, args.url, args.concurrency, args.batch_size, args.ramp_ms, duration_arg
    );

    Ok(BenchConfig {
        media_path,
        concurrency: args.concurrency,
        url_template: args.url,
        duration: args.duration.map(Duration::from_secs),
        ramp_up: RampUpConfig {
            batch_size: args.batch_size,
            interval_ms: args.ramp_ms,
        },
        ..Default::default()
    })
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
    let config = resolve_args_interactive(args)?;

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
