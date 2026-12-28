use crate::config::ProxyMode;
use crate::log_vault::LogVault;
use crate::AppError;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

/// Known structured diagnostic error codes preserved ONLY when enclosed inside an explicit
/// `（代码 <known_code>）` or `(code <known_code>)` wrapper (adapted from Claude-Cage v0.2.9 PR #2067).
pub const KNOWN_DIAGNOSTIC_ERROR_CODES: &[&str] = &[
    "env.drift_tripped",
    "env.region_blocked",
    "env.ip_mismatch",
    "env.proxy_unreachable",
    "share.unmounted",
    "updater.sig_invalid",
    "updater.network",
    "gateway.unauthorized",
    "tunnel.disconnected",
];

pub fn is_known_diagnostic_error_code(code: &str) -> bool {
    KNOWN_DIAGNOSTIC_ERROR_CODES.contains(&code.trim())
}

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
    let target_dir = desktop.join("智枢");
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
        .unwrap_or("Axon.exe");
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

fn code_wrapper_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:（\s*代码[\s:：]+([a-z][a-z0-9_]*\.[a-z][a-z0-9_]*)\s*）|\(\s*code[\s:]+([a-z][a-z0-9_]*\.[a-z][a-z0-9_]*)\s*\))",
        )
        .expect("valid diagnostic code wrapper regex")
    })
}

fn url_authority_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\b([a-z][a-z0-9+.-]{1,15}://)([^\s/'"<>(){}）]+)"#)
            .expect("valid URL authority redaction regex")
    })
}

fn dotted_host_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b([a-z0-9][a-z0-9_-]*(?:\.[a-z0-9][a-z0-9_-]*)+)(:\d{1,5})?\b")
            .expect("valid dotted host redaction regex")
    })
}

fn is_loopback_authority(authority: &str) -> bool {
    if authority.contains('@') {
        return false;
    }
    let clean = authority.trim();
    if let Some(rest) = clean.strip_prefix("[::1]") {
        return rest.is_empty()
            || rest
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    }
    let host = clean.split(':').next().unwrap_or("");
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1"
}

fn is_semver_like(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    if !(2..=3).contains(&parts.len()) {
        return false;
    }
    let first = parts[0].trim_start_matches(['v', 'V']);
    !first.is_empty()
        && first.chars().all(|c| c.is_ascii_digit())
        && parts[1..]
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn is_known_local_file_ext(ext_lower: &str) -> bool {
    matches!(
        ext_lower,
        "rs" | "ts"
            | "tsx"
            | "js"
            | "mjs"
            | "cjs"
            | "json"
            | "jsonl"
            | "yaml"
            | "yml"
            | "toml"
            | "txt"
            | "log"
            | "md"
            | "exe"
            | "dll"
            | "so"
            | "dylib"
            | "zip"
            | "gz"
            | "tgz"
            | "msi"
            | "dmg"
            | "pkg"
            | "app"
            | "bin"
            | "enc"
            | "lhsnap"
            | "bak"
            | "css"
            | "html"
            | "svg"
            | "png"
            | "webp"
            | "ico"
            | "flag"
            | "lock"
            | "sha256"
            | "idx"
            | "cache"
            | "part"
            | "old"
            | "cmd"
            | "ps1"
            | "sh"
            | "bat"
    )
}

fn should_preserve_dotted_token(
    host: &str,
    has_port: bool,
    preceded_by_path_sep: bool,
) -> bool {
    if host == "127.0.0.1" {
        return true;
    }
    if !has_port && is_semver_like(host) {
        return true;
    }
    if let Some((_, last_seg)) = host.rsplit_once('.') {
        let ext_lower = last_seg.to_ascii_lowercase();
        if is_known_local_file_ext(&ext_lower) && (!has_port || preceded_by_path_sep) {
            return true;
        }
    }
    false
}

fn redact_urls_and_hosts_in_chunk(chunk: &str) -> String {
    let after_url = url_authority_re()
        .replace_all(chunk, |caps: &regex::Captures<'_>| {
            let scheme = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let authority = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            if is_loopback_authority(authority) {
                caps.get(0).map(|m| m.as_str()).unwrap_or("").to_string()
            } else {
                format!("{}[REDACTED_HOST]", scheme)
            }
        })
        .into_owned();

    dotted_host_re()
        .replace_all(&after_url, |caps: &regex::Captures<'_>| {
            let whole = caps.get(0).expect("full dotted host match");
            let host = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let has_port = caps.get(2).is_some();
            let preceded_by_path_sep = whole.start() > 0
                && matches!(after_url.as_bytes()[whole.start() - 1], b'/' | b'\\');
            if should_preserve_dotted_token(host, has_port, preceded_by_path_sep) {
                whole.as_str().to_string()
            } else {
                "[REDACTED_HOST]".to_string()
            }
        })
        .into_owned()
}

