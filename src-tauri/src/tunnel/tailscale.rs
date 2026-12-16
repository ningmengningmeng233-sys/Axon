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
        let val: serde_json::Value = serde_json::from_slice(status_json.as_bytes())
            .map_err(|e| AppError::Tunnel(format!("解析 tailscale status --json 失败: {}", e)))?;

        if let Some(state) = val.get("BackendState").and_then(|v| v.as_str()) {
            if state.eq_ignore_ascii_case("Stopped") {
                return Err(AppError::Tunnel("Tailscale 开关已关闭".into()));
            }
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

#[derive(Debug, PartialEq, Eq)]
enum Port443 {
    Free,
    OwnTarget,
    Occupied,
}

// Only the single, exact root mapping to this MCP listener can be reused.
// Another mount, private Serve rule or standalone TCP handler must survive.
fn inspect_443(raw: &str, port: u16) -> Result<Port443, AppError> {
    let invalid = || AppError::Tunnel("Tailscale 443 端口状态无法确认".into());
    let value: serde_json::Value = serde_json::from_slice(raw.as_bytes()).map_err(|_| invalid())?;
    let config = value.as_object().ok_or_else(invalid)?;
    let map = |name: &str| match config.get(name) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => v.as_object().map(Some).ok_or_else(invalid),
    };
    let tcp = map("TCP")?.and_then(|m| m.get("443"));
    let mut handlers = map("Web")?.into_iter().flat_map(|m| m.iter())
        .filter(|(addr, _)| addr.ends_with(":443"));
    let mut public = map("AllowFunnel")?.into_iter().flat_map(|m| m.iter())
        .filter(|(addr, enabled)| addr.ends_with(":443") && enabled.as_bool() == Some(true));
    if let Some(views) = map("Foreground")? {
        for view in views.values() {
            if view.pointer("/TCP/443").is_some()
                || view.get("Web").and_then(|w| w.as_object())
                    .is_some_and(|w| w.keys().any(|addr| addr.ends_with(":443")))
            {
                return Ok(Port443::Occupied);
            }
        }
    }
    let Some((host, entry)) = handlers.next() else {
        return Ok(if tcp.is_none() && public.next().is_none() {
            Port443::Free
        } else {
            Port443::Occupied
        });
    };
    let target = format!("http://127.0.0.1:{port}");
    let own = port != 0
        && handlers.next().is_none()
        && public.next().is_some_and(|(addr, _)| addr == host)
        && public.next().is_none()
        && tcp.is_none_or(|t| t.get("HTTPS").and_then(|v| v.as_bool()) == Some(true)
            && t.get("TCPForward").is_none())
        && entry.get("Handlers").and_then(|v| v.as_object()).is_some_and(|m| m.len() == 1)
        && entry.pointer("/Handlers/~1/Proxy").and_then(|v| v.as_str())
            .is_some_and(|s| s.trim_end_matches('/') == target);
    Ok(if own { Port443::OwnTarget } else { Port443::Occupied })
}

async fn check_443(bin: &PathBuf, port: u16) -> Result<Port443, AppError> {
    let raw = run_hidden_timeout(bin, &["serve", "status", "--json"], Duration::from_secs(2))
        .await.map_err(|_| AppError::Tunnel("Tailscale 443 端口状态读取失败".into()))?;
    inspect_443(&raw, port)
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

        match check_443(&bin, local_port).await? {
            Port443::Occupied => {
                return Err(AppError::Tunnel("Tailscale 443 端口已有其他服务".into()));
            }
            Port443::OwnTarget => {
                self.mark_funnel_pending(bin, local_port);
                return Ok(public_url);
            }
            Port443::Free => {}
        }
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
        if let Some(port) = self.active_port.take() {
            let bin_opt = match self.resolved_bin.clone() {
                Some(b) => Some(b),
                None => tokio::task::spawn_blocking(Self::find_tailscale_bin)
                    .await
                    .ok()
                    .flatten(),
            };
            if let Some(bin) = bin_opt {
                // A user may have reassigned 443 while the tunnel was up.
                if !matches!(check_443(&bin, port).await, Ok(Port443::OwnTarget)) {
                    return Ok(());
                }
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
    fn protects_private_shared_and_reassigned_routes_on_443() {
        let check = |v: serde_json::Value| inspect_443(&v.to_string(), 3927).unwrap();
        assert_eq!(check(serde_json::json!({})), Port443::Free);
        assert_eq!(check(serde_json::json!({"TCP":{"8443":{}}})), Port443::Free);
        assert_eq!(check(serde_json::json!({"TCP":{"443":{"TCPForward":"localhost:95"}}})), Port443::Occupied);
        assert_eq!(check(serde_json::json!({"Foreground":{"key":{"TCP":{"443":{}}}}})), Port443::Occupied);
        let mut cfg = serde_json::json!({
            "Web":{"host:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3927/"}}}},
            "TCP":{"443":{"HTTPS":true}}
        });
        assert_eq!(check(cfg.clone()), Port443::Occupied);
        cfg["AllowFunnel"] = serde_json::json!({"host:443":true});
        assert_eq!(check(cfg.clone()), Port443::OwnTarget);
        assert_eq!(inspect_443(&cfg.to_string(), 3930).unwrap(), Port443::Occupied);
        cfg["Web"]["host:443"]["Handlers"]["/other"] = serde_json::json!({"Text":"ok"});
        assert_eq!(check(cfg), Port443::Occupied);
        assert!(inspect_443("bad", 3927).is_err());
        assert!(inspect_443(r#"{"Web":[]}"#, 3927).is_err());
    }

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
