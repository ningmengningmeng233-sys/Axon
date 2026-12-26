//! 通用多站 API Plan 监控引擎：SSRF 防护、cURL 导入解析、JSON 字段路径自动推断、
//! 多协议自动探测（SiliconFlow / OpenDesign / NewAPI / OpenAI Billing / Credits / 通用 JSON）与试测。

use super::http::{friendly_parse_error_hint, friendly_reqwest_error, LIMIT_TIMEOUT};
use super::newapi::probe_newapi_with_key_detailed;
use super::{
    cred_fingerprint_for, error_status, extract_host_from_url, finish_status, make_status,
    make_window, normalize_provider_base_url, num_f64, parse_timestamp_to_unix_secs, unconfigured,
};
use crate::config::{
    CustomApiPlanConfig, ProxyMode, MAX_CUSTOM_PLAN_BODY_BYTES, MAX_CUSTOM_PLAN_EXTRA_HEADERS,
};
use crate::infra::http::{
    classify_reqwest_probe_error, is_loopback_url, lookup_test_dns_override,
    resolve_probe_proxy_plan_async, should_allow_auto_direct_fallback, validate_proxy_entry,
    ProbeFailureKind, ProbeProxyPlan,
};
use crate::log_vault::LogVault;
use crate::monitor::{LimitProviderStatus, LimitWindowItem};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

const MAX_PROBE_URL_LEN: usize = 1024;
const MAX_FIELD_PREVIEWS: usize = 40;
const MAX_RAW_JSON_PREVIEW_BYTES: usize = 4096;

/// Parsed cURL command draft. `secret` is isolated from `extra_headers` and redacted in `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedCurlDraft {
    pub suggested_label: String,
    pub endpoint_url: String,
    pub http_method: String,
    pub auth_kind: String,
    pub auth_header: Option<String>,
    pub secret: Option<String>,
    pub extra_headers: HashMap<String, String>,
    pub request_body: Option<String>,
}

impl fmt::Debug for ParsedCurlDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedCurlDraft")
            .field("suggested_label", &self.suggested_label)
            .field("endpoint_url", &self.endpoint_url)
            .field("http_method", &self.http_method)
            .field("auth_kind", &self.auth_kind)
            .field("auth_header", &self.auth_header)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .field("extra_headers", &self.extra_headers)
            .field("request_body", &self.request_body.as_ref().map(|b| format!("<{} bytes>", b.len())))
            .finish()
    }
}

/// Redacted preview of a parsed cURL draft safe to return to the frontend (never contains `secret`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedCurlDraftPreview {
    pub suggested_label: String,
    pub endpoint_url: String,
    pub http_method: String,
    pub auth_kind: String,
    pub auth_header: Option<String>,
    pub has_secret: bool,
    pub extra_headers: HashMap<String, String>,
    pub request_body: Option<String>,
}

impl From<&ParsedCurlDraft> for ParsedCurlDraftPreview {
    fn from(d: &ParsedCurlDraft) -> Self {
        Self {
            suggested_label: d.suggested_label.clone(),
            endpoint_url: d.endpoint_url.clone(),
            http_method: d.http_method.clone(),
            auth_kind: d.auth_kind.clone(),
            auth_header: d.auth_header.clone(),
            has_secret: d.secret.as_deref().is_some_and(|s| !s.trim().is_empty()),
            extra_headers: d.extra_headers.clone(),
            request_body: d.request_body.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonFieldPreview {
    pub path: String,
    pub value_type: String,
    pub sample: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AutoDetectedJsonFields {
    pub plan_name_path: Option<String>,
    pub remaining_path: Option<String>,
    pub used_path: Option<String>,
    pub total_path: Option<String>,
    pub used_percent_path: Option<String>,
    pub reset_at_path: Option<String>,
    pub unit: String,
    pub detected_preset: Option<String>,
    pub field_previews: Vec<JsonFieldPreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomPlanTestResult {
    pub ok: bool,
    pub status: LimitProviderStatus,
    pub parsed_draft: Option<ParsedCurlDraftPreview>,
    pub detected_fields: Option<AutoDetectedJsonFields>,
    pub raw_json_preview: Option<String>,
    pub error_message: Option<String>,
}

// ---------------------------------------------------------------------------
// SSRF Protection & Safe HTTP Client
// ---------------------------------------------------------------------------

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

async fn resolve_safe_host(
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

fn verify_response_same_origin(requested_url: &str, final_url: &reqwest::Url) -> Result<(), String> {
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

// ---------------------------------------------------------------------------
// cURL Parser (Chrome/Edge DevTools bash & cmd)
// ---------------------------------------------------------------------------

fn is_cmd_curl(raw: &str) -> bool {
    raw.contains("^\"") || raw.contains("^\r\n") || raw.contains("^\n")
}

fn preprocess_cmd_curl(raw: &str) -> String {
    let mut joined = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '^' {
            match chars.peek().copied() {
                Some('\r') => {
                    chars.next();
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    joined.push(' ');
                    continue;
                }
                Some('\n') => {
                    chars.next();
                    joined.push(' ');
                    continue;
                }
                Some(next_ch) => {
                    chars.next();
                    joined.push(next_ch);
                    continue;
                }
                None => {}
            }
        }
        joined.push(c);
    }
    joined
}

fn preprocess_bash_curl(raw: &str) -> String {
    let mut joined = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if chars.peek() == Some(&'\r') {
                chars.next();
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                joined.push(' ');
                continue;
            }
            if chars.peek() == Some(&'\n') {
                chars.next();
                joined.push(' ');
                continue;
            }
        }
        joined.push(c);
    }
    joined
}

fn tokenize_shell_args(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            if in_token {
                args.push(std::mem::take(&mut cur));
                in_token = false;
            }
            continue;
        }
        in_token = true;
        if c == '$' && chars.peek() == Some(&'\'') {
            // ANSI-C quoting $'...'
            chars.next();
            let mut closed = false;
            while let Some(sc) = chars.next() {
                if sc == '\'' {
                    closed = true;
                    break;
                }
                if sc == '\\' {
                    if let Some(esc) = chars.next() {
                        match esc {
                            'n' => cur.push('\n'),
                            'r' => cur.push('\r'),
                            't' => cur.push('\t'),
                            '\\' => cur.push('\\'),
                            '\'' => cur.push('\''),
                            '"' => cur.push('"'),
                            'x' => {
                                let mut hex = String::new();
                                for _ in 0..2 {
                                    if chars.peek().is_some_and(|ch| ch.is_ascii_hexdigit()) {
                                        hex.push(chars.next().unwrap());
                                    }
                                }
                                if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                                    cur.push(byte as char);
                                }
                            }
                            other => {
                                cur.push('\\');
                                cur.push(other);
                            }
                        }
                    }
                } else {
                    cur.push(sc);
                }
            }
            if !closed {
                return Err("cURL 命令存在未闭合的 $'...' 引号".into());
            }
        } else if c == '\'' {
            let mut closed = false;
            for sc in chars.by_ref() {
                if sc == '\'' {
                    closed = true;
                    break;
                }
                cur.push(sc);
            }
            if !closed {
                return Err("cURL 命令存在未闭合的单引号".into());
            }
        } else if c == '"' {
            let mut closed = false;
            while let Some(dc) = chars.next() {
                if dc == '"' {
                    closed = true;
                    break;
                }
                if dc == '\\' {
                    if let Some(esc) = chars.next() {
                        match esc {
                            '"' | '\\' | '$' | '`' => cur.push(esc),
                            'n' => cur.push('\n'),
                            'r' => cur.push('\r'),
                            't' => cur.push('\t'),
                            other => {
                                cur.push('\\');
                                cur.push(other);
                            }
                        }
                    }
                } else {
                    cur.push(dc);
                }
            }
            if !closed {
                return Err("cURL 命令存在未闭合的双引号".into());
            }
        } else if c == '\\' {
            if let Some(esc) = chars.next() {
                cur.push(esc);
            }
        } else {
            cur.push(c);
        }
    }
    if in_token {
        args.push(cur);
    }
    Ok(args)
}

fn is_browser_noise_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "accept"
            | "accept-encoding"
            | "accept-language"
            | "cache-control"
            | "connection"
            | "content-length"
            | "dnt"
            | "host"
            | "if-modified-since"
            | "if-none-match"
            | "origin"
            | "pragma"
            | "priority"
            | "referer"
            | "sec-ch-ua"
            | "sec-ch-ua-mobile"
            | "sec-ch-ua-platform"
            | "sec-fetch-dest"
            | "sec-fetch-mode"
            | "sec-fetch-site"
            | "sec-fetch-user"
            | "sec-gpc"
            | "te"
            | "upgrade-insecure-requests"
            | "user-agent"
    ) || name_lower.starts_with(':')
        || name_lower.starts_with("sec-ch-")
        || name_lower.starts_with("sec-fetch-")
}

fn is_custom_auth_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-token"
            | "token"
            | "x-session-token"
    )
}

fn is_sensitive_header_for_extra(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-token"
            | "token"
            | "x-session-token"
    )
}

fn suggest_label_from_url(url: &str) -> String {
    let host = extract_host_from_url(url);
    if host.is_empty() {
        return "自定义套餐".into();
    }
    if host.contains("siliconflow.") {
        return "SiliconFlow".into();
    }
    if host.contains("open-design.ai") {
        return "OpenDesign Cloud".into();
    }
    if host == "127.0.0.1" || host == "localhost" {
        return "本机接口".into();
    }
    let parts: Vec<&str> = host.split('.').filter(|s| !s.is_empty()).collect();
    let stem = if parts.len() >= 2 {
        let candidate = parts[parts.len() - 2];
        if matches!(candidate, "com" | "co" | "org" | "net" | "gov" | "edu") && parts.len() >= 3 {
            parts[parts.len() - 3]
        } else {
            candidate
        }
    } else {
        parts.first().copied().unwrap_or("api")
    };
    let mut out = String::new();
    for seg in stem.split(['-', '_']).filter(|s| !s.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chs = seg.chars();
        if let Some(first) = chs.next() {
            out.extend(first.to_uppercase());
            out.push_str(chs.as_str());
        }
    }
    if out.is_empty() {
        host
    } else {
        out
    }
}

