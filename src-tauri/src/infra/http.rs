//! 统一代理探测、回环地址判定与 reqwest HTTP 客户端工厂（零业务依赖）。

pub use lingo_core::proxy::normalize_proxy_entry;
use lingo_core::{AppError, ProxyMode};
use std::collections::HashMap;
use std::net::SocketAddr;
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

/// 结构化代理配置与系统代理探测失败原因（保留原因，绝不静默退化为 `None` 直连）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyConfigError {
    EmptyCustomProxy,
    InvalidCustomProxy(String),
    SystemProxyNotConfigured,
    SystemProxyDetectFailed(String),
    InvalidSystemProxy(String),
}

impl ProxyConfigError {
    pub fn user_message(&self) -> String {
        match self {
            Self::EmptyCustomProxy => {
                "自定义代理地址为空，已停止外部套餐查询（未回退直连）".to_string()
            }
            Self::InvalidCustomProxy(detail) => format!(
                "自定义代理地址格式无效（{}），已停止外部套餐查询（未回退直连）",
                detail
            ),
            Self::SystemProxyNotConfigured => {
                "仅用系统代理：当前未检测到可用系统代理，已暂停外部套餐查询（未回退直连）"
                    .to_string()
            }
            Self::SystemProxyDetectFailed(detail) => format!(
                "仅用系统代理：读取系统代理状态失败（{}），已暂停外部套餐查询（未回退直连）",
                detail
            ),
            Self::InvalidSystemProxy(detail) => format!(
                "系统代理配置格式无效（{}），已暂停外部套餐查询（未回退直连）",
                detail
            ),
        }
    }
}

/// 外部额度探测四模式代理执行计划（R5）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeProxyPlan {
    /// `Direct` 模式，或 `Auto` 模式已确认未配置任何系统代理：仅直连首发，不做跨路由重发。
    DirectOnly,
    /// `Custom` 或 `System` 模式检出有效代理：严格仅走该代理，失败即报错（外部直连请求数 = 0；本机 loopback 例外保留）。
    ProxyStrict { proxy_url: String },
    /// `Auto` 模式检出有效系统代理：优先走代理；仅在可靠确认请求尚未发出的代理连接错误 + 只读幂等 `GET` 时允许 1 次受限直连重试。
    ProxyWithRestrictedAutoFallback { proxy_url: String },
    /// `Custom` 配置无效，或 `System` 未检出/配置损坏（外部请求数 = 0、直连请求数 = 0；本机 loopback 例外保留）。
    BlockedExternal(ProxyConfigError),
}

impl ProbeProxyPlan {
    pub fn active_proxy_url(&self) -> Option<&str> {
        match self {
            Self::ProxyStrict { proxy_url }
            | Self::ProxyWithRestrictedAutoFallback { proxy_url } => Some(proxy_url.as_str()),
            Self::DirectOnly | Self::BlockedExternal(_) => None,
        }
    }
}

/// 外部额度探测失败阶段分类：用于 `Auto` 模式严格判定是否满足受限直连回退条件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailureKind {
    /// 可靠确认请求尚未发出的代理连接阶段失败（如本地代理端口未监听 `ConnectionRefused`）。
    ProxyPreSendConnect,
    /// 阶段未知的超时（请求可能已由代理发出，禁止直连重放）。
    AmbiguousTimeout,
    /// 已收到 HTTP 状态码响应（4xx/5xx，禁止直连重放）。
    HttpStatus(u16),
    /// 收到响应头后读取响应体失败或 JSON/业务字段解析失败（禁止直连重放）。
    PostResponseOrParse,
    /// URL 校验、SSRF DNS 护栏或跨源重定向安全拦截（禁止直连重放）。
    SecurityOrValidation,
    /// 无法确认请求未发出的其他传输异常（禁止直连重放）。
    AmbiguousTransport,
    /// 代理策略阻断或客户端构造失败（禁止直连重放）。
    ProxyBlockedOrBuild,
}

pub fn is_idempotent_readonly_probe_method(method: &str) -> bool {
    method.trim().eq_ignore_ascii_case("GET")
}

