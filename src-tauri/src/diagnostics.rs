use crate::config::ProxyMode;
use crate::log_vault::LogVault;
use crate::tunnel::net_diag::{build_http_client, proxy_candidates_for_url};
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub has_update: bool,
    pub release_url: String,
    pub notes: String,
}

pub fn detect_running_in_temp() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let lower = exe.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    if let Ok(temp_env) = std::env::var("TEMP").or_else(|_| std::env::var("TMP")) {
        let t_norm = temp_env
            .trim()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if !t_norm.is_empty() && lower.starts_with(&t_norm) {
            return true;
        }
    }
    lower.contains("\\appdata\\local\\temp\\")
        || lower.contains("\\windows\\temp\\")
        || lower.contains("\\rar$ex")
        || lower.contains("\\7zo")
        || lower.contains("\\wzse")
}

pub fn current_exe_dir_string() -> Option<String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.display().to_string()))
}

pub fn copy_portable_to_desktop(data_root: Option<&Path>) -> Result<String, AppError> {
    let exe = std::env::current_exe()
        .map_err(|e| AppError::Io(format!("无法定位当前程序路径: {}", e)))?;
    let desktop = dirs::desktop_dir()
        .ok_or_else(|| AppError::Io("未能找到桌面目录，请手动解压到非临时文件夹".into()))?;
    let target_dir = desktop.join("智枢试验版");
    fs::create_dir_all(&target_dir)?;

    let exe_name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("LingoHub.exe");
    let dest_exe = target_dir.join(exe_name);
    if exe != dest_exe {
        fs::copy(&exe, &dest_exe)?;
    }
    if let Some(src_dir) = exe.parent() {
        let flag = src_dir.join("portable.flag");
        if flag.is_file() || data_root.is_some() {
            let _ = fs::write(target_dir.join("portable.flag"), b"");
        }
        let doc = src_dir.join("使用说明.txt");
        if doc.is_file() {
            let _ = fs::copy(doc, target_dir.join("使用说明.txt"));
        }
    }

    // Preserve portable data configs/secrets/bin cleanly while skipping WebView2 caches
    if let Some(src_data) = data_root {
        if src_data.is_dir() {
            let dest_data = target_dir.join("data");
            let _ = fs::create_dir_all(&dest_data);
            for fname in [
                "config.json",
                "secrets.enc",
                "token_stats.json",
                "bridge_peers.json",
            ] {
                let s = src_data.join(fname);
                if s.is_file() {
                    let _ = fs::copy(s, dest_data.join(fname));
                }
            }
            let src_bin = src_data.join("bin");
            if src_bin.is_dir() {
                let dest_bin = dest_data.join("bin");
                let _ = fs::create_dir_all(&dest_bin);
                if let Ok(entries) = fs::read_dir(&src_bin) {
                    for ent in entries.flatten() {
                        let p = ent.path();
                        if p.is_file() {
                            if let Some(n) = p.file_name() {
                                let _ = fs::copy(&p, dest_bin.join(n));
                            }
                        }
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("explorer.exe")
            .args(["/select,", &dest_exe.display().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    Ok(dest_exe.display().to_string())
}

pub fn scrub_user_paths(input: &str) -> String {
    let mut out = LogVault::redact(input);
    for env_key in ["USERNAME", "USER"] {
        if let Ok(uname) = std::env::var(env_key) {
            let trimmed = uname.trim();
            if trimmed.len() >= 2 {
                out = out.replace(&format!("\\{}\\", trimmed), "\\[USER]\\");
                out = out.replace(&format!("/{}/", trimmed), "/[USER]/");
            }
        }
    }
    out
}

pub fn build_redacted_diagnostics(
    tunnel_phase: &str,
    tunnel_kind: &str,
    proxy_mode: &str,
    mcp_port: u16,
    is_portable: bool,
    running_in_temp: bool,
    recent_logs: &[String],
    net_diag_note: &str,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "=== 智枢 试验版 (LingoHub Experimental) 脱敏诊断摘要 (v{}) ===",
        env!("CARGO_PKG_VERSION")
    ));
    lines.push(format!(
        "系统: {} / {} | 便携模式: {} | 临时目录运行: {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        is_portable,
        running_in_temp
    ));
    lines.push(format!(
        "本地 MCP 端口: {} | 通道模式: {} ({}) | 网络模式: {}",
        mcp_port, tunnel_kind, tunnel_phase, proxy_mode
    ));
    if !net_diag_note.trim().is_empty() {
        lines.push(format!("网络体检: {}", net_diag_note.trim()));
    }
    lines.push("--- 最近 25 条运行日志（已脱敏）---".to_string());
    let start = recent_logs.len().saturating_sub(25);
    for item in &recent_logs[start..] {
        lines.push(item.clone());
    }
    scrub_user_paths(&lines.join("\n"))
}

fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let major = it.next()?.parse::<u64>().ok()?;
    let minor = it.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = it.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub async fn check_github_latest_release(proxy_mode: &ProxyMode) -> ReleaseCheckResult {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let release_page = "https://github.com/ningmengningmeng233-sys/LingoBall-v2/releases".to_string();
    let api_url = "https://api.github.com/repos/ningmengningmeng233-sys/LingoBall-v2/releases/latest";

    let candidates = proxy_candidates_for_url(api_url, proxy_mode).await;
    for px in candidates {
        let Ok(client) = build_http_client(
            px.as_deref(),
            Duration::from_secs(5),
            Duration::from_secs(10),
        ) else {
            continue;
        };
        let req = client
            .get(api_url)
            .header("User-Agent", "LingoHub-Updater/2.0")
            .header("Accept", "application/vnd.github+json");
        if let Ok(resp) = req.send().await {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    let tag = json
                        .get("tag_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let html_url = json
                        .get("html_url")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&release_page)
                        .to_string();
                    let has_update = matches!(
                        (parse_semver_tuple(&current), parse_semver_tuple(&tag)),
                        (Some(cur), Some(lat)) if lat > cur
                    );
                    let notes = if has_update {
                        format!("发现新版本 {}，当前为 v{}，可点击前往发布页更新。", tag, current)
                    } else {
                        format!("当前已是最新版本（v{}）。", current)
                    };
                    return ReleaseCheckResult {
                        current_version: current,
                        latest_version: if tag.is_empty() { None } else { Some(tag) },
                        has_update,
                        release_url: html_url,
                        notes,
                    };
                }
            }
        }
    }

    ReleaseCheckResult {
        current_version: current.clone(),
        latest_version: None,
        has_update: false,
        release_url: release_page,
        notes: format!(
            "当前版本 v{}，暂未获取到在线版本清单（仓库可能为私有或网络繁忙）。",
            current
        ),
    }
}
