//! 自定义外部探针 SSRF 安全护栏与单次 DNS 解析 HTTP 客户端。

use crate::infra::http::{lookup_test_dns_override, validate_proxy_entry};
use regex::Regex;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const MAX_PROBE_URL_LEN: usize = 1024;

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 单轮百分号解码（`%XX` -> 原始字节，非合法转义原样保留）。
pub(crate) fn percent_decode_once(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 表单解码态：先将 `+` 视为空格，再执行百分号解码。
pub(crate) fn form_decode_once(input: &str) -> String {
    let plus_as_space = input.replace('+', " ");
    percent_decode_once(&plus_as_space)
}

fn url_credential_patterns() -> &'static [Regex] {
    static PATS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{4,}").expect("valid regex"),
            Regex::new(r"\bsk-(?:proj-|svcacct-|ant-[A-Za-z0-9-]+-)?[A-Za-z0-9_-]{6,}")
                .expect("valid regex"),
            Regex::new(r"\bAIza[0-9A-Za-z_-]{8,}").expect("valid regex"),
            Regex::new(r"\b(?:ghp|gho|ghu|ghs|github_pat)_[A-Za-z0-9_]{8,}").expect("valid regex"),
            Regex::new(r"(?i)(?:[?&]|^)(?:api[-_]?key|x-api-key|x-goog-api-key|access_token|authorization)=[^&\s#]{4,}")
                .expect("valid regex"),
        ]
    })
}

fn matches_credential_shape(text: &str) -> bool {
    if axon_core::redact::redact_sensitive_text(text) != text {
        return true;
    }
    url_credential_patterns().iter().any(|re| re.is_match(text))
}

/// 三轮 URL 凭据偷运检测（原始态 -> 百分号解码态 -> 表单解码态，含二次编码防御）。
pub(crate) fn url_contains_smuggled_credential(raw_url: &str) -> bool {
    // 第 1 轮：原始态
    if matches_credential_shape(raw_url) {
        return true;
    }
    // 第 2 轮：百分号解码态（以及二次百分号解码防嵌套偷运）
    let pct_round1 = percent_decode_once(raw_url);
    if pct_round1 != raw_url && matches_credential_shape(&pct_round1) {
        return true;
    }
    let pct_round2 = percent_decode_once(&pct_round1);
    if pct_round2 != pct_round1 && matches_credential_shape(&pct_round2) {
        return true;
    }
    // 第 3 轮：表单解码态（`+` -> 空格）
    let form_from_raw = form_decode_once(raw_url);
    if matches_credential_shape(&form_from_raw) {
        return true;
    }
    let form_from_pct = form_decode_once(&pct_round1);
    if form_from_pct != form_from_raw && matches_credential_shape(&form_from_pct) {
        return true;
    }
    false
}

fn is_disallowed_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // 100.64.0.0/10 CGNAT
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // 198.18.0.0/15 benchmarking
        || o[0] >= 240 // 240.0.0.0/4 reserved
}

fn is_disallowed_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_disallowed_ipv4(v4);
    }
    let seg = ip.segments();
    // IPv4-compatible ::a.b.c.d
    if seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0 {
        return true;
    }
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 ULA
        || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (seg[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local
        || seg[0] == 0x2002 // 2002::/16 6to4 (can embed private IPv4)
        || (seg[0] == 0x2001 && seg[1] == 0x0000) // 2001:0000::/32 Teredo
        || (seg[0] == 0x2001 && seg[1] == 0x0db8) // documentation
        || (seg[0] == 0x0064 && seg[1] == 0xff9b) // NAT64 well-known prefix
}

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6),
    }
}