/// Parses a Chrome/Edge DevTools `Copy as cURL (bash)` or `Copy as cURL (cmd)` snippet
/// into a `ParsedCurlDraft`, isolating credentials into `secret` and stripping browser noise headers.
pub fn parse_curl_to_plan_draft(curl_text: &str) -> Result<ParsedCurlDraft, String> {
    let trimmed = curl_text.trim();
    if trimmed.is_empty() {
        return Err("请粘贴有效的 cURL 命令".into());
    }
    let normalized = if is_cmd_curl(trimmed) {
        preprocess_cmd_curl(trimmed)
    } else {
        preprocess_bash_curl(trimmed)
    };
    let tokens = tokenize_shell_args(&normalized)?;
    if tokens.is_empty() {
        return Err("未能从输入中解析出有效 cURL 参数".into());
    }

    let mut idx = 0usize;
    let first_lower = tokens[0].to_ascii_lowercase();
    if first_lower == "curl" || first_lower == "curl.exe" {
        idx = 1;
    }

    let mut raw_url: Option<String> = None;
    let mut explicit_method: Option<String> = None;
    let mut force_get = false;
    let mut raw_headers: Vec<(String, String)> = Vec::new();
    let mut cookie_value: Option<String> = None;
    let mut body_parts: Vec<String> = Vec::new();
    let mut basic_user: Option<String> = None;

    while idx < tokens.len() {
        let tok = &tokens[idx];
        match tok.as_str() {
            "-X" | "--request" => {
                if let Some(m) = tokens.get(idx + 1) {
                    explicit_method = Some(m.trim().to_ascii_uppercase());
                    idx += 2;
                    continue;
                }
            }
            "-G" | "--get" => {
                force_get = true;
            }
            "--url" => {
                if let Some(u) = tokens.get(idx + 1) {
                    raw_url = Some(u.trim().to_string());
                    idx += 2;
                    continue;
                }
            }
            "-H" | "--header" => {
                if let Some(h) = tokens.get(idx + 1) {
                    if let Some((k, v)) = h.split_once(':') {
                        let name = k.trim().to_string();
                        let val = v.trim().to_string();
                        if !name.is_empty() && !val.is_empty() {
                            raw_headers.push((name, val));
                        }
                    }
                    idx += 2;
                    continue;
                }
            }
            "-b" | "--cookie" => {
                if let Some(c) = tokens.get(idx + 1) {
                    let cv = c.trim();
                    if !cv.is_empty() {
                        cookie_value = Some(cv.to_string());
                    }
                    idx += 2;
                    continue;
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--data-urlencode" => {
                if let Some(d) = tokens.get(idx + 1) {
                    body_parts.push(d.clone());
                    idx += 2;
                    continue;
                }
            }
            "-u" | "--user" => {
                if let Some(u) = tokens.get(idx + 1) {
                    basic_user = Some(u.clone());
                    idx += 2;
                    continue;
                }
            }
            // Known value-taking flags we safely ignore
            "-A" | "--user-agent" | "-e" | "--referer" | "-o" | "--output" | "-m" | "--max-time"
            | "--connect-timeout" | "--proxy" | "-x" | "--resolve" | "--cacert" => {
                idx += 2;
                continue;
            }
            s if s.starts_with("-X") && s.len() > 2 => {
                explicit_method = Some(s[2..].trim().to_ascii_uppercase());
            }
            s if s.starts_with("--request=") => {
                explicit_method = Some(s["--request=".len()..].trim().to_ascii_uppercase());
            }
            s if s.starts_with("--url=") => {
                raw_url = Some(s["--url=".len()..].trim().to_string());
            }
            s if s.starts_with("-H") && s.len() > 2 => {
                if let Some((k, v)) = s[2..].split_once(':') {
                    let name = k.trim().to_string();
                    let val = v.trim().to_string();
                    if !name.is_empty() && !val.is_empty() {
                        raw_headers.push((name, val));
                    }
                }
            }
            s if s.starts_with('-') => {
                // Boolean flag like --compressed, -s, -L, -k, -i, etc.
            }
            other => {
                if raw_url.is_none()
                    && (other.starts_with("https://") || other.starts_with("http://"))
                {
                    raw_url = Some(other.trim().to_string());
                }
            }
        }
        idx += 1;
    }

    let url_str = raw_url.ok_or_else(|| "未在 cURL 命令中找到有效的 http(s):// 接口地址".to_string())?;
    let endpoint_url = validate_plan_probe_url(&url_str)?;

    let request_body = if body_parts.is_empty() {
        None
    } else {
        let joined = body_parts.join("&");
        let trimmed_body = joined.trim();
        if trimmed_body.is_empty() {
            None
        } else if trimmed_body.len() > MAX_CUSTOM_PLAN_BODY_BYTES {
            return Err("请求体超过 4 KiB 限制".into());
        } else {
            Some(trimmed_body.to_string())
        }
    };

    let http_method = if force_get {
        "GET".to_string()
    } else if let Some(m) = explicit_method {
        if m == "POST" { "POST".to_string() } else { "GET".to_string() }
    } else if request_body.is_some() {
        "POST".to_string()
    } else {
        "GET".to_string()
    };

    let mut auth_kind = "none".to_string();
    let mut auth_header: Option<String> = None;
    let mut secret: Option<String> = None;
    let mut extra_headers: HashMap<String, String> = HashMap::new();

    // Pass 1: Authorization header (highest priority)
    for (name, val) in &raw_headers {
        let lower = name.to_ascii_lowercase();
        if lower == "authorization" {
            if let Some(rest) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer ")) {
                let tok = rest.trim();
                if !tok.is_empty() {
                    auth_kind = "bearer".to_string();
                    auth_header = None;
                    secret = Some(tok.to_string());
                    break;
                }
            } else if !val.trim().is_empty() {
                auth_kind = "header".to_string();
                auth_header = Some("Authorization".to_string());
                secret = Some(val.trim().to_string());
                break;
            }
        }
    }

    // Pass 2: Basic auth via -u
    if secret.is_none() {
        if let Some(u) = basic_user.filter(|s| !s.trim().is_empty()) {
            use base64::Engine as _;
            let encoded = base64::engine::general_purpose::STANDARD.encode(u.as_bytes());
            auth_kind = "header".to_string();
            auth_header = Some("Authorization".to_string());
            secret = Some(format!("Basic {}", encoded));
        }
    }

    // Pass 3: Custom auth header (x-api-key, x-auth-token, etc.)
    if secret.is_none() {
        for (name, val) in &raw_headers {
            let lower = name.to_ascii_lowercase();
            if is_custom_auth_header(&lower) && !val.trim().is_empty() {
                auth_kind = "header".to_string();
                auth_header = Some(name.clone());
                secret = Some(val.trim().to_string());
                break;
            }
        }
    }

    // Pass 4: Cookie header or -b flag
    let mut header_cookie: Option<String> = None;
    for (name, val) in &raw_headers {
        if name.eq_ignore_ascii_case("cookie") && !val.trim().is_empty() {
            header_cookie = Some(val.trim().to_string());
            break;
        }
    }
    if secret.is_none() {
        if let Some(ck) = cookie_value.or(header_cookie) {
            auth_kind = "cookie".to_string();
            auth_header = None;
            secret = Some(ck);
        }
    }

    // Pass 5: Non-sensitive extra headers (capped at 8)
    for (name, val) in raw_headers {
        let lower = name.to_ascii_lowercase();
        if is_browser_noise_header(&lower) || is_sensitive_header_for_extra(&lower) {
            continue;
        }
        if let Some(ref ah) = auth_header {
            if ah.eq_ignore_ascii_case(&name) {
                continue;
            }
        }
        if extra_headers.len() >= MAX_CUSTOM_PLAN_EXTRA_HEADERS {
            break;
        }
        if !val.chars().any(|c| c == '\r' || c == '\n' || c.is_control()) {
            extra_headers.insert(name, val.chars().take(512).collect());
        }
    }

    let suggested_label = suggest_label_from_url(&endpoint_url);
    Ok(ParsedCurlDraft {
        suggested_label,
        endpoint_url,
        http_method,
        auth_kind,
        auth_header,
        secret,
        extra_headers,
        request_body,
    })
}

// ---------------------------------------------------------------------------
// JSON Path Extraction & Auto Field Detection
// ---------------------------------------------------------------------------

/// Extracts a nested JSON value using either JSON Pointer (`/a/b/0`)
/// or dot-notation (including array indices like `designPlanWindows.0.remainingCredits`
/// or `designPlanWindows[0].remainingCredits`).
pub fn extract_json_path<'a>(val: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('/') {
        return val.pointer(trimmed);
    }
    let cleaned = trimmed
        .strip_prefix("$.")
        .or_else(|| trimmed.strip_prefix('$'))
        .or_else(|| trimmed.strip_prefix('.'))
        .unwrap_or(trimmed);
    if cleaned.is_empty() {
        return Some(val);
    }

    let mut cur = val;
    for raw_seg in cleaned.split('.') {
        if raw_seg.is_empty() {
            continue;
        }
        // Support `arr[0]` syntax as well as `arr.0`
        if let Some(bracket_pos) = raw_seg.find('[') {
            let key = &raw_seg[..bracket_pos];
            if !key.is_empty() {
                cur = cur.as_object()?.get(key)?;
            }
            let mut rest = &raw_seg[bracket_pos..];
            while let Some(after_open) = rest.strip_prefix('[') {
                let close = after_open.find(']')?;
                let idx_str = &after_open[..close];
                let idx: usize = idx_str.parse().ok()?;
                cur = cur.as_array()?.get(idx)?;
                rest = &after_open[close + 1..];
            }
        } else {
            match cur {
                Value::Object(map) => {
                    cur = map.get(raw_seg)?;
                }
                Value::Array(arr) => {
                    let idx: usize = raw_seg.parse().ok()?;
                    cur = arr.get(idx)?;
                }
                _ => return None,
            }
        }
    }
    Some(cur)
}

fn is_sensitive_json_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "apikey",
        "api_key",
        "password",
        "passwd",
        "cookie",
        "jwt",
        "session",
        "authorization",
        "credential",
        "salt",
        "hash",
        "signature",
        "private_key",
        "access_key",
        "email",
        "phone",
        "mobile",
    ]
    .iter()
    .any(|kw| k.contains(kw))
}

fn redact_json_value(val: &Value, secret_opt: Option<&str>) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if is_sensitive_json_key(k) {
                    out.insert(k.clone(), Value::String("[REDACTED]".into()));
                } else {
                    out.insert(k.clone(), redact_json_value(v, secret_opt));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .take(8)
                .map(|v| redact_json_value(v, secret_opt))
                .collect(),
        ),
        Value::String(s) => {
            let mut clean = LogVault::redact(s);
            if let Some(sec) = secret_opt.map(str::trim).filter(|sec| sec.len() >= 6) {
                if clean.contains(sec) {
                    clean = clean.replace(sec, "[REDACTED]");
                }
            }
            if clean.chars().count() > 160 {
                let truncated: String = clean.chars().take(157).collect();
                clean = format!("{}...", truncated);
            }
            Value::String(clean)
        }
        other => other.clone(),
    }
}

fn build_redacted_json_preview(val: &Value, secret_opt: Option<&str>) -> String {
    let redacted = redact_json_value(val, secret_opt);
    let mut rendered =
        serde_json::to_string_pretty(&redacted).unwrap_or_else(|_| "{}".to_string());
    if let Some(sec) = secret_opt.map(str::trim).filter(|s| s.len() >= 6) {
        if rendered.contains(sec) {
            rendered = rendered.replace(sec, "[REDACTED]");
        }
    }
    if rendered.len() > MAX_RAW_JSON_PREVIEW_BYTES {
        let mut end = MAX_RAW_JSON_PREVIEW_BYTES.saturating_sub(4);
        while end > 0 && !rendered.is_char_boundary(end) {
            end -= 1;
        }
        rendered.truncate(end);
        rendered.push_str("\n...");
    }
    rendered
}

fn collect_leaf_fields<'a>(
    val: &'a Value,
    prefix: &str,
    depth: usize,
    out: &mut Vec<(String, &'a Value)>,
) {
    if depth > 5 || out.len() >= 120 {
        return;
    }
    match val {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                let next_path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{}.{}", prefix, k)
                };
                collect_leaf_fields(&map[k], &next_path, depth + 1, out);
            }
        }
        Value::Array(arr) => {
            for (idx, item) in arr.iter().take(3).enumerate() {
                let next_path = if prefix.is_empty() {
                    idx.to_string()
                } else {
                    format!("{}.{}", prefix, idx)
                };
                collect_leaf_fields(item, &next_path, depth + 1, out);
            }
        }
        Value::Null => {}
        leaf => {
            if !prefix.is_empty() {
                out.push((prefix.to_string(), leaf));
            }
        }
    }
}

fn looks_like_timestamp_value(v: &Value) -> bool {
    if let Some(n) = v.as_i64() {
        return n >= 1_600_000_000;
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        return t.len() >= 10
            && t.as_bytes().get(4) == Some(&b'-')
            && t.as_bytes().get(7) == Some(&b'-');
    }
    false
}

