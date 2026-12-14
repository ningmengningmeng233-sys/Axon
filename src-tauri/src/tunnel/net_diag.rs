use crate::config::ProxyMode;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetDiagReport {
    pub system_proxy: Option<String>,
    pub clash_fake_ip_detected: bool,
    pub dns_samples: Vec<(String, String)>,
    pub tcp_443_direct_ms: Option<u64>,
    pub tcp_443_proxy_ms: Option<u64>,
    pub suggested_clash_rules: String,
}

pub fn is_fake_ip_198_18(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 198 && (b == 18 || b == 19)
        }
        IpAddr::V6(_) => false,
    }
}

pub async fn run_net_diag(proxy_mode: &ProxyMode) -> NetDiagReport {
    let detected = tokio::task::spawn_blocking(detect_system_proxy_uncached)
        .await
        .ok()
        .flatten();
    let system_proxy = match proxy_mode {
        ProxyMode::Custom(u) => normalize_proxy_entry(u).or(detected),
        _ => detected,
    };

    let targets = [
        "connect.ngrok-agent.com",
        "region1.v2.argotunnel.com",
    ];
    let mut dns_samples = Vec::new();
    let mut fake_ip_hit = false;

    for host in targets {
        let lookup = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::lookup_host((host, 443)),
        )
        .await;
        match lookup {
            Ok(Ok(addrs)) => {
                let ips: Vec<IpAddr> = addrs.map(|sa| sa.ip()).take(3).collect();
                for ip in &ips {
                    if is_fake_ip_198_18(*ip) {
                        fake_ip_hit = true;
                    }
                }
                let formatted = ips
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                dns_samples.push((host.to_string(), formatted));
            }
            _ => {
                dns_samples.push((host.to_string(), "unresolved".to_string()));
            }
        }
    }

    let tcp_443_direct_ms = probe_tcp_ms("connect.ngrok-agent.com:443").await;
    let tcp_443_proxy_ms = if let Some(ref proxy) = system_proxy {
        probe_via_proxy_ms(proxy, "https://region1.v2.argotunnel.com").await
    } else {
        None
    };

    let suggested_clash_rules = [
        "# 将以下规则加入 Clash / Mihomo rules 顶部以绕过 TUN Fake-IP 断流：",
        "  - DOMAIN-SUFFIX,ngrok-agent.com,DIRECT",
        "  - DOMAIN-SUFFIX,ngrok.io,DIRECT",
        "  - DOMAIN-SUFFIX,ngrok-free.app,DIRECT",
        "  - DOMAIN-SUFFIX,ngrok-free.dev,DIRECT",
        "  - DOMAIN-SUFFIX,argotunnel.com,DIRECT",
        "  - DOMAIN-SUFFIX,trycloudflare.com,DIRECT",
        "  - PROCESS-NAME,LingoHub.exe,DIRECT",
        "  - PROCESS-NAME,cloudflared.exe,DIRECT",
        "  - PROCESS-NAME,LingoHub,DIRECT",
        "  - PROCESS-NAME,cloudflared,DIRECT",
    ]
    .join("\n");

    NetDiagReport {
        system_proxy: system_proxy.as_deref().map(proxy_display_address),
        clash_fake_ip_detected: fake_ip_hit,
        dns_samples,
        tcp_443_direct_ms,
        tcp_443_proxy_ms,
        suggested_clash_rules,
    }
}

async fn probe_via_proxy_ms(proxy_url: &str, target_url: &str) -> Option<u64> {
    let start = Instant::now();
    let client = build_http_client(Some(proxy_url), Duration::from_secs(3), Duration::from_secs(4)).ok()?;
    let res = tokio::time::timeout(Duration::from_secs(4), client.head(target_url).send()).await;
    match res {
        Ok(Ok(_)) => Some(start.elapsed().as_millis() as u64),
        _ => None,
    }
}