/// Redacts secrets, OS user paths, URLs, private hostnames/ports, and underscore-suffixed hosts
/// while strictly whitelisting known structured diagnostic error codes enclosed in
/// `（代码 <known_code>）` or `(code <known_code>)`.
pub fn sanitize_diagnostic_text(input: &str) -> String {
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

    let mut protected_spans: Vec<(usize, usize)> = Vec::new();
    for caps in code_wrapper_re().captures_iter(&out) {
        let code_opt = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map(|m| m.as_str());
        if let (Some(full), Some(code)) = (caps.get(0), code_opt) {
            if is_known_diagnostic_error_code(code) {
                protected_spans.push((full.start(), full.end()));
            }
        }
    }

    if protected_spans.is_empty() {
        return redact_urls_and_hosts_in_chunk(&out);
    }

    let mut result = String::with_capacity(out.len());
    let mut cursor = 0usize;
    for (start, end) in protected_spans {
        if start > cursor {
            result.push_str(&redact_urls_and_hosts_in_chunk(&out[cursor..start]));
        }
        result.push_str(&out[start..end]);
        cursor = end;
    }
    if cursor < out.len() {
        result.push_str(&redact_urls_and_hosts_in_chunk(&out[cursor..]));
    }
    result
}

pub fn scrub_user_paths(input: &str) -> String {
    sanitize_diagnostic_text(input)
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
        "=== 智枢 (Axon) 脱敏诊断摘要 (v{}) ===",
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticBundleExport {
    pub path: String,
    pub filename: String,
    pub size_bytes: usize,
    pub summary: String,
    pub has_crash_report: bool,
    pub outdated_engines: usize,
}

const MAX_SAVED_DIAGNOSTIC_BUNDLES: usize = 10;

pub fn export_sanitized_diagnostic_bundle(
    data_root: &Path,
    tunnel_phase: &str,
    tunnel_kind: &str,
    proxy_mode: &str,
    mcp_port: u16,
    is_portable: bool,
    running_in_temp: bool,
    recent_logs: &[String],
    net_diag_note: &str,
    engine_snap: &crate::engines::EngineCenterSnapshot,
    reveal_in_os: bool,
) -> Result<DiagnosticBundleExport, AppError> {
    let mut lines = Vec::new();
    lines.push(format!(
        "=== 智枢 (Axon) 全量脱敏诊断包 (v{}) ===",
        env!("CARGO_PKG_VERSION")
    ));
    lines.push(format!(
        "系统: {} / {} | 便携模式: {} | 临时目录运行: {}",
        engine_snap.os, engine_snap.arch, is_portable, running_in_temp
    ));
    lines.push(format!(
        "本地 MCP 端口: {} | 通道模式: {} ({}) | 网络模式: {}",
        mcp_port, tunnel_kind, tunnel_phase, proxy_mode
    ));
    if !net_diag_note.trim().is_empty() {
        lines.push(format!("网络体检: {}", net_diag_note.trim()));
    }
    lines.push("--- 外挂引擎版本与校验状态 ---".to_string());
    for eng in &engine_snap.engines {
        lines.push(format!(
            "- {} ({}): status={} source={} installed={} pinned={} sha256_ok={} | {}",
            eng.name,
            eng.id,
            eng.status,
            eng.source,
            eng.installed_version.as_deref().unwrap_or("none"),
            eng.pinned_version,
            eng.sha256_verified,
            eng.note
        ));
    }
    let has_crash_report = engine_snap.last_crash.is_some();
    if let Some(ref crash) = engine_snap.last_crash {
        lines.push("--- 上次异常崩溃记录（已脱敏）---".to_string());
        lines.push(crash.raw_excerpt.trim().to_string());
    } else {
        lines.push("--- 上次异常崩溃记录: 无 ---".to_string());
    }
    lines.push("--- 最近 150 条运行日志（已脱敏）---".to_string());
    let start = recent_logs.len().saturating_sub(150);
    for item in &recent_logs[start..] {
        lines.push(item.clone());
    }

    let full_text = scrub_user_paths(&lines.join("\n"));
    let diag_dir = data_root.join("diagnostics");
    fs::create_dir_all(&diag_dir)?;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let filename = format!("axon-diag-{}.txt", ts);
    let dest = diag_dir.join(&filename);
    crate::config::atomic_write_bytes(&dest, full_text.as_bytes())?;

    // Keep at most MAX_SAVED_DIAGNOSTIC_BUNDLES newest bundles
    if let Ok(rd) = fs::read_dir(&diag_dir) {
        let mut files: Vec<std::path::PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| {
                            (n.starts_with("axon-diag-") || n.starts_with("lingohub-diag-"))
                                && n.ends_with(".txt")
                        })
            })
            .collect();
        files.sort();
        if files.len() > MAX_SAVED_DIAGNOSTIC_BUNDLES {
            let drop_n = files.len() - MAX_SAVED_DIAGNOSTIC_BUNDLES;
            for old in &files[..drop_n] {
                let _ = fs::remove_file(old);
            }
        }
    }

    if reveal_in_os {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("explorer.exe")
                .args(["/select,", &dest.display().to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        #[cfg(target_os = "macos")]
        {
            let _ = reveal_in_finder(&dest);
        }
    }

    let summary = build_redacted_diagnostics(
        tunnel_phase,
        tunnel_kind,
        proxy_mode,
        mcp_port,
        is_portable,
        running_in_temp,
        recent_logs,
        net_diag_note,
    );
    Ok(DiagnosticBundleExport {
        path: dest.display().to_string(),
        filename,
        size_bytes: full_text.len(),
        summary,
        has_crash_report,
        outdated_engines: engine_snap.outdated_count,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_sanitized_diagnostic_bundle_redacts_secrets_and_includes_engines_and_crash() {
        let tmp = tempfile::tempdir().unwrap();
        let snap = crate::engines::EngineCenterSnapshot {
            app_version: "2.2.0".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            is_portable: true,
            engines: vec![crate::engines::EngineStatusItem {
                id: "tokscale".into(),
                name: "Tokscale 扫描引擎".into(),
                role: "用量扫描".into(),
                installed: true,
                source: "portable".into(),
                installed_version: Some("4.23.1".into()),
                pinned_version: "4.27.1".into(),
                pinned_tag: crate::monitor::tokscale::PINNED_TOKSCALE_TAG.into(),
                status: "outdated".into(),
                sha256_verified: false,
                can_upgrade: true,
                note: "需要升级".into(),
            }],
            outdated_count: 1,
            last_crash: Some(crate::crash_guard::format_panic_summary(
                "main",
                Some(("src/lib.rs", 10, 1)),
                "boom Bearer super_secret_999",
            )),
            checked_at_ms: 1,
        };
        let logs = vec![
            "[INFO] connected Bearer tok_very_secret_abc123456".to_string(),
            "[WARN] api_key=sk-proj-1234567890abcdef123456".to_string(),
        ];
        let exported = export_sanitized_diagnostic_bundle(
            tmp.path(),
            "Online",
            "Tailscale",
            "Auto",
            3927,
            true,
            false,
            &logs,
            "ok",
            &snap,
            false,
        )
        .unwrap();
        assert!(exported.has_crash_report);
        assert_eq!(exported.outdated_engines, 1);
        let content = fs::read_to_string(&exported.path).unwrap();
        assert!(content.contains("Tokscale 扫描引擎"));
        assert!(content.contains("上次异常崩溃记录"));
        assert!(!content.contains("super_secret_999"));
        assert!(!content.contains("tok_very_secret_abc123456"));
        assert!(!content.contains("sk-proj-1234567890abcdef123456"));
    }

    #[test]
    fn sanitize_diagnostic_preserves_known_error_codes_and_redacts_adversarial_hosts_and_tokens() {
        let sample = concat!(
            "通道已自动熔断（代码 env.drift_tripped），挂载点异常（代码 share.unmounted），",
            "英文标记 (code updater.sig_invalid) / (code: tunnel.disconnected)。\n",
            "对抗 URL: https://share.unmounted.internal:8443/path?token=top_secret_q1\n",
            "对抗域名与端口: share.unmounted.internal:8443 env.drift_tripped:443 proxy.private.corp\n",
            "对抗下划线主机名: share.unmounted_prod env.drift_tripped_edge\n",
            "对抗伪造括号: （代码 share.unmounted_prod） (code share.unmounted.internal)\n",
            "敏感凭据: Authorization: Bearer secret_bearer_xyz987654\n",
            "保留项: 127.0.0.1:3927 v2.4.0 src/lib.rs:42:7 config.json"
        );

        let sanitized = sanitize_diagnostic_text(sample);

        // Known structured error codes in explicit wrappers MUST be preserved
        assert!(sanitized.contains("（代码 env.drift_tripped）"));
        assert!(sanitized.contains("（代码 share.unmounted）"));
        assert!(sanitized.contains("(code updater.sig_invalid)"));
        assert!(sanitized.contains("(code: tunnel.disconnected)"));

        // Adversarial URL, domains, host:port, underscore-suffixed hostnames, and tokens MUST be redacted
        for leaked in [
            "share.unmounted.internal",
            "8443",
            "share.unmounted_prod",
            "env.drift_tripped_edge",
            "env.drift_tripped:443",
            "proxy.private.corp",
            "top_secret_q1",
            "secret_bearer_xyz987654",
        ] {
            assert!(
                !sanitized.contains(leaked),
                "sanitized output leaked `{}`:\n{}",
                leaked,
                sanitized
            );
        }
        assert!(sanitized.contains("https://[REDACTED_HOST]/path"));

        // Safe local diagnostic details stay readable
        assert!(sanitized.contains("127.0.0.1:3927"));
        assert!(sanitized.contains("v2.4.0"));
        assert!(sanitized.contains("src/lib.rs:42:7"));
        assert!(sanitized.contains("config.json"));
    }
}