/// Inspects an arbitrary JSON response body and recommends field paths
/// (`plan_name_path`, `remaining_path`, `used_path`, `total_path`, `used_percent_path`,
/// `reset_at_path`, `unit`) along with a redacted list of leaf field previews.
pub fn auto_detect_json_fields(body: &Value) -> AutoDetectedJsonFields {
    let mut leaves = Vec::new();
    collect_leaf_fields(body, "", 0, &mut leaves);

    let mut previews = Vec::new();
    let mut best_plan: Option<(u32, String)> = None;
    let mut best_rem: Option<(u32, String)> = None;
    let mut best_used: Option<(u32, String)> = None;
    let mut best_total: Option<(u32, String)> = None;
    let mut best_pct: Option<(u32, String)> = None;
    let mut best_reset: Option<(u32, String)> = None;

    let mut has_usd = false;
    let mut has_cny = false;
    let mut has_credits = false;
    let mut has_times = false;

    for (path, v) in &leaves {
        let leaf_key = path.rsplit('.').next().unwrap_or(path);
        let key_lower = leaf_key.to_ascii_lowercase();
        let path_lower = path.to_ascii_lowercase();
        let sensitive = is_sensitive_json_key(&key_lower);

        if previews.len() < MAX_FIELD_PREVIEWS {
            let (vtype, sample) = match v {
                Value::Number(n) => (
                    "number".to_string(),
                    if sensitive { "[REDACTED]".into() } else { n.to_string() },
                ),
                Value::Bool(b) => ("bool".to_string(), b.to_string()),
                Value::String(s) => (
                    "string".to_string(),
                    if sensitive {
                        "[REDACTED]".into()
                    } else {
                        let red = LogVault::redact(s);
                        if red.chars().count() > 64 {
                            format!("{}...", red.chars().take(61).collect::<String>())
                        } else {
                            red
                        }
                    },
                ),
                _ => ("other".to_string(), String::new()),
            };
            if !sample.is_empty() {
                previews.push(JsonFieldPreview {
                    path: path.clone(),
                    value_type: vtype,
                    sample,
                });
            }
        }

        if sensitive {
            continue;
        }

        if key_lower.contains("usd") || path_lower.contains("dollar") {
            has_usd = true;
        }
        if key_lower.contains("cny") || key_lower.contains("rmb") {
            has_cny = true;
        }
        if key_lower.contains("credit") {
            has_credits = true;
        }
        if key_lower.contains("times") || key_lower.contains("requests") {
            has_times = true;
        }
        if let Some(s) = v.as_str() {
            if key_lower.contains("currency") {
                if s.eq_ignore_ascii_case("USD") {
                    has_usd = true;
                } else if s.eq_ignore_ascii_case("CNY") || s.eq_ignore_ascii_case("RMB") {
                    has_cny = true;
                }
            }
        }

        let is_num = num_f64(Some(v)).is_some();

        // 1. Plan name candidate
        if let Some(s) = v.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 40
                && !trimmed.starts_with("http")
                && !looks_like_timestamp_value(v)
                && !is_num
            {
                let score = if matches!(
                    key_lower.as_str(),
                    "tier" | "plan_name" | "planname" | "plan" | "package_name" | "packagename"
                ) {
                    100
                } else if path_lower.contains("plan.") && matches!(key_lower.as_str(), "title" | "name") {
                    95
                } else if key_lower.contains("plan")
                    || key_lower.contains("tier")
                    || key_lower.contains("subscription")
                    || key_lower.contains("package")
                    || key_lower.contains("vip")
                {
                    80
                } else {
                    0
                };
                if score > 0 && best_plan.as_ref().is_none_or(|(bs, _)| score > *bs) {
                    best_plan = Some((score, path.clone()));
                }
            }
        }

        // 2. Reset timestamp candidate
        if looks_like_timestamp_value(v) {
            let score = if key_lower.contains("reset") {
                100
            } else if key_lower.contains("expire") || key_lower.contains("periodend") || key_lower.contains("end_time") {
                80
            } else {
                0
            };
            if score > 0 && best_reset.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best_reset = Some((score, path.clone()));
            }
        }

        if !is_num {
            continue;
        }

        // 3. Used percent candidate
        if (key_lower.contains("percent") || key_lower.contains("ratio") || key_lower.contains("utilization"))
            && !key_lower.contains("remain")
            && !key_lower.contains("left")
        {
            let score = if key_lower.contains("used") || key_lower.contains("usage") {
                100
            } else {
                80
            };
            if best_pct.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best_pct = Some((score, path.clone()));
            }
            continue;
        }

        // 4. Remaining / balance candidate
        let rem_score = if matches!(
            key_lower.as_str(),
            "totalbalance"
                | "total_balance"
                | "remainingcredits"
                | "remaining_credits"
                | "total_available"
                | "available_balance"
                | "balanceusd"
                | "balance_usd"
        ) {
            100
        } else if matches!(key_lower.as_str(), "remaining" | "remain" | "balance" | "available" | "quota") {
            90
        } else if key_lower.contains("remain")
            || key_lower.contains("balance")
            || key_lower.contains("available")
            || key_lower.contains("left")
        {
            75
        } else {
            0
        };
        if rem_score > 0 && best_rem.as_ref().is_none_or(|(bs, _)| rem_score > *bs) {
            best_rem = Some((rem_score, path.clone()));
        }

        // 5. Used candidate
        let used_score = if matches!(
            key_lower.as_str(),
            "total_used" | "total_usage" | "used_quota" | "used_credits" | "usedcredits"
        ) {
            100
        } else if matches!(key_lower.as_str(), "used" | "usage" | "consumed" | "spent") {
            90
        } else if key_lower.contains("used") || key_lower.contains("usage") || key_lower.contains("consumed") {
            70
        } else {
            0
        };
        if used_score > 0 && best_used.as_ref().is_none_or(|(bs, _)| used_score > *bs) {
            best_used = Some((used_score, path.clone()));
        }

        // 6. Total / limit candidate (exclude total_balance / total_used / total_usage)
        if !key_lower.contains("balance") && !key_lower.contains("used") && !key_lower.contains("usage") && !key_lower.contains("available") {
            let total_score = if matches!(
                key_lower.as_str(),
                "limitcredits"
                    | "limit_credits"
                    | "total_credits"
                    | "hard_limit_usd"
                    | "system_hard_limit_usd"
                    | "total_quota"
                    | "max_quota"
            ) {
                100
            } else if matches!(key_lower.as_str(), "limit" | "total" | "cap" | "granted" | "allowance") {
                88
            } else if key_lower.contains("limit") || key_lower.contains("total") || key_lower.contains("quota") {
                70
            } else {
                0
            };
            if total_score > 0 && best_total.as_ref().is_none_or(|(bs, _)| total_score > *bs) {
                best_total = Some((total_score, path.clone()));
            }
        }
    }

    let detected_preset = if body.get("designPlanWindows").is_some()
        || body.pointer("/data/designPlanWindows").is_some()
        || body.pointer("/apiWallet/balanceUsd").is_some()
    {
        Some("opendesign".to_string())
    } else if body.pointer("/data/totalBalance").is_some()
        || (body.pointer("/data/chargeBalance").is_some() && body.pointer("/data/balance").is_some())
    {
        Some("siliconflow".to_string())
    } else if body.pointer("/data/total_available").is_some()
        || body.pointer("/data/unlimited_quota").is_some()
        || (body.pointer("/data/quota").is_some() && body.pointer("/data/used_quota").is_some())
    {
        Some("newapi".to_string())
    } else if body.get("hard_limit_usd").is_some() || body.get("system_hard_limit_usd").is_some() {
        Some("openai_billing".to_string())
    } else if best_rem.is_some() || best_pct.is_some() || (best_used.is_some() && best_total.is_some()) {
        Some("generic".to_string())
    } else {
        None
    };

    let unit = if detected_preset.as_deref() == Some("siliconflow") {
        "cny".to_string()
    } else if has_usd {
        "usd".to_string()
    } else if has_cny {
        "cny".to_string()
    } else if has_credits {
        "credits".to_string()
    } else if has_times {
        "times".to_string()
    } else if best_pct.is_some() && best_rem.is_none() {
        "percent".to_string()
    } else {
        "auto".to_string()
    };

    AutoDetectedJsonFields {
        plan_name_path: best_plan.map(|(_, p)| p),
        remaining_path: best_rem.map(|(_, p)| p),
        used_path: best_used.map(|(_, p)| p),
        total_path: best_total.map(|(_, p)| p),
        used_percent_path: best_pct.map(|(_, p)| p),
        reset_at_path: best_reset.map(|(_, p)| p),
        unit,
        detected_preset,
        field_previews: previews,
    }
}

// ---------------------------------------------------------------------------
// Protocol Parsers: SiliconFlow / OpenDesign / NewAPI / OpenAI Billing / JSON
// ---------------------------------------------------------------------------

fn capitalize_first(s: &str) -> String {
    let trimmed = s.trim();
    let mut chs = trimmed.chars();
    let Some(first) = chs.next() else {
        return String::new();
    };
    let mut out = String::new();
    out.extend(first.to_uppercase());
    out.push_str(chs.as_str());
    out
}

fn format_compact_num(v: f64) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let abs = v.abs();
    if abs >= 1_000_000.0 {
        format!("{:.1}M", v / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{:.1}k", v / 1_000.0)
    } else if (v - v.round()).abs() < 0.005 {
        format!("{:.0}", v.round())
    } else {
        format!("{:.2}", v)
    }
}

pub fn parse_siliconflow_user_info(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    cred_fingerprint: Option<String>,
) -> Option<LimitProviderStatus> {
    if body.get("status").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    if let Some(code) = body.get("code").and_then(|v| v.as_i64()) {
        if !matches!(code, 20000 | 200 | 0) {
            return None;
        }
    }
    let data = body.get("data").unwrap_or(body);
    let total_opt = num_f64(data.get("totalBalance")).filter(|v| *v >= 0.0);
    let gift_opt = num_f64(data.get("balance")).filter(|v| *v >= 0.0);
    let charge_opt = num_f64(data.get("chargeBalance")).filter(|v| *v >= 0.0);
    // Require at least one SiliconFlow-specific field so we don't misclassify generic `{ balance }`
    if total_opt.is_none() && charge_opt.is_none() {
        return None;
    }
    let total = total_opt
        .or_else(|| match (gift_opt, charge_opt) {
            (Some(g), Some(c)) => Some(g + c),
            (Some(g), None) => Some(g),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        })?;

    let mut windows = vec![make_window(
        "账户余额",
        if total > 0.0 { 0.0 } else { 100.0 },
        None,
        None,
        Some(format!("¥{:.2}", total)),
    )];
    if let (Some(charge), Some(gift)) = (charge_opt, gift_opt) {
        if charge > 0.0 && gift > 0.0 {
            windows.push(make_window(
                "充值/赠送",
                0.0,
                None,
                None,
                Some(format!("充 ¥{:.2} / 赠 ¥{:.2}", charge, gift)),
            ));
        }
    }
    let plan_label = match data.get("role").and_then(|v| v.as_str()).map(str::trim) {
        Some(role) if !role.is_empty() && role != "normal" => Some(capitalize_first(role)),
        _ => Some("按量计费".into()),
    };
    Some(finish_status(
        id,
        label,
        source.into(),
        "payg",
        plan_label,
        windows,
        "未返回硅基流动余额",
        Some(total),
        Some("CNY".into()),
        cred_fingerprint,
    ))
}

/// Probes SiliconFlow (`GET {base}/v1/user/info`) using a Bearer API key.
pub async fn probe_siliconflow_with_key(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    source: String,
    key: &str,
    base_url: Option<&str>,
) -> LimitProviderStatus {
    let base = normalize_provider_base_url(base_url, "https://api.siliconflow.cn");
    let url = format!("{}/v1/user/info", base);
    if let Err(e) = validate_plan_probe_url(&url) {
        return error_status(id, label, source, e);
    }
    let resp = match client
        .get(&url)
        .header("Authorization", format!("Bearer {}", key))
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return error_status(
                id,
                label,
                source,
                format!("查询硅基流动余额失败（{}）", friendly_reqwest_error(&e)),
            );
        }
    };
    if let Err(e) = verify_response_same_origin(&url, resp.url()) {
        return error_status(id, label, source, e);
    }
    if !resp.status().is_success() {
        return error_status(
            id,
            label,
            source,
            format!("查询硅基流动余额失败（HTTP {}）", resp.status().as_u16()),
        );
    }
    let body = match crate::crypto_util::read_json_value(resp).await {
        Ok(v) => v,
        Err(e) => {
            return error_status(
                id,
                label,
                source,
                format!("读取硅基流动余额失败（{}）", friendly_parse_error_hint(&e)),
            );
        }
    };
    let fp = Some(cred_fingerprint_for(key, Some(&base)));
    let mut st = parse_siliconflow_user_info(id, label, &source, &body, fp).unwrap_or_else(|| {
        error_status(id, label, source, "硅基流动未返回有效余额字段".into())
    });
    if st.console_url.is_none() {
        st.console_url = derive_console_url_from_endpoint(&base)
            .or_else(|| super::default_console_url_for("siliconflow"));
    }
    st
}

/// Derives a safe console URL from a custom plan / relay endpoint URL.
/// Maps known official API hosts to their web console pages; for generic API
/// endpoints (`/api/...` or `/v1/...`), collapses to the site root origin.
/// Always passes through `sanitize_console_url`.
pub(crate) fn derive_console_url_from_endpoint(endpoint_url: &str) -> Option<String> {
    let trimmed = endpoint_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();

    let mapped: Option<&'static str> = if host == "api.siliconflow.cn" || host.ends_with(".siliconflow.cn") {
        Some("https://cloud.siliconflow.cn/account/ak")
    } else if host == "api.siliconflow.com" || host.ends_with(".siliconflow.com") {
        Some("https://cloud.siliconflow.com/account/ak")
    } else if host == "open-design.ai" || host.ends_with(".open-design.ai") {
        Some("https://open-design.ai/cloud/dashboard")
    } else if host == "api.deepseek.com" || host.ends_with(".deepseek.com") {
        Some("https://platform.deepseek.com/usage")
    } else if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        Some("https://openrouter.ai/settings/credits")
    } else if host == "api.minimaxi.com" || host.ends_with(".minimaxi.com") {
        Some("https://platform.minimaxi.com/user-center/payment/balance")
    } else if host == "api.minimax.io" || host.ends_with(".minimax.io") {
        Some("https://platform.minimax.io/user-center/payment/balance")
    } else if host == "open.bigmodel.cn" || host.ends_with(".bigmodel.cn") {
        Some("https://open.bigmodel.cn/usercenter/proj-mgmt/apikeys")
    } else if host == "api.z.ai" || host == "zcode.z.ai" || host.ends_with(".z.ai") {
        Some("https://z.ai/manage-apikey/billing")
    } else if host == "api.kimi.com" || host == "api.moonshot.cn" {
        Some("https://platform.moonshot.cn/console/account")
    } else if host == "api.moonshot.ai" {
        Some("https://platform.moonshot.ai/console/account")
    } else {
        None
    };

    if let Some(known) = mapped {
        return crate::monitor::sanitize_console_url(known);
    }

    let path_lower = parsed.path().to_ascii_lowercase();
    let is_api_path = path_lower == "/api"
        || path_lower.starts_with("/api/")
        || path_lower == "/v1"
        || path_lower.starts_with("/v1/");
    if is_api_path {
        let mut root = parsed.clone();
        root.set_path("/");
        root.set_query(None);
        root.set_fragment(None);
        crate::monitor::sanitize_console_url(root.as_str())
    } else {
        crate::monitor::sanitize_console_url(trimmed)
    }
}