async fn probe_tcp_ms(addr: &str) -> Option<u64> {
    let start = Instant::now();
    let res = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(addr)).await;
    match res {
        Ok(Ok(_stream)) => Some(start.elapsed().as_millis() as u64),
        _ => None,
    }
}

// The diagnostic report is displayed and may be copied. Omit user info,
// paths, query strings and fragments even if a proxy URI contains them.
fn proxy_display_address(raw: &str) -> String {
    let hidden = || "已配置（地址已隐藏）".to_string();
    let Ok(url) = reqwest::Url::parse(raw) else {
        return hidden();
    };
    let Some(host) = url.host_str() else {
        return hidden();
    };
    if !matches!(url.scheme(), "http" | "https" | "socks4" | "socks5" | "socks5h") {
        return hidden();
    }
    match url.port() {
        Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
        None => format!("{}://{}", url.scheme(), host),
    }
}

pub fn normalize_proxy_entry(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let is_url = trimmed.split_once("://").is_some_and(|(scheme, _)| {
        !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric())
    });
    let selected = if !is_url && trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        let mut socks_val = None;
        let mut first_val = None;
        for part in trimmed.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((k, v)) = part.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                if val.is_empty() {
                    continue;
                }
                if first_val.is_none() {
                    first_val = Some((key.clone(), val.to_string()));
                }
                match key.as_str() {
                    "https" => https_val = Some(val.to_string()),
                    "http" => http_val = Some(val.to_string()),
                    "socks" | "socks5" => socks_val = Some(val.to_string()),
                    _ => {}
                }
            }
        }
        if let Some(v) = https_val.or(http_val) {
            v
        } else if let Some(v) = socks_val {
            if v.contains("://") {
                v
            } else {
                format!("socks5://{}", v)
            }
        } else if let Some((k, v)) = first_val {
            if v.contains("://") {
                v
            } else if k.starts_with("socks") {
                format!("socks5://{}", v)
            } else {
                v
            }
        } else {
            return None;
        }
    } else {
        trimmed.to_string()
    };

    let lower = selected.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
        || lower.starts_with("socks4://")
    {
        Some(selected)
    } else {
        Some(format!("http://{}", selected))
    }
}

pub fn parse_reg_proxy_server(output: &str) -> Option<String> {
    let enabled = output.lines().any(|l| {
        let t = l.trim();
        t.starts_with("ProxyEnable") && (t.contains("0x1") || t.ends_with(" 1"))
    });
    if !enabled {
        return None;
    }
    for line in output.lines() {
        let t = line.trim();
        if t.starts_with("ProxyServer") {
            let after_type = t
                .split_once("REG_EXPAND_SZ")
                .or_else(|| t.split_once("REG_SZ"))
                .map(|(_, v)| v.trim())?;
            if !after_type.is_empty() {
                return normalize_proxy_entry(after_type);
            }
        }
    }
    None
}

pub fn parse_scutil_proxy(output: &str) -> Option<String> {
    let output = output.trim();
    let body = output.strip_prefix("<dictionary> {").unwrap_or(output);
    let mut fields = std::collections::HashMap::new();
    let mut depth = 0u32;
    for line in body.lines().map(str::trim) {
        if line.ends_with('{') {
            depth += 1;
        } else if line == "}" {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            if let Some((key, value)) = line.split_once(':') {
                fields.insert(key.trim(), value.trim());
            }
        }
    }

    for (enable, proxy, port, scheme) in [
        ("HTTPSEnable", "HTTPSProxy", "HTTPSPort", "http"),
        ("HTTPEnable", "HTTPProxy", "HTTPPort", "http"),
        ("SOCKSEnable", "SOCKSProxy", "SOCKSPort", "socks5"),
    ] {
        if fields.get(enable) != Some(&"1") {
            continue;
        }
        let (Some(&host), Some(port)) = (fields.get(proxy), fields.get(port)) else {
            continue;
        };
        let Ok(port) = port.parse::<std::num::NonZeroU16>() else {
            continue;
        };
        if host.is_empty() {
            continue;
        }
        let authority = if host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let entry = format!("{scheme}://{authority}");
        if reqwest::Url::parse(&entry).is_ok_and(|url| {
            matches!(url.path(), "" | "/") && url.username().is_empty() && url.password().is_none()
                && url.query().is_none() && url.fragment().is_none()
        }) {
            return normalize_proxy_entry(&entry);
        }
    }
    None
}