pub fn should_allow_auto_direct_fallback(
    plan: &ProbeProxyPlan,
    target_is_loopback: bool,
    http_method: &str,
    failure: ProbeFailureKind,
) -> bool {
    !target_is_loopback
        && matches!(plan, ProbeProxyPlan::ProxyWithRestrictedAutoFallback { .. })
        && is_idempotent_readonly_probe_method(http_method)
        && failure == ProbeFailureKind::ProxyPreSendConnect
}

/// 校验并规范化代理地址（拒绝空串、非代理协议、畸形主机/端口、路径/查询串注入及无效 URL）。
pub fn validate_proxy_entry(raw: &str, is_custom: bool) -> Result<String, ProxyConfigError> {
    let mk_err = |msg: &str| {
        if is_custom {
            ProxyConfigError::InvalidCustomProxy(msg.to_string())
        } else {
            ProxyConfigError::InvalidSystemProxy(msg.to_string())
        }
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(if is_custom {
            ProxyConfigError::EmptyCustomProxy
        } else {
            ProxyConfigError::SystemProxyNotConfigured
        });
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(mk_err("包含空白或控制字符"));
    }
    if let Some((scheme, _)) = trimmed.split_once("://") {
        let lower_scheme = scheme.to_ascii_lowercase();
        if !matches!(
            lower_scheme.as_str(),
            "http" | "https" | "socks5" | "socks5h" | "socks4"
        ) {
            return Err(mk_err("不支持的代理协议（仅支持 http/https/socks5/socks4）"));
        }
    }

    let Some(normalized) = normalize_proxy_entry(trimmed) else {
        return Err(mk_err("无法解析代理地址"));
    };
    let Ok(parsed) = reqwest::Url::parse(&normalized) else {
        return Err(mk_err("代理 URL 语法无效"));
    };
    if !matches!(
        parsed.scheme(),
        "http" | "https" | "socks5" | "socks5h" | "socks4"
    ) {
        return Err(mk_err("不支持的代理协议"));
    }
    let Some(host_raw) = parsed.host_str() else {
        return Err(mk_err("缺少代理主机名"));
    };
    let host_clean = host_raw
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if host_clean.is_empty() {
        return Err(mk_err("代理主机名为空"));
    }
    let is_ip = host_clean.parse::<std::net::IpAddr>().is_ok();
    if parsed.port().is_none()
        && (!matches!(parsed.scheme(), "http" | "https")
            || (!is_ip && !host_clean.contains('.') && !is_loopback_host(host_clean)))
    {
        return Err(mk_err("缺少有效的代理端口或域名"));
    }
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() || parsed.fragment().is_some()
    {
        return Err(mk_err("代理地址不应包含路径或查询参数"));
    }
    if reqwest::Proxy::all(&normalized).is_err() {
        return Err(mk_err("代理客户端校验未通过"));
    }
    Ok(normalized)
}

fn extract_raw_reg_proxy_server(output: &str) -> Option<Option<String>> {
    let enabled = output.lines().any(|l| {
        let t = l.trim();
        t.starts_with("ProxyEnable") && (t.contains("0x1") || t.ends_with(" 1"))
    });
    if !enabled {
        return Some(None);
    }
    for line in output.lines() {
        let t = line.trim();
        if t.starts_with("ProxyServer") {
            let val = t
                .split_once("REG_EXPAND_SZ")
                .or_else(|| t.split_once("REG_SZ"))
                .map(|(_, v)| v.trim().to_string());
            return Some(val);
        }
    }
    Some(Some(String::new()))
}