/// Parses an OpenDesign Cloud (`/api/v1/workspaces/<id>/billing/snapshot`) response payload.
pub fn parse_opendesign_billing_snapshot(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
) -> Option<LimitProviderStatus> {
    let root = if body.get("designPlanWindows").is_some()
        || body.get("apiWallet").is_some()
        || body.get("plan").is_some()
    {
        body
    } else if let Some(d) = body.get("data") {
        d
    } else {
        body
    };

    let raw_windows = root.get("designPlanWindows").and_then(|v| v.as_array());
    let wallet_bal = root
        .get("apiWallet")
        .and_then(|w| num_f64(w.get("balanceUsd")))
        .filter(|v| *v >= 0.0);

    if raw_windows.is_none() && wallet_bal.is_none() {
        return None;
    }

    let plan_label = root
        .pointer("/plan/tier")
        .and_then(|v| v.as_str())
        .map(capitalize_first)
        .filter(|s| !s.is_empty());

    let mut windows: Vec<LimitWindowItem> = Vec::new();
    let mut has_plan_window = false;

    if let Some(arr) = raw_windows {
        for item in arr {
            let Some(limit) = num_f64(item.get("limitCredits")).filter(|v| *v > 0.0) else {
                continue;
            };
            let Some(remaining) = num_f64(item.get("remainingCredits")).filter(|v| *v >= 0.0)
            else {
                continue;
            };
            let kind = item
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let (win_label, default_secs) = match kind.to_ascii_lowercase().as_str() {
                "7d" => ("7天窗口".to_string(), Some(7 * 86400)),
                "5h" => ("5h 窗口".to_string(), Some(5 * 3600)),
                "24h" | "1d" => ("24h 窗口".to_string(), Some(86400)),
                "" => ("套餐窗口".to_string(), None),
                other => (format!("{} 窗口", other), None),
            };
            let reset_at = parse_timestamp_to_unix_secs(item.get("resetsAt"));
            let start_at = parse_timestamp_to_unix_secs(item.get("windowStart"));
            let span_secs = default_secs.or_else(|| {
                reset_at
                    .zip(start_at)
                    .and_then(|(r, s)| (r > s).then_some(r - s))
            });
            let used_pct = (((limit - remaining).max(0.0) / limit) * 100.0).clamp(0.0, 100.0);
            let bal_text = Some(format!(
                "{} / {}",
                format_compact_num(remaining),
                format_compact_num(limit)
            ));
            windows.push(make_window(&win_label, used_pct, reset_at, span_secs, bal_text));
            has_plan_window = true;
        }
    }

    let mut native_balance = None;
    let mut native_currency = None;
    if let Some(bal) = wallet_bal {
        native_balance = Some(bal);
        native_currency = Some("USD".to_string());
        windows.push(make_window(
            "API 钱包",
            if bal > 0.0 { 0.0 } else { 100.0 },
            None,
            None,
            Some(format!("${:.2}", bal)),
        ));
    }

    if windows.is_empty() {
        return None;
    }

    let billing_mode = if has_plan_window { "subscription" } else { "payg" };
    Some(finish_status(
        id,
        label,
        source.into(),
        billing_mode,
        plan_label,
        windows,
        "未能解析 OpenDesign 套餐快照",
        native_balance,
        native_currency,
        None,
    ))
}

fn parse_newapi_or_user_self_json(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    scale_divisor: Option<f64>,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    if body.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    let data = body.get("data").unwrap_or(body);
    let unit = scale_divisor.filter(|v| *v > 0.0).unwrap_or(500_000.0);

    // Format 1: /api/usage/token/
    if data.get("unlimited_quota").and_then(|v| v.as_bool()) == Some(true) {
        return Some(finish_status(
            id,
            label,
            source.into(),
            "unlimited",
            Some("无限额度".into()),
            vec![make_window("账号余额", 0.0, None, None, Some("无限".into()))],
            "",
            None,
            None,
            fp,
        ));
    }
    if let Some(avail_raw) = num_f64(data.get("total_available")).filter(|v| *v >= 0.0) {
        let rem = avail_raw / unit;
        let used = num_f64(data.get("total_used"))
            .filter(|v| *v >= 0.0)
            .map(|v| v / unit)
            .unwrap_or(0.0);
        let tot = rem + used;
        let pct = if tot > 0.0 { (used / tot) * 100.0 } else { 0.0 };
        return Some(finish_status(
            id,
            label,
            source.into(),
            "payg",
            Some("NewAPI".into()),
            vec![make_window("账号余额", pct, None, None, Some(format!("${:.2}", rem)))],
            "",
            Some(rem),
            Some("USD".into()),
            fp,
        ));
    }

    // Format 2: /api/user/self (`quota` + `used_quota`)
    if let Some(quota_raw) = num_f64(data.get("quota")).filter(|v| *v >= 0.0) {
        if data.get("used_quota").is_some() || data.get("username").is_some() {
            let rem = quota_raw / unit;
            let used = num_f64(data.get("used_quota"))
                .filter(|v| *v >= 0.0)
                .map(|v| v / unit)
                .unwrap_or(0.0);
            let tot = rem + used;
            let pct = if tot > 0.0 { (used / tot) * 100.0 } else { 0.0 };
            let group_label = data
                .get("group")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(capitalize_first)
                .or_else(|| Some("NewAPI".into()));
            return Some(finish_status(
                id,
                label,
                source.into(),
                "payg",
                group_label,
                vec![make_window("账号余额", pct, None, None, Some(format!("${:.2}", rem)))],
                "",
                Some(rem),
                Some("USD".into()),
                fp,
            ));
        }
    }
    None
}

fn parse_credits_json(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    let data = body.get("data").unwrap_or(body);
    // OpenRouter style: total_credits + total_usage
    if let (Some(total), Some(used)) = (
        num_f64(data.get("total_credits")).filter(|v| *v >= 0.0),
        num_f64(data.get("total_usage")).filter(|v| *v >= 0.0),
    ) {
        let rem = (total - used).max(0.0);
        let pct = if total > 0.0 { (used / total) * 100.0 } else { 100.0 };
        return Some(finish_status(
            id,
            label,
            source.into(),
            "payg",
            Some("Credits".into()),
            vec![make_window("账户余额", pct, None, None, Some(format!("${:.2}", rem)))],
            "",
            Some(rem),
            Some("USD".into()),
            fp,
        ));
    }
    // OpenAI legacy credit_grants style: total_granted / total_used / total_available
    if let Some(avail) = num_f64(data.get("total_available")).filter(|v| *v >= 0.0) {
        if data.get("total_granted").is_some() {
            let granted = num_f64(data.get("total_granted")).filter(|v| *v > 0.0);
            let used = num_f64(data.get("total_used")).filter(|v| *v >= 0.0).unwrap_or(0.0);
            let pct = match granted {
                Some(g) => (used / g) * 100.0,
                None => if avail > 0.0 { 0.0 } else { 100.0 },
            };
            return Some(finish_status(
                id,
                label,
                source.into(),
                "payg",
                Some("Credits".into()),
                vec![make_window("账户余额", pct, None, None, Some(format!("${:.2}", avail)))],
                "",
                Some(avail),
                Some("USD".into()),
                fp,
            ));
        }
    }
    None
}

fn parse_openai_billing_json(
    id: &str,
    label: &str,
    source: &str,
    sub_body: &Value,
    usage_body: Option<&Value>,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    let hard_limit = num_f64(sub_body.get("hard_limit_usd"))
        .or_else(|| num_f64(sub_body.get("system_hard_limit_usd")))
        .or_else(|| num_f64(sub_body.get("soft_limit_usd")))
        .filter(|v| *v > 0.0)?;
    let used_usd = usage_body
        .and_then(|u| num_f64(u.get("total_usage")))
        .filter(|v| *v >= 0.0)
        .map(|cents| cents / 100.0)
        .unwrap_or(0.0);
    let remaining = (hard_limit - used_usd).max(0.0);
    let pct = ((used_usd / hard_limit) * 100.0).clamp(0.0, 100.0);
    let plan_label = sub_body
        .pointer("/plan/title")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| Some("Billing".into()));
    let reset_at = parse_timestamp_to_unix_secs(sub_body.get("access_until"));
    Some(finish_status(
        id,
        label,
        source.into(),
        "payg",
        plan_label,
        vec![make_window(
            "账户余额",
            pct,
            reset_at,
            None,
            Some(format!("${:.2}", remaining)),
        )],
        "",
        Some(remaining),
        Some("USD".into()),
        fp,
    ))
}

fn parse_json_with_paths(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    plan_name_path: Option<&str>,
    used_path: Option<&str>,
    remaining_path: Option<&str>,
    total_path: Option<&str>,
    used_percent_path: Option<&str>,
    reset_at_path: Option<&str>,
    window_label: Option<&str>,
    unit: &str,
    scale_divisor: Option<f64>,
    fp: Option<String>,
) -> Result<LimitProviderStatus, String> {
    let div = scale_divisor.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(1.0);
    let plan_label = plan_name_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let used_val = used_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .filter(|v| *v >= 0.0)
        .map(|v| v / div);
    let rem_val = remaining_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .filter(|v| *v >= 0.0)
        .map(|v| v / div);
    let total_val = total_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .filter(|v| *v > 0.0)
        .map(|v| v / div);
    let raw_pct = used_percent_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .map(|p| {
            let is_ratio = used_percent_path
                .is_some_and(|path| path.to_ascii_lowercase().contains("ratio"));
            if is_ratio && (0.0..=1.0).contains(&p) {
                p * 100.0
            } else {
                p
            }
        })
        .map(|p| p.clamp(0.0, 100.0));
    let reset_at = reset_at_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| parse_timestamp_to_unix_secs(Some(v)));

    let effective_rem = rem_val.or_else(|| {
        total_val
            .zip(used_val)
            .map(|(t, u)| (t - u).max(0.0))
    });

    let used_percent = if let Some(p) = raw_pct {
        p
    } else if let (Some(u), Some(t)) = (used_val, total_val) {
        ((u / t) * 100.0).clamp(0.0, 100.0)
    } else if let (Some(r), Some(t)) = (rem_val, total_val) {
        (((t - r).max(0.0) / t) * 100.0).clamp(0.0, 100.0)
    } else if let (Some(u), Some(r)) = (used_val, rem_val) {
        let tot = u + r;
        if tot > 0.0 { ((u / tot) * 100.0).clamp(0.0, 100.0) } else { 0.0 }
    } else if let Some(r) = effective_rem {
        if r > 0.0 { 0.0 } else { 100.0 }
    } else {
        return Err("未能按配置的 JSON 路径提取到有效余额或百分比数值".into());
    };

    let mut native_balance = None;
    let mut native_currency = None;
    let unit_norm = unit.trim().to_ascii_lowercase();
    let balance_text = match (unit_norm.as_str(), effective_rem) {
        ("usd", Some(r)) => {
            native_balance = Some(r);
            native_currency = Some("USD".into());
            Some(format!("${:.2}", r))
        }
        ("cny", Some(r)) => {
            native_balance = Some(r);
            native_currency = Some("CNY".into());
            Some(format!("¥{:.2}", r))
        }
        ("credits", Some(r)) => match total_val {
            Some(t) => Some(format!("{} / {}", format_compact_num(r), format_compact_num(t))),
            None => Some(format!("{} 积分", format_compact_num(r))),
        },
        ("times", Some(r)) => match total_val {
            Some(t) => Some(format!("{} / {} 次", format_compact_num(r), format_compact_num(t))),
            None => Some(format!("{} 次", format_compact_num(r))),
        },
        ("percent", _) => None,
        (_, Some(r)) => match total_val {
            Some(t) => Some(format!("{} / {}", format_compact_num(r), format_compact_num(t))),
            None => Some(format_compact_num(r)),
        },
        _ => None,
    };

    let billing_mode = if matches!(unit_norm.as_str(), "usd" | "cny") && reset_at.is_none() {
        "payg"
    } else if raw_pct.is_some()
        || reset_at.is_some()
        || matches!(unit_norm.as_str(), "percent" | "credits" | "times")
    {
        "subscription"
    } else {
        "payg"
    };

    let w_label = window_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("套餐额度");

    Ok(finish_status(
        id,
        label,
        source.into(),
        billing_mode,
        plan_label,
        vec![make_window(w_label, used_percent, reset_at, None, balance_text)],
        "未解析到有效窗口数据",
        native_balance,
        native_currency,
        fp,
    ))
}

// ---------------------------------------------------------------------------
// Request Execution & Unified Auto/JSON/BrowserPush Probe
// ---------------------------------------------------------------------------

fn sanitize_err_with_secret(msg: &str, secret_opt: Option<&str>) -> String {
    let mut clean = LogVault::redact(msg);
    if let Some(sec) = secret_opt.map(str::trim).filter(|s| s.len() >= 6) {
        if clean.contains(sec) {
            clean = clean.replace(sec, "[REDACTED]");
        }
    }
    clean
}