pub fn resolve_proxy_url(mode: &ProxyMode) -> Option<String> {
    match mode {
        ProxyMode::Direct => None,
        ProxyMode::Custom(url) => normalize_proxy_entry(url),
        ProxyMode::System | ProxyMode::Auto => detect_system_proxy(),
    }
}

pub async fn resolve_proxy_url_async(mode: &ProxyMode) -> Option<String> {
    match mode {
        ProxyMode::Direct => None,
        ProxyMode::Custom(url) => normalize_proxy_entry(url),
        ProxyMode::System | ProxyMode::Auto => tokio::task::spawn_blocking(detect_system_proxy)
            .await
            .ok()
            .flatten(),
    }
}

pub fn is_loopback_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("https://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("https://localhost")
        || lower.starts_with("http://[::1]")
        || lower.starts_with("https://[::1]")
}

/// Returns ordered proxy candidates for a target URL (`Some(proxy)` / `None` direct).
/// Shared across tunnel probes, hub URL probes, and on-demand component downloads.
pub async fn proxy_candidates_for_url(url: &str, mode: &ProxyMode) -> Vec<Option<String>> {
    if is_loopback_url(url) || matches!(mode, ProxyMode::Direct) {
        return vec![None];
    }
    if let ProxyMode::Custom(ref raw) = mode {
        return vec![normalize_proxy_entry(raw)];
    }
    let mut list = Vec::with_capacity(2);
    if let Some(px) = resolve_proxy_url_async(mode).await {
        list.push(Some(px));
    }
    list.push(None);
    list
}

/// Shared reqwest client builder with explicit proxy/no-proxy isolation and keep-alive defaults.
pub fn build_http_client(
    proxy_url: Option<&str>,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<reqwest::Client, AppError> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(timeout)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(30));
    if let Some(px_str) = proxy_url {
        let px = reqwest::Proxy::all(px_str)
            .map_err(|_| AppError::Tunnel("代理地址格式不正确，请检查代理协议、主机名和端口".into()))?;
        builder = builder.proxy(px);
    } else {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| AppError::Tunnel(e.to_string()))
}

fn detect_system_proxy() -> Option<String> {
    static CACHE: OnceLock<Mutex<Option<(Instant, Option<String>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((ts, ref cached)) = *guard {
            if ts.elapsed() < Duration::from_secs(5) {
                return cached.clone();
            }
        }
    }
    let detected = detect_system_proxy_uncached();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), detected.clone()));
    }
    detected
}

fn detect_system_proxy_uncached() -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                if let Some(p) = parse_reg_proxy_server(&txt) {
                    return Some(p);
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
    {
        if out.status.success() {
            if let Some(proxy) = parse_scutil_proxy(&String::from_utf8_lossy(&out.stdout)) {
                return Some(proxy);
            }
        }
    }
    std::env::var("HTTPS_PROXY")
        .or_else(|_| std::env::var("HTTP_PROXY"))
        .or_else(|_| std::env::var("ALL_PROXY"))
        .ok()
        .and_then(|s| normalize_proxy_entry(&s))
}