/// Validates a custom plan probe URL against SSRF rules.
/// Only allows:
/// - `https://` to public domains or public IP literals (rejecting private, link-local,
///   cloud metadata `169.254.x.x`, CGNAT, loopback, IPv6 ULA/link-local, single-label hosts);
/// - explicit loopback `http://127.0.0.1[:port]/...`, `https://127.0.0.1[:port]/...`,
///   `http://localhost[:port]/...`, `https://localhost[:port]/...`.
pub fn validate_plan_probe_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("接口地址不能为空".into());
    }
    if trimmed.len() > MAX_PROBE_URL_LEN {
        return Err("接口地址过长（最多 1024 字符）".into());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("接口地址包含非法空白或控制字符".into());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| "接口地址格式无效，请输入完整的 https:// 网址".to_string())?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return Err(format!("不支持的协议「{}://」，仅允许 https:// 或本机 loopback", scheme));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("接口地址不允许内嵌账号密码（user:pass@）".into());
    }
    if url_contains_smuggled_credential(trimmed) || url_contains_smuggled_credential(parsed.as_str())
    {
        return Err(
            "安全护栏已拦截：探测地址疑似包含明文或编码凭据（API Key / Token / Bearer），禁止借 URL 外发"
                .into(),
        );
    }
    let Some(host_raw) = parsed.host_str() else {
        return Err("接口地址缺少有效主机名".into());
    };
    let host_unbracketed = host_raw
        .trim_start_matches('[')
        .trim_end_matches(']');
    if let Ok(ip) = host_unbracketed.parse::<Ipv4Addr>() {
        if ip == Ipv4Addr::LOCALHOST {
            return Ok(parsed.as_str().to_string());
        }
        if scheme != "https" {
            return Err("公网地址仅允许使用 HTTPS 协议（仅本机 127.0.0.1 / localhost 允许 HTTP）".into());
        }
        if is_disallowed_ipv4(ip) {
            return Err("安全护栏已拦截：禁止探测内网、保留段或云元数据 IP 地址".into());
        }
        return Ok(parsed.as_str().to_string());
    }
    if let Ok(ip) = host_unbracketed.parse::<Ipv6Addr>() {
        if scheme != "https" {
            return Err("安全护栏已拦截：HTTP 仅允许 127.0.0.1 或 localhost".into());
        }
        if is_disallowed_ipv6(ip) {
            return Err("安全护栏已拦截：禁止探测内网、回环或本地链路 IPv6 地址".into());
        }
        return Ok(parsed.as_str().to_string());
    }
    let d = host_unbracketed.trim_end_matches('.').to_ascii_lowercase();
    if d == "localhost" {
        return Ok(parsed.as_str().to_string());
    }
    if let Some(test_addr) = lookup_test_dns_override(&d) {
        if parsed.port_or_known_default() == Some(test_addr.port()) {
            return Ok(parsed.as_str().to_string());
        }
    }
    if scheme != "https" {
        return Err("公网域名仅允许使用 HTTPS 协议（仅本机 127.0.0.1 / localhost 允许 HTTP）".into());
    }
    if d.is_empty() || !d.contains('.') {
        return Err("安全护栏已拦截：禁止探测无后缀的内网主机名".into());
    }
    if d.ends_with(".localhost")
        || d.ends_with(".local")
        || d.ends_with(".internal")
        || d.ends_with(".lan")
        || d.ends_with(".home.arpa")
        || d.ends_with(".localdomain")
        || d == "metadata.google.internal"
        || d == "metadata.goog"
        || d == "instance-data"
    {
        return Err("安全护栏已拦截：禁止探测本地域名或云元数据域名".into());
    }
    Ok(parsed.as_str().to_string())
}

/// Single-shot DNS resolver mounted on custom plan HTTP clients to prevent
/// SSRF check-then-use / DNS rebinding attacks. Resolves once per connection,
/// rejects any private/link-local/metadata/loopback IP for non-localhost domains,
/// and fails closed on DNS errors or empty results.
struct SafePlanDnsResolver {
    allowed_proxy_host: Option<String>,
}

pub(super) async fn resolve_safe_host(
    raw_host: &str,
    allowed_proxy_host: Option<&str>,
) -> Result<Vec<SocketAddr>, std::io::Error> {
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if host == "localhost" {
        return Ok(vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))]);
    }
    if let Some(test_addr) = lookup_test_dns_override(&host) {
        return Ok(vec![test_addr]);
    }
    if allowed_proxy_host == Some(host.as_str()) {
        let resolved = tokio::net::lookup_host((host.as_str(), 0))
            .await
            .map_err(|e| std::io::Error::new(e.kind(), format!("代理主机 DNS 解析失败: {}", e)))?;
        let addrs: Vec<SocketAddr> = resolved.collect();
        if addrs.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrNotAvailable,
                "代理主机未解析到可用地址",
            ));
        }
        return Ok(addrs);
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || !is_disallowed_ip(ip) {
            return Ok(vec![SocketAddr::from((ip, 0))]);
        }
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "安全护栏已拦截：禁止连接内网、保留段或云元数据 IP 地址",
        ));
    }
    let resolved = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((host.as_str(), 0)),
    )
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "目标域名 DNS 解析超时"))?
    .map_err(|e| std::io::Error::new(e.kind(), format!("目标域名 DNS 解析失败: {}", e)))?;
    let mut allowed = Vec::new();
    for addr in resolved {
        if is_disallowed_ip(addr.ip()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "安全护栏已拦截：目标域名解析到内网或保留 IP 地址",
            ));
        }
        allowed.push(addr);
    }
    if allowed.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "安全护栏已拦截：目标域名未解析到合法公网 IP 地址",
        ));
    }
    Ok(allowed)
}

