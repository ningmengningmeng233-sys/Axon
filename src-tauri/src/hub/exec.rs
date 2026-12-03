//! 子进程安全执行（防 Windows 4KB 管道死锁）与外部二进制路径统一发现源。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const MAX_PIPE_CAPTURE_BYTES: usize = 256 * 1024;

#[allow(unused_mut)]
pub fn hidden_command(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[allow(unused_mut)]
pub fn hidden_command_str(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn spawn_pipe_drainer<R: Read + Send + 'static>(
    mut reader: R,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        while let Ok(n) = reader.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let remaining = MAX_PIPE_CAPTURE_BYTES.saturating_sub(buf.len());
            if remaining > 0 {
                buf.extend_from_slice(&chunk[..n.min(remaining)]);
            }
        }
        buf
    })
}

/// 执行短时外部命令并实时排空 stdout/stderr，避免 Windows 管道缓冲写满触发假死锁。
pub fn run_cmd_timeout(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = hidden_command(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 {}: {}", bin.display(), e))?;

    let out_handle = child.stdout.take().map(spawn_pipe_drainer);
    let err_handle = child.stderr.take().map(spawn_pipe_drainer);

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout_bytes = out_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                let stderr_bytes = err_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                let stdout = String::from_utf8_lossy(&stdout_bytes).to_string();
                let stderr = String::from_utf8_lossy(&stderr_bytes).to_string();
                if status.success() {
                    return Ok(stdout);
                }
                let msg = if !stderr.trim().is_empty() {
                    stderr.trim().to_string()
                } else {
                    stdout.trim().to_string()
                };
                return Err(if msg.is_empty() {
                    format!("命令退出码 {:?}", status.code())
                } else {
                    msg
                });
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("命令执行超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => return Err(format!("等待命令失败: {}", e)),
        }
    }
}

pub fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// 唯一 Tailscale CLI 发现入口（纯文件系统探测，零额外子进程开销）。
pub fn find_tailscale_bin() -> Option<PathBuf> {
    if let Some(p) = find_in_path(&["tailscale.exe", "tailscale"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        for p in [
            PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Tailscale\tailscale.exe"),
        ] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            PathBuf::from("/usr/local/bin/tailscale"),
            PathBuf::from("/opt/homebrew/bin/tailscale"),
            PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale"),
        ] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn find_adb_bin(data_bin_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = data_bin_dir {
        for rel in ["platform-tools/adb.exe", "platform-tools/adb", "adb.exe", "adb"] {
            let p = dir.join(rel);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(p) = find_in_path(&["adb.exe", "adb"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\platform-tools\adb.exe"),
            PathBuf::from(r"D:\platform-tools\adb.exe"),
            PathBuf::from(r"F:\AI\tools\platform-tools\adb.exe"),
        ];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local).join(r"Android\Sdk\platform-tools\adb.exe"));
        }
        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let system = ["/opt/homebrew/bin/adb", "/usr/local/bin/adb"];
        return system
            .into_iter()
            .map(PathBuf::from)
            .chain(dirs::home_dir().map(|home| home.join("Library/Android/sdk/platform-tools/adb")))
            .find(|path| path.is_file());
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// 唯一 cloudflared 发现入口（优先隔离 data/bin，其次 PATH 与常见工具目录）。
pub fn find_cloudflared_bin(data_bin_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = data_bin_dir {
        for name in ["cloudflared.exe", "cloudflared"] {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(p) = find_in_path(&["cloudflared.exe", "cloudflared"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        for p in [
            PathBuf::from(r"F:\AI\tools\cloudflared\cloudflared.exe"),
            PathBuf::from(r"C:\Program Files\cloudflared\cloudflared.exe"),
        ] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    return ["/opt/homebrew/bin/cloudflared", "/usr/local/bin/cloudflared"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file());
    #[cfg(not(target_os = "macos"))]
    None
}