pub fn detect_system_proxy_detailed_uncached() -> Result<Option<String>, ProxyConfigError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        match std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            ])
            .creation_flags(crate::infra::exec::CREATE_NO_WINDOW)
            .output()
        {
            Ok(out) if out.status.success() => {
                let txt = String::from_utf8_lossy(&out.stdout);
                if let Some(Some(raw_server)) = extract_raw_reg_proxy_server(&txt) {
                    if raw_server.trim().is_empty() {
                        return Err(ProxyConfigError::InvalidSystemProxy(
                            "已启用系统代理但代理服务器地址为空".into(),
                        ));
                    }
                    let valid = validate_proxy_entry(&raw_server, false)?;
                    return Ok(Some(valid));
                }
            }
            Ok(_) => {}
            Err(e) => {
                return Err(ProxyConfigError::SystemProxyDetectFailed(format!(
                    "读取注册表代理设置失败: {}",
                    e
                )));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        match std::process::Command::new("/usr/sbin/scutil")
            .arg("--proxy")
            .output()
        {
            Ok(out) if out.status.success() => {
                if let Some(proxy) = parse_scutil_proxy(&String::from_utf8_lossy(&out.stdout)) {
                    let valid = validate_proxy_entry(&proxy, false)?;
                    return Ok(Some(valid));
                }
            }
            Ok(_) => {}
            Err(e) => {
                return Err(ProxyConfigError::SystemProxyDetectFailed(format!(
                    "调用 scutil 失败: {}",
                    e
                )));
            }
        }
    }

    for key in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"] {
        if let Ok(raw) = std::env::var(key) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let valid = validate_proxy_entry(trimmed, false)?;
                return Ok(Some(valid));
            }
        }
    }
    Ok(None)
}

fn detect_system_proxy_detailed() -> Result<Option<String>, ProxyConfigError> {
    static DETAILED_CACHE: OnceLock<
        Mutex<Option<(Instant, Result<Option<String>, ProxyConfigError>)>>,
    > = OnceLock::new();
    let cache = DETAILED_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((ts, ref cached)) = *guard {
            if ts.elapsed() < Duration::from_secs(5) {
                return cached.clone();
            }
        }
    }
    let detected = detect_system_proxy_detailed_uncached();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), detected.clone()));
    }
    detected
}

pub fn resolve_probe_proxy_plan_with<F>(mode: &ProxyMode, detect_sys: F) -> ProbeProxyPlan
where
    F: FnOnce() -> Result<Option<String>, ProxyConfigError>,
{
    match mode {
        ProxyMode::Direct => ProbeProxyPlan::DirectOnly,
        ProxyMode::Custom(raw) => match validate_proxy_entry(raw, true) {
            Ok(proxy_url) => ProbeProxyPlan::ProxyStrict { proxy_url },
            Err(err) => ProbeProxyPlan::BlockedExternal(err),
        },
        ProxyMode::System => match detect_sys() {
            Ok(Some(proxy_url)) => ProbeProxyPlan::ProxyStrict { proxy_url },
            Ok(None) => ProbeProxyPlan::BlockedExternal(ProxyConfigError::SystemProxyNotConfigured),
            Err(err) => ProbeProxyPlan::BlockedExternal(err),
        },
        ProxyMode::Auto => match detect_sys() {
            Ok(Some(proxy_url)) => ProbeProxyPlan::ProxyWithRestrictedAutoFallback { proxy_url },
            Ok(None) => ProbeProxyPlan::DirectOnly,
            Err(err) => ProbeProxyPlan::BlockedExternal(err),
        },
    }
}

pub fn resolve_probe_proxy_plan(mode: &ProxyMode) -> ProbeProxyPlan {
    resolve_probe_proxy_plan_with(mode, detect_system_proxy_detailed)
}

pub async fn resolve_probe_proxy_plan_async(mode: &ProxyMode) -> ProbeProxyPlan {
    match mode {
        ProxyMode::Direct | ProxyMode::Custom(_) => {
            resolve_probe_proxy_plan_with(mode, || Ok(None))
        }
        ProxyMode::System | ProxyMode::Auto => {
            let pm = mode.clone();
            tokio::task::spawn_blocking(move || resolve_probe_proxy_plan(&pm))
                .await
                .unwrap_or_else(|e| {
                    ProbeProxyPlan::BlockedExternal(ProxyConfigError::SystemProxyDetectFailed(
                        e.to_string(),
                    ))
                })
        }
    }
}