fn build_plan_request(
    client: &reqwest::Client,
    url: &str,
    method: &str,
    auth_kind: &str,
    auth_header: Option<&str>,
    secret_opt: Option<&str>,
    extra_headers: &HashMap<String, String>,
    request_body: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut req = if method.eq_ignore_ascii_case("POST") {
        client.post(url)
    } else {
        client.get(url)
    };
    req = req.header("Accept", "application/json");
    if let Some(sec) = secret_opt.map(str::trim).filter(|s| !s.is_empty()) {
        match auth_kind {
            "bearer" => {
                req = req.header("Authorization", format!("Bearer {}", sec));
            }
            "header" => {
                let hdr = auth_header
                    .map(str::trim)
                    .filter(|h| !h.is_empty())
                    .unwrap_or("Authorization");
                req = req.header(hdr, sec);
            }
            "cookie" => {
                req = req.header("Cookie", sec);
            }
            _ => {}
        }
    }
    let mut has_content_type = false;
    for (k, v) in extra_headers {
        if k.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    if method.eq_ignore_ascii_case("POST") {
        if let Some(body) = request_body.filter(|b| !b.is_empty()) {
            if !has_content_type && (body.starts_with('{') || body.starts_with('[')) {
                req = req.header("Content-Type", "application/json");
            }
            req = req.body(body.to_string());
        }
    }
    req
}

#[derive(Debug, Clone)]
pub(crate) struct CustomPlanProbeOutcome {
    pub status: LimitProviderStatus,
    pub raw_body: Option<Value>,
    pub failure_kind: Option<ProbeFailureKind>,
}

async fn send_and_read_json_detailed(
    client: &reqwest::Client,
    via_proxy: bool,
    url: &str,
    method: &str,
    auth_kind: &str,
    auth_header: Option<&str>,
    secret_opt: Option<&str>,
    extra_headers: &HashMap<String, String>,
    request_body: Option<&str>,
) -> Result<Value, (ProbeFailureKind, String)> {
    let validated =
        validate_plan_probe_url(url).map_err(|e| (ProbeFailureKind::SecurityOrValidation, e))?;
    let req = build_plan_request(
        client,
        &validated,
        method,
        auth_kind,
        auth_header,
        secret_opt,
        extra_headers,
        request_body,
    );
    let resp = req.send().await.map_err(|e| {
        let kind = classify_reqwest_probe_error(&e, via_proxy);
        let msg = sanitize_err_with_secret(
            &format!("请求接口失败（{}）", friendly_reqwest_error(&e)),
            secret_opt,
        );
        (kind, msg)
    })?;
    verify_response_same_origin(&validated, resp.url())
        .map_err(|e| (ProbeFailureKind::SecurityOrValidation, e))?;
    let status = resp.status();
    if !status.is_success() {
        return Err((
            ProbeFailureKind::HttpStatus(status.as_u16()),
            format!("接口返回 HTTP {}", status.as_u16()),
        ));
    }
    crate::crypto_util::read_json_value(resp).await.map_err(|e| {
        (
            ProbeFailureKind::PostResponseOrParse,
            sanitize_err_with_secret(
                &format!("解析 JSON 失败（{}）", friendly_parse_error_hint(&e)),
                secret_opt,
            ),
        )
    })
}

fn is_base_like_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.query().is_some() {
        return false;
    }
    let path = parsed.path().trim_end_matches('/').to_ascii_lowercase();
    matches!(path.as_str(), "" | "/v1" | "/api" | "/api/v1")
}

fn current_month_billing_dates() -> (String, String) {
    let stamp = crate::token_stats::current_local_stamp();
    // stamp.date is "YYYY-MM-DD"
    let start = if stamp.date.len() >= 7 {
        format!("{}-01", &stamp.date[..7])
    } else {
        "2026-01-01".to_string()
    };
    let end = if stamp.date.len() >= 10 {
        stamp.date[..10].to_string()
    } else {
        "2026-01-31".to_string()
    };
    (start, end)
}

fn try_parse_known_json(
    plan: &CustomApiPlanConfig,
    body: &Value,
    source: &str,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    if let Some(st) = parse_opendesign_billing_snapshot(&plan.id, &plan.label, source, body) {
        return Some(st);
    }
    if let Some(st) = parse_siliconflow_user_info(&plan.id, &plan.label, source, body, fp.clone()) {
        return Some(st);
    }
    if let Some(st) = parse_newapi_or_user_self_json(
        &plan.id,
        &plan.label,
        source,
        body,
        plan.scale_divisor,
        fp.clone(),
    ) {
        return Some(st);
    }
    if let Some(st) = parse_credits_json(&plan.id, &plan.label, source, body, fp.clone()) {
        return Some(st);
    }
    if let Some(st) = parse_openai_billing_json(&plan.id, &plan.label, source, body, None, fp) {
        return Some(st);
    }
    None
}

async fn probe_custom_api_plan_detailed(
    client: &reqwest::Client,
    short_client: &reqwest::Client,
    via_proxy: bool,
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
) -> CustomPlanProbeOutcome {
    let mut out =
        probe_custom_api_plan_with_body_inner(client, short_client, via_proxy, plan, secret_opt)
            .await;
    if out.status.console_url.is_none() {
        out.status.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
    }
    out
}

async fn probe_custom_api_plan_with_body_inner(
    client: &reqwest::Client,
    short_client: &reqwest::Client,
    via_proxy: bool,
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
) -> CustomPlanProbeOutcome {
    let label = if plan.label.trim().is_empty() {
        plan.id.as_str()
    } else {
        plan.label.as_str()
    };
    let mode = plan.mode.trim().to_ascii_lowercase();

    if mode == "browser_push" {
        let mut st = make_status(
            &plan.id,
            label,
            "unavailable",
            false,
            "browser_push".into(),
            "unknown",
        );
        st.unavailable_reason = Some(
            "等待网页桥扩展同步额度（打开控制台后点击扩展「同步当前页」或「自动同步此站」）"
                .into(),
        );
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let validated_url = match validate_plan_probe_url(&plan.endpoint_url) {
        Ok(u) => u,
        Err(e) => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::SecurityOrValidation),
            };
        }
    };

    let secret_clean = secret_opt.map(str::trim).filter(|s| !s.is_empty());
    if plan.auth_kind != "none" && secret_clean.is_none() {
        let mut st = unconfigured(&plan.id, label);
        st.error_message = Some("尚未配置凭据，请填写 API Key 或粘贴 cURL 导入".into());
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let fp = secret_clean.map(|s| cred_fingerprint_for(s, Some(&validated_url)));
    let source = "custom_plan";

    // Explicit JSON mapping mode
    if mode == "json" {
        match send_and_read_json_detailed(
            client,
            via_proxy,
            &validated_url,
            &plan.http_method,
            &plan.auth_kind,
            plan.auth_header.as_deref(),
            secret_clean,
            &plan.extra_headers,
            plan.request_body.as_deref(),
        )
        .await
        {
            Ok(body) => {
                match parse_json_with_paths(
                    &plan.id,
                    label,
                    source,
                    &body,
                    plan.plan_name_path.as_deref(),
                    plan.used_path.as_deref(),
                    plan.remaining_path.as_deref(),
                    plan.total_path.as_deref(),
                    plan.used_percent_path.as_deref(),
                    plan.reset_at_path.as_deref(),
                    plan.window_label.as_deref(),
                    &plan.unit,
                    plan.scale_divisor,
                    fp,
                ) {
                    Ok(st) => {
                        return CustomPlanProbeOutcome {
                            status: st,
                            raw_body: Some(body),
                            failure_kind: None,
                        };
                    }
                    Err(e) => {
                        return CustomPlanProbeOutcome {
                            status: error_status(
                                &plan.id,
                                label,
                                source.into(),
                                sanitize_err_with_secret(&e, secret_clean),
                            ),
                            raw_body: Some(body),
                            failure_kind: Some(ProbeFailureKind::PostResponseOrParse),
                        };
                    }
                }
            }
            Err((kind, e)) => {
                return CustomPlanProbeOutcome {
                    status: error_status(
                        &plan.id,
                        label,
                        source.into(),
                        sanitize_err_with_secret(&e, secret_clean),
                    ),
                    raw_body: None,
                    failure_kind: Some(kind),
                };
            }
        }
    }

    // Mode: "auto"
    let host = extract_host_from_url(&validated_url);

    // 1. Direct SiliconFlow host shortcut when URL is base-like
    if (host == "api.siliconflow.cn"
        || host == "api.siliconflow.com"
        || host.ends_with(".siliconflow.cn")
        || host.ends_with(".siliconflow.com"))
        && is_base_like_url(&validated_url)
    {
        if let Some(key) = secret_clean {
            let base =
                normalize_provider_base_url(Some(&validated_url), "https://api.siliconflow.cn");
            let sf_url = format!("{}/v1/user/info", base);
            match send_and_read_json_detailed(
                client,
                via_proxy,
                &sf_url,
                "GET",
                "bearer",
                None,
                Some(key),
                &plan.extra_headers,
                None,
            )
            .await
            {
                Ok(body) => {
                    if let Some(st) =
                        parse_siliconflow_user_info(&plan.id, label, source, &body, fp.clone())
                    {
                        return CustomPlanProbeOutcome {
                            status: st,
                            raw_body: Some(body),
                            failure_kind: None,
                        };
                    }
                }
                Err((ProbeFailureKind::ProxyPreSendConnect, msg)) => {
                    return CustomPlanProbeOutcome {
                        status: error_status(&plan.id, label, source.into(), msg),
                        raw_body: None,
                        failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
                    };
                }
                Err(_) => {}
            }
        }
    }

    // 2. If endpoint_url points to a specific API path (not just `/` or `/v1`), query it directly first
    if !is_base_like_url(&validated_url) {
        match send_and_read_json_detailed(
            client,
            via_proxy,
            &validated_url,
            &plan.http_method,
            &plan.auth_kind,
            plan.auth_header.as_deref(),
            secret_clean,
            &plan.extra_headers,
            plan.request_body.as_deref(),
        )
        .await
        {
            Ok(body) => {
                // If user pasted /v1/dashboard/billing/subscription directly, also try fetching usage on same origin
                if validated_url
                    .to_ascii_lowercase()
                    .contains("/dashboard/billing/subscription")
                {
                    if let Ok(parsed) = reqwest::Url::parse(&validated_url) {
                        if let Some(origin) =
                            parsed.origin().ascii_serialization().strip_prefix("http")
                        {
                            let origin_full = format!("http{}", origin);
                            let (start, end) = current_month_billing_dates();
                            let usage_url = format!(
                                "{}/v1/dashboard/billing/usage?start_date={}&end_date={}",
                                origin_full, start, end
                            );
                            let usage_opt = send_and_read_json_detailed(
                                short_client,
                                via_proxy,
                                &usage_url,
                                "GET",
                                &plan.auth_kind,
                                plan.auth_header.as_deref(),
                                secret_clean,
                                &plan.extra_headers,
                                None,
                            )
                            .await
                            .ok();
                            if let Some(st) = parse_openai_billing_json(
                                &plan.id,
                                label,
                                source,
                                &body,
                                usage_opt.as_ref(),
                                fp.clone(),
                            ) {
                                return CustomPlanProbeOutcome {
                                    status: st,
                                    raw_body: Some(body),
                                    failure_kind: None,
                                };
                            }
                        }
                    }
                }

                if let Some(st) = try_parse_known_json(plan, &body, source, fp.clone()) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }

                // Fallback: generic JSON auto field detection
                let detected = auto_detect_json_fields(&body);
                if let Ok(st) = parse_json_with_paths(
                    &plan.id,
                    label,
                    source,
                    &body,
                    plan.plan_name_path
                        .as_deref()
                        .or(detected.plan_name_path.as_deref()),
                    plan.used_path.as_deref().or(detected.used_path.as_deref()),
                    plan.remaining_path
                        .as_deref()
                        .or(detected.remaining_path.as_deref()),
                    plan.total_path.as_deref().or(detected.total_path.as_deref()),
                    plan.used_percent_path
                        .as_deref()
                        .or(detected.used_percent_path.as_deref()),
                    plan.reset_at_path
                        .as_deref()
                        .or(detected.reset_at_path.as_deref()),
                    plan.window_label.as_deref(),
                    if plan.unit == "auto" {
                        &detected.unit
                    } else {
                        &plan.unit
                    },
                    plan.scale_divisor,
                    fp,
                ) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }

                return CustomPlanProbeOutcome {
                    status: error_status(
                        &plan.id,
                        label,
                        source.into(),
                        "接口已返回 JSON，但未能自动识别余额字段，请切换到 JSON 路径模式指定字段"
                            .into(),
                    ),
                    raw_body: Some(body),
                    failure_kind: Some(ProbeFailureKind::PostResponseOrParse),
                };
            }
            Err((kind, e)) => {
                return CustomPlanProbeOutcome {
                    status: error_status(
                        &plan.id,
                        label,
                        source.into(),
                        sanitize_err_with_secret(&e, secret_clean),
                    ),
                    raw_body: None,
                    failure_kind: Some(kind),
                };
            }
        }
    }

    // 3. Base URL multi-protocol auto-discovery
    let base = normalize_provider_base_url(Some(&validated_url), "");
    if base.is_empty() {
        return CustomPlanProbeOutcome {
            status: error_status(&plan.id, label, source.into(), "站点基础地址无效".into()),
            raw_body: None,
            failure_kind: Some(ProbeFailureKind::SecurityOrValidation),
        };
    }

    let mut any_non_presend_activity = false;

    // 3a. `/api/user/self` & NewAPI (`/api/status` + `/api/usage/token/`)
    // 先通过带结构化分类的探测确认代理链路可达性，若代理连接本身未建立则立即返回 ProxyPreSendConnect，不重复轰炸死代理
    let user_self_url = format!("{}/api/user/self", base);
    match send_and_read_json_detailed(
        short_client,
        via_proxy,
        &user_self_url,
        "GET",
        &plan.auth_kind,
        plan.auth_header.as_deref(),
        secret_clean,
        &plan.extra_headers,
        None,
    )
    .await
    {
        Ok(body) => {
            any_non_presend_activity = true;
            if let Some(st) = parse_newapi_or_user_self_json(
                &plan.id,
                label,
                source,
                &body,
                plan.scale_divisor,
                fp.clone(),
            ) {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: Some(body),
                    failure_kind: None,
                };
            }
        }
        Err((ProbeFailureKind::ProxyPreSendConnect, msg)) => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, source.into(), msg),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
            };
        }
        Err((kind, _)) => {
            if kind != ProbeFailureKind::ProxyPreSendConnect {
                any_non_presend_activity = true;
            }
        }
    }

    // 3b. NewAPI / OneAPI (`/api/status` + `/api/usage/token/`)
    if plan.auth_kind == "bearer" {
        if let Some(key) = secret_clean {
            if let Ok(st) = probe_newapi_with_key_detailed(
                short_client,
                &plan.id,
                label,
                source,
                key,
                &base,
            )
            .await
            {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: None,
                    failure_kind: None,
                };
            }
            any_non_presend_activity = true;
        }
    }

    // 3c. OpenAI Billing (`/v1/dashboard/billing/subscription` + `usage`)
    let sub_url = format!("{}/v1/dashboard/billing/subscription", base);
    match send_and_read_json_detailed(
        short_client,
        via_proxy,
        &sub_url,
        "GET",
        &plan.auth_kind,
        plan.auth_header.as_deref(),
        secret_clean,
        &plan.extra_headers,
        None,
    )
    .await
    {
        Ok(sub_body) => {
            any_non_presend_activity = true;
            let (start, end) = current_month_billing_dates();
            let usage_url = format!(
                "{}/v1/dashboard/billing/usage?start_date={}&end_date={}",
                base, start, end
            );
            let usage_opt = send_and_read_json_detailed(
                short_client,
                via_proxy,
                &usage_url,
                "GET",
                &plan.auth_kind,
                plan.auth_header.as_deref(),
                secret_clean,
                &plan.extra_headers,
                None,
            )
            .await
            .ok();
            if let Some(st) = parse_openai_billing_json(
                &plan.id,
                label,
                source,
                &sub_body,
                usage_opt.as_ref(),
                fp.clone(),
            ) {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: Some(sub_body),
                    failure_kind: None,
                };
            }
        }
        Err((ProbeFailureKind::ProxyPreSendConnect, msg)) if !any_non_presend_activity => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, source.into(), msg),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
            };
        }
        Err(_) => {
            any_non_presend_activity = true;
        }
    }

    // 3d. `/v1/credits` and `/api/v1/credits`
    for path in ["/v1/credits", "/api/v1/credits"] {
        let credits_url = format!("{}{}", base, path);
        match send_and_read_json_detailed(
            short_client,
            via_proxy,
            &credits_url,
            "GET",
            &plan.auth_kind,
            plan.auth_header.as_deref(),
            secret_clean,
            &plan.extra_headers,
            None,
        )
        .await
        {
            Ok(body) => {
                any_non_presend_activity = true;
                if let Some(st) = parse_credits_json(&plan.id, label, source, &body, fp.clone()) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }
                if let Some(st) = try_parse_known_json(plan, &body, source, fp.clone()) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }
            }
            Err((ProbeFailureKind::ProxyPreSendConnect, msg)) if !any_non_presend_activity => {
                return CustomPlanProbeOutcome {
                    status: error_status(&plan.id, label, source.into(), msg),
                    raw_body: None,
                    failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
                };
            }
            Err(_) => {
                any_non_presend_activity = true;
            }
        }
    }

    // 3e. `/v1/user/info` (SiliconFlow compatible)
    let user_info_url = format!("{}/v1/user/info", base);
    match send_and_read_json_detailed(
        short_client,
        via_proxy,
        &user_info_url,
        "GET",
        &plan.auth_kind,
        plan.auth_header.as_deref(),
        secret_clean,
        &plan.extra_headers,
        None,
    )
    .await
    {
        Ok(body) => {
            if let Some(st) = parse_siliconflow_user_info(&plan.id, label, source, &body, fp.clone())
            {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: Some(body),
                    failure_kind: None,
                };
            }
        }
        Err((ProbeFailureKind::ProxyPreSendConnect, msg)) if !any_non_presend_activity => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, source.into(), msg),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
            };
        }
        Err(_) => {}
    }

    CustomPlanProbeOutcome {
        status: error_status(
            &plan.id,
            label,
            source.into(),
            "未能自动探测到兼容的余额接口，请填写完整查额 URL 或粘贴浏览器 cURL 试测".into(),
        ),
        raw_body: None,
        failure_kind: Some(ProbeFailureKind::PostResponseOrParse),
    }
}

