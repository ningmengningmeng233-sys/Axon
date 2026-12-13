use crate::tunnel::TunnelProvider;
use crate::AppError;
use async_trait::async_trait;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Drives the official `tailscale` CLI (zero custom VPN/tunnel reinvention) to expose
/// the local MCP HTTP port via `tailscale funnel --bg`, modeled on `Darek3399/MCP-Bridge`.
pub struct TailscaleFunnelProvider {
    active_port: Option<u16>,
    resolved_bin: Option<PathBuf>,
}

impl Default for TailscaleFunnelProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl TailscaleFunnelProvider {
    pub fn new() -> Self {
        Self {
            active_port: None,
            resolved_bin: None,
        }
    }

    fn mark_funnel_pending(&mut self, bin: PathBuf, local_port: u16) {
        self.resolved_bin = Some(bin);
        self.active_port = Some(local_port);
    }

    #[cfg(test)]
    async fn disconnect_with_runner<F>(&mut self, mut run_off: F)
    where
        F: FnMut(&PathBuf, &[&str]) -> Result<String, AppError>,
    {
        if self.active_port.take().is_some() {
            let bin_opt = match self.resolved_bin.clone() {
                Some(b) => Some(b),
                None => tokio::task::spawn_blocking(Self::find_tailscale_bin)
                    .await
                    .ok()
                    .flatten(),
            };
            if let Some(bin) = bin_opt {
                let _ = run_off(&bin, &["funnel", "--https=443", "off"]);
            }
        }
    }

    pub fn find_tailscale_bin() -> Option<PathBuf> {
        crate::hub::find_tailscale_bin()
    }

    pub fn parse_status_https_url(status_json: &str) -> Result<String, AppError> {
        let val: serde_json::Value = serde_json::from_str(status_json)
            .map_err(|e| AppError::Tunnel(format!("解析 tailscale status --json 失败: {}", e)))?;

        if let Some(state) = val.get("BackendState").and_then(|v| v.as_str()) {
            if !state.eq_ignore_ascii_case("Running") {
                return Err(AppError::Tunnel(format!(
                    "Tailscale 当前未登录运行（状态：{}），请先在 Tailscale 客户端完成登录",
                    state
                )));
            }
        }

        let dns = val
            .get("Self")
            .and_then(|s| s.get("DNSName"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().trim_end_matches('.'))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::Tunnel(
                    "未读取到 Tailscale MagicDNS 域名，请在 Tailscale 控制台开启 MagicDNS 与 Funnel"
                        .into(),
                )
            })?;

        Ok(format!("https://{}", dns))
    }
}

async fn run_hidden_timeout(
    bin: &PathBuf,
    args: &[&str],
    limit: Duration,
) -> Result<String, AppError> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::Tunnel(format!("执行 tailscale 失败: {}", e)))?;

    let out_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let err_buf = Arc::new(Mutex::new(Vec::<u8>::new()));

    let out_task = child.stdout.take().map(|mut s| {
        let buf = Arc::clone(&out_buf);
        tokio::spawn(async move {
            let mut chunk = [0u8; 1024];
            while let Ok(n) = s.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut g = buf.lock().unwrap_or_else(|p| p.into_inner());
                if g.len() < 512 * 1024 {
                    g.extend_from_slice(&chunk[..n]);
                }
            }
        })
    });
    let err_task = child.stderr.take().map(|mut s| {
        let buf = Arc::clone(&err_buf);
        tokio::spawn(async move {
            let mut chunk = [0u8; 1024];
            while let Ok(n) = s.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut g = buf.lock().unwrap_or_else(|p| p.into_inner());
                if g.len() < 64 * 1024 {
                    g.extend_from_slice(&chunk[..n]);
                }
            }
        })
    });

    let wait_res = tokio::time::timeout(limit, child.wait()).await;
    match wait_res {
        Ok(Ok(status)) => {
            if let Some(t) = out_task {
                let _ = tokio::time::timeout(Duration::from_millis(200), t).await;
            }
            if let Some(t) = err_task {
                let _ = tokio::time::timeout(Duration::from_millis(200), t).await;
            }
            let stdout = String::from_utf8_lossy(&out_buf.lock().unwrap_or_else(|p| p.into_inner()))
                .to_string();
            let stderr = String::from_utf8_lossy(&err_buf.lock().unwrap_or_else(|p| p.into_inner()))
                .trim()
                .to_string();
            if status.success() {
                Ok(stdout)
            } else {
                let detail = if !stderr.is_empty() {
                    stderr
                } else {
                    stdout.trim().to_string()
                };
                Err(AppError::Tunnel(format!("tailscale {:?} 失败: {}", args, detail)))
            }
        }
        Ok(Err(e)) => {
            let _ = child.kill().await;
            Err(AppError::Tunnel(format!("等待 tailscale 失败: {}", e)))
        }
        Err(_) => {
            let _ = child.kill().await;
            let partial_err =
                String::from_utf8_lossy(&err_buf.lock().unwrap_or_else(|p| p.into_inner()))
                    .trim()
                    .to_string();
            let partial_out =
                String::from_utf8_lossy(&out_buf.lock().unwrap_or_else(|p| p.into_inner()))
                    .trim()
                    .to_string();
            let hint = if !partial_err.is_empty() {
                partial_err
            } else if !partial_out.is_empty() {
                partial_out
            } else {
                "可能需要先在浏览器完成 Tailscale Funnel 授权".to_string()
            };
            Err(AppError::Tunnel(format!(
                "tailscale {:?} 等待超时（{}s）：{}",
                args,
                limit.as_secs(),
                hint
            )))
        }
    }
}

