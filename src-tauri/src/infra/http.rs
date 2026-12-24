//! 统一代理探测、回环地址判定与 reqwest HTTP 客户端工厂（零业务依赖）。

pub use lingo_core::proxy::normalize_proxy_entry;
use lingo_core::{AppError, ProxyMode};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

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
            matches!(url.path(), "" | "/")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        }) {
            return normalize_proxy_entry(&entry);
        }
    }
    None
}

pub fn detect_system_proxy_uncached() -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(out) = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            ])
            .creation_flags(crate::infra::exec::CREATE_NO_WINDOW)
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

pub fn is_loopback_host(host: &str) -> bool {
    let bare = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    bare == "localhost"
        || bare == "127.0.0.1"
        || bare == "::1"
        || bare.starts_with("127.")
}

pub fn is_loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|parsed| parsed.host_str().map(is_loopback_host))
        .unwrap_or(false)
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

fn base_http_builder(connect_timeout: Duration, timeout: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(timeout)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(30))
}

/// Shared reqwest client builder with explicit proxy/no-proxy isolation and keep-alive defaults.
pub fn build_http_client(
    proxy_url: Option<&str>,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<reqwest::Client, AppError> {
    let mut builder = base_http_builder(connect_timeout, timeout);
    if let Some(px_str) = proxy_url {
        let px = reqwest::Proxy::all(px_str).map_err(|_| {
            AppError::Tunnel("代理地址格式不正确，请检查代理协议、主机名和端口".into())
        })?;
        builder = builder.proxy(px);
    } else {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|e| AppError::Tunnel(e.to_string()))
}

/// Lenient reqwest client builder that always bypasses loopback (`127.0.0.1`, `localhost`, `::1`)
/// even when a proxy is configured, and falls back to direct / default client on invalid proxy input.
pub fn build_http_client_lenient(
    proxy_url: Option<&str>,
    connect_timeout: Duration,
    timeout: Duration,
) -> reqwest::Client {
    let mut builder = base_http_builder(connect_timeout, timeout).no_proxy();
    if let Some(p) = proxy_url.filter(|s| !s.trim().is_empty()) {
        if let Ok(px) = reqwest::Proxy::all(p) {
            let px = px.no_proxy(reqwest::NoProxy::from_string("127.0.0.1,localhost,::1"));
            builder = builder.proxy(px);
        }
    }
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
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
    fn loopback_url_detection_handles_v4_v6_and_rejects_remote_lookalikes() {
        assert!(is_loopback_url("http://127.0.0.1:8080/health"));
        assert!(is_loopback_url("https://localhost:3000"));
        assert!(is_loopback_url("http://[::1]:8788/api"));
        assert!(is_loopback_url("http://127.0.0.2/test"));
        assert!(!is_loopback_url("https://localhost.example.com"));
        assert!(!is_loopback_url("https://example.com"));
    }
}