fn effective_custom_plan_http_method<'a>(
    plan: &'a CustomApiPlanConfig,
    validated_url: &str,
) -> &'a str {
    if plan.mode.trim().eq_ignore_ascii_case("auto") && is_base_like_url(validated_url) {
        "GET"
    } else if plan.http_method.trim().is_empty() {
        "GET"
    } else {
        plan.http_method.trim()
    }
}

/// 统一执行自定义套餐探测（自定义定时/手动刷新入口与手动试测入口共用同一 R5 四模式代理调度与 POST 禁重发护栏）。
pub(crate) async fn execute_custom_plan_with_proxy_plan(
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
    proxy_plan: &ProbeProxyPlan,
) -> CustomPlanProbeOutcome {
    let label = if plan.label.trim().is_empty() {
        plan.id.as_str()
    } else {
        plan.label.as_str()
    };
    let mode = plan.mode.trim().to_ascii_lowercase();
    if mode == "browser_push" {
        let mut st = make_status(
            &plan.id,
            label,
            "unavailable",
            false,
            "browser_push".into(),
            "unknown",
        );
        st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
        st.unavailable_reason = Some(
            "等待网页桥扩展同步额度（打开控制台后点击扩展「同步当前页」或「自动同步此站」）"
                .into(),
        );
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let validated_url = match validate_plan_probe_url(&plan.endpoint_url) {
        Ok(u) => u,
        Err(e) => {
            let mut st = error_status(&plan.id, label, "custom_plan".into(), e);
            if st.console_url.is_none() {
                st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
            }
            return CustomPlanProbeOutcome {
                status: st,
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::SecurityOrValidation),
            };
        }
    };

    let secret_clean = secret_opt.map(str::trim).filter(|s| !s.is_empty());
    if plan.auth_kind != "none" && secret_clean.is_none() {
        let mut st = unconfigured(&plan.id, label);
        st.error_message = Some("尚未配置凭据，请填写 API Key 或粘贴 cURL 导入".into());
        if st.console_url.is_none() {
            st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
        }
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let target_is_loopback = is_loopback_url(&validated_url);
    let build_safe_pair = |px: Option<&str>| -> Result<(reqwest::Client, reqwest::Client), String> {
        let c = build_safe_plan_http_client(px, Duration::from_secs(6), LIMIT_TIMEOUT)?;
        let sc = build_safe_plan_http_client(px, Duration::from_secs(2), Duration::from_secs(4))?;
        Ok((c, sc))
    };

    if target_is_loopback {
        return match build_safe_pair(None) {
            Ok((cli, s_cli)) => {
                probe_custom_api_plan_detailed(&cli, &s_cli, false, plan, secret_clean).await
            }
            Err(e) => CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            },
        };
    }

    match proxy_plan {
        ProbeProxyPlan::BlockedExternal(cfg_err) => {
            let mut st = error_status(
                &plan.id,
                label,
                "custom_plan".into(),
                cfg_err.user_message(),
            );
            if st.console_url.is_none() {
                st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
            }
            CustomPlanProbeOutcome {
                status: st,
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            }
        }
        ProbeProxyPlan::DirectOnly => match build_safe_pair(None) {
            Ok((cli, s_cli)) => {
                probe_custom_api_plan_detailed(&cli, &s_cli, false, plan, secret_clean).await
            }
            Err(e) => CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            },
        },
        ProbeProxyPlan::ProxyStrict { proxy_url } => match build_safe_pair(Some(proxy_url)) {
            Ok((cli, s_cli)) => {
                probe_custom_api_plan_detailed(&cli, &s_cli, true, plan, secret_clean).await
            }
            Err(e) => CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            },
        },
        ProbeProxyPlan::ProxyWithRestrictedAutoFallback { proxy_url } => {
            let (cli, s_cli) = match build_safe_pair(Some(proxy_url)) {
                Ok(pair) => pair,
                Err(e) => {
                    return CustomPlanProbeOutcome {
                        status: error_status(&plan.id, label, "custom_plan".into(), e),
                        raw_body: None,
                        failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
                    };
                }
            };
            let primary =
                probe_custom_api_plan_detailed(&cli, &s_cli, true, plan, secret_clean).await;
            let method = effective_custom_plan_http_method(plan, &validated_url);
            let allow_direct_retry = primary.status.status == "error"
                && primary.failure_kind.is_some_and(|fk| {
                    should_allow_auto_direct_fallback(proxy_plan, false, method, fk)
                });
            if !allow_direct_retry {
                return primary;
            }
            match build_safe_pair(None) {
                Ok((d_cli, d_s_cli)) => {
                    probe_custom_api_plan_detailed(&d_cli, &d_s_cli, false, plan, secret_clean)
                        .await
                }
                Err(_) => primary,
            }
        }
    }
}

/// Probes a single custom API plan according to its mode (`auto` | `json` | `browser_push`).
pub async fn probe_custom_api_plan(
    client: &reqwest::Client,
    short_client: &reqwest::Client,
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
) -> LimitProviderStatus {
    probe_custom_api_plan_detailed(client, short_client, false, plan, secret_opt)
        .await
        .status
}

/// Tests a custom plan configuration (or parses `curl_text` first) and returns a redacted
/// diagnostic result containing the parsed status, recommended JSON paths, and redacted JSON summary.
/// Never returns raw secrets.
pub async fn test_custom_api_plan_probe(
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
    curl_text: Option<&str>,
    proxy_mode: &ProxyMode,
) -> CustomPlanTestResult {
    let proxy_plan = resolve_probe_proxy_plan_async(proxy_mode).await;
    test_custom_api_plan_probe_with_proxy_plan(plan, secret_opt, curl_text, &proxy_plan).await
}

pub(crate) async fn test_custom_api_plan_probe_with_proxy_plan(
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
    curl_text: Option<&str>,
    proxy_plan: &ProbeProxyPlan,
) -> CustomPlanTestResult {
    let mut effective_plan = plan.clone();
    if effective_plan.id.trim().is_empty() {
        effective_plan.id = "plan-preview".to_string();
    }
    let mut effective_secret = secret_opt
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut parsed_preview: Option<ParsedCurlDraftPreview> = None;

    if let Some(raw_curl) = curl_text.map(str::trim).filter(|s| !s.is_empty()) {
        match parse_curl_to_plan_draft(raw_curl) {
            Ok(draft) => {
                parsed_preview = Some(ParsedCurlDraftPreview::from(&draft));
                effective_plan.endpoint_url = draft.endpoint_url;
                effective_plan.http_method = draft.http_method;
                effective_plan.auth_kind = draft.auth_kind;
                effective_plan.auth_header = draft.auth_header;
                effective_plan.extra_headers = draft.extra_headers;
                effective_plan.request_body = draft.request_body;
                if effective_plan.label.trim().is_empty() {
                    effective_plan.label = draft.suggested_label;
                }
                if effective_secret.is_none() {
                    effective_secret = draft.secret;
                }
            }
            Err(err) => {
                let red_err = LogVault::redact(&err);
                let label = if effective_plan.label.trim().is_empty() {
                    "试测套餐"
                } else {
                    effective_plan.label.as_str()
                };
                let st = error_status(&effective_plan.id, label, "custom_plan".into(), red_err.clone());
                return CustomPlanTestResult {
                    ok: false,
                    status: st,
                    parsed_draft: None,
                    detected_fields: None,
                    raw_json_preview: None,
                    error_message: Some(red_err),
                };
            }
        }
    }

    if effective_plan.label.trim().is_empty() {
        effective_plan.label = suggest_label_from_url(&effective_plan.endpoint_url);
    }

    let outcome = execute_custom_plan_with_proxy_plan(
        &effective_plan,
        effective_secret.as_deref(),
        proxy_plan,
    )
    .await;
    let status = outcome.status;
    let raw_body = outcome.raw_body;

    let detected_fields = raw_body.as_ref().map(auto_detect_json_fields);
    let raw_json_preview = raw_body
        .as_ref()
        .map(|b| build_redacted_json_preview(b, effective_secret.as_deref()));
    let ok = status.status == "ok";
    let error_message = if ok {
        None
    } else {
        status
            .error_message
            .clone()
            .or_else(|| status.unavailable_reason.clone())
    };

    CustomPlanTestResult {
        ok,
        status,
        parsed_draft: parsed_preview,
        detected_fields,
        raw_json_preview,
        error_message,
    }
}

