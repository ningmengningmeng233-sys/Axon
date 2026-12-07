use crate::config::ProxyMode;
use crate::log_vault::LogVault;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub has_update: bool,
    pub release_url: String,
    pub notes: String,
    #[serde(default)]
    pub min_version: Option<String>,
    #[serde(default)]
    pub force_blocked: bool,
    #[serde(default)]
    pub source_ok: bool,
}

pub fn detect_running_in_temp() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let path = exe.to_string_lossy().to_ascii_lowercase();
    #[cfg(target_os = "macos")]
    if ["/apptranslocation/", "/volumes/", "/private/var/folders/", "/tmp/"]
        .iter()
        .any(|part| path.contains(part))
    {
        return true;
    }
    let lower = path.replace('/', "\\");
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

    #[cfg(target_os = "macos")]
    if let Some(bundle) = mac_app_bundle(&exe) {
        if let Some(name) = bundle.file_name() {
            let dest = target_dir.join(name);
            if bundle != dest {
                if fs::symlink_metadata(&dest).is_ok() {
                    return Err(AppError::Io(format!(
                        "桌面已有同名应用。请先挪走旧副本，再复制：{}",
                        dest.display()
                    )));
                }
                let stage = tempfile::tempdir_in(&target_dir)?;
                let staged_app = stage.path().join(name);
                let output = std::process::Command::new("/bin/cp")
                    .arg("-R")
                    .arg(bundle)
                    .arg(&staged_app)
                    .output()?;
                if !output.status.success() {
                    return Err(AppError::Io(format!(
                        "复制应用失败：{}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )));
                }
                fs::rename(staged_app, &dest)?;
            }
            reveal_in_finder(&dest)?;
            return Ok(dest.display().to_string());
        }
    }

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
                "daily_spend.json",
                "bridge_peers.json",
                "bg.webp",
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

    #[cfg(target_os = "macos")]
    reveal_in_finder(&dest_exe)?;
    Ok(dest_exe.display().to_string())
}

#[cfg(target_os = "macos")]
fn mac_app_bundle(exe: &Path) -> Option<&Path> {
    let macos = exe.parent().filter(|p| p.ends_with("MacOS"))?;
    let contents = macos.parent().filter(|p| p.ends_with("Contents"))?;
    contents.parent().filter(|p| p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app")))
}

#[cfg(target_os = "macos")]
fn reveal_in_finder(path: &Path) -> Result<(), AppError> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::Io(format!("已复制到 {}，但无法在 Finder 中选中。", path.display())))
    }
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

pub fn release_check_from_remote_snapshot(
    snap: &crate::remote_config::RemoteConfigStateSnapshot,
) -> ReleaseCheckResult {
    if snap.source_ok {
        let notes = if snap.release_notes.trim().is_empty() {
            if snap.update_available {
                format!(
                    "发现新版本 v{}（当前 v{}），可点击下载安装。",
                    snap.latest_version.as_deref().unwrap_or(""),
                    snap.current_version
                )
            } else {
                format!("当前已是最新版本（v{}）。", snap.current_version)
            }
        } else {
            snap.release_notes.clone()
        };
        ReleaseCheckResult {
            current_version: snap.current_version.clone(),
            latest_version: snap.latest_version.clone(),
            has_update: snap.update_available,
            release_url: snap.download_url.clone().unwrap_or_default(),
            notes,
            min_version: snap.min_version.clone(),
            force_blocked: snap.force_blocked,
            source_ok: true,
        }
    } else {
        ReleaseCheckResult {
            current_version: snap.current_version.clone(),
            latest_version: None,
            has_update: false,
            release_url: String::new(),
            notes: format!(
                "当前已是本地版本（v{}），暂未获取到线上版本信息，稍后会自动重查。",
                snap.current_version
            ),
            min_version: None,
            force_blocked: false,
            source_ok: false,
        }
    }
}

/// 无状态版本检查兜底辅助函数；主命令 `check_app_update_cmd` 直接复用
/// `AppRuntimeState::remote_config`（支持 `AppConfig` URL 覆盖与磁盘缓存）。
pub async fn check_github_latest_release(proxy_mode: &ProxyMode) -> ReleaseCheckResult {
    let mgr = crate::remote_config::RemoteConfigManager::new_in_memory();
    let _ = mgr.refresh(proxy_mode, None).await;
    release_check_from_remote_snapshot(&mgr.snapshot())
}