/// For local Clash / Mihomo / v2rayN mixed ports (`http://127.0.0.1:<port>`),
/// derives the matching `socks5://` fallback URL on the same loopback port.
pub fn derive_mixed_socks5_fallback(proxy_url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(proxy_url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    let port = parsed.port()?;
    if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") {
        Some(format!("socks5://{}:{}", host, port))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_proxy_label_only_includes_the_network_address() {
        let raw = "http://sample:demo@localhost:7890/p?q=test#frag";
        assert_eq!(normalize_proxy_entry(raw).as_deref(), Some(raw));
        assert_eq!(proxy_display_address(raw), "http://localhost:7890");
        assert_eq!(proxy_display_address("socks5://[::1]:1080"), "socks5://[::1]:1080");
        assert_eq!(proxy_display_address("invalid address"), "已配置（地址已隐藏）");
        let err = build_http_client(Some("http://sample:demo@[x"), Duration::ZERO, Duration::ZERO)
            .expect_err("invalid URI");
        assert!(!err.to_string().contains("demo"));
    }

    #[test]
    fn scutil_proxy_prefers_https_then_http_then_socks() {
        let output = "<dictionary> {\n\
            HTTPSEnable : 1\n HTTPSProxy : secure.local\n HTTPSPort : 8443\n\
            HTTPEnable : 1\n HTTPProxy : web.local\n HTTPPort : 8080\n\
            SOCKSEnable : 1\n SOCKSProxy : ::1\n SOCKSPort : 1080\n\
            __SCOPED__ : <dictionary> {\n HTTPSProxy : ignored.local\n }\n}";
        assert_eq!(parse_scutil_proxy(output).as_deref(), Some("http://secure.local:8443"));
        let output = output.replace("HTTPSEnable : 1", "HTTPSEnable : 0");
        assert_eq!(parse_scutil_proxy(&output).as_deref(), Some("http://web.local:8080"));
        let output = output.replace("HTTPEnable : 1", "HTTPEnable : 0");
        assert_eq!(parse_scutil_proxy(&output).as_deref(), Some("socks5://[::1]:1080"));
        assert_eq!(parse_scutil_proxy(&output.replace("SOCKSEnable : 1", "SOCKSEnable : 0")), None);
    }

    #[test]
    fn scutil_proxy_skips_incomplete_or_invalid_entries() {
        let output = "HTTPSEnable : 1\nHTTPSPort : 65536\n\
            HTTPEnable : 1\nHTTPProxy : invalid/host\nHTTPPort : 8080\n\
            SOCKSEnable : 1\nSOCKSProxy : 127.0.0.1\nSOCKSPort : 1080";
        assert_eq!(parse_scutil_proxy(output).as_deref(), Some("socks5://127.0.0.1:1080"));
        assert_eq!(parse_scutil_proxy("HTTPEnable : 1\nHTTPProxy : localhost"), None);
    }

    #[test]
    fn parses_registry_proxy_formats_and_ignores_blank_or_disabled() {
        let blank_val = "    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    \r\n";
        assert_eq!(parse_reg_proxy_server(blank_val), None);

        let disabled = "    ProxyEnable    REG_DWORD    0x0\r\n    ProxyServer    REG_SZ    127.0.0.1:7890\r\n";
        assert_eq!(parse_reg_proxy_server(disabled), None);

        let simple = "    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    127.0.0.1:7890\r\n";
        assert_eq!(
            parse_reg_proxy_server(simple),
            Some("http://127.0.0.1:7890".to_string())
        );

        let multi = "    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892\r\n";
        assert_eq!(
            parse_reg_proxy_server(multi),
            Some("http://127.0.0.1:7891".to_string())
        );

        assert_eq!(resolve_proxy_url(&ProxyMode::Direct), None);
        assert_eq!(
            resolve_proxy_url(&ProxyMode::Custom("127.0.0.1:10809".into())),
            Some("http://127.0.0.1:10809".to_string())
        );
        assert_eq!(
            derive_mixed_socks5_fallback("http://127.0.0.1:7897"),
            Some("socks5://127.0.0.1:7897".to_string())
        );
        assert_eq!(derive_mixed_socks5_fallback("socks5://127.0.0.1:7897"), None);
        assert_eq!(derive_mixed_socks5_fallback("http://user:pass@127.0.0.1:7897"), None);
        assert_eq!(derive_mixed_socks5_fallback("http://proxy.corp.local:8080"), None);
    }
}