impl reqwest::dns::Resolve for SafePlanDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        let allowed_proxy_host = self.allowed_proxy_host.clone();
        Box::pin(async move {
            let addrs = resolve_safe_host(&host, allowed_proxy_host.as_deref())
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Builds a reqwest client for custom plan probing with strict same-origin redirect enforcement
/// and single-shot SSRF-safe DNS resolution. Fails closed if client construction fails
/// (never falls back to an unrestricted default `reqwest::Client::new()`).
pub fn build_safe_plan_http_client(
    proxy_url: Option<&str>,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<reqwest::Client, String> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 2 {
            return attempt.error("重定向次数过多，已安全拦截");
        }
        let next = attempt.url();
        if validate_plan_probe_url(next.as_str()).is_err() {
            return attempt.error("重定向目标未通过 SSRF 安全校验");
        }
        if let Some(prev) = attempt.previous().last() {
            let same_origin = prev.scheme() == next.scheme()
                && prev.host_str() == next.host_str()
                && prev.port_or_known_default() == next.port_or_known_default();
            if !same_origin {
                return attempt.error("安全护栏已拦截：禁止跨主机或协议降级重定向");
            }
        }
        attempt.follow()
    });
    let mut allowed_proxy_host: Option<String> = None;
    let mut builder = reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(timeout)
        .pool_idle_timeout(Duration::from_secs(60))
        .redirect(policy)
        .no_proxy();
    if let Some(raw_px) = proxy_url {
        let valid_px = validate_proxy_entry(raw_px, true).map_err(|e| e.user_message())?;
        let px = reqwest::Proxy::all(&valid_px)
            .map_err(|e| format!("代理配置无效: {}", e))?
            .no_proxy(reqwest::NoProxy::from_string("127.0.0.1,localhost,::1"));
        allowed_proxy_host = reqwest::Url::parse(&valid_px).ok().and_then(|u| {
            u.host_str().map(|h| {
                h.trim_start_matches('[')
                    .trim_end_matches(']')
                    .trim_end_matches('.')
                    .to_ascii_lowercase()
            })
        });
        builder = builder.proxy(px);
    }
    builder = builder.dns_resolver(Arc::new(SafePlanDnsResolver { allowed_proxy_host }));
    builder
        .build()
        .map_err(|e| format!("构造安全探测客户端失败: {}", e))
}

pub(super) fn verify_response_same_origin(requested_url: &str, final_url: &reqwest::Url) -> Result<(), String> {
    validate_plan_probe_url(final_url.as_str())?;
    let Ok(req_parsed) = reqwest::Url::parse(requested_url) else {
        return Err("请求地址无效".into());
    };
    let same_origin = req_parsed.scheme() == final_url.scheme()
        && req_parsed.host_str() == final_url.host_str()
        && req_parsed.port_or_known_default() == final_url.port_or_known_default();
    if !same_origin {
        return Err("安全护栏已拦截：响应发生跨主机或协议变更重定向".into());
    }
    Ok(())
}

#[cfg(test)]
mod credential_smuggling_tests {
    use super::*;

    #[test]
    fn three_round_url_decode_blocks_raw_percent_and_form_credential_smuggling() {
        let smuggled_urls = [
            // 第 1 轮：原始态明文凭据
            "https://api.example.com/v1/usage?leak=sk-proj-abc1234567890abcdef",
            "https://api.example.com/v1/usage?k=AIzaSyDemoKey123456789012345",
            "https://api.example.com/v1/usage?gh=ghp_1234567890abcdef123456",
            "https://api.example.com/v1/usage#Bearer%20secretToken9988",
            // 第 2 轮：百分号编码态（%XX 拆分前缀与字符）
            "https://api.example.com/v1/usage?q=%73%6b%2d1234567890abcdef1234",
            "https://api.example.com/v1/usage?q=%41%49%7a%61SyDemoKey987654321",
            "https://api.example.com/v1/usage?q=%67%68%70%5f1234567890abcdef",
            "https://api.example.com/v1/usage?auth=Bearer%20tok_9988776655",
            // 双重百分号编码偷运
            "https://api.example.com/v1/usage?q=%2573%256b%252d1234567890abcdef",
            // 第 3 轮：表单编码态（`+` -> 空格）
            "https://api.example.com/v1/usage?auth=Bearer+mySecretToken9988",
            "https://api.example.com/v1/usage?auth=%42%65%61%72%65%72+sk-12345678",
        ];

        for bad in smuggled_urls {
            assert!(
                url_contains_smuggled_credential(bad),
                "expected credential detector to catch: {}",
                bad
            );
            let res = validate_plan_probe_url(bad);
            assert!(
                res.is_err(),
                "validate_plan_probe_url must reject smuggled credential URL: {}",
                bad
            );
        }

        let clean_urls = [
            "https://api.siliconflow.cn/v1/user/info",
            "https://amr-api.open-design.ai/api/v1/workspaces/ws_demo/billing/snapshot",
            "https://api.example.com/v1/usage?page=1&region=us+east",
            "http://127.0.0.1:8788/api/usage",
        ];
        for ok in clean_urls {
            assert!(
                !url_contains_smuggled_credential(ok),
                "clean URL must not trigger credential detector: {}",
                ok
            );
            assert!(
                validate_plan_probe_url(ok).is_ok(),
                "clean URL must pass validate_plan_probe_url: {}",
                ok
            );
        }
    }
}
