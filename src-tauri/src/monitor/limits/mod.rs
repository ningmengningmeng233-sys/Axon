mod antigravity;
mod claude;
mod codex;
pub mod custom_plans;
mod http;
mod keyed;
mod local;
mod newapi;
mod zai;

use crate::config::{
    is_valid_plan_provider_id, CustomApiPlanConfig, ProxyMode, StoredLimitCredential,
};
use crate::infra::http::{
    build_probe_http_client, is_idempotent_readonly_probe_method, is_loopback_url,
    resolve_probe_proxy_plan_async, should_allow_auto_direct_fallback, ProbeFailureKind,
    ProbeProxyPlan,
};
use crate::log_vault::LogVault;
use crate::monitor::{LimitProviderStatus, LimitWindowItem};
use futures_util::future::join_all;
use http::{build_http_client, build_short_http_client};
use newapi::probe_dsh_endpoint;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinHandle;

pub use crate::infra::time::now_unix_ms;

struct ProviderDescriptor {
    id: &'static str,
    label: &'static str,
}

const PROVIDERS: &[ProviderDescriptor] = &[
    ProviderDescriptor { id: "claude", label: "Claude Code" },
    ProviderDescriptor { id: "codex", label: "Codex" },
    ProviderDescriptor { id: "antigravity", label: "Antigravity" },
    ProviderDescriptor { id: "cursor", label: "Cursor" },
    ProviderDescriptor { id: "copilot", label: "GitHub Copilot" },
    ProviderDescriptor { id: "deepseek", label: "DeepSeek" },
    ProviderDescriptor { id: "minimax", label: "MiniMax" },
    ProviderDescriptor { id: "kimi", label: "Kimi" },
    ProviderDescriptor { id: "zai", label: "Z.ai / GLM" },
    ProviderDescriptor { id: "openrouter", label: "OpenRouter" },
    ProviderDescriptor { id: "ollama", label: "Ollama" },
    ProviderDescriptor { id: "thirdparty", label: "第三方中转 API" },
];

pub(crate) fn default_console_url_for(id: &str) -> Option<String> {
    let raw = match id.trim().to_ascii_lowercase().as_str() {
        "deepseek" => "https://platform.deepseek.com/usage",
        "minimax" => "https://platform.minimaxi.com/user-center/payment/balance",
        "zai" => "https://open.bigmodel.cn/usercenter/proj-mgmt/apikeys",
        "kimi" => "https://platform.moonshot.cn/console/account",
        "openrouter" => "https://openrouter.ai/settings/credits",
        "claude" => "https://claude.ai/settings/usage",
        "codex" => "https://chatgpt.com/codex/settings/usage",
        "cursor" => "https://cursor.com/dashboard",
        "copilot" => "https://github.com/settings/copilot",
        "siliconflow" => "https://cloud.siliconflow.cn/account/ak",
        _ => return None,
    };
    Some(raw.to_string())
}

pub fn default_unconfigured_limits() -> Vec<LimitProviderStatus> {
    PROVIDERS.iter().map(|p| unconfigured(p.id, p.label)).collect()
}

fn now_unix_secs() -> i64 {
    crate::infra::time::now_unix_secs() as i64
}

pub fn format_reset_countdown(reset_at_unix: Option<i64>, now_secs: i64) -> String {
    let Some(target) = reset_at_unix else {
        return String::new();
    };
    let diff = target - now_secs;
    if diff <= 60 {
        return "即将重置".to_string();
    }
    let days = diff / 86400;
    let hours = (diff % 86400) / 3600;
    let mins = (diff % 3600) / 60;
    if days > 0 {
        format!("{}d {}h 后重置", days, hours)
    } else if hours > 0 {
        format!("{}h {}m 后重置", hours, mins)
    } else {
        format!("{}m 后重置", mins)
    }
}

fn estimate_burn_rate_per_hour(
    used_percent: f64,
    reset_at_unix: Option<i64>,
    window_secs: Option<i64>,
    now_secs: i64,
) -> Option<f64> {
    let (reset, span) = (reset_at_unix?, window_secs?);
    if span <= 0 || used_percent <= 0.0 {
        return None;
    }
    let start = reset - span;
    let elapsed = now_secs - start;
    if elapsed < 60 || (elapsed < 300 && used_percent < 2.0) {
        return None;
    }
    let hours = elapsed as f64 / 3600.0;
    let rate = used_percent / hours;
    if rate.is_finite() && rate > 0.0 {
        Some((rate * 10.0).round() / 10.0)
    } else {
        None
    }
}

fn parse_timestamp_to_unix_secs(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    if let Some(n) = v.as_i64() {
        if n <= 0 {
            return None;
        }
        return Some(if n > 20_000_000_000 { n / 1000 } else { n });
    }
    if let Some(f) = v.as_f64() {
        if !f.is_finite() || f <= 0.0 {
            return None;
        }
        let n = f as i64;
        return Some(if n > 20_000_000_000 { n / 1000 } else { n });
    }
    let s = v.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<i64>() {
        if n > 0 {
            return Some(if n > 20_000_000_000 { n / 1000 } else { n });
        }
    }
    parse_iso8601_utc_secs(s)
}

/// Parses ISO-8601 UTC / offset timestamps like `2026-11-28T15:30:00Z` or `+08:00`.
pub fn parse_iso8601_utc_secs(s: &str) -> Option<i64> {
    let raw = s.trim();
    if raw.len() < 10 {
        return None;
    }
    let y: i64 = raw.get(0..4)?.parse().ok()?;
    let mo: u32 = raw.get(5..7)?.parse().ok()?;
    let d: u32 = raw.get(8..10)?.parse().ok()?;
    let days = crate::token_stats::days_from_civil(y, mo, d);
    if raw.len() == 10 {
        return Some(days * 86400);
    }
    let rest = raw.get(11..)?;
    let hh: i64 = rest.get(0..2)?.parse().ok()?;
    let mm: i64 = rest.get(3..5)?.parse().ok()?;
    let mut after_hm = rest.get(5..).unwrap_or("");
    let ss: i64 = if after_hm.starts_with(':') {
        let s_val = after_hm.get(1..3).and_then(|x| x.parse().ok()).unwrap_or(0);
        after_hm = after_hm.get(3..).unwrap_or("");
        s_val
    } else {
        0
    };
    let mut tz_offset_secs: i64 = 0;
    if let Some(tz_pos) = after_hm.find(['+', '-']) {
        let tz = &after_hm[tz_pos..];
        let sign = if tz.starts_with('-') { -1 } else { 1 };
        let digits: String = tz[1..].chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() >= 2 {
            let th: i64 = digits[0..2].parse().unwrap_or(0);
            let tm: i64 = digits.get(2..4).and_then(|x| x.parse().ok()).unwrap_or(0);
            tz_offset_secs = sign * (th * 3600 + tm * 60);
        }
    }
    Some(days * 86400 + hh * 3600 + mm * 60 + ss - tz_offset_secs)
}

fn num_f64(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    if let Some(f) = v.as_f64() {
        return f.is_finite().then_some(f);
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<f64>().ok().filter(|f| f.is_finite());
    }
    None
}


