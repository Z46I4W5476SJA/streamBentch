use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("dist") => {
            if let Err(err) = build_dist() {
                eprintln!("打包失败: {err}");
                exit(1);
            }
        }
        _ => {
            eprintln!("用法: cargo dist");
            exit(1);
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("无法定位 workspace 根目录")
        .to_path_buf()
}

fn build_dist() -> Result<(), String> {
    let root = workspace_root();
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());

    println!("==> 1. 编译 Release 可执行文件 (sb-gui / sb-cli)...");
    let status = Command::new(&cargo)
        .current_dir(&root)
        .args(["build", "--release", "-p", "sb-gui", "-p", "sb-cli"])
        .status()
        .map_err(|e| format!("启动 cargo 失败: {e}"))?;
    if !status.success() {
        return Err("cargo build --release 失败".to_string());
    }

    let os = env::consts::OS;
    let arch = env::consts::ARCH;
    let dist_dir = root.join("dist").join(format!("StreamBench-{os}-{arch}"));

    if dist_dir.exists() {
        fs::remove_dir_all(&dist_dir).map_err(|e| format!("清理旧 dist 目录失败: {e}"))?;
    }
    fs::create_dir_all(&dist_dir).map_err(|e| format!("创建 dist 目录失败: {e}"))?;

    println!("==> 2. 复制干净的可执行文件到 {}...", dist_dir.display());
    let release_dir = root.join("target").join("release");
    let exe_suffix = env::consts::EXE_SUFFIX;

    for bin in ["streambench", "streambench-cli"] {
        let filename = format!("{bin}{exe_suffix}");
        let src = release_dir.join(&filename);
        if !src.is_file() {
            return Err(format!("未找到编译产物: {}", src.display()));
        }
        fs::copy(&src, dist_dir.join(&filename))
            .map_err(|e| format!("复制 {filename} 失败: {e}"))?;
    }

    // Windows 下自动收集 FFmpeg 运行期 DLL，保证发给用户即可双击运行
    if os == "windows" {
        copy_windows_ffmpeg_dlls(&dist_dir)?;
    }

    println!("==> 打包完成！干净分发目录: {}", dist_dir.display());
    Ok(())
}

fn copy_windows_ffmpeg_dlls(dist_dir: &Path) -> Result<(), String> {
    let mut candidates = Vec::new();
    if let Ok(bin_dir) = env::var("FFMPEG_BIN_DIR") {
        candidates.push(PathBuf::from(bin_dir));
    }
    if let Ok(libs_dir) = env::var("FFMPEG_LIBS_DIR") {
        let p = PathBuf::from(libs_dir);
        if let Some(parent) = p.parent() {
            candidates.push(parent.join("bin"));
        }
        candidates.push(p);
    }
    if let Ok(path_var) = env::var("PATH") {
        for entry in env::split_paths(&path_var) {
            candidates.push(entry);
        }
    }

    let prefixes = [
        "avcodec-",
        "avdevice-",
        "avfilter-",
        "avformat-",
        "avutil-",
        "swresample-",
        "swscale-",
    ];

    for dir in candidates {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut matched_ffmpeg = false;
        let mut dlls = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".dll") {
                if prefixes.iter().any(|p| lower.starts_with(p)) {
                    matched_ffmpeg = true;
                }
                dlls.push((name.to_string(), path));
            }
        }
        if matched_ffmpeg {
            println!("==> 3. 复制 FFmpeg 运行期 DLL ({})...", dir.display());
            for (name, path) in dlls {
                fs::copy(&path, dist_dir.join(&name))
                    .map_err(|e| format!("复制 {name} 失败: {e}"))?;
            }
            return Ok(());
        }
    }

    println!("提示: 未在环境变量或 PATH 中发现 FFmpeg DLL，若目标机器无全局环境请手动复制 *.dll 到 dist 目录。");
    Ok(())
}