/// 严格分类 `reqwest::Error`：仅当确认走代理且在发送请求前发生非超时、非安全拦截的底层连接失败时才返回 `ProxyPreSendConnect`。
pub fn classify_reqwest_probe_error(err: &reqwest::Error, via_proxy: bool) -> ProbeFailureKind {
    if err.is_timeout() {
        return ProbeFailureKind::AmbiguousTimeout;
    }
    if err.is_redirect() {
        return ProbeFailureKind::SecurityOrValidation;
    }
    if let Some(st) = err.status() {
        return ProbeFailureKind::HttpStatus(st.as_u16());
    }
    if err.is_decode() || err.is_body() {
        return ProbeFailureKind::PostResponseOrParse;
    }

    let mut cur: Option<&(dyn std::error::Error + 'static)> =
        std::error::Error::source(err);
    while let Some(cause) = cur {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            if io_err.kind() == std::io::ErrorKind::PermissionDenied {
                return ProbeFailureKind::SecurityOrValidation;
            }
            if io_err.kind() == std::io::ErrorKind::TimedOut {
                return ProbeFailureKind::AmbiguousTimeout;
            }
        }
        let msg = cause.to_string();
        if msg.contains("安全护栏已拦截") || msg.contains("重定向") {
            return ProbeFailureKind::SecurityOrValidation;
        }
        cur = cause.source();
    }

    let top_msg = err.to_string();
    if top_msg.contains("安全护栏已拦截") || top_msg.contains("重定向") {
        return ProbeFailureKind::SecurityOrValidation;
    }

    if via_proxy && err.is_connect() {
        ProbeFailureKind::ProxyPreSendConnect
    } else {
        ProbeFailureKind::AmbiguousTransport
    }
}

fn test_dns_overrides_registry() -> &'static Mutex<HashMap<String, SocketAddr>> {
    static REG: OnceLock<Mutex<HashMap<String, SocketAddr>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
pub(crate) struct ScopedTestDnsOverride {
    host: String,
}

#[cfg(test)]
impl ScopedTestDnsOverride {
    pub(crate) fn register(host: &str, addr: SocketAddr) -> Self {
        let norm = host.trim().trim_end_matches('.').to_ascii_lowercase();
        test_dns_overrides_registry()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(norm.clone(), addr);
        Self { host: norm }
    }
}

#[cfg(test)]
impl Drop for ScopedTestDnsOverride {
    fn drop(&mut self) {
        test_dns_overrides_registry()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.host);
    }
}

pub(crate) fn lookup_test_dns_override(host: &str) -> Option<SocketAddr> {
    if !cfg!(test) {
        return None;
    }
    let norm = host.trim().trim_end_matches('.').to_ascii_lowercase();
    test_dns_overrides_registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&norm)
        .copied()
}