// ---------------------------------------------------------------------------
// Unit Tests (Table-Driven & Mock Server Coverage)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn validate_plan_probe_url_enforces_strict_ssrf_guardrails() {
        let allowed = [
            "https://api.siliconflow.cn/v1/user/info",
            "https://amr-api.open-design.ai/api/v1/workspaces/ws_demo/billing/snapshot",
            "https://1.1.1.1/status",
            "http://127.0.0.1:8788/api/usage",
            "https://127.0.0.1:8443/api/usage",
            "http://localhost:3000/v1/credits",
            "https://localhost/v1/credits",
        ];
        for url in allowed {
            assert!(
                validate_plan_probe_url(url).is_ok(),
                "expected allowed URL: {}",
                url
            );
        }

        let blocked = [
            "",
            "   ",
            "file:///etc/passwd",
            "ftp://example.com/quota",
            "javascript:alert(1)",
            "http://api.example.com/v1/credits",
            "https://user:pass@api.example.com/v1/credits",
            "https://169.254.169.254/latest/meta-data/",
            "http://169.254.169.254/latest/meta-data/",
            "https://10.0.0.1/api",
            "https://172.16.0.5/api",
            "https://192.168.1.1/api",
            "https://100.64.0.1/api",
            "https://0.0.0.0/api",
            "http://127.0.0.2:8080/api",
            "http://[::1]:8080/api",
            "https://[::1]/api",
            "https://[fc00::1]/api",
            "https://[fe80::1]/api",
            "https://[2002:0a00:0001::1]/api",
            "https://[2001:0000:4136:e378::1]/api",
            "https://[::ffff:169.254.169.254]/api",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://printer.local/api",
            "https://service.internal/api",
            "https://sub.localhost/api",
            "https://intranet/api",
            "https://api.example.com/a\r\nb",
        ];
        for url in blocked {
            assert!(
                validate_plan_probe_url(url).is_err(),
                "expected blocked URL: {}",
                url
            );
        }
    }

    #[test]
    fn parse_curl_handles_bash_and_cmd_devtools_formats_and_isolates_secrets() {
        // 1. Chrome DevTools Copy as cURL (bash) with Cookie + noise headers
        let bash_curl = r#"curl 'https://amr-api.open-design.ai/api/v1/workspaces/ws_demo_01/billing/snapshot' \
  -H 'accept: */*' \
  -H 'accept-language: zh-CN,zh;q=0.9' \
  -H 'sec-ch-ua: "Chromium";v="130"' \
  -H 'sec-fetch-mode: cors' \
  -H 'user-agent: Mozilla/5.0' \
  -H 'x-workspace-id: ws_demo_01' \
  -b 'od_session=secret_cookie_val_9911; theme=dark' \
  --compressed"#;
        let d1 = parse_curl_to_plan_draft(bash_curl).expect("bash curl");
        assert_eq!(
            d1.endpoint_url,
            "https://amr-api.open-design.ai/api/v1/workspaces/ws_demo_01/billing/snapshot"
        );
        assert_eq!(d1.http_method, "GET");
        assert_eq!(d1.auth_kind, "cookie");
        assert_eq!(d1.auth_header, None);
        assert_eq!(
            d1.secret.as_deref(),
            Some("od_session=secret_cookie_val_9911; theme=dark")
        );
        assert_eq!(d1.extra_headers.get("x-workspace-id").map(String::as_str), Some("ws_demo_01"));
        assert!(!d1.extra_headers.contains_key("accept"));
        assert!(!d1.extra_headers.contains_key("user-agent"));
        assert!(!d1.extra_headers.contains_key("cookie"));
        // Debug redacts secret
        let dbg = format!("{:?}", d1);
        assert!(!dbg.contains("secret_cookie_val_9911"));
        assert!(dbg.contains("[REDACTED]"));

        // 2. Chrome DevTools Copy as cURL (cmd) with Bearer + JSON POST body
        let cmd_curl = concat!(
            "curl ^\"https://api.example.com/v1/quota/query^\" ^\r\n",
            "  -H ^\"authorization: Bearer sk-cmd-secret-778899^\" ^\r\n",
            "  -H ^\"x-token: should_not_leak_x_token^\" ^\r\n",
            "  -H ^\"token: should_not_leak_token^\" ^\r\n",
            "  -H ^\"content-type: application/json^\" ^\r\n",
            "  -H ^\"x-tenant: team-alpha^\" ^\r\n",
            "  -b ^\"sid=should_not_leak_to_extra^\" ^\r\n",
            "  --data-raw ^\"^{^\\^\"scope^\\^\":^\\^\"month^\\^\"^}^\" ^\r\n",
            "  --compressed"
        );
        let d2 = parse_curl_to_plan_draft(cmd_curl).expect("cmd curl");
        assert_eq!(d2.endpoint_url, "https://api.example.com/v1/quota/query");
        assert_eq!(d2.http_method, "POST");
        assert_eq!(d2.auth_kind, "bearer");
        assert_eq!(d2.secret.as_deref(), Some("sk-cmd-secret-778899"));
        assert_eq!(d2.request_body.as_deref(), Some(r#"{"scope":"month"}"#));
        assert_eq!(d2.extra_headers.get("x-tenant").map(String::as_str), Some("team-alpha"));
        assert!(!d2.extra_headers.contains_key("authorization"));
        assert!(!d2.extra_headers.contains_key("cookie"));
        assert!(!d2.extra_headers.contains_key("x-token"));
        assert!(!d2.extra_headers.contains_key("token"));

        // 3. Custom X-API-Key header
        let hdr_curl = r#"curl -X GET "https://api.example.com/billing" -H "X-API-Key: my_custom_key_42""#;
        let d3 = parse_curl_to_plan_draft(hdr_curl).expect("custom header curl");
        assert_eq!(d3.auth_kind, "header");
        assert_eq!(d3.auth_header.as_deref(), Some("X-API-Key"));
        assert_eq!(d3.secret.as_deref(), Some("my_custom_key_42"));
        assert!(d3.extra_headers.is_empty());

        // 4. SSRF blocked inside cURL
        assert!(parse_curl_to_plan_draft("curl http://169.254.169.254/latest/meta-data/").is_err());
    }

    #[test]
    fn extract_json_path_supports_dot_array_bracket_and_pointer_syntax() {
        let sample = serde_json::json!({
            "plan": { "tier": "plus" },
            "designPlanWindows": [
                { "kind": "7d", "remainingCredits": "15000", "limitCredits": "200000" },
                { "kind": "5h", "remainingCredits": "0", "limitCredits": "50000" }
            ],
            "apiWallet": { "balanceUsd": "6.7478" }
        });
        assert_eq!(
            extract_json_path(&sample, "plan.tier").and_then(Value::as_str),
            Some("plus")
        );
        assert_eq!(
            extract_json_path(&sample, "designPlanWindows.0.remainingCredits").and_then(Value::as_str),
            Some("15000")
        );
        assert_eq!(
            extract_json_path(&sample, "designPlanWindows[1].limitCredits").and_then(Value::as_str),
            Some("50000")
        );
        assert_eq!(
            extract_json_path(&sample, "/designPlanWindows/0/kind").and_then(Value::as_str),
            Some("7d")
        );
        assert_eq!(
            extract_json_path(&sample, "$.apiWallet.balanceUsd").and_then(Value::as_str),
            Some("6.7478")
        );
        assert!(extract_json_path(&sample, "designPlanWindows.9.kind").is_none());
        assert!(extract_json_path(&sample, "").is_none());
    }

    #[test]
    fn parse_opendesign_billing_snapshot_extracts_tier_windows_and_wallet() {
        let body = serde_json::json!({
            "plan": {
                "tier": "plus",
                "interval": "year",
                "currentPeriodEnd": "2027-01-01T00:00:00Z"
            },
            "designPlanWindows": [
                {
                    "kind": "7d",
                    "windowStart": "2026-12-20T00:00:00Z",
                    "resetsAt": "2026-12-27T00:00:00Z",
                    "remainingCredits": "0",
                    "limitCredits": "200000"
                },
                {
                    "kind": "5h",
                    "windowStart": "2026-12-26T00:00:00Z",
                    "resetsAt": "2026-12-26T05:00:00Z",
                    "remainingCredits": "25000",
                    "limitCredits": "50000"
                }
            ],
            "apiWallet": {
                "balanceUsd": "6.7478",
                "memberGrantBalanceUsd": "2.00"
            }
        });
        let st = parse_opendesign_billing_snapshot(
            "plan-opendesign",
            "OpenDesign Cloud",
            "custom_plan",
            &body,
        )
        .expect("opendesign parsed");
        assert_eq!(st.status, "ok");
        assert_eq!(st.plan_label.as_deref(), Some("Plus"));
        assert_eq!(st.billing_mode, "subscription");
        assert_eq!(st.native_balance, Some(6.7478));
        assert_eq!(st.native_currency.as_deref(), Some("USD"));
        assert_eq!(st.windows.len(), 3);
        assert_eq!(st.windows[0].label, "7天窗口");
        assert_eq!(st.windows[0].used_percent, 100.0);
        assert!(st.windows[0].reset_at_unix.is_some());
        assert_eq!(st.windows[1].label, "5h 窗口");
        assert_eq!(st.windows[1].used_percent, 50.0);
        assert_eq!(st.windows[2].label, "API 钱包");
        assert_eq!(st.windows[2].balance_text.as_deref(), Some("$6.75"));
    }

    #[test]
    fn auto_detect_json_fields_recommends_paths_and_redacts_sensitive_keys() {
        let unknown = serde_json::json!({
            "account": {
                "tier": "pro",
                "api_key": "sk-super-secret-value-12345",
                "email": "user@example.com"
            },
            "quota": {
                "remaining_credits": 1200,
                "limit_credits": 5000,
                "used_credits": 3800,
                "reset_at": "2026-12-31T23:59:59Z"
            }
        });
        let detected = auto_detect_json_fields(&unknown);
        assert_eq!(detected.plan_name_path.as_deref(), Some("account.tier"));
        assert_eq!(detected.remaining_path.as_deref(), Some("quota.remaining_credits"));
        assert_eq!(detected.total_path.as_deref(), Some("quota.limit_credits"));
        assert_eq!(detected.used_path.as_deref(), Some("quota.used_credits"));
        assert_eq!(detected.reset_at_path.as_deref(), Some("quota.reset_at"));
        assert_eq!(detected.unit, "credits");

        for prev in &detected.field_previews {
            assert!(!prev.sample.contains("sk-super-secret-value-12345"));
            assert!(!prev.sample.contains("user@example.com"));
        }
        let raw_prev = build_redacted_json_preview(&unknown, Some("sk-super-secret-value-12345"));
        assert!(!raw_prev.contains("sk-super-secret-value-12345"));
        assert!(!raw_prev.contains("user@example.com"));
    }

    #[tokio::test]
    async fn probe_protocols_and_redirect_ssrf_guard_work_end_to_end() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, extra_hdr, body) = if path == "/v1/user/info" {
                        (
                            "200 OK",
                            "",
                            r#"{"code":20000,"status":true,"data":{"balance":"12.50","chargeBalance":"30.00","totalBalance":"42.50","role":"normal"}}"#,
                        )
                    } else if path == "/api/v1/workspaces/ws_demo/billing/snapshot" {
                        (
                            "200 OK",
                            "",
                            r#"{"plan":{"tier":"pro"},"designPlanWindows":[{"kind":"7d","remainingCredits":"500","limitCredits":"1000","resetsAt":"2026-12-30T00:00:00Z"}],"apiWallet":{"balanceUsd":"8.50"}}"#,
                        )
                    } else if path == "/v1/dashboard/billing/subscription" {
                        (
                            "200 OK",
                            "",
                            r#"{"hard_limit_usd":100.0,"plan":{"title":"Pay-as-you-go"}}"#,
                        )
                    } else if path.starts_with("/v1/dashboard/billing/usage") {
                        ("200 OK", "", r#"{"total_usage":2550.0}"#)
                    } else if path == "/custom/json-plan" {
                        (
                            "200 OK",
                            "",
                            r#"{"meta":{"tier":"Team"},"stats":{"rem":250000,"tot":1000000,"reset":"2026-12-29T12:00:00Z"}}"#,
                        )
                    } else if path == "/redirect-evil" {
                        (
                            "302 Found",
                            "Location: http://169.254.169.254/latest/meta-data/\r\n",
                            "",
                        )
                    } else {
                        ("404 Not Found", "", r#"{"error":"not found"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let cli = build_safe_plan_http_client(None, Duration::from_secs(2), Duration::from_secs(5))
            .expect("safe cli");
        let short_cli =
            build_safe_plan_http_client(None, Duration::from_secs(2), Duration::from_secs(3))
                .expect("safe short cli");
        let base = format!("http://{}", addr);

        // 1. SiliconFlow probe
        let sf = probe_siliconflow_with_key(
            &cli,
            "plan-sf",
            "SiliconFlow",
            "custom_plan".into(),
            "sk-sf-demo",
            Some(&base),
        )
        .await;
        assert_eq!(sf.status, "ok", "sf: {:?}", sf);
        assert_eq!(sf.native_balance, Some(42.5));
        assert_eq!(sf.native_currency.as_deref(), Some("CNY"));

        // 2. OpenDesign via auto mode
        let od_plan = CustomApiPlanConfig {
            id: "plan-od".into(),
            label: "OpenDesign".into(),
            mode: "auto".into(),
            endpoint_url: format!("{}/api/v1/workspaces/ws_demo/billing/snapshot", base),
            auth_kind: "cookie".into(),
            ..Default::default()
        };
        let od_res = probe_custom_api_plan(&cli, &short_cli, &od_plan, Some("sid=demo123")).await;
        assert_eq!(od_res.status, "ok", "od: {:?}", od_res);
        assert_eq!(od_res.plan_label.as_deref(), Some("Pro"));
        assert_eq!(od_res.native_balance, Some(8.5));

        // 3. OpenAI Billing via base URL auto discovery
        let oai_plan = CustomApiPlanConfig {
            id: "plan-oai".into(),
            label: "OpenAI Compat".into(),
            mode: "auto".into(),
            endpoint_url: format!("{}/v1", base),
            auth_kind: "bearer".into(),
            ..Default::default()
        };
        let oai_res = probe_custom_api_plan(&cli, &short_cli, &oai_plan, Some("sk-oai-demo")).await;
        assert_eq!(oai_res.status, "ok", "oai: {:?}", oai_res);
        assert_eq!(oai_res.native_balance, Some(74.5));
        assert_eq!(oai_res.native_currency.as_deref(), Some("USD"));

        // 4. Custom JSON path mode with scale_divisor
        let json_plan = CustomApiPlanConfig {
            id: "plan-custom".into(),
            label: "My Plan".into(),
            mode: "json".into(),
            endpoint_url: format!("{}/custom/json-plan", base),
            auth_kind: "none".into(),
            plan_name_path: Some("meta.tier".into()),
            remaining_path: Some("stats.rem".into()),
            total_path: Some("stats.tot".into()),
            reset_at_path: Some("stats.reset".into()),
            window_label: Some("月度池".into()),
            unit: "usd".into(),
            scale_divisor: Some(10_000.0),
            ..Default::default()
        };
        let json_res = probe_custom_api_plan(&cli, &short_cli, &json_plan, None).await;
        assert_eq!(json_res.status, "ok", "json: {:?}", json_res);
        assert_eq!(json_res.plan_label.as_deref(), Some("Team"));
        assert_eq!(json_res.native_balance, Some(25.0));
        assert_eq!(json_res.windows[0].label, "月度池");
        assert_eq!(json_res.windows[0].used_percent, 75.0);

        // 5. Browser push mode returns waiting status without network call
        let push_plan = CustomApiPlanConfig {
            id: "webplan-console".into(),
            label: "Console Plan".into(),
            mode: "browser_push".into(),
            endpoint_url: "https://console.example.com/billing".into(),
            ..Default::default()
        };
        let push_res = probe_custom_api_plan(&cli, &short_cli, &push_plan, None).await;
        assert_eq!(push_res.status, "unavailable");
        assert_eq!(push_res.credential_source, "browser_push");
        assert!(push_res.unavailable_reason.is_some());

        // 6. Cross-host SSRF redirect must be blocked
        let redir_plan = CustomApiPlanConfig {
            id: "plan-evil".into(),
            label: "Evil".into(),
            mode: "auto".into(),
            endpoint_url: format!("{}/redirect-evil", base),
            auth_kind: "none".into(),
            ..Default::default()
        };
        let redir_res = probe_custom_api_plan(&cli, &short_cli, &redir_plan, None).await;
        assert_eq!(redir_res.status, "error");

        // 7. test_custom_api_plan_probe with cURL returns redacted preview without secret
        let curl = format!(
            "curl '{}/api/v1/workspaces/ws_demo/billing/snapshot' -b 'session=my_very_secret_cookie_999'",
            base
        );
        let test_res = test_custom_api_plan_probe(
            &CustomApiPlanConfig::default(),
            None,
            Some(&curl),
            &ProxyMode::Direct,
        )
        .await;
        assert!(test_res.ok, "test_res: {:?}", test_res);
        assert!(test_res.parsed_draft.as_ref().is_some_and(|d| d.has_secret));
        assert!(test_res.detected_fields.is_some());
        let serialized = serde_json::to_string(&test_res).unwrap();
        assert!(!serialized.contains("my_very_secret_cookie_999"));

        srv.abort();
    }

    #[tokio::test]
    async fn safe_dns_resolver_fails_closed_on_private_and_unresolvable_hosts() {
        let loc = resolve_safe_host("localhost", None).await.expect("localhost");
        assert_eq!(loc, vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))]);

        let lo_ip = resolve_safe_host("127.0.0.1", None).await.expect("127.0.0.1");
        assert_eq!(lo_ip, vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))]);

        let pub_ip = resolve_safe_host("1.1.1.1", None).await.expect("public ip");
        assert_eq!(pub_ip, vec![SocketAddr::from((Ipv4Addr::new(1, 1, 1, 1), 0))]);

        for blocked in [
            "169.254.169.254",
            "10.0.0.1",
            "192.168.1.1",
            "2002:0a00:0001::1",
            "2001:0000:4136:e378::1",
            "::1",
            "nonexistent.invalid",
        ] {
            assert!(
                resolve_safe_host(blocked, None).await.is_err(),
                "expected DNS resolver to fail closed on {}",
                blocked
            );
        }
    }

    #[test]
    fn derive_console_url_from_endpoint_maps_official_and_collapses_api_paths() {
        assert_eq!(
            derive_console_url_from_endpoint("https://api.siliconflow.cn/v1/user/info").as_deref(),
            Some("https://cloud.siliconflow.cn/account/ak")
        );
        assert_eq!(
            derive_console_url_from_endpoint("https://open-design.ai/api/v1/workspaces/ws1/billing/snapshot").as_deref(),
            Some("https://open-design.ai/cloud/dashboard")
        );
        assert_eq!(
            derive_console_url_from_endpoint("https://relay.example.com/v1/user/info?token=secret").as_deref(),
            Some("https://relay.example.com/")
        );
        assert_eq!(
            derive_console_url_from_endpoint("https://console.example.com/billing?tab=plan&api_key=leak").as_deref(),
            Some("https://console.example.com/billing?tab=plan")
        );
        assert_eq!(
            derive_console_url_from_endpoint("javascript:alert(1)"),
            None
        );
        assert_eq!(
            crate::monitor::limits::default_console_url_for("deepseek").as_deref(),
            Some("https://platform.deepseek.com/usage")
        );
        assert_eq!(
            crate::monitor::limits::default_console_url_for("claude").as_deref(),
            Some("https://claude.ai/settings/usage")
        );
        assert_eq!(
            crate::monitor::limits::default_console_url_for("codex").as_deref(),
            Some("https://chatgpt.com/codex/settings/usage")
        );
    }

    #[tokio::test]
    async fn r5_manual_test_entry_enforces_four_proxy_modes_post_no_retry_and_discovery_distinction() {
        use crate::infra::http::{ProxyConfigError, ScopedTestDnsOverride};
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Proxy server behavior selector:
        // 0 = 200 valid SiliconFlow JSON
        // 1 = 502 Bad Gateway
        // 2 = 200 malformed JSON `{broken`
        // 3 = 302 cross-host SSRF redirect
        // 4 = drop body mid-stream (Content-Length mismatch)
        // 5 = stall > 4.5s (ambiguous timeout)
        // 6 = 404 Not Found (for base-URL multi-endpoint discovery test)
        let proxy_behavior = Arc::new(AtomicUsize::new(0));
        let wire_hits: Arc<std::sync::Mutex<Vec<(String, String, String)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));

        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let direct_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let direct_addr = direct_listener.local_addr().unwrap();

        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_proxy_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let hits_px = Arc::clone(&wire_hits);
        let beh_px = Arc::clone(&proxy_behavior);
        let px_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = proxy_listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&hits_px);
                let beh = beh_px.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let uri = parts.next().unwrap_or("").to_string();
                    hits.lock().unwrap().push(("proxy".into(), method, uri));

                    match beh {
                        0 => {
                            let body = r#"{"code":20000,"status":true,"data":{"totalBalance":"66.00"}}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        1 => {
                            let body = r#"{"error":"bad gateway"}"#;
                            let resp = format!(
                                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        2 => {
                            let body = "{malformed_json";
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        3 => {
                            let resp = "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        4 => {
                            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 200\r\nConnection: close\r\n\r\n{\"partial\":";
                            let _ = sock.write_all(resp.as_bytes()).await;
                            drop(sock);
                        }
                        5 => {
                            tokio::time::sleep(Duration::from_secs(11)).await;
                        }
                        _ => {
                            let body = r#"{"error":"not found"}"#;
                            let resp = format!(
                                "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                    }
                });
            }
        });

        let hits_dir = Arc::clone(&wire_hits);
        let dir_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = direct_listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&hits_dir);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let uri = parts.next().unwrap_or("").to_string();
                    hits.lock().unwrap().push(("direct".into(), method, uri));

                    let body = r#"{"code":20000,"status":true,"data":{"totalBalance":"99.00"}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let ext_host = format!("r5-manual-{}.example.test", direct_addr.port());
        let _dns_guard = ScopedTestDnsOverride::register(&ext_host, direct_addr);

        let count_routes = || -> (usize, usize) {
            let g = wire_hits.lock().unwrap();
            let px = g.iter().filter(|(r, _, _)| r == "proxy").count();
            let dir = g.iter().filter(|(r, _, _)| r == "direct").count();
            (px, dir)
        };

        let get_plan = CustomApiPlanConfig {
            id: "plan-r5-manual-get".into(),
            label: "R5 Manual GET".into(),
            mode: "auto".into(),
            endpoint_url: format!("http://{}:{}/v1/user/info", ext_host, direct_addr.port()),
            http_method: "GET".into(),
            auth_kind: "bearer".into(),
            enabled: true,
            ..Default::default()
        };
        let post_plan = CustomApiPlanConfig {
            id: "plan-r5-manual-post".into(),
            label: "R5 Manual POST".into(),
            mode: "auto".into(),
            endpoint_url: format!("http://{}:{}/v1/quota/query", ext_host, direct_addr.port()),
            http_method: "POST".into(),
            request_body: Some(r#"{"scope":"month"}"#.into()),
            auth_kind: "bearer".into(),
            enabled: true,
            ..Default::default()
        };

        // 1. Direct -> proxy=0, direct=1
        wire_hits.lock().unwrap().clear();
        let r_direct = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &ProbeProxyPlan::DirectOnly,
        )
        .await;
        assert!(r_direct.ok);
        assert_eq!(r_direct.status.native_balance, Some(99.0));
        assert_eq!(count_routes(), (0, 1));

        // 2. Custom invalid -> proxy=0, direct=0
        wire_hits.lock().unwrap().clear();
        let r_bad_custom = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &ProbeProxyPlan::BlockedExternal(ProxyConfigError::InvalidCustomProxy("bad".into())),
        )
        .await;
        assert!(!r_bad_custom.ok);
        assert_eq!(count_routes(), (0, 0));

        // 3. Custom dead proxy (ProxyStrict) -> proxy=0, direct=0 (NEVER falls back to direct!)
        wire_hits.lock().unwrap().clear();
        let r_dead_strict = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &ProbeProxyPlan::ProxyStrict {
                proxy_url: format!("http://{}", dead_proxy_addr),
            },
        )
        .await;
        assert!(!r_dead_strict.ok);
        assert_eq!(count_routes(), (0, 0));

        // 4. System missing proxy -> external blocked (0, 0), loopback exception still succeeds (0, 1)!
        wire_hits.lock().unwrap().clear();
        let sys_missing = ProbeProxyPlan::BlockedExternal(ProxyConfigError::SystemProxyNotConfigured);
        let r_sys_ext = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &sys_missing,
        )
        .await;
        assert!(!r_sys_ext.ok);
        assert_eq!(count_routes(), (0, 0));

        let mut loopback_plan = get_plan.clone();
        loopback_plan.endpoint_url = format!("http://127.0.0.1:{}/v1/user/info", direct_addr.port());
        let r_sys_lo = test_custom_api_plan_probe_with_proxy_plan(
            &loopback_plan,
            Some("sk-r5"),
            None,
            &sys_missing,
        )
        .await;
        assert!(r_sys_lo.ok);
        assert_eq!(count_routes(), (0, 1));

        // 5. Auto with dead proxy (pre-send connect error): GET allows 1 restricted direct retry; POST has 0 direct retries!
        let auto_dead = ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
            proxy_url: format!("http://{}", dead_proxy_addr),
        };
        wire_hits.lock().unwrap().clear();
        let r_auto_get = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &auto_dead,
        )
        .await;
        assert!(r_auto_get.ok);
        assert_eq!(r_auto_get.status.native_balance, Some(99.0));
        assert_eq!(count_routes(), (0, 1));

        wire_hits.lock().unwrap().clear();
        let r_auto_post = test_custom_api_plan_probe_with_proxy_plan(
            &post_plan,
            Some("sk-r5"),
            None,
            &auto_dead,
        )
        .await;
        assert!(!r_auto_post.ok);
        assert_eq!(count_routes(), (0, 0), "POST must NEVER auto-retry on direct route");

        // 6. Auto with live proxy failing on HTTP 502 / bad JSON / SSRF redirect / dropped body / timeout -> direct=0!
        let auto_live = ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
            proxy_url: format!("http://{}", proxy_addr),
        };
        for beh in [1usize, 2, 3, 4, 5] {
            proxy_behavior.store(beh, Ordering::SeqCst);
            wire_hits.lock().unwrap().clear();
            let res = test_custom_api_plan_probe_with_proxy_plan(
                &get_plan,
                Some("sk-r5"),
                None,
                &auto_live,
            )
            .await;
            assert!(!res.ok, "behavior {} expected error", beh);
            let (px_c, dir_c) = count_routes();
            assert_eq!(px_c, 1, "behavior {} expected 1 proxy hit", beh);
            assert_eq!(dir_c, 0, "behavior {} must NOT trigger direct fallback", beh);
        }

        // 7. Auto base-URL multi-endpoint discovery with live proxy returning 404 -> probes multiple discovery paths via proxy, direct=0!
        proxy_behavior.store(6, Ordering::SeqCst);
        wire_hits.lock().unwrap().clear();
        let mut base_disc_plan = get_plan.clone();
        base_disc_plan.endpoint_url = format!("http://{}:{}/v1", ext_host, direct_addr.port());
        let r_disc = test_custom_api_plan_probe_with_proxy_plan(
            &base_disc_plan,
            Some("sk-r5"),
            None,
            &auto_live,
        )
        .await;
        assert!(!r_disc.ok);
        let (px_disc, dir_disc) = count_routes();
        assert!(px_disc >= 2, "expected multiple discovery endpoints queried via proxy, got {}", px_disc);
        assert_eq!(dir_disc, 0, "multi-endpoint 404 discovery must NEVER replay on direct route");

        px_srv.abort();
        dir_srv.abort();
    }
}
