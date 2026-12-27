//! 子进程安全执行（防 Windows 4KB 管道死锁）与外部二进制路径统一发现源。

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const MAX_PIPE_CAPTURE_BYTES: usize = 256 * 1024;

/// 订阅制托管子进程需定向剥离的按量计费环境变量名（防止静默回退到按量 API Key）。
pub const BILLING_API_KEY_ENV_NAMES: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "AGY_ADC_AUTH",
    "DSH_AGY_LOCAL_KEY",
];

fn is_billing_env_key(key: &OsStr) -> bool {
    key.to_str().is_some_and(|s| {
        BILLING_API_KEY_ENV_NAMES
            .iter()
            .any(|target| s.eq_ignore_ascii_case(target))
    })
}

/// 从给定环境变量集合中按大小写不敏感匹配所有计费环境变量键名。
pub fn matching_billing_env_keys<I, K, V>(vars: I) -> Vec<OsString>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<OsString>,
{
    let mut keys = Vec::new();
    for (k, _) in vars {
        let os_key: OsString = k.into();
        if is_billing_env_key(&os_key) {
            keys.push(os_key);
        }
    }
    keys
}

/// 基于指定环境变量快照对 `std::process::Command` 执行定向计费 Env 清洗（不触碰代理与 `PATH`）。
pub fn sanitize_billing_env_vars_from<I, K, V>(cmd: &mut Command, vars: I)
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<OsString>,
{
    for target in BILLING_API_KEY_ENV_NAMES {
        cmd.env_remove(target);
    }
    let pre_attached: Vec<OsString> = cmd
        .get_envs()
        .filter_map(|(k, v)| (v.is_some() && is_billing_env_key(k)).then(|| k.to_os_string()))
        .collect();
    for key in pre_attached {
        cmd.env_remove(key);
    }
    for key in matching_billing_env_keys(vars) {
        cmd.env_remove(key);
    }
}

/// 仅用于显式订阅制托管子进程的定向计费 Env 清洗工具（`std::process::Command`）。
///
/// 按 Q8 约束：严禁全局套用到用户任意命令，亦绝不移除 `HTTP_PROXY`/`HTTPS_PROXY`/`PATH` 等环境。
pub fn sanitize_billing_env_vars_for_managed_child(cmd: &mut Command) {
    sanitize_billing_env_vars_from(cmd, std::env::vars_os());
}

/// 仅用于显式订阅制托管子进程的定向计费 Env 清洗工具（`tokio::process::Command`）。
pub fn sanitize_billing_env_vars_for_managed_tokio_child(cmd: &mut tokio::process::Command) {
    sanitize_billing_env_vars_for_managed_child(cmd.as_std_mut());
}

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

/// 将外部命令字节输出按 UTF-8 优先、Windows 回退 GB18030/CP936 容错解码为文本。
pub fn decode_command_output(bytes: &[u8]) -> String {
    let clean = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(utf8) = std::str::from_utf8(clean) {
        return utf8.to_string();
    }
    #[cfg(windows)]
    {
        let (decoded, _, _) = encoding_rs::GB18030.decode(clean);
        decoded.into_owned()
    }
    #[cfg(not(windows))]
    {
        String::from_utf8_lossy(clean).into_owned()
    }
}

fn spawn_pipe_drainer_capped<R: Read + Send + 'static>(
    mut reader: R,
    max_bytes: usize,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        while let Ok(n) = reader.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let remaining = max_bytes.saturating_sub(buf.len());
            if remaining > 0 {
                buf.extend_from_slice(&chunk[..n.min(remaining)]);
            }
        }
        buf
    })
}