/// 严格探针 HTTP 客户端构造器（用于内置与 DSH 探针）：
/// - `proxy_url = None` 时严格 `.no_proxy()`；
/// - `proxy_url = Some(p)` 时严格校验代理并对本机回环设置 bypass，若代理无效直接返回 `Err`（严禁静默退回默认 `reqwest::Client::new()` 或直连）。
pub fn build_probe_http_client(
    proxy_url: Option<&str>,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<reqwest::Client, String> {
    let mut builder = base_http_builder(connect_timeout, timeout).no_proxy();
    if cfg!(test) {
        let overrides = test_dns_overrides_registry()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        for (domain, addr) in overrides {
            builder = builder.resolve(&domain, addr);
        }
    }
    if let Some(raw_px) = proxy_url {
        let valid_px = validate_proxy_entry(raw_px, true).map_err(|e| e.user_message())?;
        let px = reqwest::Proxy::all(&valid_px)
            .map_err(|e| format!("构造代理客户端失败: {}", e))?
            .no_proxy(reqwest::NoProxy::from_string("127.0.0.1,localhost,::1"));
        builder = builder.proxy(px);
    }
    builder
        .build()
        .map_err(|e| format!("构造探测 HTTP 客户端失败: {}", e))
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

    #[test]
    fn four_mode_probe_proxy_plan_preserves_reasons_and_blocks_post_or_non_presend_fallback() {
        // 1. Direct -> DirectOnly
        assert_eq!(
            resolve_probe_proxy_plan_with(&ProxyMode::Direct, || {
                Ok(Some("http://127.0.0.1:7890".into()))
            }),
            ProbeProxyPlan::DirectOnly
        );

        // 2. Custom -> ProxyStrict on valid, BlockedExternal on empty or malformed (never falls back to direct!)
        assert_eq!(
            resolve_probe_proxy_plan_with(&ProxyMode::Custom("127.0.0.1:7890".into()), || Ok(None)),
            ProbeProxyPlan::ProxyStrict {
                proxy_url: "http://127.0.0.1:7890".into()
            }
        );
        assert_eq!(
            resolve_probe_proxy_plan_with(&ProxyMode::Custom("   ".into()), || Ok(None)),
            ProbeProxyPlan::BlockedExternal(ProxyConfigError::EmptyCustomProxy)
        );
        for bad_custom in [
            "ftp://127.0.0.1:7890",
            "invalid_proxy_token",
            "http://127.0.0.1:7890/with/path?leak=1",
            "http://127.0.0.1:99999",
        ] {
            assert!(
                matches!(
                    resolve_probe_proxy_plan_with(&ProxyMode::Custom(bad_custom.into()), || Ok(None)),
                    ProbeProxyPlan::BlockedExternal(ProxyConfigError::InvalidCustomProxy(_))
                ),
                "expected invalid custom proxy rejection for {}",
                bad_custom
            );
        }

        // 3. System -> ProxyStrict when detected, BlockedExternal when absent or detect error
        assert_eq!(
            resolve_probe_proxy_plan_with(&ProxyMode::System, || {
                Ok(Some("socks5://127.0.0.1:1080".into()))
            }),
            ProbeProxyPlan::ProxyStrict {
                proxy_url: "socks5://127.0.0.1:1080".into()
            }
        );
        assert_eq!(
            resolve_probe_proxy_plan_with(&ProxyMode::System, || Ok(None)),
            ProbeProxyPlan::BlockedExternal(ProxyConfigError::SystemProxyNotConfigured)
        );
        assert!(matches!(
            resolve_probe_proxy_plan_with(&ProxyMode::System, || {
                Err(ProxyConfigError::SystemProxyDetectFailed("reg failed".into()))
            }),
            ProbeProxyPlan::BlockedExternal(ProxyConfigError::SystemProxyDetectFailed(_))
        ));

        // 4. Auto -> DirectOnly when confirmed no proxy; ProxyWithRestrictedAutoFallback when present
        assert_eq!(
            resolve_probe_proxy_plan_with(&ProxyMode::Auto, || Ok(None)),
            ProbeProxyPlan::DirectOnly
        );
        let auto_px = resolve_probe_proxy_plan_with(&ProxyMode::Auto, || {
            Ok(Some("http://127.0.0.1:7890".into()))
        });
        assert_eq!(
            auto_px,
            ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
                proxy_url: "http://127.0.0.1:7890".into()
            }
        );

        // Restricted Auto fallback ONLY allows GET + ProxyPreSendConnect + non-loopback
        assert!(should_allow_auto_direct_fallback(
            &auto_px,
            false,
            "GET",
            ProbeFailureKind::ProxyPreSendConnect
        ));
        assert!(!should_allow_auto_direct_fallback(
            &auto_px,
            false,
            "POST",
            ProbeFailureKind::ProxyPreSendConnect
        ));
        assert!(!should_allow_auto_direct_fallback(
            &auto_px,
            true,
            "GET",
            ProbeFailureKind::ProxyPreSendConnect
        ));
        for non_fallback_kind in [
            ProbeFailureKind::AmbiguousTimeout,
            ProbeFailureKind::HttpStatus(502),
            ProbeFailureKind::HttpStatus(401),
            ProbeFailureKind::PostResponseOrParse,
            ProbeFailureKind::SecurityOrValidation,
            ProbeFailureKind::AmbiguousTransport,
            ProbeFailureKind::ProxyBlockedOrBuild,
        ] {
            assert!(!should_allow_auto_direct_fallback(
                &auto_px,
                false,
                "GET",
                non_fallback_kind
            ));
        }

        // Strict client builder fails closed on invalid proxy (never falls back to default Client)
        assert!(build_probe_http_client(
            Some("ftp://127.0.0.1:7890"),
            Duration::from_secs(1),
            Duration::from_secs(2)
        )
        .is_err());
    }
}
