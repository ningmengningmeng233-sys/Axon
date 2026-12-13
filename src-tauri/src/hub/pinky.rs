//! Pinky（DIYgod/pinky）本机探测、`pinkyctl token` 获取、拉起应用与一次性令牌白名单校验。
//! 绝不翻读 Pinky 私有配置目录，仅通过标准可执行路径、`127.0.0.1:7465` 探测与 `pinkyctl token` 交互。

use super::exec::{find_in_path, hidden_command, run_cmd_timeout};
use super::services::is_local_port_open;
use super::HubActionResult;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

pub const PINKY_DEFAULT_HTTP_PORT: u16 = 7465;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinkyStatus {
    pub installed: bool,
    pub exe_path: Option<String>,
    pub running_http: bool,
    pub http_port: u16,
    pub has_token: bool,
    pub bridge_enabled: bool,
    pub remote_mcp_url: Option<String>,
}

/// 严格匹配 `^[A-Za-z0-9_-]{16,128}$`，杜绝 `/upload/{ot}` 与 `/download/{ot}` 路径穿越与 SSRF。
pub fn validate_pinky_one_time_token(ot: &str) -> bool {
    let len = ot.len();
    (16..=128).contains(&len)
        && ot
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn find_pinky_bin() -> Option<PathBuf> {
    if let Some(p) = find_in_path(&["pinky.exe", "Pinky.exe", "pinky", "pinkyctl.exe", "pinkyctl"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        let mut candidates = Vec::new();
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(&local);
            candidates.push(base.join(r"Programs\Pinky\Pinky.exe"));
            candidates.push(base.join(r"Programs\pinky\pinky.exe"));
            candidates.push(base.join(r"Pinky\Pinky.exe"));
            candidates.push(base.join(r"pinky\pinky.exe"));
        }
        if let Ok(pf) = std::env::var("PROGRAMFILES") {
            let base = PathBuf::from(&pf);
            candidates.push(base.join(r"Pinky\Pinky.exe"));
            candidates.push(base.join(r"pinky\pinky.exe"));
        }
        if let Ok(pf86) = std::env::var("PROGRAMFILES(X86)") {
            let base = PathBuf::from(&pf86);
            candidates.push(base.join(r"Pinky\Pinky.exe"));
        }
        return candidates.into_iter().find(|p| p.is_file());
    }
    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![
            PathBuf::from("/Applications/Pinky.app/Contents/MacOS/Pinky"),
            PathBuf::from("/Applications/Pinky.app/Contents/MacOS/pinky"),
            PathBuf::from("/opt/homebrew/bin/pinky"),
            PathBuf::from("/usr/local/bin/pinky"),
        ];
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join("Applications/Pinky.app/Contents/MacOS/Pinky"));
        }
        return candidates.into_iter().find(|p| p.is_file());
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(home) = dirs::home_dir() {
            let local_bin = home.join(".local/bin/pinky");
            if local_bin.is_file() {
                return Some(local_bin);
            }
        }
        None
    }
}

pub fn find_pinkyctl_bin() -> Option<PathBuf> {
    if let Some(p) = find_in_path(&["pinkyctl.exe", "pinkyctl"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        let mut candidates = Vec::new();
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(&local);
            candidates.push(base.join(r"Programs\Pinky\pinkyctl.exe"));
            candidates.push(base.join(r"Programs\Pinky\resources\bin\pinkyctl.exe"));
            candidates.push(base.join(r"Pinky\pinkyctl.exe"));
        }
        if let Ok(pf) = std::env::var("PROGRAMFILES") {
            let base = PathBuf::from(&pf);
            candidates.push(base.join(r"Pinky\pinkyctl.exe"));
            candidates.push(base.join(r"Pinky\resources\bin\pinkyctl.exe"));
        }
        if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
            return Some(found);
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            PathBuf::from("/opt/homebrew/bin/pinkyctl"),
            PathBuf::from("/usr/local/bin/pinkyctl"),
            PathBuf::from("/Applications/Pinky.app/Contents/MacOS/pinkyctl"),
            PathBuf::from("/Applications/Pinky.app/Contents/Resources/bin/pinkyctl"),
        ] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(pinky_bin) = find_pinky_bin() {
        if let Some(dir) = pinky_bin.parent() {
            for name in ["pinkyctl.exe", "pinkyctl"] {
                let sibling = dir.join(name);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
        }
    }
    None
}

pub fn inspect_pinky_status(
    has_token: bool,
    bridge_enabled: bool,
    active_mcp_public_url: Option<&str>,
    mcp_token: &str,
) -> PinkyStatus {
    let bin = find_pinky_bin().or_else(find_pinkyctl_bin);
    let installed = bin.is_some();
    let exe_path = bin.map(|p| p.display().to_string());
    let running_http = is_local_port_open(PINKY_DEFAULT_HTTP_PORT);
    let clean_public = active_mcp_public_url
        .map(str::trim)
        .filter(|u| !u.is_empty());
    let clean_tok = mcp_token.trim();
    let remote_mcp_url = if bridge_enabled && has_token && !clean_tok.is_empty() {
        clean_public.map(|u| format!("{}/pinky-mcp/{}", u.trim_end_matches('/'), clean_tok))
    } else {
        None
    };
    PinkyStatus {
        installed,
        exe_path,
        running_http,
        http_port: PINKY_DEFAULT_HTTP_PORT,
        has_token,
        bridge_enabled,
        remote_mcp_url,
    }
}

pub fn parse_pinky_cli_token_output(stdout: &str) -> Result<String, AppError> {
    let first_line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| AppError::Config("pinkyctl token 未返回有效密钥".into()))?;
    let stripped = first_line
        .strip_prefix("Bearer ")
        .or_else(|| first_line.strip_prefix("bearer "))
        .or_else(|| first_line.strip_prefix("token:"))
        .or_else(|| first_line.strip_prefix("Token:"))
        .unwrap_or(first_line)
        .trim();
    if stripped.len() < 8
        || stripped.len() > 512
        || stripped.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(AppError::Config(
            "pinkyctl token 输出格式不符合预期，请手动粘贴 Pinky Agent Token".into(),
        ));
    }
    Ok(stripped.to_string())
}