/// 执行短时外部命令并实时排空 stdout/stderr，返回原始 stdout 字节（用于 screencap 等二进制输出）。
pub fn run_cmd_bytes_timeout(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut child = hidden_command(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 {}: {}", bin.display(), e))?;

    let out_handle = child
        .stdout
        .take()
        .map(|r| spawn_pipe_drainer_capped(r, max_stdout_bytes));
    let err_handle = child
        .stderr
        .take()
        .map(|r| spawn_pipe_drainer_capped(r, MAX_PIPE_CAPTURE_BYTES));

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
                if status.success() {
                    return Ok(stdout_bytes);
                }
                let stderr = decode_command_output(&stderr_bytes);
                let stdout = decode_command_output(&stdout_bytes);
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

/// 执行短时外部命令并实时排空 stdout/stderr，避免 Windows 管道缓冲写满触发假死锁。
pub fn run_cmd_timeout(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let stdout_bytes = run_cmd_bytes_timeout(bin, args, timeout, MAX_PIPE_CAPTURE_BYTES)?;
    Ok(decode_command_output(&stdout_bytes))
}

pub fn find_in_path_var(names: &[&str], path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in std::env::split_paths(path_var) {
        for name in names {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH");
    find_in_path_var(names, path_var.as_deref())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_command_output_prefers_utf8_and_handles_gb18030_on_windows() {
        let utf8_text = "智枢 UTF-8 输出成功 123";
        assert_eq!(decode_command_output(utf8_text.as_bytes()), utf8_text);

        #[cfg(windows)]
        {
            let (gb_bytes, _, had_err) = encoding_rs::GB18030.encode("无线配对成功：设备已就绪");
            assert!(!had_err);
            assert_eq!(decode_command_output(&gb_bytes), "无线配对成功：设备已就绪");
        }
    }

    #[test]
    fn matching_billing_env_keys_matches_case_variants_only() {
        let matched = matching_billing_env_keys([
            ("gemini_api_key", "dummy"),
            ("Google_Api_Key", "dummy"),
            ("aGy_AdC_aUtH", "1"),
            ("dsh_agy_local_key", "dummy"),
            ("HTTP_PROXY", "http://127.0.0.1:7890"),
            ("GEMINI_API_KEY_EXTRA", "keep"),
            ("PATH", "/usr/bin"),
        ]);
        let names: Vec<String> = matched
            .into_iter()
            .map(|k| k.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec![
                "gemini_api_key",
                "Google_Api_Key",
                "aGy_AdC_aUtH",
                "dsh_agy_local_key",
            ]
        );
    }

    #[test]
    fn sanitize_billing_env_vars_strips_case_variants_and_preserves_proxy_and_path() {
        let mut cmd = Command::new("noop");
        cmd.env("gemini_api_key", "dummy-1")
            .env("Google_Api_Key", "dummy-2")
            .env("aGy_AdC_aUtH", "1")
            .env("dsh_agy_local_key", "dummy-3")
            .env("HTTP_PROXY", "http://127.0.0.1:7890")
            .env("HTTPS_PROXY", "http://127.0.0.1:7890")
            .env("PATH", "/usr/local/bin:/usr/bin");

        sanitize_billing_env_vars_from(
            &mut cmd,
            [
                ("Gemini_Api_Key", "dummy-env"),
                ("GOOGLE_API_KEY", "dummy-env"),
                ("HTTP_PROXY", "http://127.0.0.1:7890"),
                ("PATH", "/usr/local/bin:/usr/bin"),
            ],
        );

        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();

        for target in BILLING_API_KEY_ENV_NAMES {
            assert!(
                envs.iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case(target) && v.is_none()),
                "expected {} to be removed",
                target
            );
            assert!(
                envs.iter()
                    .all(|(k, v)| !k.eq_ignore_ascii_case(target) || v.is_none()),
                "expected no remaining value for {}",
                target
            );
        }
        assert!(envs.iter().any(|(k, v)| k.eq_ignore_ascii_case("HTTP_PROXY")
            && v.as_deref() == Some("http://127.0.0.1:7890")));
        assert!(envs.iter().any(|(k, v)| k.eq_ignore_ascii_case("HTTPS_PROXY")
            && v.as_deref() == Some("http://127.0.0.1:7890")));
        assert!(envs.iter().any(|(k, v)| k.eq_ignore_ascii_case("PATH")
            && v.as_deref() == Some("/usr/local/bin:/usr/bin")));
    }

    #[test]
    fn sanitize_billing_env_vars_tokio_child_strips_billing_keys_and_preserves_proxy_and_path() {
        let mut cmd = tokio::process::Command::new("noop");
        cmd.env("gemini_api_key", "dummy")
            .env("GOOGLE_API_KEY", "dummy")
            .env("HTTP_PROXY", "http://127.0.0.1:7890")
            .env("PATH", "/usr/bin");

        sanitize_billing_env_vars_for_managed_tokio_child(&mut cmd);

        let envs: Vec<(String, Option<String>)> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();

        for target in BILLING_API_KEY_ENV_NAMES {
            assert!(envs
                .iter()
                .all(|(k, v)| !k.eq_ignore_ascii_case(target) || v.is_none()));
            assert!(envs
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case(target) && v.is_none()));
        }
        assert!(envs.iter().any(|(k, v)| k.eq_ignore_ascii_case("HTTP_PROXY")
            && v.as_deref() == Some("http://127.0.0.1:7890")));
        assert!(envs
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("PATH") && v.as_deref() == Some("/usr/bin")));
    }
}