const TAILSCALE_MISSING_MSG: &str =
    "未检测到 Tailscale（请先安装并登录 Tailscale，或在设置中改用免注册线路）";

#[async_trait]
impl TunnelProvider for TailscaleFunnelProvider {
    async fn connect(&mut self, local_port: u16) -> Result<String, AppError> {
        let bin = tokio::task::spawn_blocking(Self::find_tailscale_bin)
            .await
            .map_err(|e| AppError::Tunnel(e.to_string()))?
            .ok_or_else(|| AppError::Tunnel(TAILSCALE_MISSING_MSG.into()))?;

        let status_json =
            match run_hidden_timeout(&bin, &["status", "--json"], Duration::from_secs(5)).await {
                Ok(out) => out,
                Err(e) => {
                    let raw = e.to_string();
                    let lower = raw.to_ascii_lowercase();
                    if lower.contains("failed to connect")
                        || lower.contains("tailscaled")
                        || lower.contains("pipe")
                        || lower.contains("service running")
                    {
                        return Err(AppError::Tunnel(
                            "Tailscale 后台服务未启动，请先打开 Tailscale 客户端并登录，或改用免注册线路\n[技术详情] tailscaled service is not running"
                                .into(),
                        ));
                    }
                    return Err(e);
                }
            };
        let public_url = Self::parse_status_https_url(&status_json)?;

        let target = format!("http://127.0.0.1:{}", local_port);
        // Pre-record resolved_bin and active_port before `funnel --bg` so cancellation triggers `funnel off` in disconnect().
        self.mark_funnel_pending(bin.clone(), local_port);
        if let Err(e) = run_hidden_timeout(
            &bin,
            &["funnel", "--bg", "--https=443", &target],
            Duration::from_secs(12),
        )
        .await
        {
            self.active_port = None;
            let raw = e.to_string();
            let lower = raw.to_ascii_lowercase();
            if lower.contains("funnel is not enabled")
                || lower.contains("not available")
                || lower.contains("not allowed")
                || lower.contains("permission denied")
            {
                return Err(AppError::Tunnel(format!(
                    "Tailscale 尚未开启公网 Funnel 权限，请到 Tailscale 控制台开启 Funnel，或先改用免注册线路\n[技术详情] {}",
                    raw
                )));
            }
            return Err(AppError::Tunnel(format!(
                "{}（若提示 Funnel 未启用，请在 Tailscale Admin ACLs 中为本机开启 Funnel 权限）",
                raw
            )));
        }

        Ok(public_url)
    }

    async fn disconnect(&mut self) -> Result<(), AppError> {
        if self.active_port.take().is_some() {
            let bin_opt = match self.resolved_bin.clone() {
                Some(b) => Some(b),
                None => tokio::task::spawn_blocking(Self::find_tailscale_bin)
                    .await
                    .ok()
                    .flatten(),
            };
            if let Some(bin) = bin_opt {
                let _ = run_hidden_timeout(
                    &bin,
                    &["funnel", "--https=443", "off"],
                    Duration::from_secs(4),
                )
                .await;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tailscale_dns_name_and_rejects_stopped_state() {
        let ok_json = r#"{"BackendState":"Running","Self":{"DNSName":"win-desktop.tail1234.ts.net."}}"#;
        let url = TailscaleFunnelProvider::parse_status_https_url(ok_json).expect("valid dns");
        assert_eq!(url, "https://win-desktop.tail1234.ts.net");

        let stopped_json = r#"{"BackendState":"Stopped","Self":{"DNSName":"win-desktop.tail1234.ts.net."}}"#;
        assert!(TailscaleFunnelProvider::parse_status_https_url(stopped_json).is_err());

        let no_dns = r#"{"BackendState":"Running","Self":{"DNSName":""}}"#;
        assert!(TailscaleFunnelProvider::parse_status_https_url(no_dns).is_err());
    }

    #[test]
    fn missing_tailscale_message_triggers_fatal_tunnel_stop_and_avoids_tech_jargon() {
        assert!(super::super::is_fatal_tunnel_error(TAILSCALE_MISSING_MSG));
        assert!(super::super::is_fatal_tunnel_error(
            "failed to connect to local tailscaled process; is the Tailscale service running?"
        ));
        assert!(super::super::is_fatal_tunnel_error(
            "Tailscale 后台服务未启动\n[技术详情] tailscaled service is not running"
        ));
        assert!(super::super::is_fatal_tunnel_error(
            "Tailscale 尚未开启公网 Funnel 权限"
        ));
        let (msg, tip) = super::super::classify_tunnel_error(
            "failed to connect to local tailscaled process; is the Tailscale service running?",
        );
        assert!(msg.contains("Tailscale 后台服务未启动"));
        assert!(tip.contains("打开 Tailscale"));
        assert!(!TAILSCALE_MISSING_MSG.contains("CLI"));
        assert!(!TAILSCALE_MISSING_MSG.contains("Cloudflare"));
        assert!(!TAILSCALE_MISSING_MSG.contains("ngrok"));
    }

    #[tokio::test]
    async fn disconnect_runs_funnel_off_when_pre_marked_before_funnel_bg_completes() {
        let mut prov = TailscaleFunnelProvider::new();
        prov.mark_funnel_pending(PathBuf::from("tailscale"), 3927);
        let mut called_args: Vec<Vec<String>> = Vec::new();
        prov.disconnect_with_runner(|_bin, args| {
            called_args.push(args.iter().map(|s| (*s).to_string()).collect());
            Ok(String::new())
        })
        .await;
        assert_eq!(called_args, vec![vec!["funnel", "--https=443", "off"]]);
        assert_eq!(prov.active_port, None);
    }
}