fn env_nonempty(keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Ok(v) = std::env::var(k) {
            let trimmed = v.trim().trim_matches(['"', '\'']);
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn resolve_stored_or_env(
    provider_id: &str,
    env_keys: &[&str],
    stored: &HashMap<String, StoredLimitCredential>,
) -> Option<(String, Option<String>, String)> {
    if let Some(c) = stored.get(provider_id) {
        let sec = c.secret.trim();
        if !sec.is_empty() {
            return Some((sec.to_string(), c.base_url.clone(), c.source.clone()));
        }
    }
    if let Some(sec) = env_nonempty(env_keys) {
        return Some((sec, None, "local_auto".to_string()));
    }
    None
}

fn make_window(
    label: &str,
    used_percent: f64,
    reset_at_unix: Option<i64>,
    window_secs: Option<i64>,
    balance_text: Option<String>,
) -> LimitWindowItem {
    let used = used_percent.clamp(0.0, 100.0);
    let rem = (100.0 - used).clamp(0.0, 100.0);
    let now_s = now_unix_secs();
    LimitWindowItem {
        label: label.to_string(),
        used_percent: (used * 10.0).round() / 10.0,
        remaining_percent: (rem * 10.0).round() / 10.0,
        reset_at_unix,
        reset_text: format_reset_countdown(reset_at_unix, now_s),
        balance_text,
        burn_rate_per_hour: estimate_burn_rate_per_hour(used, reset_at_unix, window_secs, now_s),
    }
}

fn fallback_with_cache(
    fresh: LimitProviderStatus,
    previous: Option<&LimitProviderStatus>,
) -> LimitProviderStatus {
    if fresh.status == "error" {
        if let Some(prev) = previous {
            if (prev.status == "ok" || prev.status == "cached") && !prev.windows.is_empty() {
                return LimitProviderStatus {
                    id: fresh.id,
                    label: fresh.label,
                    status: "cached".to_string(),
                    plan_label: prev.plan_label.clone(),
                    windows: prev.windows.clone(),
                    error_message: fresh.error_message,
                    updated_at_ms: prev.updated_at_ms,
                    has_credential: fresh.has_credential,
                    credential_source: fresh.credential_source,
                    unavailable_reason: prev.unavailable_reason.clone(),
                    billing_mode: prev.billing_mode.clone(),
                    native_balance: prev.native_balance,
                    native_currency: prev.native_currency.clone(),
                    console_url: fresh.console_url.or_else(|| prev.console_url.clone()),
                    cred_fingerprint: fresh.cred_fingerprint.or_else(|| prev.cred_fingerprint.clone()),
                };
            }
        }
    }
    fresh
}

fn key_fingerprint(raw: &str) -> String {
    let hex = crate::crypto_util::sha256_hex(raw.trim().as_bytes());
    hex[..16].to_string()
}

fn cred_fingerprint_for(key: &str, base_url: Option<&str>) -> String {
    let mut h = crate::crypto_util::sha256_context();
    h.update(key.trim().as_bytes());
    h.update(b"\0");
    h.update(
        base_url
            .unwrap_or("")
            .trim()
            .trim_end_matches('/')
            .to_ascii_lowercase()
            .as_bytes(),
    );
    let hex = crate::crypto_util::hex_encode(h.finish().as_ref());
    hex[..16].to_string()
}

fn extract_host_from_url(url: &str) -> String {
    reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
        .unwrap_or_default()
}

fn normalize_provider_base_url(raw: Option<&str>, default_base: &str) -> String {
    let mut u = raw.unwrap_or("").trim().trim_end_matches('/');
    if let Some(stripped) = u.strip_suffix("/v1").or_else(|| u.strip_suffix("/V1")) {
        u = stripped.trim_end_matches('/');
    }
    if u.starts_with("http://") || u.starts_with("https://") {
        u.to_string()
    } else {
        default_base.to_string()
    }
}

fn unavailable_dsh_status(
    id: &str,
    label: &str,
    has_credential: bool,
    reason: &str,
) -> LimitProviderStatus {
    let mut st = make_status(id, label, "unavailable", has_credential, "local_auto".into(), "unknown");
    st.unavailable_reason = Some(reason.to_string());
    st
}

pub fn sort_limits_soonest_first(limits: &mut [LimitProviderStatus], usd_to_cny: f64) {
    let fx = if usd_to_cny.is_finite() && usd_to_cny > 0.1 {
        usd_to_cny
    } else {
        7.20
    };
    let now_s = now_unix_secs();
    let key_for = |lim: &LimitProviderStatus| -> (u8, f64) {
        if lim.status == "unconfigured" {
            return (6, 0.0);
        }
        if lim.status == "unavailable" || lim.unavailable_reason.is_some() {
            return (5, 0.0);
        }
        if lim.status == "error" {
            return (4, 0.0);
        }
        if lim.billing_mode == "unlimited" {
            return (3, 0.0);
        }

        // Tier 0: Exhausted
        let bal_exhausted = lim.native_balance.is_some_and(|b| b <= 0.0);
        let win_exhausted = lim.windows.iter().any(|w| {
            w.remaining_percent <= 0.0
                && !w.balance_text.as_deref().is_some_and(|t| t.contains("无限"))
        });
        if bal_exhausted || win_exhausted {
            return (0, 0.0);
        }

        // Tier 1: Imminent burn-rate ETA that will actually exhaust before reset
        // (high-remaining or post-reset ETAs fall through to Tier 2 so they don't
        // outrank low-remaining pay-as-you-go channels lacking burn-rate telemetry).
        let min_eta = lim
            .windows
            .iter()
            .filter_map(|w| {
                let rate = w.burn_rate_per_hour?;
                if rate > 0.0 && w.remaining_percent > 0.0 {
                    let eta_hours = w.remaining_percent / rate;
                    let exhausts_before_reset = match w.reset_at_unix {
                        Some(reset_s) if reset_s > now_s => {
                            eta_hours <= ((reset_s - now_s) as f64) / 3600.0
                        }
                        Some(_) => false,
                        None => true,
                    };
                    (exhausts_before_reset && eta_hours <= 24.0 && w.remaining_percent <= 50.0)
                        .then_some(eta_hours)
                } else {
                    None
                }
            })
            .reduce(f64::min);
        if let Some(eta) = min_eta {
            return (1, eta);
        }

        // Tier 2: Low balance / low remaining percentage urgency
        let min_win_rem = lim
            .windows
            .iter()
            .map(|w| w.remaining_percent.clamp(0.0, 100.0))
            .reduce(f64::min);
        let bal_urgency = if lim.billing_mode == "payg" {
            lim.native_balance.map(|bal| {
                let bal_cny = if lim
                    .native_currency
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case("USD"))
                {
                    bal * fx
                } else {
                    bal
                };
                (bal_cny * 5.0).clamp(0.01, 99.9)
            })
        } else {
            None
        };
        let score = match (min_win_rem, bal_urgency) {
            (Some(w), Some(b)) => {
                if lim.billing_mode == "payg" && (w - 100.0).abs() < 0.01 {
                    b
                } else {
                    w.min(b)
                }
            }
            (Some(w), None) => w,
            (None, Some(b)) => b,
            (None, None) => 100.0,
        };
        (2, score)
    };

    limits.sort_by(|a, b| {
        let ka = key_for(a);
        let kb = key_for(b);
        ka.0.cmp(&kb.0)
            .then_with(|| ka.1.total_cmp(&kb.1))
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub async fn refresh_all_limits(
    stored: &HashMap<String, StoredLimitCredential>,
    previous: &[LimitProviderStatus],
    target_provider: Option<&str>,
    enabled_providers: &[String],
    proxy_mode: &crate::config::ProxyMode,
) -> Vec<LimitProviderStatus> {
    refresh_all_limits_with_options(
        stored,
        previous,
        target_provider,
        enabled_providers,
        proxy_mode,
        true,
    )
    .await
}

fn is_builtin_target_local_or_loopback(
    id: &str,
    stored: &HashMap<String, StoredLimitCredential>,
) -> bool {
    if id == "antigravity" {
        return true;
    }
    if id == "ollama" {
        let has_cloud_cookie = resolve_stored_or_env(
            "ollama",
            &["OLLAMA_COOKIE", "TOKEN_MONITOR_OLLAMA_COOKIE"],
            stored,
        )
        .map(|(_, base, _)| !base.as_deref().is_some_and(is_loopback_url))
        .unwrap_or(false);
        return !has_cloud_cookie;
    }
    if stored
        .get(id)
        .and_then(|c| c.base_url.as_deref())
        .is_some_and(is_loopback_url)
    {
        return true;
    }
    let env_base = match id {
        "deepseek" => env_nonempty(&["DEEPSEEK_BASE_URL", "DEEPSEEK_API_BASE"]),
        "openrouter" => env_nonempty(&["OPENROUTER_BASE_URL", "TOKEN_MONITOR_OPENROUTER_BASE_URL"]),
        "thirdparty" => env_nonempty(&["TOKEN_MONITOR_NEWAPI_BASE_URL"]),
        "zai" => env_nonempty(&["ZAI_API_BASE_URL", "ZCODE_API_BASE_URL"]),
        _ => None,
    };
    env_base.as_deref().is_some_and(is_loopback_url)
}

/// 四模式代理枚举标识（携带至结构化探测错误分类，确保 `Direct`/`Custom`/`System`/`Auto` 严格区分）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeProxyModeKind {
    Direct,
    Custom,
    System,
    Auto,
}

impl ProbeProxyModeKind {
    pub fn from_proxy_mode(mode: &ProxyMode) -> Self {
        match mode {
            ProxyMode::Direct => Self::Direct,
            ProxyMode::Custom(_) => Self::Custom,
            ProxyMode::System => Self::System,
            ProxyMode::Auto => Self::Auto,
        }
    }

    pub fn infer_from_plan(plan: &ProbeProxyPlan) -> Self {
        match plan {
            ProbeProxyPlan::DirectOnly => Self::Direct,
            ProbeProxyPlan::ProxyStrict { .. } => Self::Custom,
            ProbeProxyPlan::ProxyWithRestrictedAutoFallback { .. } => Self::Auto,
            ProbeProxyPlan::BlockedExternal(err) => match err {
                crate::infra::http::ProxyConfigError::EmptyCustomProxy
                | crate::infra::http::ProxyConfigError::InvalidCustomProxy(_) => Self::Custom,
                crate::infra::http::ProxyConfigError::SystemProxyNotConfigured
                | crate::infra::http::ProxyConfigError::SystemProxyDetectFailed(_)
                | crate::infra::http::ProxyConfigError::InvalidSystemProxy(_) => Self::System,
            },
        }
    }
}

/// 探测传输阶段分类（严禁靠中英文错误文案子串猜测，未知阶段一律 fail-closed 不补发）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeTransportStage {
    /// 代理策略阻断或客户端构造失败（未发起外部连接）
    BlockedByPolicy,
    /// 连接代理服务器 TCP 握手阶段即失败（请求尚未发出任何字节）
    ProxyPreSendConnect,
    /// 连接或读写超时（阶段未知，请求可能已发出，严禁补发）
    Timeout,
    /// 已连上代理或已发出请求字节，但尚未收到完整响应头
    RequestDispatched,
    /// 已收到 HTTP 状态码响应
    HttpResponse,
    /// 收到响应头后读取或解析 JSON 失败
    ResponseBodyOrParse,
    /// 安全护栏、SSRF 或权限拦截
    SecurityOrValidation,
    /// 未知或未观测传输阶段（一律禁止直连补发）
    Unknown,
}

/// M8 结构化探测错误分类（携带传输阶段、请求方法、是否已发、状态码与代理模式）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredProbeErrorClassification {
    pub stage: ProbeTransportStage,
    pub http_method: String,
    pub request_sent: bool,
    pub status_code: Option<u16>,
    pub proxy_mode: ProbeProxyModeKind,
    pub target_is_loopback: bool,
}

impl StructuredProbeErrorClassification {
    pub fn to_probe_failure_kind(&self) -> ProbeFailureKind {
        if self.request_sent {
            if let Some(code) = self.status_code {
                return ProbeFailureKind::HttpStatus(code);
            }
            return match self.stage {
                ProbeTransportStage::Timeout => ProbeFailureKind::AmbiguousTimeout,
                ProbeTransportStage::ResponseBodyOrParse => ProbeFailureKind::PostResponseOrParse,
                ProbeTransportStage::SecurityOrValidation => ProbeFailureKind::SecurityOrValidation,
                _ => ProbeFailureKind::AmbiguousTransport,
            };
        }
        if let Some(code) = self.status_code {
            return ProbeFailureKind::HttpStatus(code);
        }
        match self.stage {
            ProbeTransportStage::ProxyPreSendConnect => ProbeFailureKind::ProxyPreSendConnect,
            ProbeTransportStage::Timeout => ProbeFailureKind::AmbiguousTimeout,
            ProbeTransportStage::HttpResponse => ProbeFailureKind::AmbiguousTransport,
            ProbeTransportStage::ResponseBodyOrParse => ProbeFailureKind::PostResponseOrParse,
            ProbeTransportStage::SecurityOrValidation => ProbeFailureKind::SecurityOrValidation,
            ProbeTransportStage::BlockedByPolicy => ProbeFailureKind::ProxyBlockedOrBuild,
            ProbeTransportStage::RequestDispatched | ProbeTransportStage::Unknown => {
                ProbeFailureKind::AmbiguousTransport
            }
        }
    }

    pub fn allows_restricted_auto_direct_fallback(&self, plan: &ProbeProxyPlan) -> bool {
        if self.proxy_mode != ProbeProxyModeKind::Auto {
            return false;
        }
        if self.target_is_loopback || self.request_sent || self.status_code.is_some() {
            return false;
        }
        if self.stage != ProbeTransportStage::ProxyPreSendConnect {
            return false;
        }
        if !is_idempotent_readonly_probe_method(&self.http_method) {
            return false;
        }
        should_allow_auto_direct_fallback(
            plan,
            self.target_is_loopback,
            &self.http_method,
            self.to_probe_failure_kind(),
        )
    }
}

#[derive(Debug, Clone)]
struct WitnessTelemetry {
    attempts: usize,
    any_proxy_connected: bool,
    any_request_sent: bool,
    any_timeout: bool,
    observed_method: Option<String>,
    saw_non_readonly_method: bool,
    last_status_code: Option<u16>,
    stage: ProbeTransportStage,
}

impl Default for WitnessTelemetry {
    fn default() -> Self {
        Self {
            attempts: 0,
            any_proxy_connected: false,
            any_request_sent: false,
            any_timeout: false,
            observed_method: None,
            saw_non_readonly_method: false,
            last_status_code: None,
            stage: ProbeTransportStage::Unknown,
        }
    }
}

fn parse_http_request_method(buf: &[u8]) -> Option<String> {
    let line_end = buf.iter().position(|&b| b == b'\r' || b == b'\n').unwrap_or(buf.len());
    let first_line = std::str::from_utf8(&buf[..line_end]).ok()?.trim();
    let method = first_line.split_whitespace().next()?.trim();
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some(method.to_string())
}

fn parse_http_response_status(buf: &[u8]) -> Option<u16> {
    let line_end = buf.iter().position(|&b| b == b'\r' || b == b'\n').unwrap_or(buf.len());
    let first_line = std::str::from_utf8(&buf[..line_end]).ok()?.trim();
    if !first_line.starts_with("HTTP/1.") {
        return None;
    }
    let code_str = first_line.split_whitespace().nth(1)?;
    code_str.parse::<u16>().ok()
}

/// 本地回环传输阶段见证器：仅在 `Auto` 模式首发代理探测时就地观测真实套接字握手与字节发送状态，
/// 彻底消除对 `LimitProviderStatus.error_message` 中英文文案的脆弱子串匹配。
struct ProxyAttemptWitness {
    proxy_pair: (reqwest::Client, reqwest::Client),
    telemetry: Arc<StdMutex<WitnessTelemetry>>,
    accept_task: JoinHandle<()>,
}

impl Drop for ProxyAttemptWitness {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

impl ProxyAttemptWitness {
    async fn start(upstream_proxy_url: &str) -> Option<Self> {
        let parsed = reqwest::Url::parse(upstream_proxy_url.trim()).ok()?;
        let scheme = parsed.scheme().to_ascii_lowercase();
        // TLS-to-proxy (`https://`) cannot terminate on 127.0.0.1 without cert mismatch -> fail-closed (`None` => `Unknown`).
        if !matches!(scheme.as_str(), "http" | "socks5" | "socks5h" | "socks4") {
            return None;
        }
        let host = parsed
            .host_str()?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let port = parsed.port_or_known_default()?;
        let is_http_proxy = scheme == "http";

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.ok()?;
        let local_addr = listener.local_addr().ok()?;
        let mut witness_url = parsed.clone();
        let _ = witness_url.set_host(Some("127.0.0.1"));
        let _ = witness_url.set_port(Some(local_addr.port()));

        let proxy_pair = build_strict_probe_client_pair(Some(witness_url.as_str())).ok()?;
        let telemetry = Arc::new(StdMutex::new(WitnessTelemetry::default()));
        let tel_bg = Arc::clone(&telemetry);

        let accept_task = tokio::spawn(async move {
            while let Ok((mut local_sock, _)) = listener.accept().await {
                let tel_conn = Arc::clone(&tel_bg);
                let up_host = host.clone();
                tokio::spawn(async move {
                    {
                        let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                        g.attempts = g.attempts.saturating_add(1);
                    }
                    let connect_res = tokio::time::timeout(
                        Duration::from_secs(5),
                        tokio::net::TcpStream::connect((up_host.as_str(), port)),
                    )
                    .await;

                    let mut proxy_sock = match connect_res {
                        Err(_) => {
                            let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                            g.any_timeout = true;
                            g.stage = ProbeTransportStage::Timeout;
                            return;
                        }
                        Ok(Err(io_err)) => {
                            let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                            if io_err.kind() == std::io::ErrorKind::TimedOut {
                                g.any_timeout = true;
                                g.stage = ProbeTransportStage::Timeout;
                            } else if io_err.kind() == std::io::ErrorKind::PermissionDenied {
                                g.stage = ProbeTransportStage::SecurityOrValidation;
                            } else if !g.any_proxy_connected
                                && !g.any_request_sent
                                && !g.any_timeout
                                && g.stage != ProbeTransportStage::SecurityOrValidation
                            {
                                g.stage = ProbeTransportStage::ProxyPreSendConnect;
                            }
                            return;
                        }
                        Ok(Ok(s)) => s,
                    };

                    {
                        let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                        g.any_proxy_connected = true;
                        g.stage = ProbeTransportStage::RequestDispatched;
                    }

                    let mut first_req = [0u8; 4096];
                    let n_req = match tokio::time::timeout(
                        Duration::from_secs(6),
                        local_sock.read(&mut first_req),
                    )
                    .await
                    {
                        Ok(Ok(0)) | Ok(Err(_)) => return,
                        Err(_) => {
                            let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                            g.any_timeout = true;
                            g.stage = ProbeTransportStage::Timeout;
                            return;
                        }
                        Ok(Ok(n)) => n,
                    };

                    if is_http_proxy {
                        if let Some(m) = parse_http_request_method(&first_req[..n_req]) {
                            let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                            if m != "GET" && m != "CONNECT" {
                                g.saw_non_readonly_method = true;
                                g.observed_method = Some(m);
                            } else if g.observed_method.is_none() {
                                g.observed_method = Some("GET".to_string());
                            }
                        }
                    }

                    {
                        let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                        g.any_request_sent = true;
                        g.stage = ProbeTransportStage::RequestDispatched;
                    }

                    if proxy_sock.write_all(&first_req[..n_req]).await.is_err() {
                        return;
                    }

                    let mut first_resp = [0u8; 4096];
                    match tokio::time::timeout(
                        http::LIMIT_TIMEOUT,
                        proxy_sock.read(&mut first_resp),
                    )
                    .await
                    {
                        Ok(Ok(n_resp)) if n_resp > 0 => {
                            if is_http_proxy {
                                if let Some(code) = parse_http_response_status(&first_resp[..n_resp]) {
                                    let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                                    g.last_status_code = Some(code);
                                    g.stage = ProbeTransportStage::HttpResponse;
                                }
                            }
                            if local_sock.write_all(&first_resp[..n_resp]).await.is_err() {
                                return;
                            }
                            let _ = tokio::io::copy_bidirectional(&mut local_sock, &mut proxy_sock)
                                .await;
                        }
                        Ok(Ok(_)) | Ok(Err(_)) => {}
                        Err(_) => {
                            let mut g = tel_conn.lock().unwrap_or_else(|p| p.into_inner());
                            g.any_timeout = true;
                            g.stage = ProbeTransportStage::Timeout;
                        }
                    }
                });
            }
        });

        Some(Self {
            proxy_pair,
            telemetry,
            accept_task,
        })
    }

    fn classify(
        &self,
        default_method: &str,
        proxy_mode: ProbeProxyModeKind,
        target_is_loopback: bool,
        fresh: &LimitProviderStatus,
    ) -> StructuredProbeErrorClassification {
        let snap = self
            .telemetry
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        let http_method = if snap.saw_non_readonly_method {
            snap.observed_method
                .unwrap_or_else(|| "UNKNOWN".to_string())
        } else {
            snap.observed_method
                .unwrap_or_else(|| default_method.to_string())
        };

        let request_sent = snap.any_request_sent || snap.any_proxy_connected;
        let stage = if snap.attempts == 0 {
            ProbeTransportStage::Unknown
        } else if snap.any_timeout {
            ProbeTransportStage::Timeout
        } else if let Some(code) = snap.last_status_code {
            if (200..300).contains(&code) && fresh.status == "error" {
                ProbeTransportStage::ResponseBodyOrParse
            } else {
                ProbeTransportStage::HttpResponse
            }
        } else if request_sent {
            ProbeTransportStage::RequestDispatched
        } else {
            snap.stage
        };

        StructuredProbeErrorClassification {
            stage,
            http_method,
            request_sent,
            status_code: snap.last_status_code,
            proxy_mode,
            target_is_loopback,
        }
    }
}

#[cfg(test)]
fn should_retry_direct_for_provider(
    id: &str,
    has_proxy: bool,
    fresh_status: &str,
    stored: &HashMap<String, StoredLimitCredential>,
) -> bool {
    if !has_proxy || fresh_status != "error" {
        return false;
    }
    !is_builtin_target_local_or_loopback(id, stored)
}

fn detect_external_builtin_cred_source(
    id: &str,
    stored: &HashMap<String, StoredLimitCredential>,
) -> Option<String> {
    let check_file_nonempty = |p: Option<std::path::PathBuf>| -> bool {
        p.filter(|f| f.is_file())
            .and_then(|f| std::fs::metadata(f).ok())
            .is_some_and(|m| m.len() > 2)
    };
    match id {
        "deepseek" => resolve_stored_or_env("deepseek", &["DEEPSEEK_API_KEY", "DEEPSEEK_KEY"], stored)
            .map(|(_, _, s)| s),
        "minimax" => resolve_stored_or_env("minimax", &["MINIMAX_CODING_API_KEY"], stored)
            .map(|(_, _, s)| s),
        "kimi" => resolve_stored_or_env("kimi", &["KIMI_CODE_API_KEY", "KIMI_AUTH_TOKEN"], stored)
            .map(|(_, _, s)| s),
        "openrouter" => resolve_stored_or_env(
            "openrouter",
            &["TOKEN_MONITOR_OPENROUTER_API_KEY", "OPENROUTER_API_KEY"],
            stored,
        )
        .map(|(_, _, s)| s),
        "copilot" => resolve_stored_or_env(
            "copilot",
            &["COPILOT_API_TOKEN", "GITHUB_COPILOT_TOKEN"],
            stored,
        )
        .map(|(_, _, s)| s),
        "thirdparty" => {
            resolve_stored_or_env("thirdparty", &["TOKEN_MONITOR_NEWAPI_API_KEY"], stored)
                .map(|(_, _, s)| s)
        }
        "ollama" => resolve_stored_or_env(
            "ollama",
            &["OLLAMA_COOKIE", "TOKEN_MONITOR_OLLAMA_COOKIE"],
            stored,
        )
        .map(|(_, _, s)| s),
        "claude" => {
            if let Some((_, _, s)) =
                resolve_stored_or_env("claude", &["CLAUDE_CODE_OAUTH_TOKEN"], stored)
            {
                return Some(s);
            }
            let p = env_nonempty(&["CLAUDE_CONFIG_DIR"])
                .map(std::path::PathBuf::from)
                .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
                .map(|d| d.join(".credentials.json"));
            check_file_nonempty(p).then(|| "local_auto".to_string())
        }
        "codex" => {
            if let Some((_, _, s)) = resolve_stored_or_env("codex", &[], stored) {
                return Some(s);
            }
            let p = env_nonempty(&["CODEX_HOME"])
                .map(std::path::PathBuf::from)
                .or_else(|| dirs::home_dir().map(|h| h.join(".codex")))
                .map(|d| d.join("auth.json"));
            check_file_nonempty(p).then(|| "local_auto".to_string())
        }
        "cursor" => {
            if let Some((_, _, s)) =
                resolve_stored_or_env("cursor", &["CURSOR_SESSION_TOKEN"], stored)
            {
                return Some(s);
            }
            let p = env_nonempty(&["XDG_CONFIG_HOME"])
                .map(std::path::PathBuf::from)
                .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
                .map(|d| d.join("tokscale").join("cursor-credentials.json"));
            check_file_nonempty(p).then(|| "local_auto".to_string())
        }
        "zai" => {
            if let Some((_, _, s)) = resolve_stored_or_env(
                "zai",
                &["ZAI_API_KEY", "Z_AI_API_KEY", "GLM_API_KEY", "ZHIPU_API_KEY"],
                stored,
            ) {
                return Some(s);
            }
            let disc = crate::monitor::zcode_discovery::discover_zcode_connection();
            (disc.entitled && disc.credential_token.is_some()).then(|| "local_auto".to_string())
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DshProbeTarget {
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub is_local: bool,
    pub has_key: bool,
    pub raw_key: String,
}

fn build_strict_probe_client_pair(
    proxy_url: Option<&str>,
) -> Result<(reqwest::Client, reqwest::Client), String> {
    let _ = (build_http_client, build_short_http_client);
    let cli = build_probe_http_client(proxy_url, Duration::from_secs(6), http::LIMIT_TIMEOUT)?;
    let short_cli =
        build_probe_http_client(proxy_url, Duration::from_secs(2), Duration::from_secs(3))?;
    Ok((cli, short_cli))
}

async fn run_dsh_target_with_proxy_plan(
    target: DshProbeTarget,
    proxy_plan: &ProbeProxyPlan,
    proxy_mode: ProbeProxyModeKind,
    proxy_pair: Option<&Result<(reqwest::Client, reqwest::Client), String>>,
    direct_pair: &Result<(reqwest::Client, reqwest::Client), String>,
    prev_opt: Option<LimitProviderStatus>,
) -> LimitProviderStatus {
    let is_loopback = target.is_local || is_loopback_url(&target.base_url);
    if !target.has_key || crate::fingerprint::is_placeholder_local_key(&target.raw_key) {
        return unavailable_dsh_status(&target.id, &target.label, target.has_key, "这个渠道暂时查不到余额");
    }
    let host = extract_host_from_url(&target.base_url);
    if host.is_empty()
        || matches!(
            host.as_str(),
            "api.openai.com"
                | "api.anthropic.com"
                | "generativelanguage.googleapis.com"
                | "aiplatform.googleapis.com"
                | "api.x.ai"
                | "api.groq.com"
                | "api.mistral.ai"
        )
    {
        return unavailable_dsh_status(&target.id, &target.label, true, "这个渠道暂时查不到余额");
    }

    if is_loopback {
        let fresh = match direct_pair {
            Ok((d_cli, s_d_cli)) => {
                probe_dsh_endpoint(
                    d_cli,
                    s_d_cli,
                    &target.id,
                    &target.label,
                    &target.base_url,
                    target.is_local,
                    target.has_key,
                    &target.raw_key,
                )
                .await
            }
            Err(e) => error_status(&target.id, &target.label, "local_auto".into(), e.clone()),
        };
        return fallback_with_cache(fresh, prev_opt.as_ref());
    }

    let fresh = match proxy_plan {
        ProbeProxyPlan::BlockedExternal(cfg_err) => error_status(
            &target.id,
            &target.label,
            "local_auto".into(),
            cfg_err.user_message(),
        ),
        ProbeProxyPlan::DirectOnly => match direct_pair {
            Ok((d_cli, s_d_cli)) => {
                probe_dsh_endpoint(
                    d_cli,
                    s_d_cli,
                    &target.id,
                    &target.label,
                    &target.base_url,
                    target.is_local,
                    target.has_key,
                    &target.raw_key,
                )
                .await
            }
            Err(e) => error_status(&target.id, &target.label, "local_auto".into(), e.clone()),
        },
        ProbeProxyPlan::ProxyStrict { .. } => match proxy_pair {
            Some(Ok((cli, s_cli))) => {
                probe_dsh_endpoint(
                    cli,
                    s_cli,
                    &target.id,
                    &target.label,
                    &target.base_url,
                    target.is_local,
                    target.has_key,
                    &target.raw_key,
                )
                .await
            }
            Some(Err(e)) => error_status(&target.id, &target.label, "local_auto".into(), e.clone()),
            None => error_status(
                &target.id,
                &target.label,
                "local_auto".into(),
                "代理探测客户端未初始化".into(),
            ),
        },
        ProbeProxyPlan::ProxyWithRestrictedAutoFallback { ref proxy_url } => {
            match ProxyAttemptWitness::start(proxy_url).await {
                Some(witness) => {
                    let (ref w_cli, ref w_short) = witness.proxy_pair;
                    let primary = probe_dsh_endpoint(
                        w_cli,
                        w_short,
                        &target.id,
                        &target.label,
                        &target.base_url,
                        target.is_local,
                        target.has_key,
                        &target.raw_key,
                    )
                    .await;
                    let cls = witness.classify("GET", proxy_mode, is_loopback, &primary);
                    if primary.status == "error"
                        && cls.allows_restricted_auto_direct_fallback(proxy_plan)
                    {
                        if let Ok((d_cli, s_d_cli)) = direct_pair {
                            probe_dsh_endpoint(
                                d_cli,
                                s_d_cli,
                                &target.id,
                                &target.label,
                                &target.base_url,
                                target.is_local,
                                target.has_key,
                                &target.raw_key,
                            )
                            .await
                        } else {
                            primary
                        }
                    } else {
                        primary
                    }
                }
                None => match proxy_pair {
                    Some(Ok((cli, s_cli))) => {
                        // Witness unavailable (e.g. TLS-to-proxy): stage is Unknown -> fail-closed, never fallback to direct!
                        probe_dsh_endpoint(
                            cli,
                            s_cli,
                            &target.id,
                            &target.label,
                            &target.base_url,
                            target.is_local,
                            target.has_key,
                            &target.raw_key,
                        )
                        .await
                    }
                    Some(Err(e)) => {
                        error_status(&target.id, &target.label, "local_auto".into(), e.clone())
                    }
                    None => error_status(
                        &target.id,
                        &target.label,
                        "local_auto".into(),
                        "代理探测客户端未初始化".into(),
                    ),
                },
            }
        }
    };
    fallback_with_cache(fresh, prev_opt.as_ref())
}

pub async fn refresh_all_limits_with_options(
    stored: &HashMap<String, StoredLimitCredential>,
    previous: &[LimitProviderStatus],
    target_provider: Option<&str>,
    enabled_providers: &[String],
    proxy_mode: &crate::config::ProxyMode,
    allow_cred_scan: bool,
) -> Vec<LimitProviderStatus> {
    refresh_all_limits_with_plans(
        stored,
        previous,
        target_provider,
        enabled_providers,
        proxy_mode,
        allow_cred_scan,
        &[],
        &[],
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn refresh_all_limits_with_plans(
    stored: &HashMap<String, StoredLimitCredential>,
    previous: &[LimitProviderStatus],
    target_provider: Option<&str>,
    enabled_providers: &[String],
    proxy_mode: &crate::config::ProxyMode,
    allow_cred_scan: bool,
    custom_plans: &[CustomApiPlanConfig],
    pushed_plans: &[LimitProviderStatus],
) -> Vec<LimitProviderStatus> {
    let proxy_plan = resolve_probe_proxy_plan_async(proxy_mode).await;
    let mode_kind = ProbeProxyModeKind::from_proxy_mode(proxy_mode);
    refresh_all_limits_with_proxy_plan_and_mode(
        stored,
        previous,
        target_provider,
        enabled_providers,
        &proxy_plan,
        mode_kind,
        allow_cred_scan,
        custom_plans,
        pushed_plans,
        None,
    )
    .await
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn refresh_all_limits_with_proxy_plan(
    stored: &HashMap<String, StoredLimitCredential>,
    previous: &[LimitProviderStatus],
    target_provider: Option<&str>,
    enabled_providers: &[String],
    proxy_plan: &ProbeProxyPlan,
    allow_cred_scan: bool,
    custom_plans: &[CustomApiPlanConfig],
    pushed_plans: &[LimitProviderStatus],
    injected_dsh_targets: Option<Vec<DshProbeTarget>>,
) -> Vec<LimitProviderStatus> {
    let mode_kind = ProbeProxyModeKind::infer_from_plan(proxy_plan);
    refresh_all_limits_with_proxy_plan_and_mode(
        stored,
        previous,
        target_provider,
        enabled_providers,
        proxy_plan,
        mode_kind,
        allow_cred_scan,
        custom_plans,
        pushed_plans,
        injected_dsh_targets,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn refresh_all_limits_with_proxy_plan_and_mode(
    stored: &HashMap<String, StoredLimitCredential>,
    previous: &[LimitProviderStatus],
    target_provider: Option<&str>,
    enabled_providers: &[String],
    proxy_plan: &ProbeProxyPlan,
    proxy_mode_kind: ProbeProxyModeKind,
    allow_cred_scan: bool,
    custom_plans: &[CustomApiPlanConfig],
    pushed_plans: &[LimitProviderStatus],
    injected_dsh_targets: Option<Vec<DshProbeTarget>>,
) -> Vec<LimitProviderStatus> {
    let direct_pair = build_strict_probe_client_pair(None);
    let proxy_pair = proxy_plan
        .active_proxy_url()
        .map(|px| build_strict_probe_client_pair(Some(px)));
    let prev_map: HashMap<&str, &LimitProviderStatus> =
        previous.iter().map(|p| (p.id.as_str(), p)).collect();
    let enabled_set: std::collections::HashSet<String> = enabled_providers
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut tasks = Vec::new();
    for desc in PROVIDERS {
        let should_run = match target_provider {
            Some(target) if !target.trim().is_empty() => desc.id == target.trim(),
            _ => enabled_set.is_empty() || enabled_set.contains(desc.id),
        };
        let p_plan = proxy_plan.clone();
        let p_mode = proxy_mode_kind;
        let p_pair = proxy_pair.clone();
        let d_pair = direct_pair.clone();
        let stored_clone = stored.clone();
        let prev_opt = prev_map.get(desc.id).copied().cloned();
        let id = desc.id;
        let label = desc.label;

        tasks.push(async move {
            if !should_run {
                if let Some(prev) = prev_opt {
                    return prev;
                }
                return unconfigured(id, label);
            }
            if !allow_cred_scan
                && !stored_clone.contains_key(id)
                && !matches!(id, "antigravity" | "ollama" | "thirdparty")
            {
                let mut uncfg = unconfigured(id, label);
                uncfg.error_message = Some(
                    "已保护隐私：请在设置「AI 监控与额度账号」开启自动查找，或手动填入连接密码".into(),
                );
                return uncfg;
            }

            let is_local_or_loopback = is_builtin_target_local_or_loopback(id, &stored_clone);
            if is_local_or_loopback {
                let fresh = match d_pair {
                    Ok((ref d_cli, ref s_d_cli)) => {
                        probe_single_provider(d_cli, s_d_cli, id, label, &stored_clone).await
                    }
                    Err(e) => error_status(id, label, "local_auto".into(), e),
                };
                return fallback_with_cache(fresh, prev_opt.as_ref());
            }

            let fresh = match p_plan {
                ProbeProxyPlan::BlockedExternal(ref cfg_err) => {
                    // Ollama 优先允许探测本机 127.0.0.1:11434 守护进程（本机回环例外），但绝不向 ollama.com 发外部请求
                    if id == "ollama" {
                        if let Ok((ref d_cli, _)) = d_pair {
                            let local_only = local::probe_ollama(d_cli, &HashMap::new()).await;
                            if local_only.status == "ok" {
                                return local_only;
                            }
                        }
                    }
                    let cred_src = tokio::task::spawn_blocking({
                        let st_check = stored_clone.clone();
                        move || detect_external_builtin_cred_source(id, &st_check)
                    })
                    .await
                    .ok()
                    .flatten();
                    match cred_src {
                        Some(src) => error_status(id, label, src, cfg_err.user_message()),
                        None => return unconfigured(id, label),
                    }
                }
                ProbeProxyPlan::DirectOnly => match d_pair {
                    Ok((ref d_cli, ref s_d_cli)) => {
                        probe_single_provider(d_cli, s_d_cli, id, label, &stored_clone).await
                    }
                    Err(e) => error_status(id, label, "none".into(), e),
                },
                ProbeProxyPlan::ProxyStrict { .. } => match p_pair {
                    Some(Ok((ref cli, ref s_cli))) => {
                        probe_single_provider(cli, s_cli, id, label, &stored_clone).await
                    }
                    Some(Err(e)) => error_status(id, label, "none".into(), e),
                    None => error_status(id, label, "none".into(), "代理客户端未初始化".into()),
                },
                ProbeProxyPlan::ProxyWithRestrictedAutoFallback { ref proxy_url } => {
                    match ProxyAttemptWitness::start(proxy_url).await {
                        Some(witness) => {
                            let (ref w_cli, ref w_short) = witness.proxy_pair;
                            let primary =
                                probe_single_provider(w_cli, w_short, id, label, &stored_clone)
                                    .await;
                            let cls =
                                witness.classify("GET", p_mode, is_local_or_loopback, &primary);
                            if primary.status == "error"
                                && cls.allows_restricted_auto_direct_fallback(&p_plan)
                            {
                                if let Ok((ref d_cli, ref s_d_cli)) = d_pair {
                                    probe_single_provider(d_cli, s_d_cli, id, label, &stored_clone)
                                        .await
                                } else {
                                    primary
                                }
                            } else {
                                primary
                            }
                        }
                        None => match p_pair {
                            Some(Ok((ref cli, ref s_cli))) => {
                                // Witness unavailable: stage is Unknown -> fail-closed, never fallback to direct!
                                probe_single_provider(cli, s_cli, id, label, &stored_clone).await
                            }
                            Some(Err(e)) => error_status(id, label, "none".into(), e),
                            None => error_status(id, label, "none".into(), "代理客户端未初始化".into()),
                        },
                    }
                }
            };
            fallback_with_cache(fresh, prev_opt.as_ref())
        });
    }

    let targeted = target_provider
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let want_dsh = allow_cred_scan
        && match targeted {
            Some(t) => t.starts_with("dsh-"),
            None => enabled_set.is_empty()
                || enabled_set.contains("dsh")
                || enabled_set.iter().any(|s| s.starts_with("dsh-")),
        };

    // Build seen_host_keys synchronously up front (in-memory/env only) so DSH probing
    // runs concurrently with built-in providers via tokio::join!.
    let seen_host_keys: HashSet<(String, String)> = if want_dsh {
        let mut keys = HashSet::new();
        if let Some((k, _, _)) =
            resolve_stored_or_env("deepseek", &["DEEPSEEK_API_KEY", "DEEPSEEK_KEY"], stored)
        {
            keys.insert(("api.deepseek.com".into(), key_fingerprint(&k)));
        }
        if let Some((k, _, _)) = resolve_stored_or_env(
            "openrouter",
            &["TOKEN_MONITOR_OPENROUTER_API_KEY", "OPENROUTER_API_KEY"],
            stored,
        ) {
            keys.insert(("openrouter.ai".into(), key_fingerprint(&k)));
        }
        if let Some((k, _, _)) =
            resolve_stored_or_env("minimax", &["MINIMAX_CODING_API_KEY"], stored)
        {
            keys.insert(("api.minimaxi.com".into(), key_fingerprint(&k)));
            keys.insert(("api.minimax.io".into(), key_fingerprint(&k)));
        }
        if let Some((k, _, _)) =
            resolve_stored_or_env("kimi", &["KIMI_CODE_API_KEY", "KIMI_AUTH_TOKEN"], stored)
        {
            keys.insert(("api.kimi.com".into(), key_fingerprint(&k)));
        }
        keys
    } else {
        HashSet::new()
    };

    let dsh_fut = async {
        if !want_dsh {
            return Vec::new();
        }
        let mut seen_host_keys = seen_host_keys;
        let raw_targets: Vec<DshProbeTarget> = match injected_dsh_targets {
            Some(list) => list,
            None => tokio::task::spawn_blocking(crate::fingerprint::discover_dsh_endpoints_for_limits)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|ep| {
                    let info = ep.info().clone();
                    let raw_key = ep.raw_key().trim().to_string();
                    DshProbeTarget {
                        id: info.id,
                        label: info.label,
                        base_url: info.base_url,
                        is_local: info.is_local,
                        has_key: info.has_key,
                        raw_key,
                    }
                })
                .collect(),
        };
        let mut dsh_tasks = Vec::new();
        for target in raw_targets {
            if target.id == "dsh-agy-link" {
                continue;
            }
            if let Some(t) = targeted {
                if target.id != t {
                    continue;
                }
            } else if !enabled_set.is_empty()
                && !enabled_set.contains(&target.id.to_ascii_lowercase())
                && !enabled_set.contains("dsh")
            {
                continue;
            }
            let host = extract_host_from_url(&target.base_url);
            if !target.raw_key.is_empty() && !host.is_empty() {
                if !seen_host_keys.insert((host, key_fingerprint(&target.raw_key))) {
                    continue;
                }
            }
            let p_plan = proxy_plan.clone();
            let p_mode = proxy_mode_kind;
            let p_pair = proxy_pair.clone();
            let d_pair = direct_pair.clone();
            let prev_opt = prev_map.get(target.id.as_str()).copied().cloned();
            dsh_tasks.push(async move {
                run_dsh_target_with_proxy_plan(
                    target,
                    &p_plan,
                    p_mode,
                    p_pair.as_ref(),
                    &d_pair,
                    prev_opt,
                )
                .await
            });
        }
        join_all(dsh_tasks).await
    };

    let pushed_map: HashMap<&str, &LimitProviderStatus> = pushed_plans
        .iter()
        .filter(|p| is_valid_plan_provider_id(&p.id))
        .map(|p| (p.id.as_str(), p))
        .collect();

    let non_push_custom_ids: HashSet<String> = custom_plans
        .iter()
        .filter(|p| {
            p.enabled
                && is_valid_plan_provider_id(&p.id)
                && !p.mode.eq_ignore_ascii_case("browser_push")
        })
        .map(|p| p.id.clone())
        .collect();

    let mut custom_tasks = Vec::new();
    let mut seen_custom_ids: HashSet<String> = HashSet::new();
    for plan in custom_plans {
        if !plan.enabled || !is_valid_plan_provider_id(&plan.id) {
            continue;
        }
        if !seen_custom_ids.insert(plan.id.clone()) {
            continue;
        }
        let should_run = match targeted {
            Some(t) => plan.id == t,
            None => {
                enabled_set.is_empty()
                    || enabled_set.contains(&plan.id.to_ascii_lowercase())
                    || enabled_set.contains("custom_plans")
            }
        };
        let prev_opt = prev_map.get(plan.id.as_str()).copied().cloned();
        let pushed_opt = pushed_map.get(plan.id.as_str()).copied().cloned();
        let plan_clone = plan.clone();
        let secret_opt = stored.get(&plan.id).map(|c| c.secret.clone());
        let p_plan = proxy_plan.clone();

        custom_tasks.push(async move {
            if plan_clone.mode.eq_ignore_ascii_case("browser_push") {
                if let Some(mut pushed) = pushed_opt {
                    if pushed.label.trim().is_empty() && !plan_clone.label.trim().is_empty() {
                        pushed.label = plan_clone.label.clone();
                    }
                    if pushed.console_url.is_none() {
                        pushed.console_url =
                            custom_plans::derive_console_url_from_endpoint(&plan_clone.endpoint_url);
                    }
                    return pushed;
                }
                let mut st = make_status(
                    &plan_clone.id,
                    if plan_clone.label.trim().is_empty() {
                        plan_clone.id.as_str()
                    } else {
                        plan_clone.label.as_str()
                    },
                    "unavailable",
                    false,
                    "browser_push".into(),
                    "unknown",
                );
                st.console_url =
                    custom_plans::derive_console_url_from_endpoint(&plan_clone.endpoint_url);
                st.unavailable_reason = Some(
                    "等待网页桥扩展同步额度（打开控制台后点击扩展「同步当前页」或「自动同步此站」）"
                        .into(),
                );
                return st;
            }
            if !should_run {
                if let Some(prev) = prev_opt {
                    return prev;
                }
                return unconfigured(&plan_clone.id, &plan_clone.label);
            }
            let fresh = custom_plans::execute_custom_plan_with_proxy_plan(
                &plan_clone,
                secret_opt.as_deref(),
                &p_plan,
            )
            .await
            .status;
            fallback_with_cache(fresh, prev_opt.as_ref())
        });
    }

    let (mut results, dsh_results, custom_results) =
        tokio::join!(join_all(tasks), dsh_fut, join_all(custom_tasks));
    results.extend(dsh_results);
    results.extend(custom_results);

    if allow_cred_scan {
        let seen_ids: HashSet<String> = results.iter().map(|r| r.id.clone()).collect();
        for prev in previous {
            if !prev.id.starts_with("dsh-") || seen_ids.contains(&prev.id) {
                continue;
            }
            let skipped_by_scope = match targeted {
                Some(t) => prev.id != t,
                None => {
                    !want_dsh
                        || (!enabled_set.is_empty()
                            && !enabled_set.contains("dsh")
                            && !enabled_set.contains(&prev.id.to_ascii_lowercase()))
                }
            };
            if skipped_by_scope {
                results.push(prev.clone());
            }
        }
    }

    // Merge browser-pushed plan snapshots (only valid `webplan-`/`plan-` IDs;
    // never overwrite built-ins or configured non-browser_push custom probes).
    for pushed in pushed_plans {
        if !is_valid_plan_provider_id(&pushed.id) || non_push_custom_ids.contains(&pushed.id) {
            continue;
        }
        if let Some(existing) = results.iter_mut().find(|r| r.id == pushed.id) {
            if existing.credential_source == "browser_push"
                && (pushed.updated_at_ms >= existing.updated_at_ms
                    || existing.status == "unavailable"
                    || existing.status == "unconfigured")
            {
                let fallback_url = existing.console_url.clone();
                let mut next = pushed.clone();
                if next.console_url.is_none() {
                    next.console_url = fallback_url;
                }
                *existing = next;
            }
        } else {
            results.push(pushed.clone());
        }
    }

    sort_limits_soonest_first(&mut results, 7.20);
    results
}

fn probe_single_provider<'a>(
    client: &'a reqwest::Client,
    short_client: &'a reqwest::Client,
    id: &'a str,
    label: &'a str,
    stored: &'a HashMap<String, StoredLimitCredential>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = LimitProviderStatus> + Send + 'a>> {
    match id {
        "claude" => Box::pin(claude::probe_claude(client, stored)),
        "codex" => Box::pin(codex::probe_codex(client, stored)),
        "antigravity" => Box::pin(antigravity::probe_antigravity()),
        "cursor" => Box::pin(local::probe_cursor(client, stored)),
        "copilot" => Box::pin(local::probe_copilot(client, stored)),
        "deepseek" => Box::pin(keyed::probe_deepseek(client, stored)),
        "minimax" => Box::pin(keyed::probe_minimax(client, stored)),
        "kimi" => Box::pin(keyed::probe_kimi(client, stored)),
        "zai" => Box::pin(zai::probe_zai(client, stored)),
        "openrouter" => Box::pin(keyed::probe_openrouter(client, stored)),
        "ollama" => Box::pin(local::probe_ollama(client, stored)),
        "thirdparty" => Box::pin(newapi::probe_thirdparty(short_client, stored)),
        _ => Box::pin(std::future::ready(unconfigured(id, label))),
    }
}

#[inline(never)]
fn make_status(
    id: &str,
    label: &str,
    status: &str,
    has_credential: bool,
    credential_source: String,
    billing_mode: &str,
) -> LimitProviderStatus {
    LimitProviderStatus {
        id: id.into(),
        label: label.into(),
        status: status.into(),
        plan_label: None,
        windows: Vec::new(),
        error_message: None,
        updated_at_ms: now_unix_ms(),
        has_credential,
        credential_source,
        unavailable_reason: None,
        billing_mode: billing_mode.into(),
        native_balance: None,
        native_currency: None,
        console_url: default_console_url_for(id),
        cred_fingerprint: None,
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn finish_status(
    id: &str,
    label: &str,
    source: String,
    billing_mode: &str,
    plan_label: Option<String>,
    windows: Vec<LimitWindowItem>,
    empty_err: &str,
    native_balance: Option<f64>,
    native_currency: Option<String>,
    cred_fingerprint: Option<String>,
) -> LimitProviderStatus {
    let ok = !windows.is_empty();
    let mut st = make_status(id, label, if ok { "ok" } else { "error" }, true, source, billing_mode);
    st.plan_label = plan_label;
    st.error_message = if ok { None } else { Some(empty_err.into()) };
    st.windows = windows;
    st.native_balance = native_balance;
    st.native_currency = native_currency;
    st.cred_fingerprint = cred_fingerprint;
    st
}


#[inline(never)]
fn unconfigured(id: &str, label: &str) -> LimitProviderStatus {
    make_status(id, label, "unconfigured", false, "none".into(), "unknown")
}

#[inline(never)]
fn error_status(id: &str, label: &str, source: String, msg: String) -> LimitProviderStatus {
    let mut st = make_status(id, label, "error", true, source, "unknown");
    st.error_message = Some(LogVault::redact(&msg));
    st
}


#[cfg(test)]
pub(self) mod tests {
    use super::*;
    use super::antigravity::parse_antigravity_ps_line;
    use super::keyed::{probe_deepseek_with_key, probe_openrouter_with_key};
    use super::newapi::probe_newapi_with_key;

    pub(super) fn mk_test_lim(
        id: &str,
        label: &str,
        status: &str,
        billing_mode: &str,
        rem_pct: Option<f64>,
        burn: Option<f64>,
        bal: Option<f64>,
        cur: Option<&str>,
    ) -> LimitProviderStatus {
        let windows = rem_pct
            .map(|r| {
                vec![LimitWindowItem {
                    label: "额度".into(),
                    used_percent: 100.0 - r,
                    remaining_percent: r,
                    reset_at_unix: None,
                    reset_text: String::new(),
                    balance_text: None,
                    burn_rate_per_hour: burn,
                }]
            })
            .unwrap_or_default();
        LimitProviderStatus {
            id: id.into(),
            label: label.into(),
            status: status.into(),
            plan_label: None,
            windows,
            error_message: None,
            updated_at_ms: 1000,
            has_credential: status != "unconfigured",
            credential_source: "local_auto".into(),
            unavailable_reason: (status == "unavailable")
                .then(|| "这个渠道暂时查不到余额".to_string()),
            billing_mode: billing_mode.into(),
            native_balance: bal,
            native_currency: cur.map(|s| s.to_string()),
            console_url: default_console_url_for(id),
            cred_fingerprint: None,
        }
    }


    #[test]
    fn sort_limits_soonest_first_orders_exhausted_eta_low_balance_unlimited_err_unavail_uncfg() {
        let mut items = vec![
            mk_test_lim("uncfg", "未配置", "unconfigured", "unknown", None, None, None, None),
            mk_test_lim("unavail", "OpenAI", "unavailable", "unknown", None, None, None, None),
            mk_test_lim("err", "坏掉的", "error", "unknown", None, None, None, None),
            mk_test_lim("ollama", "Ollama", "ok", "unlimited", Some(100.0), None, None, None),
            mk_test_lim("zai", "ZCode", "ok", "subscription", Some(80.0), None, None, None),
            mk_test_lim("ds_low", "DeepSeek", "ok", "payg", Some(100.0), None, Some(1.5), Some("CNY")),
            mk_test_lim("claude_slow", "Claude", "ok", "subscription", Some(40.0), Some(5.0), None, None), // 8h
            mk_test_lim("codex_fast", "Codex", "ok", "subscription", Some(20.0), Some(20.0), None, None), // 1h
            mk_test_lim("empty", "耗尽", "ok", "subscription", Some(0.0), None, None, None),
        ];

        sort_limits_soonest_first(&mut items, 7.2);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "empty",
                "codex_fast",
                "claude_slow",
                "ds_low",
                "zai",
                "ollama",
                "err",
                "unavail",
                "uncfg"
            ]
        );
    }

    #[test]
    fn sort_limits_soonest_first_demotes_post_reset_and_high_remaining_windows_below_low_payg() {
        let now = now_unix_secs();
        let mut zai = mk_test_lim(
            "zai",
            "Z.ai / GLM",
            "ok",
            "subscription",
            Some(65.0),
            Some(11.7),
            None,
            None,
        );
        zai.windows[0].reset_at_unix = Some(now + 2 * 3600);

        let mut claude_weekly = mk_test_lim(
            "claude_weekly",
            "Claude Code",
            "ok",
            "subscription",
            Some(80.0),
            Some(1.2),
            None,
            None,
        );
        claude_weekly.windows[0].reset_at_unix = Some(now + 150 * 3600);

        let openrouter = mk_test_lim(
            "dsh-prov-openrouter-main",
            "DSH · OpenRouter",
            "ok",
            "payg",
            Some(20.0),
            None,
            Some(20.0),
            Some("USD"),
        );

        let mut items = vec![claude_weekly, zai, openrouter];
        sort_limits_soonest_first(&mut items, 7.2);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        let or_idx = ids.iter().position(|&id| id == "dsh-prov-openrouter-main").unwrap();
        let zai_idx = ids.iter().position(|&id| id == "zai").unwrap();
        let claude_idx = ids.iter().position(|&id| id == "claude_weekly").unwrap();
        assert!(or_idx < zai_idx, "openrouter must rank before zai: {:?}", ids);
        assert!(
            or_idx < claude_idx,
            "openrouter must rank before claude_weekly: {:?}",
            ids
        );
        assert_eq!(ids, vec!["dsh-prov-openrouter-main", "zai", "claude_weekly"]);

        // Imminent low-remaining window that truly exhausts before reset stays in Tier 1.
        let mut codex_imminent = mk_test_lim(
            "codex_imminent",
            "Codex",
            "ok",
            "subscription",
            Some(15.0),
            Some(10.0),
            None,
            None,
        );
        codex_imminent.windows[0].reset_at_unix = Some(now + 3 * 3600);
        items.push(codex_imminent);
        sort_limits_soonest_first(&mut items, 7.2);
        let ids_with_imminent: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids_with_imminent,
            vec![
                "codex_imminent",
                "dsh-prov-openrouter-main",
                "zai",
                "claude_weekly"
            ]
        );
    }

    #[tokio::test]
    async fn targeted_refresh_preserves_unprobed_dsh_when_scan_enabled_and_clears_when_disabled() {
        let previous = vec![
            mk_test_lim("deepseek", "DeepSeek", "ok", "payg", Some(80.0), None, Some(12.5), Some("CNY")),
            mk_test_lim("dsh-prov-demo", "DSH · Demo", "ok", "payg", Some(60.0), None, Some(8.0), Some("CNY")),
        ];
        let stored = HashMap::new();

        let kept = refresh_all_limits_with_options(
            &stored,
            &previous,
            Some("deepseek"),
            &[],
            &crate::config::ProxyMode::Direct,
            true,
        )
        .await;
        let demo_kept = kept.iter().find(|p| p.id == "dsh-prov-demo");
        assert!(demo_kept.is_some(), "expected dsh-prov-demo to be preserved during targeted deepseek refresh");
        assert_eq!(demo_kept.unwrap().native_balance, Some(8.0));

        let cleared_targeted = refresh_all_limits_with_options(
            &stored,
            &previous,
            Some("deepseek"),
            &[],
            &crate::config::ProxyMode::Direct,
            false,
        )
        .await;
        assert!(
            cleared_targeted.iter().all(|p| p.id != "dsh-prov-demo"),
            "expected dsh-prov-demo to be cleared when allow_cred_scan is false"
        );

        let cleared_enabled = refresh_all_limits_with_options(
            &stored,
            &previous,
            None,
            &["deepseek".to_string()],
            &crate::config::ProxyMode::Direct,
            false,
        )
        .await;
        assert!(
            cleared_enabled.iter().all(|p| p.id != "dsh-prov-demo"),
            "expected dsh-prov-demo to be cleared on full/scoped refresh when allow_cred_scan is false"
        );
    }

    #[test]
    fn normalize_provider_base_url_strips_v1_and_falls_back() {
        assert_eq!(
            normalize_provider_base_url(Some("http://127.0.0.1:9001/v1/"), "https://api.deepseek.com"),
            "http://127.0.0.1:9001"
        );
        assert_eq!(
            normalize_provider_base_url(Some("https://relay.example.com/V1"), "https://openrouter.ai"),
            "https://relay.example.com"
        );
        assert_eq!(
            normalize_provider_base_url(Some("not-a-url"), "https://api.deepseek.com"),
            "https://api.deepseek.com"
        );
        assert_eq!(
            normalize_provider_base_url(None, "https://openrouter.ai"),
            "https://openrouter.ai"
        );
        // Multibyte UTF-8 characters near tail must never panic on byte slicing
        assert_eq!(
            normalize_provider_base_url(Some("https://api.example.com/中1"), "https://api.deepseek.com"),
            "https://api.example.com/中1"
        );
        assert_eq!(
            normalize_provider_base_url(Some("https://api.example.com/\u{1F680}"), "https://api.deepseek.com"),
            "https://api.example.com/\u{1F680}"
        );
        assert_eq!(
            normalize_provider_base_url(Some("https://api.example.com/中/V1/"), "https://api.deepseek.com"),
            "https://api.example.com/中"
        );
    }

    #[tokio::test]
    async fn nan_and_negative_balances_do_not_clamp_to_zero_or_corrupt_spend() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let ds_mode = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ds_mode_srv = Arc::clone(&ds_mode);

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mode = ds_mode_srv.load(Ordering::Relaxed);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let body = if path == "/user/balance" {
                        match mode {
                            0 => r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"100.000"}]}"#,
                            1 => r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"NaN"}]}"#,
                            2 => r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"-5.00"}]}"#,
                            _ => r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"0.00"}]}"#,
                        }
                    } else if path == "/api/status" {
                        r#"{"success":true,"data":{"quota_per_unit":500000}}"#
                    } else if path == "/api/usage/token/" {
                        r#"{"code":true,"data":{"unlimited_quota":false,"total_available":-500000,"total_used":100}}"#
                    } else if path == "/api/v1/credits" {
                        r#"{"data":{"total_credits":10.0,"total_usage":15.0}}"#
                    } else if path == "/api/v1/key" {
                        r#"{"data":{"is_free_tier":false,"limit":10.0,"limit_remaining":-2.0}}"#
                    } else {
                        r#"{"error":"not found"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let cli = build_http_client(None);
        let short_cli = build_short_http_client(None);
        let base = format!("http://{}/v1", addr);
        let mut tracker = crate::monitor::DailySpendTracker::load_or_init(None, "2026-12-07");

        // Baseline 100.000
        let ok100 = probe_deepseek_with_key(&cli, "dsh-ds", "DS", "local_auto".into(), "sk-1", Some(&base)).await;
        assert_eq!(ok100.status, "ok");
        assert_eq!(ok100.native_balance, Some(100.0));
        tracker.ingest_limits_for_date(&[ok100], "2026-12-07", 1000);

        // NaN must error and NOT update accumulated_spend
        ds_mode.store(1, Ordering::Relaxed);
        let nan_res = probe_deepseek_with_key(&cli, "dsh-ds", "DS", "local_auto".into(), "sk-1", Some(&base)).await;
        assert_eq!(nan_res.status, "error");
        assert_eq!(nan_res.native_balance, None);
        tracker.ingest_limits_for_date(&[nan_res], "2026-12-07", 2000);

        // Negative must error and NOT update accumulated_spend
        ds_mode.store(2, Ordering::Relaxed);
        let neg_res = probe_deepseek_with_key(&cli, "dsh-ds", "DS", "local_auto".into(), "sk-1", Some(&base)).await;
        assert_eq!(neg_res.status, "error");
        assert_eq!(neg_res.native_balance, None);
        tracker.ingest_limits_for_date(&[neg_res], "2026-12-07", 3000);

        let rec = tracker.disk().channels.get("dsh-ds").unwrap();
        assert_eq!(rec.last_observed_amount, 100.0);
        assert_eq!(rec.accumulated_spend, 0.0);

        // Genuine 0.00 still reports ok
        ds_mode.store(3, Ordering::Relaxed);
        let zero_res = probe_deepseek_with_key(&cli, "dsh-ds", "DS", "local_auto".into(), "sk-1", Some(&base)).await;
        assert_eq!(zero_res.status, "ok");
        assert_eq!(zero_res.native_balance, Some(0.0));

        // NewAPI negative total_available -> None
        let na_neg = probe_newapi_with_key(&short_cli, "dsh-na", "NA", "local_auto", "sk-1", &base).await;
        assert!(na_neg.is_none());

        // OpenRouter over-used / negative remaining -> error
        let or_neg = probe_openrouter_with_key(&cli, "dsh-or", "OR", "local_auto".into(), "sk-1", Some(&base)).await;
        assert_eq!(or_neg.status, "error");
        assert_eq!(or_neg.native_balance, None);

        srv.abort();
    }

    #[test]
    fn should_retry_direct_skips_local_probes_and_loopback_urls() {
        let mut stored = HashMap::new();
        assert!(!should_retry_direct_for_provider("antigravity", true, "error", &stored));
        assert!(!should_retry_direct_for_provider("ollama", true, "error", &stored));
        assert!(should_retry_direct_for_provider("deepseek", true, "error", &stored));
        assert!(!should_retry_direct_for_provider("deepseek", false, "error", &stored));
        assert!(!should_retry_direct_for_provider("deepseek", true, "ok", &stored));

        stored.insert(
            "deepseek".to_string(),
            StoredLimitCredential {
                secret: "sk-local".to_string(),
                base_url: Some("http://127.0.0.1:18080/v1".to_string()),
                source: "manual".to_string(),
            },
        );
        assert!(!should_retry_direct_for_provider("deepseek", true, "error", &stored));

        let parsed = parse_antigravity_ps_line(
            r#"20004|28849|"C:\Program Files\Antigravity\language_server.exe" --standalone --override_ide_name antigravity --read_host_bridge_token_from_stdin"#,
        )
        .expect("expected stdin bridge AgProc");
        assert!(parsed.0.has_stdin_bridge_token);
        assert!(parsed.0.csrf.is_empty());
        assert!(parsed.0.ext_port.is_none());
    }

    #[tokio::test]
    async fn refresh_all_limits_with_plans_probes_custom_and_merges_pushed_without_losing_dsh() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let body = r#"{"code":20000,"status":true,"data":{"totalBalance":"88.00"}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut stored = HashMap::new();
        stored.insert(
            "plan-sf-test".to_string(),
            StoredLimitCredential {
                secret: "sk-sf-123".to_string(),
                base_url: None,
                source: "manual".to_string(),
            },
        );
        let previous = vec![mk_test_lim(
            "dsh-prov-keep",
            "DSH · Keep",
            "ok",
            "payg",
            Some(50.0),
            None,
            Some(12.0),
            Some("CNY"),
        )];
        let custom_plans = vec![
            CustomApiPlanConfig {
                id: "plan-sf-test".into(),
                label: "SF Custom".into(),
                mode: "auto".into(),
                endpoint_url: format!("http://{}/v1/user/info", addr),
                auth_kind: "bearer".into(),
                enabled: true,
                ..Default::default()
            },
            CustomApiPlanConfig {
                id: "webplan-od".into(),
                label: "OpenDesign".into(),
                mode: "browser_push".into(),
                endpoint_url: "https://open-design.ai/billing".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        let pushed_plans = vec![
            {
                let mut od_push = mk_test_lim(
                    "webplan-od",
                    "OpenDesign Cloud",
                    "ok",
                    "subscription",
                    Some(25.0),
                    None,
                    Some(6.75),
                    Some("USD"),
                );
                od_push.credential_source = "browser_push".into();
                od_push.console_url = Some("https://open-design.ai/cloud/dashboard?workspaceId=ws1".into());
                od_push
            },
            // Pushed snapshot with same ID as an active `auto` probe must NOT overwrite probe result
            {
                let mut spoof = mk_test_lim(
                    "plan-sf-test",
                    "Spoofed Push",
                    "ok",
                    "payg",
                    Some(10.0),
                    None,
                    Some(999.0),
                    Some("USD"),
                );
                spoof.updated_at_ms = u64::MAX;
                spoof
            },
            // Malicious built-in overwrite attempt must be ignored
            mk_test_lim("claude", "Hijacked", "ok", "subscription", Some(99.0), None, None, None),
        ];

        let res = refresh_all_limits_with_plans(
            &stored,
            &previous,
            Some("plan-sf-test"),
            &[],
            &crate::config::ProxyMode::Direct,
            true,
            &custom_plans,
            &pushed_plans,
        )
        .await;

        let sf = res.iter().find(|r| r.id == "plan-sf-test").expect("sf present");
        assert_eq!(sf.status, "ok");
        assert_eq!(sf.native_balance, Some(88.0));
        assert_eq!(
            sf.console_url.as_deref(),
            Some(format!("http://{}/", addr).as_str())
        );

        let od = res.iter().find(|r| r.id == "webplan-od").expect("pushed od present");
        assert_eq!(od.status, "ok");
        assert_eq!(od.native_balance, Some(6.75));
        assert_eq!(
            od.console_url.as_deref(),
            Some("https://open-design.ai/cloud/dashboard?workspaceId=ws1")
        );

        let dsh = res.iter().find(|r| r.id == "dsh-prov-keep").expect("dsh preserved");
        assert_eq!(dsh.native_balance, Some(12.0));

        let claude = res.iter().find(|r| r.id == "claude").expect("claude present");
        assert_ne!(claude.label, "Hijacked");

        srv.abort();
    }

    #[tokio::test]
    async fn r5_refresh_entries_builtin_dsh_and_custom_enforce_four_proxy_modes_and_post_no_retry() {
        use crate::infra::http::{ProxyConfigError, ScopedTestDnsOverride};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // 0 = 200 valid DeepSeek + SiliconFlow JSON, 1 = 500 Internal Error, 2 = malformed JSON
        let proxy_mode_state = Arc::new(AtomicUsize::new(0));
        let wire_ledger: Arc<Mutex<Vec<(String, String, String)>>> =
            Arc::new(Mutex::new(Vec::new()));

        let px_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let px_addr = px_listener.local_addr().unwrap();
        let dir_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dir_addr = dir_listener.local_addr().unwrap();
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_px_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let led_px = Arc::clone(&wire_ledger);
        let st_px = Arc::clone(&proxy_mode_state);
        let px_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = px_listener.accept().await else {
                    break;
                };
                let led = Arc::clone(&led_px);
                let beh = st_px.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let uri = parts.next().unwrap_or("").to_string();
                    led.lock().unwrap().push(("proxy".into(), method, uri.clone()));

                    let (status, body) = match beh {
                        0 => {
                            if uri.contains("/user/balance") {
                                (
                                    "200 OK",
                                    r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"51.00"}]}"#,
                                )
                            } else {
                                (
                                    "200 OK",
                                    r#"{"code":20000,"status":true,"data":{"totalBalance":"61.00"}}"#,
                                )
                            }
                        }
                        1 => ("500 Internal Server Error", r#"{"error":"upstream failed"}"#),
                        _ => ("200 OK", "{not_json"),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let led_dir = Arc::clone(&wire_ledger);
        let dir_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = dir_listener.accept().await else {
                    break;
                };
                let led = Arc::clone(&led_dir);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let uri = parts.next().unwrap_or("").to_string();
                    led.lock().unwrap().push(("direct".into(), method, uri.clone()));

                    let body = if uri.contains("/user/balance") {
                        r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"77.00"}]}"#
                    } else {
                        r#"{"code":20000,"status":true,"data":{"totalBalance":"87.00"}}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let ext_host = format!("r5-refresh-{}.example.test", dir_addr.port());
        let _dns_guard = ScopedTestDnsOverride::register(&ext_host, dir_addr);
        let ext_base = format!("http://{}:{}/v1", ext_host, dir_addr.port());

        let mut stored = HashMap::new();
        stored.insert(
            "deepseek".into(),
            StoredLimitCredential {
                secret: "sk-builtin-r5".into(),
                base_url: Some(ext_base.clone()),
                source: "manual".into(),
            },
        );
        stored.insert(
            "plan-r5-get".into(),
            StoredLimitCredential {
                secret: "sk-custom-get".into(),
                base_url: None,
                source: "custom_plan".into(),
            },
        );
        stored.insert(
            "plan-r5-post".into(),
            StoredLimitCredential {
                secret: "sk-custom-post".into(),
                base_url: None,
                source: "custom_plan".into(),
            },
        );

        let custom_plans = vec![
            CustomApiPlanConfig {
                id: "plan-r5-get".into(),
                label: "R5 Refresh GET".into(),
                mode: "auto".into(),
                endpoint_url: format!("{}/user/info", ext_base),
                http_method: "GET".into(),
                auth_kind: "bearer".into(),
                enabled: true,
                ..Default::default()
            },
            CustomApiPlanConfig {
                id: "plan-r5-post".into(),
                label: "R5 Refresh POST".into(),
                mode: "auto".into(),
                endpoint_url: format!("{}/quota/post", ext_base),
                http_method: "POST".into(),
                request_body: Some(r#"{"q":1}"#.into()),
                auth_kind: "bearer".into(),
                enabled: true,
                ..Default::default()
            },
        ];

        let mk_dsh = |local_loopback: bool| {
            vec![DshProbeTarget {
                id: "dsh-prov-deepseek".into(),
                label: "DSH DeepSeek".into(),
                base_url: if local_loopback {
                    format!("http://127.0.0.1:{}/v1", dir_addr.port())
                } else {
                    ext_base.clone()
                },
                is_local: local_loopback,
                has_key: true,
                raw_key: "sk-dsh-r5-distinct".into(),
            }]
        };

        let counts = || -> (usize, usize) {
            let g = wire_ledger.lock().unwrap();
            let px = g.iter().filter(|(r, _, _)| r == "proxy").count();
            let dir = g.iter().filter(|(r, _, _)| r == "direct").count();
            (px, dir)
        };

        // --- Entry 1 (Built-in: deepseek), Entry 2 (DSH: dsh-prov-deepseek), Entry 3 (Custom Refresh: plan-r5-get & plan-r5-post) ---

        // A. System missing / Custom invalid -> ALL 3 external entries send 0 proxy & 0 direct requests!
        let blocked = ProbeProxyPlan::BlockedExternal(ProxyConfigError::SystemProxyNotConfigured);
        for target_id in ["deepseek", "dsh-prov-deepseek", "plan-r5-get", "plan-r5-post"] {
            wire_ledger.lock().unwrap().clear();
            let res = refresh_all_limits_with_proxy_plan(
                &stored,
                &[],
                Some(target_id),
                &[],
                &blocked,
                true,
                &custom_plans,
                &[],
                Some(mk_dsh(false)),
            )
            .await;
            let st = res.iter().find(|r| r.id == target_id).expect("target present");
            assert_eq!(st.status, "error", "expected error under strict System no-proxy for {}", target_id);
            assert_eq!(counts(), (0, 0), "strict System no-proxy must send 0 requests for {}", target_id);
        }

        // Loopback DSH exception under System missing -> still reaches local loopback (0, 1)!
        wire_ledger.lock().unwrap().clear();
        let res_lo_dsh = refresh_all_limits_with_proxy_plan(
            &stored,
            &[],
            Some("dsh-prov-deepseek"),
            &[],
            &blocked,
            true,
            &custom_plans,
            &[],
            Some(mk_dsh(true)),
        )
        .await;
        assert_eq!(
            res_lo_dsh
                .iter()
                .find(|r| r.id == "dsh-prov-deepseek")
                .unwrap()
                .status,
            "ok"
        );
        assert_eq!(counts(), (0, 1));

        // B. ProxyStrict (Custom / System) with dead proxy OR live HTTP 500 proxy -> direct=0 across all 3 entries!
        let strict_dead = ProbeProxyPlan::ProxyStrict {
            proxy_url: format!("http://{}", dead_px_addr),
        };
        let strict_live = ProbeProxyPlan::ProxyStrict {
            proxy_url: format!("http://{}", px_addr),
        };
        proxy_mode_state.store(1, Ordering::SeqCst); // HTTP 500
        for target_id in ["deepseek", "dsh-prov-deepseek", "plan-r5-get", "plan-r5-post"] {
            wire_ledger.lock().unwrap().clear();
            let r1 = refresh_all_limits_with_proxy_plan(
                &stored,
                &[],
                Some(target_id),
                &[],
                &strict_dead,
                true,
                &custom_plans,
                &[],
                Some(mk_dsh(false)),
            )
            .await;
            assert_eq!(r1.iter().find(|r| r.id == target_id).unwrap().status, "error");
            assert_eq!(counts(), (0, 0), "dead strict proxy must have direct=0 for {}", target_id);

            wire_ledger.lock().unwrap().clear();
            let r2 = refresh_all_limits_with_proxy_plan(
                &stored,
                &[],
                Some(target_id),
                &[],
                &strict_live,
                true,
                &custom_plans,
                &[],
                Some(mk_dsh(false)),
            )
            .await;
            assert_eq!(r2.iter().find(|r| r.id == target_id).unwrap().status, "error");
            assert_eq!(counts(), (1, 0), "500 strict proxy must have proxy=1, direct=0 for {}", target_id);
        }

        // C. Auto with dead proxy (pre-send connect error): GET entries do 1 restricted direct retry; POST custom plan does 0 direct retries!
        let auto_dead = ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
            proxy_url: format!("http://{}", dead_px_addr),
        };
        for get_target in ["deepseek", "dsh-prov-deepseek", "plan-r5-get"] {
            wire_ledger.lock().unwrap().clear();
            let res = refresh_all_limits_with_proxy_plan(
                &stored,
                &[],
                Some(get_target),
                &[],
                &auto_dead,
                true,
                &custom_plans,
                &[],
                Some(mk_dsh(false)),
            )
            .await;
            assert_eq!(
                res.iter().find(|r| r.id == get_target).unwrap().status,
                "ok",
                "Auto dead-proxy GET should succeed via 1 direct fallback for {}",
                get_target
            );
            assert_eq!(counts(), (0, 1), "expected 1 direct fallback for {}", get_target);
        }

        wire_ledger.lock().unwrap().clear();
        let res_post = refresh_all_limits_with_proxy_plan(
            &stored,
            &[],
            Some("plan-r5-post"),
            &[],
            &auto_dead,
            true,
            &custom_plans,
            &[],
            Some(mk_dsh(false)),
        )
        .await;
        assert_eq!(
            res_post.iter().find(|r| r.id == "plan-r5-post").unwrap().status,
            "error"
        );
        assert_eq!(counts(), (0, 0), "Auto dead-proxy POST must NEVER fallback to direct");

        // D. Auto with live proxy returning HTTP 500 or malformed JSON -> direct=0 across ALL 3 entries!
        let auto_live = ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
            proxy_url: format!("http://{}", px_addr),
        };
        for beh in [1usize, 2] {
            proxy_mode_state.store(beh, Ordering::SeqCst);
            for target_id in ["deepseek", "dsh-prov-deepseek", "plan-r5-get"] {
                wire_ledger.lock().unwrap().clear();
                let res = refresh_all_limits_with_proxy_plan(
                    &stored,
                    &[],
                    Some(target_id),
                    &[],
                    &auto_live,
                    true,
                    &custom_plans,
                    &[],
                    Some(mk_dsh(false)),
                )
                .await;
                assert_eq!(res.iter().find(|r| r.id == target_id).unwrap().status, "error");
                assert_eq!(
                    counts(),
                    (1, 0),
                    "Auto live-proxy non-connect error (beh={}) must have direct=0 for {}",
                    beh,
                    target_id
                );
            }
        }

        px_srv.abort();
        dir_srv.abort();
    }

    #[test]
    fn m8_structured_probe_classification_rejects_unknown_stage_sent_requests_post_and_non_auto_modes() {
        let auto_plan = ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
            proxy_url: "http://127.0.0.1:7890".into(),
        };
        let strict_plan = ProbeProxyPlan::ProxyStrict {
            proxy_url: "http://127.0.0.1:7890".into(),
        };

        // Only confirmed Auto + GET + !request_sent + status_code=None + ProxyPreSendConnect + !loopback is allowed!
        let valid_presend = StructuredProbeErrorClassification {
            stage: ProbeTransportStage::ProxyPreSendConnect,
            http_method: "GET".into(),
            request_sent: false,
            status_code: None,
            proxy_mode: ProbeProxyModeKind::Auto,
            target_is_loopback: false,
        };
        assert!(valid_presend.allows_restricted_auto_direct_fallback(&auto_plan));
        assert!(!valid_presend.allows_restricted_auto_direct_fallback(&strict_plan));

        // Non-Auto proxy modes (Direct / Custom / System) MUST NEVER allow fallback even on ProxyPreSendConnect
        for mode in [
            ProbeProxyModeKind::Direct,
            ProbeProxyModeKind::Custom,
            ProbeProxyModeKind::System,
        ] {
            let mut c = valid_presend.clone();
            c.proxy_mode = mode;
            assert!(
                !c.allows_restricted_auto_direct_fallback(&auto_plan),
                "mode {:?} must never fallback to direct",
                mode
            );
        }

        // Non-idempotent POST/PUT/PATCH/DELETE MUST NEVER fallback even on ProxyPreSendConnect
        for method in ["POST", "PUT", "PATCH", "DELETE", "UNKNOWN"] {
            let mut c = valid_presend.clone();
            c.http_method = method.into();
            assert!(
                !c.allows_restricted_auto_direct_fallback(&auto_plan),
                "method {} must never fallback to direct",
                method
            );
        }

        // Unknown / Timeout / RequestDispatched / HttpResponse / ResponseBodyOrParse / SecurityOrValidation / BlockedByPolicy MUST NEVER fallback
        for stage in [
            ProbeTransportStage::Unknown,
            ProbeTransportStage::Timeout,
            ProbeTransportStage::RequestDispatched,
            ProbeTransportStage::HttpResponse,
            ProbeTransportStage::ResponseBodyOrParse,
            ProbeTransportStage::SecurityOrValidation,
            ProbeTransportStage::BlockedByPolicy,
        ] {
            let mut c = valid_presend.clone();
            c.stage = stage;
            assert!(
                !c.allows_restricted_auto_direct_fallback(&auto_plan),
                "stage {:?} must fail closed without direct fallback",
                stage
            );
        }

        // Any sent byte (`request_sent = true`) or any observed status code (`Some(502)`) MUST NEVER fallback
        let mut sent = valid_presend.clone();
        sent.request_sent = true;
        assert!(!sent.allows_restricted_auto_direct_fallback(&auto_plan));

        let mut with_status = valid_presend;
        with_status.status_code = Some(502);
        assert!(!with_status.allows_restricted_auto_direct_fallback(&auto_plan));
    }
}
