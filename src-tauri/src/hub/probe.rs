//! 纯离线矢量二维码生成与统一代理回退 URL 探活（复用 tunnel::net_diag 公共网络层）。

use super::HubProbeResult;
use crate::config::ProxyMode;
use crate::log_vault::LogVault;
use crate::tunnel::net_diag::{build_http_client, is_loopback_url, proxy_candidates_for_url};
use crate::AppError;
use qrcode::{Color, EcLevel, QrCode};
use regex::Regex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub fn redact_probe_detail(raw: &str) -> String {
    static TICKET_RE: OnceLock<Regex> = OnceLock::new();
    static SHORT_MCP_RE: OnceLock<Regex> = OnceLock::new();
    let base = LogVault::redact(raw);
    let ticket_re = TICKET_RE.get_or_init(|| {
        Regex::new(r#"(?i)([?&]ticket=)[^&\s"'\)\]]+"#).expect("valid ticket regex")
    });
    let step1 = ticket_re.replace_all(&base, "${1}[REDACTED]");
    let mcp_re = SHORT_MCP_RE.get_or_init(|| {
        Regex::new(r"(/mcp/)[^/\s?#&)]+").expect("valid mcp path regex")
    });
    mcp_re.replace_all(&step1, "${1}[REDACTED]").into_owned()
}

/// 离线生成单路径矢量二维码 SVG（0 外部网络请求、绝不泄露密钥/链接）。
pub fn generate_qr_svg(content: &str) -> Result<String, AppError> {
    let text = content.trim();
    if text.is_empty() {
        return Err(AppError::Config("二维码内容不能为空".into()));
    }
    if text.len() > 2048 {
        return Err(AppError::Config("二维码内容过长（最多 2048 字符）".into()));
    }
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|e| AppError::Config(format!("生成二维码失败: {}", e)))?;
    let width = code.width();
    let quiet = 3usize;
    let total = width + quiet * 2;
    let mut path_data = String::with_capacity(width * width * 6);
    for y in 0..width {
        let mut x = 0;
        while x < width {
            if code[(x, y)] == Color::Dark {
                let run_start = x;
                while x < width && code[(x, y)] == Color::Dark {
                    x += 1;
                }
                let run_len = x - run_start;
                path_data.push_str(&format!(
                    "M{},{}h{}v1h-{}z",
                    run_start + quiet,
                    y + quiet,
                    run_len,
                    run_len
                ));
            } else {
                x += 1;
            }
        }
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {t} {t}" shape-rendering="crispEdges" role="img" aria-label="扫码连接二维码"><rect width="100%" height="100%" fill="#ffffff" rx="2"/><path fill="#0b0e16" d="{d}"/></svg>"##,
        t = total,
        d = path_data
    ))
}

pub async fn probe_hub_url(url: &str, proxy_mode: &ProxyMode) -> HubProbeResult {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return HubProbeResult {
            ok: false,
            status_code: None,
            latency_ms: 0,
            diagnosis: "地址必须以 http:// 或 https:// 开头".to_string(),
        };
    }

    let is_local = is_loopback_url(trimmed);
    let proxy_candidates = proxy_candidates_for_url(trimmed, proxy_mode).await;

    let mut last_err_raw: Option<String> = None;
    let mut last_status: Option<(u16, u64)> = None;
    let t_all = Instant::now();

    for px_opt in proxy_candidates {
        let Ok(client) = build_http_client(
            px_opt.as_deref(),
            Duration::from_secs(5),
            Duration::from_secs(8),
        ) else {
            continue;
        };

        for attempt in 0..2u8 {
            let t0 = Instant::now();
            match client.get(trimmed).send().await {
                Ok(resp) => {
                    let ms = t0.elapsed().as_millis() as u64;
                    let code = resp.status().as_u16();
                    if code == 530 && attempt == 0 {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                    if code < 500 {
                        return HubProbeResult {
                            ok: true,
                            status_code: Some(code),
                            latency_ms: ms,
                            diagnosis: if ms >= 2000 && !is_local {
                                if trimmed.to_ascii_lowercase().contains(".ts.net") {
                                    format!(
                                        "[OK] 链路已通（延迟 {}ms，当前延迟偏高，可尝试免注册线路或检查代理直连规则）",
                                        ms
                                    )
                                } else {
                                    format!(
                                        "[OK] 链路已通（延迟 {}ms，当前线路偏慢，换免注册线路或 Tailscale 会快很多）",
                                        ms
                                    )
                                }
                            } else {
                                format!("[OK] 链路畅通（延迟 {}ms），可以直接连接使用！", ms)
                            },
                        };
                    }
                    last_status = Some((code, ms));
                    break;
                }
                Err(e) => {
                    last_err_raw = Some(redact_probe_detail(&e.to_string()));
                    break;
                }
            }
        }
    }

    if let Some((code, ms)) = last_status {
        return HubProbeResult {
            ok: false,
            status_code: Some(code),
            latency_ms: ms,
            diagnosis: format!(
                "[WARN] 连接线路已通但本机软件返回异常（{}ms），请确认对应软件是否已正常打开。",
                ms
            ),
        };
    }

    let ms = t_all.elapsed().as_millis() as u64;
    let raw = redact_probe_detail(last_err_raw.as_deref().unwrap_or("连接失败"));
    let lower = raw.to_ascii_lowercase();
    let diagnosis = if lower.contains("dns") || lower.contains("resolve") {
        "[ERR] 域名无法解析：请检查网络或代理规则是否拦住了该域名。".to_string()
    } else if lower.contains("refused") {
        "[ERR] 目标端口拒绝连接：请先确认本机对应的软件已经点过「开始连接」。".to_string()
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "[ERR] 连接超时：如果是 Tailscale 请确认已在网页后台打开权限；如果是免注册线路请稍后重试或换条线路。".to_string()
    } else {
        format!("[ERR] 测速未通过，请检查网络后重试\n[技术详情] {}", raw)
    };
    HubProbeResult {
        ok: false,
        status_code: None,
        latency_ms: ms,
        diagnosis,
    }
}