pub fn fetch_pinky_token_via_cli() -> Result<String, AppError> {
    let bin = find_pinkyctl_bin().ok_or_else(|| {
        AppError::Config("未找到 pinkyctl 命令，请确认已安装 Pinky 或手动粘贴 Pinky 密钥".into())
    })?;
    let out = run_cmd_timeout(&bin, &["token"], Duration::from_secs(5))
        .map_err(|e| AppError::Io(format!("执行 pinkyctl token 失败：{}", e)))?;
    parse_pinky_cli_token_output(&out)
}

pub fn launch_pinky_app() -> Result<HubActionResult, AppError> {
    let local_url = format!("http://127.0.0.1:{}", PINKY_DEFAULT_HTTP_PORT);
    if is_local_port_open(PINKY_DEFAULT_HTTP_PORT) {
        return Ok(HubActionResult {
            ok: true,
            message: format!("Pinky 已在运行中（127.0.0.1:{}）", PINKY_DEFAULT_HTTP_PORT),
            url: Some(local_url),
            detail: None,
        });
    }
    let bin = find_pinky_bin().ok_or_else(|| {
        AppError::Config("未检测到本机安装的 Pinky，请先从官方 Releases 下载安装".into())
    })?;

    let mut child = {
        #[cfg(target_os = "macos")]
        {
            if let Some(app_bundle) = bin
                .ancestors()
                .find(|p| p.extension().is_some_and(|e| e == "app"))
            {
                let mut cmd = std::process::Command::new("/usr/bin/open");
                cmd.arg("-a").arg(app_bundle);
                cmd
            } else {
                hidden_command(&bin)
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            hidden_command(&bin)
        }
    }
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .map_err(|e| AppError::Io(format!("拉起 Pinky 失败：{}", e)))?;

    for _ in 0..8 {
        if is_local_port_open(PINKY_DEFAULT_HTTP_PORT) {
            return Ok(HubActionResult {
                ok: true,
                message: format!("[OK] 已启动 Pinky（127.0.0.1:{} 就绪）", PINKY_DEFAULT_HTTP_PORT),
                url: Some(local_url),
                detail: Some(bin.display().to_string()),
            });
        }
        if let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                return Err(AppError::Io(format!(
                    "Pinky 启动后立即退出（退出码 {:?}）",
                    status.code()
                )));
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    Ok(HubActionResult {
        ok: true,
        message: "已拉起 Pinky 应用（若尚未监听 7465 端口，请稍候片刻再刷新状态）".to_string(),
        url: Some(local_url),
        detail: Some(bin.display().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_pinky_one_time_token_enforces_strict_allowlist_and_blocks_traversal() {
        assert!(validate_pinky_one_time_token("abcd1234EFGH5678"));
        assert!(validate_pinky_one_time_token("a_b-c_D_1234567890"));
        assert!(validate_pinky_one_time_token(&"x".repeat(128)));

        for bad in [
            "",
            "short1234567890",
            &"x".repeat(129),
            "..%2Fmcp",
            "../etc/passwd_1234",
            "abc/def_1234567890",
            "abc\\def_1234567890",
            "tok1234567890123?x=1",
            "tok 1234567890123",
            "tok.1234567890123",
        ] {
            assert!(
                !validate_pinky_one_time_token(bad),
                "must reject invalid ot '{}'",
                bad
            );
        }
    }

    #[test]
    fn parse_pinky_cli_token_output_extracts_clean_token_and_rejects_bad_output() {
        assert_eq!(
            parse_pinky_cli_token_output("  pk_live_1234567890abcdef  \n").unwrap(),
            "pk_live_1234567890abcdef"
        );
        assert_eq!(
            parse_pinky_cli_token_output("Bearer pk_bearer_12345678\n").unwrap(),
            "pk_bearer_12345678"
        );
        assert!(parse_pinky_cli_token_output("").is_err());
        assert!(parse_pinky_cli_token_output("short").is_err());
        assert!(parse_pinky_cli_token_output("invalid token with spaces").is_err());
    }

    #[test]
    fn inspect_pinky_status_computes_remote_url_only_when_enabled_and_authenticated() {
        let off = inspect_pinky_status(true, false, Some("https://demo.trycloudflare.com/"), "tok_123");
        assert_eq!(off.http_port, 7465);
        assert!(off.has_token);
        assert!(!off.bridge_enabled);
        assert_eq!(off.remote_mcp_url, None);

        let no_tok = inspect_pinky_status(false, true, Some("https://demo.trycloudflare.com"), "tok_123");
        assert_eq!(no_tok.remote_mcp_url, None);

        let on = inspect_pinky_status(true, true, Some("https://demo.trycloudflare.com/"), "tok_123");
        assert_eq!(
            on.remote_mcp_url.as_deref(),
            Some("https://demo.trycloudflare.com/pinky-mcp/tok_123")
        );
    }
}
