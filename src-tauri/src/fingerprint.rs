use crate::config::atomic_write_bytes;
use crate::monitor::zcode_discovery::discover_zcode_connection;
use crate::AppError;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CALIBRATION_TEXT: &str =
    "智枢LingoHub#2026: αβγ ∑(x²) -> [\"hello_world\", 3.14159] \u{1F680}\u{2728}";
const BASELINE_HI_TEXT: &str = "Hi";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredEndpoint {
    pub id: String,
    pub label: String,
    pub protocol: String, // "openai" | "anthropic" | "gemini"
    pub base_url: String,
    pub model_hint: String,
    pub has_key: bool,
    pub key_masked: String,
    pub source_label: String,
    #[serde(default)]
    pub available_models: Vec<String>,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default)]
    pub auth_header_mode: String, // "bearer" | "x-api-key" | "x-goog-api-key" | "auto"
    #[serde(default)]
    pub app_id: String, // "claude" | "zcode" | "codex" | "env" | "local"
    #[serde(default)]
    pub app_name: String, // "Claude Code" | "ZCode" | "Codex" | "系统环境变量" | "本机本地推理"
    #[serde(default)]
    pub agent_display_name: String, // 对应软件中用户看到的真实配置/供应商名
    #[serde(default)]
    pub route_summary: String, // 大白话线路走向说明
    #[serde(default)]
    pub bound_agents: Vec<String>, // 当前软件中绑定该通道的角色/用途标签
    #[serde(default)]
    pub active_model_hint: Option<String>, // 实际正在使用/绑定的默认模型名
    #[serde(default)]
    pub local_reachable: Option<bool>, // 本地端口 TCP 探测结果
    #[serde(default = "default_health_status")]
    pub health_status: String, // "unknown" | "alive" | "reachable" | "oauth_managed" | "auth_failed" | "quota_exhausted" | "unreachable" | "offline_local"
    #[serde(default)]
    pub health_reason: Option<String>, // 简明大白话原因
}

fn default_health_status() -> String {
    "unknown".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointHealthResult {
    pub endpoint_id: String,
    pub health_status: String,
    pub health_reason: Option<String>,
    pub latency_ms: u64,
    pub live_models: Vec<String>,
}

const HEALTH_CACHE_FILE: &str = "fingerprint_health_cache.json";
const HEALTH_CACHE_TTL_MS: u64 = 30 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct HealthCacheFile {
    version: u32,
    entries: HashMap<String, HealthCacheEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HealthCacheEntry {
    checked_at_ms: u64,
    result: EndpointHealthResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointModelsRequest {
    pub protocol: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub endpoint_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointModelsResponse {
    pub models: Vec<String>,
    pub source: String, // "live_api" | "config_cache" | "static_fallback" | "empty"
    pub latency_ms: u64,
    pub warning: Option<String>,
    #[serde(default)]
    pub detected_protocol: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ResolvedEndpointSecret {
    info: DiscoveredEndpoint,
    raw_key: String,
}

impl std::fmt::Debug for ResolvedEndpointSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedEndpointSecret")
            .field("info", &self.info)
            .field("raw_key", &"[REDACTED]")
            .finish()
    }
}

impl ResolvedEndpointSecret {
    pub(crate) fn info(&self) -> &DiscoveredEndpoint {
        &self.info
    }

    pub(crate) fn raw_key(&self) -> &str {
        &self.raw_key
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FingerprintProbeRequest {
    pub protocol: String, // "openai" | "anthropic" | "gemini"
    pub base_url: String,
    pub api_key: Option<String>,
    pub endpoint_id: Option<String>,
    pub model: String,
    pub mode: String, // "quick" | "deep"
    pub baseline_id: Option<String>,
    #[serde(default)]
    pub proxy_mode: Option<crate::config::ProxyMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeaderClue {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetadataForensics {
    pub requested_model: String,
    pub returned_model: Option<String>,
    pub model_echo_match: bool,
    pub system_fingerprint: Option<String>,
    pub response_id: Option<String>,
    pub channel_hint: String,
    pub is_relay_suspected: bool,
    pub ttft_ms: u64,
    pub avg_latency_ms: u64,
    pub tok_per_sec: Option<f64>,
    pub has_cache_usage: bool,
    pub has_reasoning_usage: bool,
    pub headers_observed: Vec<HeaderClue>,
    #[serde(default)]
    pub prompt_injection_suspected: bool,
    #[serde(default)]
    pub auto_resolved_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenizerFingerprint {
    pub hi_prompt_tokens: Option<u64>,
    pub calibration_prompt_tokens: Option<u64>,
    pub pure_delta_tokens: Option<i64>,
    pub family_hint: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CapabilityCheck {
    pub status: String, // "pass" | "verified_signed" | "present_unsigned" | "degraded_text" | "stripped" | "not_applicable" | "error"
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityForensics {
    pub tool_use: CapabilityCheck,
    pub thinking: CapabilityCheck,
    #[serde(default)]
    pub prompt_cache: CapabilityCheck,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BehavioralCellResult {
    pub cell_id: String,
    pub title: String,
    pub samples: u32,
    pub counts: BTreeMap<String, u32>,
    pub top_token: String,
    pub top_ratio: f64,
    pub entropy_bits: f64,
    pub jsd_vs_baseline: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaselineComparison {
    pub baseline_id: String,
    pub baseline_name: String,
    pub mean_jsd: f64,
    pub similarity_pct: u32,
    pub tokenizer_delta_diff: Option<i64>,
    pub model_echo_changed: bool,
    pub verdict: String, // "verified" | "drift" | "mismatch"
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FingerprintCheckItem {
    pub id: String,
    pub group: String, // "pass" | "issue" | "uncovered"
    pub title: String,
    pub expected: String,
    pub actual: String,
    pub impact: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FingerprintReport {
    pub digest: String,
    pub probed_at_ms: u64,
    pub protocol: String,
    pub host_hint: String,
    pub mode: String,
    pub total_requests: u32,
    pub failed_requests: u32,
    pub verdict: String, // "verified" | "drift" | "mismatch" | "collected" | "warning"
    pub confidence_score: u32,
    pub headline: String,
    pub findings: Vec<String>,
    pub metadata: MetadataForensics,
    pub tokenizer: TokenizerFingerprint,
    pub capabilities: CapabilityForensics,
    pub behavioral: Vec<BehavioralCellResult>,
    pub comparison: Option<BaselineComparison>,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub checks: Vec<FingerprintCheckItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FingerprintBaseline {
    pub id: String,
    pub name: String,
    pub created_at_ms: u64,
    pub protocol: String,
    pub host_hint: String,
    pub claimed_model: String,
    pub returned_model: Option<String>,
    pub system_fingerprint: Option<String>,
    pub tokenizer_delta: Option<i64>,
    pub tool_use_status: String,
    pub thinking_status: String,
    pub ttft_ms: u64,
    pub digest: String,
    pub behavioral: Vec<BehavioralCellResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct BaselineStoreFile {
    version: u32,
    baselines: Vec<FingerprintBaseline>,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn mask_secret(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_string();
    }
    let prefix: String = chars.iter().take(6).collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{}…{}", prefix, suffix)
}

pub fn extract_host_hint(base_url: &str) -> String {
    let s = base_url.trim();
    let no_scheme = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    no_scheme
        .split('/')
        .next()
        .unwrap_or("unknown")
        .trim()
        .to_string()
}

/// Returns the host portion of a URL with any `:port` suffix removed (lowercased).
pub(crate) fn host_without_port(base_url: &str) -> String {
    let host = extract_host_hint(base_url).to_ascii_lowercase();
    let bare = if let Some(stripped) = host.strip_prefix('[') {
        // IPv6 literal like [::1]:1234
        stripped.split(']').next().unwrap_or(stripped).to_string()
    } else {
        host.rsplit_once(':')
            .map(|(h, _)| h.to_string())
            .unwrap_or_else(|| host.clone())
    };
    bare
}

pub(crate) fn is_local_host(base_url: &str) -> bool {
    let host = host_without_port(base_url);
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "0.0.0.0")
}

/// Returns the explicit `:port` from a URL, if any.
fn url_port(base_url: &str) -> Option<u16> {
    let host = extract_host_hint(base_url);
    let port_str: Option<&str> = if let Some(stripped) = host.strip_prefix('[') {
        stripped
            .split_once("]:")
            .map(|(_, p)| p)
            .or_else(|| {
                stripped
                    .split_once(']')
                    .and_then(|(_, rest)| rest.strip_prefix(':'))
            })
    } else {
        host.rsplit_once(':').map(|(_, p)| p)
    };
    port_str
        .and_then(|p| p.split('/').next())
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p > 0)
}

/// Plain-language description of where an endpoint actually routes to.
pub(crate) fn summarize_route(base_url: &str, is_local: bool) -> String {
    let host = extract_host_hint(base_url).to_ascii_lowercase();
    let bare = host_without_port(base_url);
    if host.starts_with("open.bigmodel.cn") {
        return "智谱官网直连 · open.bigmodel.cn".to_string();
    }
    if bare == "api.z.ai" || bare == "zcode.z.ai" {
        return format!("Z.ai 官方套餐 · {}", host);
    }
    if bare == "api.minimaxi.com" || bare == "api.minimax.chat" {
        return format!("MiniMax 官网直连 · {}", host);
    }
    if bare == "api.anthropic.com" {
        return "Anthropic 官网直连".to_string();
    }
    if bare == "api.openai.com" {
        return "OpenAI 官网直连".to_string();
    }
    if bare == "api.deepseek.com" {
        return "DeepSeek 官网直连".to_string();
    }
    if bare == "generativelanguage.googleapis.com" {
        return "Google 官方直连".to_string();
    }
    if matches!(bare.as_str(), "127.0.0.1" | "localhost" | "::1" | "0.0.0.0") {
        match url_port(base_url) {
            Some(11434) => "本机 Ollama (:11434)".to_string(),
            Some(1234) => "本机 LM Studio (:1234)".to_string(),
            Some(port) => format!("本机中转服务 (:{})", port),
            None => "本机中转服务".to_string(),
        }
    } else if is_local {
        match url_port(base_url) {
            Some(port) => format!("本机中转服务 (:{})", port),
            None => "本机中转服务".to_string(),
        }
    } else {
        format!("第三方中转 · {}", host)
    }
}

const ZCODE_ROLE_NAMES: &[(&str, &str)] = &[
    ("Explore", "探索助手"),
    ("general-purpose", "通用助手"),
    ("Plan", "规划助手"),
    ("Code", "编码助手"),
    ("Coder", "编码助手"),
];

fn zcode_role_label(agent_id: &str) -> String {
    ZCODE_ROLE_NAMES
        .iter()
        .find(|(en, _)| en.eq_ignore_ascii_case(agent_id))
        .map(|(_, zh)| (*zh).to_string())
        .unwrap_or_else(|| agent_id.to_string())
}

/// Parses ZCode `agents-state.json` role bindings, aggregating by `providerId`.
/// Returns `providerId -> (bound_labels, first_model_id)`.
pub(crate) fn parse_zcode_agent_bindings(
    raw_json: &str,
) -> HashMap<String, (Vec<String>, Option<String>)> {
    let mut out: HashMap<String, (Vec<String>, Option<String>)> = HashMap::new();
    let Ok(v) = serde_json::from_str::<Value>(raw_json) else {
        return out;
    };
    let sections = ["builtInModelSelectionOverrides", "pluginAgentModelSelectionOverrides"];
    for section in sections {
        let Some(map) = v.get(section).and_then(|m| m.as_object()) else {
            continue;
        };
        for (agent_id, sel) in map {
            let Some(provider_id) = sel
                .get("providerId")
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let model_id = sel
                .get("modelId")
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let role = zcode_role_label(agent_id);
            let label = match &model_id {
                Some(m) => format!("{} → {}", role, m),
                None => role,
            };
            let entry = out.entry(provider_id).or_insert_with(|| (Vec::new(), None));
            if !entry.0.contains(&label) {
                entry.0.push(label);
            }
            if entry.1.is_none() {
                entry.1 = model_id;
            }
        }
    }
    out
}

/// Placeholder keys that local gateways ship with; they carry no secret value.
pub(crate) fn is_placeholder_local_key(raw: &str) -> bool {
    let k = raw.trim().to_ascii_lowercase();
    if k.is_empty() {
        return true;
    }
    matches!(
        k.as_str(),
        "local-proxy"
            | "ollama"
            | "lm-studio"
            | "none"
            | "dummy"
            | "placeholder"
            | "no-key"
            | "empty"
    )
}

/// Milliseconds-scale TCP reachability probe for a local endpoint's host:port.
fn probe_local_tcp_reachable(base_url: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let host = host_without_port(base_url);
    let host = match host.as_str() {
        "localhost" | "::1" | "0.0.0.0" => "127.0.0.1".to_string(),
        _ => host,
    };
    let port = url_port(base_url).unwrap_or_else(|| {
        if base_url.trim().to_ascii_lowercase().starts_with("https://") {
            443
        } else {
            80
        }
    });
    let addr_str = format!("{}:{}", host, port);
    let Ok(mut addrs) = addr_str.to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
}

fn normalize_url_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Detects an already-versioned API path suffix such as `/v1`, `/v4` or `/v2`
/// so callers never double-append a version segment (e.g. `/v4/v1/...`).
pub(crate) fn has_api_version_suffix(base: &str) -> bool {
    let trimmed = base.trim().trim_end_matches('/');
    let Some(last) = trimmed.rsplit('/').next() else {
        return false;
    };
    let lower = last.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('v') {
        !rest.is_empty() && rest.len() <= 2 && rest.chars().all(|c| c.is_ascii_digit())
    } else {
        false
    }
}

/// Parses a `/models` style response body from OpenAI / Gemini / Anthropic.
pub(crate) fn parse_models_response(raw: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut models: Vec<String> = Vec::new();
    let mut push = |name: String| {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let cleaned = trimmed.strip_prefix("models/").unwrap_or(trimmed).to_string();
        models.push(cleaned);
    };

    if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|s| s.as_str()) {
                push(id.to_string());
            }
        }
    }
    if let Some(arr) = v.get("models").and_then(|m| m.as_array()) {
        for item in arr {
            if let Some(name) = item.as_str() {
                push(name.to_string());
            } else if let Some(name) = item
                .get("name")
                .or_else(|| item.get("id"))
                .and_then(|s| s.as_str())
            {
                push(name.to_string());
            }
        }
    }

    let non_chat = [
        "embedding",
        "whisper",
        "tts",
        "dall-e",
        "moderation",
        "rerank",
        "bge-",
        "speech",
        "transcribe",
        "imagen",
        "veo",
    ];
    let mut seen = std::collections::HashSet::new();
    models
        .into_iter()
        .filter(|m| {
            let lower = m.to_ascii_lowercase();
            !non_chat.iter().any(|kw| lower.contains(kw))
        })
        .filter(|m| seen.insert(m.to_ascii_lowercase()))
        .collect()
}

/// Ranks flagship / mainline chat models first while keeping the rest stable.
pub(crate) fn sort_models_priority(models: &mut [String]) {
    const PRIORITY: &[&str] = &[
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-opus-4",
        "claude-sonnet-4",
        "gpt-6",
        "gpt-5",
        "gemini-4",
        "gemini-3",
        "gemini-2.5",
        "glm-5",
        "deepseek-v4",
        "deepseek-r1",
        "minimax-m3",
        "minimax-m2.7",
        "qwen3",
    ];
    models.sort_by(|a, b| {
        let ra = model_priority_rank(a, PRIORITY);
        let rb = model_priority_rank(b, PRIORITY);
        ra.cmp(&rb).then_with(|| a.cmp(b))
    });
}

fn model_priority_rank(model: &str, priority: &[&str]) -> usize {
    let lower = model.to_ascii_lowercase();
    priority
        .iter()
        .position(|kw| lower.contains(kw))
        .unwrap_or(priority.len())
}

/// Classifies the health of a free `/models` probe from its HTTP status and body.
/// Distinguishes a genuinely dead key/quota from a vendor that simply does not
/// expose a free model-list endpoint.
#[cfg(test)]
pub(crate) fn classify_models_probe_health(
    status_code: u16,
    body: &str,
) -> (String, Option<String>) {
    match status_code {
        401 | 403 => (
            "auth_failed".to_string(),
            Some(format!("密钥已失效或无权限\n[技术详情] HTTP {}", status_code)),
        ),
        402 => (
            "quota_exhausted".to_string(),
            Some("账户余额不足或额度已耗尽\n[技术详情] HTTP 402".to_string()),
        ),
        404 | 405 | 400 | 422 => {
            let lower = body.to_ascii_lowercase();
            if lower.contains("invalid_api_key")
                || lower.contains("invalid api key")
                || lower.contains("authentication")
                || lower.contains("unauthorized")
                || lower.contains("expired")
                || lower.contains("revoked")
            {
                (
                    "auth_failed".to_string(),
                    Some("密钥认证失败或已过期".to_string()),
                )
            } else if lower.contains("insufficient_quota")
                || lower.contains("insufficient balance")
                || (lower.contains("balance") && lower.contains("not enough"))
                || lower.contains("余额不足")
                || lower.contains("欠费")
            {
                (
                    "quota_exhausted".to_string(),
                    Some("账户余额不足或套餐已到期".to_string()),
                )
            } else {
                (
                    "reachable".to_string(),
                    Some("服务已连通（未开放模型清单，可直接点验真）".to_string()),
                )
            }
        }
        code if code >= 500 => (
            "unreachable".to_string(),
            Some(format!("对方服务暂时异常，请稍后重试\n[技术详情] HTTP {}", code)),
        ),
        code if (200..=299).contains(&code) => classify_wrapped_probe_success(body),
        other => (
            "unreachable".to_string(),
            Some(format!("对方服务暂时无法访问，请稍后重试\n[技术详情] HTTP {}", other)),
        ),
    }
}

/// Many relays return HTTP 200 while wrapping a business error in the JSON body.
#[cfg(test)]
fn classify_wrapped_probe_success(body: &str) -> (String, Option<String>) {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return ("alive".to_string(), None);
    };

    let success_false = v.get("success").and_then(|s| s.as_bool()) == Some(false);
    let has_error_obj = v
        .get("error")
        .map(|e| {
            !e.is_null()
                && !(e.as_object().map(|o| o.is_empty()).unwrap_or(false))
                && !(e.as_str().map(|s| s.trim().is_empty()).unwrap_or(false))
        })
        .unwrap_or(false);
    let code_num = v
        .get("code")
        .and_then(|c| c.as_i64())
        .or_else(|| v.get("status").and_then(|c| c.as_i64()));
    let code_bad = code_num
        .map(|n| n != 0 && n != 200)
        .unwrap_or(false);

    if !(success_false || has_error_obj || code_bad) {
        return ("alive".to_string(), None);
    }

    let lower = body.to_ascii_lowercase();
    let code = code_num.unwrap_or(0);

    if code == 401
        || code == 403
        || lower.contains("auth")
        || lower.contains("invalid_api_key")
        || lower.contains("token")
        || lower.contains("expired")
        || lower.contains("密钥")
    {
        return (
            "auth_failed".to_string(),
            Some("密钥认证失败或已失效".to_string()),
        );
    }
    if code == 402
        || lower.contains("quota")
        || lower.contains("balance")
        || lower.contains("余额不足")
        || lower.contains("欠费")
    {
        return (
            "quota_exhausted".to_string(),
            Some("账户余额不足或额度耗尽".to_string()),
        );
    }
    if code == 500 && (lower.contains("404") || lower.contains("not_found")) {
        return (
            "reachable".to_string(),
            Some("服务已连通（未开放模型清单，可直接点验真）".to_string()),
        );
    }

    ("alive".to_string(), None)
}

/// A `sk-` style relay key is orphaned for Gemini when no custom base URL is set
/// (only genuine Google `AIza...` keys can talk to the official endpoint).
pub(crate) fn is_orphan_gemini_sk_key(key: &str, custom_base: Option<&str>) -> bool {
    if custom_base.map(|b| !b.trim().is_empty()).unwrap_or(false) {
        return false;
    }
    let k = key.trim();
    !k.is_empty() && !k.starts_with("AIza")
}

/// `"Hi"` should cost a handful of tokens; a wildly inflated count indicates the
/// relay silently injected hidden system prompts.
pub(crate) fn is_prompt_injection_suspected(hi_prompt_tokens: Option<u64>) -> bool {
    hi_prompt_tokens.unwrap_or(0) > 85
}

fn protocol_for_url(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    if lower.contains("/anthropic") || lower.contains("api.anthropic.com") {
        "anthropic"
    } else if lower.contains("generativelanguage") || lower.contains("/v1beta") {
        "gemini"
    } else {
        "openai"
    }
}

pub fn should_inject_saved_relay_key(req_base_url: &str, saved_base_url: &str) -> bool {
    let req_trimmed = req_base_url.trim();
    if req_trimmed.is_empty() {
        return true;
    }
    let req_cleaned = clean_relay_base_url(req_trimmed);
    let saved_cleaned = clean_relay_base_url(saved_base_url);
    let (Ok(req_u), Ok(saved_u)) = (
        reqwest::Url::parse(&req_cleaned),
        reqwest::Url::parse(&saved_cleaned),
    ) else {
        return false;
    };
    let (Some(req_host), Some(saved_host)) = (req_u.host_str(), saved_u.host_str()) else {
        return false;
    };
    req_host.eq_ignore_ascii_case(saved_host)
        && req_u.port_or_known_default() == saved_u.port_or_known_default()
}

fn push_unique_endpoint(list: &mut Vec<ResolvedEndpointSecret>, item: ResolvedEndpointSecret) {
    let norm_url = normalize_url_key(&item.info.base_url);
    if list.iter().any(|e| {
        e.info.id == item.info.id
            || (e.info.protocol == item.info.protocol
                && normalize_url_key(&e.info.base_url) == norm_url
                && e.info.key_masked == item.info.key_masked
                && e.info.model_hint.eq_ignore_ascii_case(&item.info.model_hint))
    }) {
        return;
    }
    list.push(item);
}

/// Parses ZCode's real provider registry (`~/.zcode/v2/config.json` -> `provider` map)
/// into resolved endpoints. Enabled providers only; secrets stay in memory.
pub(crate) fn parse_zcode_config_providers(raw_json: &str) -> Vec<ResolvedEndpointSecret> {
    let Ok(v) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let Some(providers) = v.get("provider").and_then(|p| p.as_object()) else {
        return Vec::new();
    };

    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    for (pid, pv) in providers {
        if pv.get("enabled").and_then(|x| x.as_bool()) == Some(false) {
            continue;
        }
        let options = pv.get("options");
        let pick = |key: &str| {
            options
                .and_then(|o| o.get(key))
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let base_url = pick("baseURL")
            .or_else(|| pick("baseUrl"))
            .or_else(|| pick("api"));
        let Some(base_url) = base_url else {
            continue;
        };
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            continue;
        }

        let api_key = pick("apiKey").unwrap_or_default();
        let is_local = is_local_host(&base_url);
        if !is_local && api_key.is_empty() {
            continue;
        }

        let mut available_models: Vec<String> = pv
            .get("models")
            .and_then(|m| m.as_object())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        available_models.retain(|m| seen.insert(m.to_ascii_lowercase()));
        sort_models_priority(&mut available_models);
        let model_hint = available_models.first().cloned().unwrap_or_default();
        let protocol = protocol_for_url(&base_url);
        let auth_header_mode = match protocol {
            "anthropic" => "x-api-key",
            "gemini" => "x-goog-api-key",
            _ => "bearer",
        };

        let display_name = pv
            .get("name")
            .and_then(|s| s.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| pid.clone());

        let key_masked = if is_local && is_placeholder_local_key(&api_key) {
            String::new()
        } else {
            mask_secret(&api_key)
        };
        out.push(ResolvedEndpointSecret {
            info: DiscoveredEndpoint {
                id: format!("zcode-prov-{}", pid),
                label: format!(
                    "ZCode · {} ({})",
                    display_name,
                    extract_host_hint(&base_url)
                ),
                protocol: protocol.to_string(),
                base_url: base_url.clone(),
                model_hint,
                has_key: !api_key.is_empty(),
                key_masked,
                source_label: "ZCode 配置渠道".to_string(),
                available_models,
                is_local,
                auth_header_mode: auth_header_mode.to_string(),
                app_id: "zcode".into(),
                app_name: "ZCode".into(),
                agent_display_name: display_name,
                route_summary: summarize_route(&base_url, is_local),
                bound_agents: Vec::new(),
                active_model_hint: None,
                local_reachable: None, health_status: "unknown".into(), health_reason: None,
            },
            raw_key: api_key,
        });
    }
    out
}

fn read_zcode_registry_json(home: Option<&PathBuf>) -> Option<Value> {
    let path = home?.join(".zcode").join("v2").join("config.json");
    let raw = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

fn unquote_dsh(raw: &str) -> String {
    let t = raw.trim();
    let t = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(t);
    let t = t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(t);
    t.trim().to_string()
}

fn is_dsh_browser_session(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.starts_with("client-connection") || k.contains("browser-session") || k == "browser-session"
}

/// Resolves the DSH home directory from env, DSH NEXT marker, or `~/.dsh`.
fn resolve_dsh_home_dir() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("DSH_HOME") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let marker = PathBuf::from(appdata)
            .join("DSH NEXT")
            .join("home")
            .join("desktop-next-last-home.json");
        if let Ok(raw) = std::fs::read_to_string(&marker) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(home) = v.get("home").and_then(|s| s.as_str()) {
                    let p = PathBuf::from(home.trim());
                    if p.is_dir() {
                        return Some(p);
                    }
                }
            }
        }
    }
    let fallback = dirs::home_dir()?.join(".dsh");
    if fallback.is_dir() {
        Some(fallback)
    } else {
        None
    }
}

/// Lightweight indentation-based parser for `$DSH_HOME/.credentials.yaml`.
/// Extracts `records.<key>.{apiKey,key,token,secret}` values, ignoring browser
/// session grants that must never be treated as an LLM API key.
pub(crate) fn parse_dsh_credentials_yaml(raw: &str) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut in_records = false;
    let mut records_indent: Option<usize> = None;
    let mut record_indent: Option<usize> = None;
    let mut current_key: Option<String> = None;

    for line in raw.lines() {
        let no_tab = line.replace('\t', "  ");
        let trimmed = no_tab.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = no_tab.len() - no_tab.trim_start().len();

        if !in_records {
            if trimmed == "records:" || trimmed.starts_with("records:") {
                in_records = true;
                records_indent = Some(indent);
            }
            continue;
        }

        if let Some(ri) = records_indent {
            if indent <= ri {
                break;
            }
        }

        let rec_indent = match record_indent {
            Some(r) => r,
            None => {
                record_indent = Some(indent);
                indent
            }
        };

        if indent == rec_indent {
            let (left, right) = match trimmed.split_once(':') {
                Some((a, b)) => (a.trim(), b.trim()),
                None => (trimmed, ""),
            };
            let key = unquote_dsh(left);
            if is_dsh_browser_session(&key) {
                current_key = None;
            } else {
                current_key = Some(key.clone());
                let value = unquote_dsh(right);
                if !value.is_empty() {
                    out.entry(key).or_insert(value);
                }
            }
            continue;
        }

        if indent > rec_indent {
            let Some(ref ck) = current_key else {
                continue;
            };
            if let Some((field, value)) = trimmed.split_once(':') {
                let field = field.trim();
                let value = unquote_dsh(value);
                if !value.is_empty() && matches!(field, "apiKey" | "key" | "token" | "secret") {
                    out.entry(ck.clone()).or_insert(value);
                }
            }
        }
    }
    out
}

fn map_dsh_protocol(api: Option<&str>) -> &'static str {
    match api.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "anthropic" => "anthropic",
        "gemini" | "google" => "gemini",
        _ => "openai",
    }
}

fn resolve_dsh_secret(
    creds: &HashMap<String, String>,
    pid: &str,
    credential_key: Option<&str>,
    api_key_env: Option<&str>,
    inline_api_key: Option<&str>,
) -> String {
    let candidates = [
        credential_key.map(|s| s.to_string()),
        Some(format!("providers/{}", pid)),
        Some(format!("llm/{}", pid)),
        Some(pid.to_string()),
    ];
    for key in candidates.into_iter().flatten() {
        if let Some(v) = creds.get(&key) {
            let t = v.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    if let Some(env) = api_key_env {
        if let Ok(v) = std::env::var(env) {
            let t = v.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    if let Some(v) = inline_api_key {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    String::new()
}

#[allow(clippy::too_many_arguments)]
fn build_dsh_provider_endpoint(
    pid: &str,
    display: Option<String>,
    base_url: String,
    api: Option<&str>,
    api_key_env: Option<&str>,
    credential_key: Option<&str>,
    inline_api_key: Option<&str>,
    mut models: Vec<String>,
    creds: &HashMap<String, String>,
) -> ResolvedEndpointSecret {
    let protocol = map_dsh_protocol(api);
    let secret = resolve_dsh_secret(creds, pid, credential_key, api_key_env, inline_api_key);
    let is_local = is_local_host(&base_url);
    let key_masked = if is_local && is_placeholder_local_key(&secret) {
        String::new()
    } else {
        mask_secret(&secret)
    };
    let mut seen = std::collections::HashSet::new();
    models.retain(|m| seen.insert(m.to_ascii_lowercase()));
    sort_models_priority(&mut models);
    let model_hint = models.first().cloned().unwrap_or_default();
    let auth_header_mode = match protocol {
        "anthropic" => "x-api-key",
        "gemini" => "x-goog-api-key",
        _ => "bearer",
    };
    let display_name = display
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| pid.to_string());

    ResolvedEndpointSecret {
        info: DiscoveredEndpoint {
            id: format!("dsh-prov-{}", pid),
            label: format!("DSH · {} ({})", display_name, extract_host_hint(&base_url)),
            protocol: protocol.to_string(),
            base_url: base_url.clone(),
            model_hint,
            has_key: !secret.is_empty(),
            key_masked,
            source_label: "DSH 配置渠道".into(),
            available_models: models,
            is_local,
            auth_header_mode: auth_header_mode.into(),
            app_id: "dsh".into(),
            app_name: "DSH".into(),
            agent_display_name: display_name,
            route_summary: summarize_route(&base_url, is_local),
            bound_agents: vec!["DSH 模型配置".into()],
            active_model_hint: None,
            local_reachable: None,
            health_status: "unknown".into(),
            health_reason: None,
        },
        raw_key: secret,
    }
}

/// Parses DSH custom provider configuration (JSON or YAML) into resolved endpoints.
#[cfg(test)]
pub(crate) fn parse_dsh_providers_config(
    raw: &str,
    creds: &HashMap<String, String>,
) -> Vec<ResolvedEndpointSecret> {
    parse_dsh_providers_config_with(raw, creds, false)
}

pub(crate) fn parse_dsh_providers_config_with(
    raw: &str,
    creds: &HashMap<String, String>,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        parse_dsh_providers_json(trimmed, creds, allow_invalid_url)
    } else {
        parse_dsh_providers_yaml(raw, creds, allow_invalid_url)
    }
}

fn parse_dsh_providers_json(
    raw: &str,
    creds: &HashMap<String, String>,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    let mut roots: Vec<&serde_json::Map<String, Value>> = Vec::new();
    if let Some(m) = v.get("providers").and_then(|x| x.as_object()) {
        roots.push(m);
    }
    if let Some(m) = v
        .pointer("/llm-pi-ai/providers")
        .and_then(|x| x.as_object())
    {
        roots.push(m);
    }

    for providers in roots {
        for (pid, pv) in providers {
            let Some(obj) = pv.as_object() else {
                continue;
            };
            if obj.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            let pick = |keys: &[&str]| -> Option<String> {
                keys.iter().find_map(|k| {
                    obj.get(*k)
                        .and_then(|s| s.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
            };
            let Some(base_url) = pick(&["baseURL", "baseUrl", "url"]) else {
                continue;
            };
            if !allow_invalid_url
                && !(base_url.starts_with("http://") || base_url.starts_with("https://"))
            {
                continue;
            }
            let display = pick(&["displayName", "name"]);
            let api = pick(&["api", "protocol"]);
            let api_key_env = pick(&["apiKeyEnv"]);
            let credential_key = pick(&["credentialKey"]);
            let inline_key = pick(&["apiKey"]);

            let mut models: Vec<String> = Vec::new();
            if let Some(arr) = obj.get("models").and_then(|m| m.as_array()) {
                for item in arr {
                    if let Some(id) = item.as_str() {
                        models.push(id.to_string());
                    } else if let Some(id) = item.get("id").and_then(|s| s.as_str()) {
                        models.push(id.to_string());
                    }
                }
            } else if let Some(m) = obj.get("models").and_then(|m| m.as_object()) {
                models.extend(m.keys().cloned());
            }

            out.push(build_dsh_provider_endpoint(
                pid,
                display,
                base_url,
                api.as_deref(),
                api_key_env.as_deref(),
                credential_key.as_deref(),
                inline_key.as_deref(),
                models,
                creds,
            ));
        }
    }
    out
}

struct DshProviderDraft {
    pid: String,
    display: Option<String>,
    base_url: Option<String>,
    api: Option<String>,
    api_key_env: Option<String>,
    credential_key: Option<String>,
    inline_key: Option<String>,
    models: Vec<String>,
    enabled: bool,
}

fn parse_dsh_providers_yaml(
    raw: &str,
    creds: &HashMap<String, String>,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let lines: Vec<&str> = raw.lines().collect();
    let mut providers_indent: Option<usize> = None;
    let mut start_idx: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t == "providers:" {
            let no_tab = line.replace('\t', "  ");
            providers_indent = Some(no_tab.len() - no_tab.trim_start().len());
            start_idx = Some(i + 1);
            break;
        }
    }
    let (Some(pind), Some(start)) = (providers_indent, start_idx) else {
        return Vec::new();
    };

    let mut drafts: Vec<DshProviderDraft> = Vec::new();
    let mut prov_indent: Option<usize> = None;
    let mut in_models = false;
    let mut models_indent = 0usize;

    for line in lines.iter().skip(start) {
        let no_tab = line.replace('\t', "  ");
        let t = no_tab.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let indent = no_tab.len() - no_tab.trim_start().len();
        if indent <= pind {
            break;
        }

        let pi = match prov_indent {
            Some(p) => p,
            None => {
                prov_indent = Some(indent);
                indent
            }
        };

        if indent == pi {
            let (left, right) = match t.split_once(':') {
                Some((a, b)) => (a.trim(), b.trim()),
                None => (t, ""),
            };
            let pid = unquote_dsh(left);
            in_models = false;
            drafts.push(DshProviderDraft {
                pid,
                display: None,
                base_url: None,
                api: None,
                api_key_env: None,
                credential_key: None,
                inline_key: if right.is_empty() {
                    None
                } else {
                    Some(unquote_dsh(right))
                },
                models: Vec::new(),
                enabled: true,
            });
            continue;
        }

        if indent > pi {
            if in_models {
                if indent <= models_indent && !t.starts_with('-') {
                    in_models = false;
                } else {
                    if t.starts_with('-') && indent >= models_indent {
                        let item = t.trim_start_matches('-').trim();
                        if !item.is_empty() {
                            let model_id = match item.split_once(':') {
                                Some((k, v)) => {
                                    let key = k.trim();
                                    if key == "id" || key == "name" {
                                        unquote_dsh(v)
                                    } else {
                                        unquote_dsh(item)
                                    }
                                }
                                None => unquote_dsh(item),
                            };
                            if !model_id.is_empty() {
                                if let Some(d) = drafts.last_mut() {
                                    d.models.push(model_id);
                                }
                            }
                        }
                    }
                    continue;
                }
            }

            if let Some((field, value)) = t.split_once(':') {
                let field = field.trim();
                let value = unquote_dsh(value);
                let Some(d) = drafts.last_mut() else {
                    continue;
                };
                match field {
                    "displayName" | "name" => d.display = Some(value),
                    "baseURL" | "baseUrl" | "url" => d.base_url = Some(value),
                    "api" | "protocol" => d.api = Some(value),
                    "apiKeyEnv" => d.api_key_env = Some(value),
                    "credentialKey" => d.credential_key = Some(value),
                    "apiKey" => d.inline_key = Some(value),
                    "enabled" => {
                        if value.eq_ignore_ascii_case("false") || value == "0" {
                            d.enabled = false;
                        }
                    }
                    "models" => {
                        if value.is_empty() {
                            in_models = true;
                            models_indent = indent;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    for d in drafts {
        if !d.enabled {
            continue;
        }
        let Some(base_url) = d.base_url.clone() else {
            continue;
        };
        if !allow_invalid_url
            && !(base_url.starts_with("http://") || base_url.starts_with("https://"))
        {
            continue;
        }
        out.push(build_dsh_provider_endpoint(
            &d.pid,
            d.display,
            base_url,
            d.api.as_deref(),
            d.api_key_env.as_deref(),
            d.credential_key.as_deref(),
            d.inline_key.as_deref(),
            d.models,
            creds,
        ));
    }
    out
}

/// Reads DSH's `agy-link` subscription bridge model catalog and account count.
fn parse_dsh_agy_link(dsh_home: &Path) -> Option<ResolvedEndpointSecret> {
    let catalog =
        std::fs::read_to_string(dsh_home.join("agy-link").join("model-catalog.json")).ok()?;
    let v = serde_json::from_str::<Value>(&catalog).ok()?;

    let mut models: Vec<String> = Vec::new();
    if let Some(arr) = v
        .pointer("/current/models")
        .and_then(|m| m.as_array())
    {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|s| s.as_str()) {
                let id = id.trim();
                if !id.is_empty() {
                    models.push(id.to_string());
                }
            }
        }
    }
    if models.is_empty() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    models.retain(|m| seen.insert(m.to_ascii_lowercase()));
    sort_models_priority(&mut models);
    let model_hint = models.first().cloned().unwrap_or_default();

    let acc_count = std::fs::read_to_string(dsh_home.join("agy-accounts").join("pool.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| {
            v.get("accounts")
                .and_then(|a| a.as_array())
                .map(|a| a.len())
        })
        .unwrap_or(0);

    let route_summary = if acc_count > 0 {
        format!("DSH 内置 agy 订阅池（{} 个账号）", acc_count)
    } else {
        "DSH 内置 agy 订阅线路".to_string()
    };

    Some(ResolvedEndpointSecret {
        info: DiscoveredEndpoint {
            id: "dsh-agy-link".into(),
            label: "DSH · Agy-Link 订阅线路".into(),
            protocol: "gemini".into(),
            base_url: "agy-cli://dsh-agy-link".into(),
            model_hint,
            has_key: false,
            key_masked: String::new(),
            source_label: "DSH 插件订阅".into(),
            available_models: models,
            is_local: false,
            auth_header_mode: "x-goog-api-key".into(),
            app_id: "dsh".into(),
            app_name: "DSH".into(),
            agent_display_name: "Agy-Link 订阅线路".into(),
            route_summary,
            bound_agents: vec!["dsh-agy-link 插件".into()],
            active_model_hint: None,
            local_reachable: None,
            health_status: "oauth_managed".into(),
            health_reason: Some("官方 agy 订阅登录（无需填写连接密码）".into()),
        },
        raw_key: String::new(),
    })
}

fn discover_endpoints_internal() -> Vec<ResolvedEndpointSecret> {
    let mut out = Vec::new();
    let home = dirs::home_dir();

    // ZCode role/model bindings (~/.zcode/v2/agents-state.json)
    let zcode_bindings = home
        .as_ref()
        .and_then(|h| {
            std::fs::read_to_string(h.join(".zcode").join("v2").join("agents-state.json")).ok()
        })
        .map(|raw| parse_zcode_agent_bindings(&raw))
        .unwrap_or_default();

    // 0. ZCode real provider registry (~/.zcode/v2/config.json)
    if let Some(ref h) = home {
        if let Ok(raw) = std::fs::read_to_string(h.join(".zcode").join("v2").join("config.json")) {
            for mut ep in parse_zcode_config_providers(&raw) {
                if let Some(binding) = zcode_bindings.get(&ep.info.id["zcode-prov-".len()..]) {
                    ep.info.bound_agents = binding.0.clone();
                    if let Some(model) = binding.1.clone() {
                        ep.info.active_model_hint = Some(model.clone());
                        ep.info.available_models.retain(|m| !m.eq_ignore_ascii_case(&model));
                        ep.info.available_models.insert(0, model.clone());
                        ep.info.model_hint = model;
                    }
                }
                push_unique_endpoint(&mut out, ep);
            }
        }
    }

    // 1. Claude Code (~/.claude/settings.json)
    if let Some(ref h) = home {
        let claude_path = h.join(".claude").join("settings.json");
        if let Ok(raw) = std::fs::read_to_string(&claude_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                let env_obj = v.get("env").and_then(|e| e.as_object());
                let base_url = env_obj
                    .and_then(|e| e.get("ANTHROPIC_BASE_URL"))
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "https://api.anthropic.com".to_string());
                let auth_token = env_obj
                    .and_then(|e| e.get("ANTHROPIC_AUTH_TOKEN"))
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let api_key_env = env_obj
                    .and_then(|e| e.get("ANTHROPIC_API_KEY"))
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let key = auth_token.clone().or(api_key_env).unwrap_or_default();
                let model = v
                    .get("model")
                    .and_then(|s| s.as_str())
                    .or_else(|| {
                        env_obj
                            .and_then(|e| e.get("ANTHROPIC_MODEL"))
                            .and_then(|s| s.as_str())
                    })
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let auth_header_mode = if auth_token.is_some() {
                    "bearer"
                } else {
                    "x-api-key"
                };
                if !key.is_empty() || base_url != "https://api.anthropic.com" {
                    let is_local = is_local_host(&base_url);
                    let key_masked = if is_local && is_placeholder_local_key(&key) {
                        String::new()
                    } else {
                        mask_secret(&key)
                    };
                    push_unique_endpoint(
                        &mut out,
                        ResolvedEndpointSecret {
                            info: DiscoveredEndpoint {
                                id: "local-claude-code".into(),
                                label: format!("Claude Code ({})", extract_host_hint(&base_url)),
                                protocol: "anthropic".into(),
                                base_url: base_url.clone(),
                                model_hint: model.clone(),
                                has_key: !key.is_empty(),
                                key_masked,
                                source_label: "Claude Code 本机配置".into(),
                                available_models: Vec::new(),
                                is_local,
                                auth_header_mode: auth_header_mode.into(),
                                app_id: "claude".into(),
                                app_name: "Claude Code".into(),
                                agent_display_name: "Claude Code 主配置".into(),
                                route_summary: summarize_route(&base_url, is_local),
                                bound_agents: vec!["Claude Code 终端与插件主通道".into()],
                                active_model_hint: if model.trim().is_empty() {
                                    None
                                } else {
                                    Some(model.clone())
                                },
                                local_reachable: None, health_status: "unknown".into(), health_reason: None,
                            },
                            raw_key: key,
                        },
                    );
                }
            }
        }

        // 2. Codex CLI (~/.codex/config.toml + ~/.codex/auth.json)
        let codex_dir = h.join(".codex");
        let codex_cfg = std::fs::read_to_string(codex_dir.join("config.toml")).ok();
        let codex_auth = std::fs::read_to_string(codex_dir.join("auth.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok());
        if codex_cfg.is_some() || codex_auth.is_some() {
            let mut base_url = "https://api.openai.com/v1".to_string();
            let mut model = String::new();
            if let Some(ref cfg) = codex_cfg {
                for line in cfg.lines() {
                    let l = line.trim();
                    if let Some(rest) = l.strip_prefix("base_url") {
                        if let Some(val) = rest.split('=').nth(1) {
                            let clean = val.trim().trim_matches('"').trim_matches('\'');
                            if clean.starts_with("http") {
                                base_url = clean.to_string();
                            }
                        }
                    } else if let Some(rest) = l
                        .strip_prefix("model ")
                        .or_else(|| l.strip_prefix("model="))
                    {
                        if let Some(val) = rest.split('=').last() {
                            let clean = val.trim().trim_matches('"').trim_matches('\'');
                            if !clean.is_empty() {
                                model = clean.to_string();
                            }
                        }
                    }
                }
            }
            let key = codex_auth
                .as_ref()
                .and_then(|v| {
                    v.get("OPENAI_API_KEY")
                        .or_else(|| v.pointer("/tokens/access_token"))
                        .and_then(|s| s.as_str())
                })
                .unwrap_or("")
                .trim()
                .to_string();
            if !key.is_empty() || base_url != "https://api.openai.com/v1" {
                let is_local = is_local_host(&base_url);
                let key_masked = if is_local && is_placeholder_local_key(&key) {
                    String::new()
                } else {
                    mask_secret(&key)
                };
                push_unique_endpoint(
                    &mut out,
                    ResolvedEndpointSecret {
                        info: DiscoveredEndpoint {
                            id: "local-codex".into(),
                            label: format!("Codex ({})", extract_host_hint(&base_url)),
                            protocol: "openai".into(),
                            base_url: base_url.clone(),
                            model_hint: model.clone(),
                            has_key: !key.is_empty(),
                            key_masked,
                            source_label: "Codex 本机配置".into(),
                            available_models: Vec::new(),
                            is_local,
                            auth_header_mode: "bearer".into(),
                            app_id: "codex".into(),
                            app_name: "Codex".into(),
                            agent_display_name: "Codex 主配置".into(),
                            route_summary: summarize_route(&base_url, is_local),
                            bound_agents: vec!["Codex CLI 主通道".into()],
                            active_model_hint: if model.trim().is_empty() {
                                None
                            } else {
                                Some(model.clone())
                            },
                            local_reachable: None, health_status: "unknown".into(), health_reason: None,
                        },
                        raw_key: key,
                    },
                );
            }
        }
    }

    // 3. ZCode built-in connection credentials (reusing existing zcode_discovery)
    let zc = discover_zcode_connection();
    if let Some(token) = zc.credential_token.filter(|s| !s.trim().is_empty()) {
        let registry = read_zcode_registry_json(home.as_ref());
        let zcode_provider = registry
            .as_ref()
            .and_then(|v| v.get("provider"))
            .and_then(|p| p.get(&zc.provider_id));
        let provider_enabled = zcode_provider
            .and_then(|pv| pv.get("enabled"))
            .and_then(|v| v.as_bool());
        let provider_sys_disabled = zcode_provider
            .and_then(|pv| pv.get("systemDisabledReason"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let zcode_disabled_reason: Option<String> = if !zc.entitled
            || provider_enabled == Some(false)
            || provider_sys_disabled.is_some()
        {
            let code = provider_sys_disabled
                .as_deref()
                .or(zc.reason.as_deref())
                .unwrap_or("");
            let friendly = if code.contains("not_entitled") {
                "ZCode 已标记无套餐权限或套餐已到期".to_string()
            } else if code.contains("oauth_provider_inactive") {
                "ZCode 内置登录通道未启用".to_string()
            } else {
                "软件内已停用此配置".to_string()
            };
            Some(friendly)
        } else {
            None
        };
        let matched = registry.as_ref().and_then(|v| {
            v.get("provider")
                .and_then(|p| p.get(&zc.provider_id))
                .and_then(|pv| {
                    let options = pv.get("options");
                    let pick = |key: &str| {
                        options
                            .and_then(|o| o.get(key))
                            .and_then(|s| s.as_str())
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                    };
                    let base = pick("baseURL")
                        .or_else(|| pick("baseUrl"))
                        .or_else(|| pick("api"))?;
                    let mut models: Vec<String> = pv
                        .get("models")
                        .and_then(|m| m.as_object())
                        .map(|m| m.keys().cloned().collect())
                        .unwrap_or_default();
                    sort_models_priority(&mut models);
                    Some((base, models))
                })
        });
        let (z_url, z_models) = matched.unwrap_or_else(|| {
            let fallback = if zc.family.eq_ignore_ascii_case("bigmodel") {
                "https://open.bigmodel.cn/api/anthropic"
            } else {
                "https://api.z.ai/api/anthropic"
            };
            (fallback.to_string(), Vec::new())
        });
        let is_local = is_local_host(&z_url);
        let key_masked = if is_local && is_placeholder_local_key(&token) {
            String::new()
        } else {
            mask_secret(&token)
        };
        let already = out.iter().any(|e| {
            e.info.protocol == "anthropic"
                && normalize_url_key(&e.info.base_url) == normalize_url_key(&z_url)
                && e.info.key_masked == key_masked
        });
        if !already {
            let is_bigmodel = zc.family.eq_ignore_ascii_case("bigmodel");
            let agent_display_name = if is_bigmodel {
                "智谱编程套餐".to_string()
            } else {
                "Z.ai 编程套餐".to_string()
            };
            let plan_selected = home
                .as_ref()
                .and_then(|h| {
                    std::fs::read_to_string(h.join(".zcode").join("v2").join("setting.json")).ok()
                })
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .and_then(|v| {
                    v.get("modelProviderFamilySelectedKeys")
                        .and_then(|k| k.as_array())
                        .map(|arr| {
                            arr.iter().filter_map(|x| x.as_str()).any(|k| {
                                k.eq_ignore_ascii_case("coding-plan")
                                    || k.eq_ignore_ascii_case("start-plan")
                            })
                        })
                })
                .unwrap_or(false);
            let bound_agents = if zcode_disabled_reason.is_some() {
                Vec::new()
            } else if plan_selected {
                vec!["ZCode 默认套餐通道".to_string()]
            } else {
                Vec::new()
            };
            let (health_status, health_reason) = match zcode_disabled_reason {
                Some(reason) => ("disabled_in_app".to_string(), Some(reason)),
                None => ("unknown".to_string(), None),
            };
            push_unique_endpoint(
                &mut out,
                ResolvedEndpointSecret {
                    info: DiscoveredEndpoint {
                        id: "local-zcode".into(),
                        label: format!("ZCode 智谱通道 ({})", extract_host_hint(&z_url)),
                        protocol: "anthropic".into(),
                        base_url: z_url.clone(),
                        model_hint: z_models.first().cloned().unwrap_or_default(),
                        has_key: true,
                        key_masked,
                        source_label: "ZCode 本地凭据".into(),
                        available_models: z_models,
                        is_local,
                        auth_header_mode: "bearer".into(),
                        app_id: "zcode".into(),
                        app_name: "ZCode".into(),
                        agent_display_name,
                        route_summary: summarize_route(&z_url, is_local),
                        bound_agents,
                        active_model_hint: None,
                        local_reachable: None, health_status, health_reason,
                    },
                    raw_key: token,
                },
            );
        }
    }

    // 4. Environment variables (OPENAI_API_KEY / ANTHROPIC_API_KEY / GEMINI_API_KEY)
    if let Ok(key) = std::env::var("OPENAI_API_KEY") {
        if !key.trim().is_empty() {
            let base = std::env::var("OPENAI_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.openai.com/v1".into());
            let is_local = is_local_host(&base);
            let key_masked = if is_local && is_placeholder_local_key(&key) {
                String::new()
            } else {
                mask_secret(&key)
            };
            push_unique_endpoint(
                &mut out,
                ResolvedEndpointSecret {
                    info: DiscoveredEndpoint {
                        id: "env-openai".into(),
                        label: format!("环境变量 OpenAI ({})", extract_host_hint(&base)),
                        protocol: "openai".into(),
                        base_url: base.clone(),
                        model_hint: String::new(),
                        has_key: true,
                        key_masked,
                        source_label: "系统环境变量".into(),
                        available_models: Vec::new(),
                        is_local,
                        auth_header_mode: "bearer".into(),
                        app_id: "env".into(),
                        app_name: "系统环境变量".into(),
                        agent_display_name: "OPENAI_API_KEY".into(),
                        route_summary: summarize_route(&base, is_local),
                        bound_agents: vec!["环境变量注入通道".into()],
                        active_model_hint: None,
                        local_reachable: None, health_status: "unknown".into(), health_reason: None,
                    },
                    raw_key: key.trim().to_string(),
                },
            );
        }
    }
    if let Ok(key) = std::env::var("ANTHROPIC_API_KEY") {
        if !key.trim().is_empty() {
            let base = std::env::var("ANTHROPIC_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.anthropic.com".into());
            let is_local = is_local_host(&base);
            let key_masked = if is_local && is_placeholder_local_key(&key) {
                String::new()
            } else {
                mask_secret(&key)
            };
            push_unique_endpoint(
                &mut out,
                ResolvedEndpointSecret {
                    info: DiscoveredEndpoint {
                        id: "env-anthropic".into(),
                        label: format!("环境变量 Claude ({})", extract_host_hint(&base)),
                        protocol: "anthropic".into(),
                        base_url: base.clone(),
                        model_hint: String::new(),
                        has_key: true,
                        key_masked,
                        source_label: "系统环境变量".into(),
                        available_models: Vec::new(),
                        is_local,
                        auth_header_mode: "x-api-key".into(),
                        app_id: "env".into(),
                        app_name: "系统环境变量".into(),
                        agent_display_name: "ANTHROPIC_API_KEY".into(),
                        route_summary: summarize_route(&base, is_local),
                        bound_agents: vec!["环境变量注入通道".into()],
                        active_model_hint: None,
                        local_reachable: None, health_status: "unknown".into(), health_reason: None,
                    },
                    raw_key: key.trim().to_string(),
                },
            );
        }
    }
    if let Ok(key) = std::env::var("GEMINI_API_KEY") {
        if !key.trim().is_empty() {
            let custom_base = std::env::var("GEMINI_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    std::env::var("GOOGLE_GEMINI_BASE_URL")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                });
            if !is_orphan_gemini_sk_key(&key, custom_base.as_deref()) {
                let base = custom_base
                    .unwrap_or_else(|| "https://generativelanguage.googleapis.com".into());
                let is_local = is_local_host(&base);
                let key_masked = if is_local && is_placeholder_local_key(&key) {
                    String::new()
                } else {
                    mask_secret(&key)
                };
                push_unique_endpoint(
                    &mut out,
                    ResolvedEndpointSecret {
                        info: DiscoveredEndpoint {
                            id: "env-gemini".into(),
                            label: format!("环境变量 Gemini ({})", extract_host_hint(&base)),
                            protocol: "gemini".into(),
                            base_url: base.clone(),
                            model_hint: "gemini-2.5-pro".into(),
                            has_key: true,
                            key_masked,
                            source_label: "系统环境变量".into(),
                            available_models: Vec::new(),
                            is_local,
                            auth_header_mode: "x-goog-api-key".into(),
                            app_id: "env".into(),
                            app_name: "系统环境变量".into(),
                            agent_display_name: "GEMINI_API_KEY".into(),
                            route_summary: summarize_route(&base, is_local),
                            bound_agents: vec!["环境变量注入通道".into()],
                            active_model_hint: None,
                            local_reachable: None, health_status: "unknown".into(), health_reason: None,
                        },
                        raw_key: key.trim().to_string(),
                    },
                );
            }
        }
    }

    // 5. Built-in local engine presets (Ollama & LM Studio) — only when host:port absent
    let has_host = |list: &[ResolvedEndpointSecret], needle: &str| {
        list.iter()
            .any(|e| extract_host_hint(&e.info.base_url).to_ascii_lowercase() == needle)
    };
    if !has_host(&out, "127.0.0.1:11434") && !has_host(&out, "localhost:11434") {
        push_unique_endpoint(
            &mut out,
            ResolvedEndpointSecret {
                info: DiscoveredEndpoint {
                    id: "local-ollama".into(),
                    label: "Ollama 本地引擎 (127.0.0.1:11434)".into(),
                    protocol: "openai".into(),
                    base_url: "http://127.0.0.1:11434/v1".into(),
                    model_hint: "qwen2.5:7b".into(),
                    has_key: false,
                    key_masked: "本地免 Key".into(),
                    source_label: "本地推理引擎".into(),
                    available_models: Vec::new(),
                    is_local: true,
                    auth_header_mode: "bearer".into(),
                    app_id: "local".into(),
                    app_name: "本机本地推理".into(),
                    agent_display_name: "Ollama".into(),
                    route_summary: summarize_route("http://127.0.0.1:11434/v1", true),
                    bound_agents: vec!["本机 Ollama 引擎".into()],
                    active_model_hint: Some("qwen2.5:7b".into()),
                    local_reachable: None, health_status: "unknown".into(), health_reason: None,
                },
                raw_key: "ollama".into(),
            },
        );
    }
    if !has_host(&out, "127.0.0.1:1234") && !has_host(&out, "localhost:1234") {
        push_unique_endpoint(
            &mut out,
            ResolvedEndpointSecret {
                info: DiscoveredEndpoint {
                    id: "local-lmstudio".into(),
                    label: "LM Studio 本地引擎 (127.0.0.1:1234)".into(),
                    protocol: "openai".into(),
                    base_url: "http://127.0.0.1:1234/v1".into(),
                    model_hint: "local-model".into(),
                    has_key: false,
                    key_masked: "本地免 Key".into(),
                    source_label: "本地推理引擎".into(),
                    available_models: Vec::new(),
                    is_local: true,
                    auth_header_mode: "bearer".into(),
                    app_id: "local".into(),
                    app_name: "本机本地推理".into(),
                    agent_display_name: "LM Studio".into(),
                    route_summary: summarize_route("http://127.0.0.1:1234/v1", true),
                    bound_agents: vec!["本机 LM Studio 引擎".into()],
                    active_model_hint: Some("local-model".into()),
                    local_reachable: None, health_status: "unknown".into(), health_reason: None,
                },
                raw_key: "lm-studio".into(),
            },
        );
    }

    // 6. DSH (DeepSeek Harness / DSH Desktop / DSH NEXT) native discovery.
    if let Some(dsh_home) = resolve_dsh_home_dir() {
        for ep in discover_dsh_endpoints_in_dir(&dsh_home, true, false) {
            push_unique_endpoint(&mut out, ep);
        }
    }

    // Probe every distinct local host:port once, in milliseconds, without blocking the UI.
    let mut local_probes: Vec<(String, bool)> = Vec::new();
    for ep in out.iter().filter(|e| e.info.is_local) {
        let host = extract_host_hint(&ep.info.base_url).to_ascii_lowercase();
        if !local_probes.iter().any(|(h, _)| h == &host) {
            local_probes.push((host, false));
        }
    }
    if !local_probes.is_empty() {
        std::thread::scope(|scope| {
            let handles: Vec<_> = local_probes
                .iter()
                .map(|(host, _)| {
                    let url = format!("http://{}", host);
                    scope.spawn(move || probe_local_tcp_reachable(&url))
                })
                .collect();
            for (idx, handle) in handles.into_iter().enumerate() {
                if let Ok(ok) = handle.join() {
                    local_probes[idx].1 = ok;
                }
            }
        });
    }
    for ep in out.iter_mut().filter(|e| e.info.is_local) {
        let host = extract_host_hint(&ep.info.base_url).to_ascii_lowercase();
        if let Some((_, ok)) = local_probes.iter().find(|(h, _)| h == &host) {
            ep.info.local_reachable = Some(*ok);
            if !*ok {
                ep.info.health_status = "offline_local".into();
                ep.info.health_reason = Some("本地端口未启动".into());
            }
        }
    }

    // Scientific stable ordering for a human-friendly overview.
    let tier = |e: &ResolvedEndpointSecret| -> u8 {
        if e.info.id == "local-claude-code" {
            0
        } else if e.info.health_status == "oauth_managed" {
            3
        } else if !e.info.bound_agents.is_empty()
            && (!e.info.is_local || e.info.local_reachable == Some(true))
        {
            1
        } else if !e.info.is_local {
            2
        } else if e.info.local_reachable == Some(true) {
            3
        } else {
            4
        }
    };
    out.sort_by_key(tier);
    out
}

pub(crate) fn discover_dsh_endpoints_in_dir(
    dsh_home: &Path,
    include_env_deepseek: bool,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    let creds = std::fs::read_to_string(dsh_home.join(".credentials.yaml"))
        .ok()
        .map(|raw| parse_dsh_credentials_yaml(&raw))
        .unwrap_or_default();

    let provider_files = [
        dsh_home.join("settings.yaml"),
        dsh_home
            .join("profiles")
            .join("desktop")
            .join("cordis.patch.yml"),
        dsh_home.join("settings.json"),
        dsh_home.join("providers.json"),
    ];
    for path in provider_files {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            for ep in parse_dsh_providers_config_with(&raw, &creds, allow_invalid_url) {
                push_unique_endpoint(&mut out, ep);
            }
        }
    }

    if let Some(ep) = parse_dsh_agy_link(dsh_home) {
        push_unique_endpoint(&mut out, ep);
    }

    let has_dsh_deepseek = out.iter().any(|e| {
        e.info.app_id == "dsh"
            && extract_host_hint(&e.info.base_url).to_ascii_lowercase() == "api.deepseek.com"
    });
    if !has_dsh_deepseek {
        let occupied_raw_keys: std::collections::HashSet<String> = out
            .iter()
            .filter(|e| e.info.app_id == "dsh")
            .map(|e| e.raw_key.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        let occupied_pids: std::collections::HashSet<String> = out
            .iter()
            .filter(|e| e.info.app_id == "dsh")
            .filter_map(|e| e.info.id.strip_prefix("dsh-prov-"))
            .map(|pid| pid.to_ascii_lowercase())
            .collect();

        let mut sorted_creds: Vec<(&String, &String)> = creds.iter().collect();
        sorted_creds.sort_by_key(|(k, _)| {
            let kl = k.to_ascii_lowercase();
            let priority = match kl.as_str() {
                "llm/deepseek" => 0,
                "deepseek" => 1,
                "providers/deepseek" => 2,
                _ => 3,
            };
            (priority, kl)
        });

        let cred_key = sorted_creds.into_iter().find_map(|(k, v)| {
            let kl = k.to_ascii_lowercase();
            let val = v.trim();
            if !kl.contains("deepseek") || val.is_empty() {
                return None;
            }
            if occupied_raw_keys.contains(val) {
                return None;
            }
            let bare_pid = kl
                .strip_prefix("providers/")
                .or_else(|| kl.strip_prefix("llm/"))
                .unwrap_or(&kl);
            if occupied_pids.contains(bare_pid) {
                return None;
            }
            Some(val.to_string())
        });
        let env_key = if include_env_deepseek {
            std::env::var("DEEPSEEK_API_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && !occupied_raw_keys.contains(s))
        } else {
            None
        };
        if let Some(raw_key) = cred_key.or(env_key) {
            let key_masked = mask_secret(&raw_key);
            out.push(ResolvedEndpointSecret {
                info: DiscoveredEndpoint {
                    id: "dsh-deepseek-official".into(),
                    label: "DSH · DeepSeek 官方接口 (api.deepseek.com)".into(),
                    protocol: "openai".into(),
                    base_url: "https://api.deepseek.com/v1".into(),
                    model_hint: "deepseek-chat".into(),
                    has_key: true,
                    key_masked,
                    source_label: "DSH 官方凭据".into(),
                    available_models: vec![
                        "deepseek-v4.1-flash".into(),
                        "deepseek-chat".into(),
                        "deepseek-reasoner".into(),
                    ],
                    is_local: false,
                    auth_header_mode: "bearer".into(),
                    app_id: "dsh".into(),
                    app_name: "DSH".into(),
                    agent_display_name: "DeepSeek 官方接口".into(),
                    route_summary: summarize_route("https://api.deepseek.com/v1", false),
                    bound_agents: vec!["DSH 官方 DeepSeek".into()],
                    active_model_hint: None,
                    local_reachable: None,
                    health_status: "unknown".into(),
                    health_reason: None,
                },
                raw_key,
            });
        }
    }
    out
}

pub(crate) fn discover_dsh_endpoints_for_limits() -> Vec<ResolvedEndpointSecret> {
    let Some(dsh_home) = resolve_dsh_home_dir() else {
        return Vec::new();
    };
    discover_dsh_endpoints_in_dir(&dsh_home, false, true)
}

pub fn discover_local_endpoints() -> Vec<DiscoveredEndpoint> {
    discover_endpoints_internal()
        .into_iter()
        .map(|e| e.info)
        .collect()
}

fn merge_live_models(
    live: Vec<String>,
    static_models: &[String],
    active_hint: Option<&str>,
) -> Vec<String> {
    let mut merged: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for m in live.into_iter().chain(static_models.iter().cloned()) {
        if seen.insert(m.to_ascii_lowercase()) {
            merged.push(m);
        }
    }
    sort_models_priority(&mut merged);
    if let Some(hint) = active_hint {
        if let Some(pos) = merged.iter().position(|m| m.eq_ignore_ascii_case(hint)) {
            let item = merged.remove(pos);
            merged.insert(0, item);
        }
    }
    merged
}

fn health_cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(HEALTH_CACHE_FILE)
}

fn load_health_cache(data_dir: Option<&Path>) -> HealthCacheFile {
    let Some(dir) = data_dir else {
        return HealthCacheFile {
            version: 1,
            entries: HashMap::new(),
        };
    };
    std::fs::read(health_cache_path(dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HealthCacheFile>(&bytes).ok())
        .unwrap_or_else(|| HealthCacheFile {
            version: 1,
            entries: HashMap::new(),
        })
}

fn persist_health_cache(data_dir: Option<&Path>, cache: &HealthCacheFile) {
    let Some(dir) = data_dir else {
        return;
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(cache) {
        let _ = atomic_write_bytes(&health_cache_path(dir), &bytes);
    }
}

/// Cache key that never contains a plaintext secret (uses the masked key only).
fn health_cache_key(info: &DiscoveredEndpoint, probe_model: &str) -> String {
    format!(
        "{}|{}|{}|{}",
        info.id,
        normalize_url_key(&info.base_url),
        info.key_masked,
        probe_model.to_ascii_lowercase()
    )
}

fn html_response_body(body: &str) -> bool {
    let head: String = body
        .trim_start()
        .chars()
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn short_error_summary(body: &str) -> Option<String> {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return None;
    };
    let pick = |val: Option<&Value>| -> Option<String> {
        val.and_then(|x| x.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(80).collect())
    };
    let error = v.get("error");
    pick(error.and_then(|e| e.get("message")))
        .or_else(|| pick(error.and_then(|e| e.get("msg"))))
        .or_else(|| pick(v.get("msg")))
        .or_else(|| pick(v.get("message")))
        .or_else(|| pick(error.filter(|e| e.is_string())))
}

fn extract_business_code(v: &Value) -> Option<String> {
    let as_code = |val: Option<&Value>| -> Option<String> {
        match val {
            Some(Value::Number(n)) => Some(n.to_string()),
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            _ => None,
        }
    };
    let error = v.get("error");
    as_code(v.get("code"))
        .or_else(|| error.and_then(|e| as_code(e.get("code"))))
        .or_else(|| error.and_then(|e| as_code(e.get("type"))))
}

fn code_is_bad(code: &str) -> bool {
    match code.parse::<i64>() {
        Ok(n) => n != 0 && n != 200,
        Err(_) => {
            let l = code.to_ascii_lowercase();
            !l.is_empty() && l != "success" && l != "ok"
        }
    }
}

fn format_quota_reason(code: Option<&str>, summary: Option<&str>) -> String {
    let mut reason = String::from("余额不足或套餐额度已耗尽");
    match (code, summary) {
        (Some(c), Some(s)) => reason.push_str(&format!("（{}：{}）", c, s)),
        (Some(c), None) => reason.push_str(&format!("（{}）", c)),
        (None, Some(s)) => reason.push_str(&format!("：{}", s)),
        (None, None) => {}
    }
    reason
}

/// Classifies a real 1-token liveness `POST` by HTTP status and body, telling a
/// genuinely dead key/quota apart from a transient rate-limit or a non-API page.
pub(crate) fn classify_liveness_post_result(
    status_code: u16,
    body: &str,
) -> (String, Option<String>) {
    if html_response_body(body) {
        return (
            "unreachable".to_string(),
            Some("目标地址返回网页而非 API 接口，可能已失效".to_string()),
        );
    }
    let lower = body.to_ascii_lowercase();
    let summary = short_error_summary(body);
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let code = parsed.as_ref().and_then(extract_business_code);

    let quota_kw = lower.contains("insufficient_balance")
        || lower.contains("insufficient balance")
        || lower.contains("insufficient_quota")
        || lower.contains("exceed quota")
        || lower.contains("no resource package")
        || lower.contains("余额不足")
        || lower.contains("欠费")
        || lower.contains("无可用资源包")
        || lower.contains("额度已耗尽")
        || lower.contains("额度不足");
    let auth_kw = lower.contains("invalid_api_key")
        || lower.contains("invalid api key")
        || lower.contains("unauthorized")
        || lower.contains("authentication")
        || lower.contains("未授权")
        || lower.contains("授权 token")
        || lower.contains("授权token")
        || lower.contains("revoked")
        || lower.contains("expired");

    match status_code {
        200..=299 => {
            let has_err = parsed
                .as_ref()
                .map(|v| {
                    let success_false =
                        v.get("success").and_then(|s| s.as_bool()) == Some(false);
                    let has_error_obj = v
                        .get("error")
                        .map(|e| {
                            !e.is_null()
                                && !(e.as_object().map(|o| o.is_empty()).unwrap_or(false))
                                && !(e.as_str().map(|s| s.trim().is_empty()).unwrap_or(false))
                        })
                        .unwrap_or(false);
                    let code_bad = code.as_deref().map(code_is_bad).unwrap_or(false);
                    success_false || has_error_obj || code_bad
                })
                .unwrap_or(false);
            if !has_err {
                return ("alive".to_string(), None);
            }
            let code_str = code.as_deref().unwrap_or("");
            if matches!(code_str, "1113" | "1008" | "1005" | "402") || quota_kw {
                return (
                    "quota_exhausted".to_string(),
                    Some(format_quota_reason(code.as_deref(), summary.as_deref())),
                );
            }
            if matches!(code_str, "401" | "403") || auth_kw {
                let reason = summary
                    .clone()
                    .filter(|s| has_cjk(s))
                    .unwrap_or_else(|| "密钥已失效或未授权".to_string());
                return ("auth_failed".to_string(), Some(reason));
            }
            let reason = summary.unwrap_or_else(|| "服务返回业务错误".to_string());
            ("unreachable".to_string(), Some(reason))
        }
        401 | 403 => {
            let reason = summary
                .clone()
                .filter(|s| has_cjk(s))
                .unwrap_or_else(|| "密钥已失效或未授权\n[技术详情] HTTP 401/403".to_string());
            ("auth_failed".to_string(), Some(reason))
        }
        402 => {
            let reason = summary
                .map(|s| {
                    if has_cjk(&s) {
                        s
                    } else {
                        format!("账户余额不足（{}）", s)
                    }
                })
                .unwrap_or_else(|| "账户余额不足或额度已耗尽\n[技术详情] HTTP 402".to_string());
            ("quota_exhausted".to_string(), Some(reason))
        }
        429 => {
            let rate_hit = lower.contains("1113")
                || lower.contains("1008")
                || lower.contains("1005")
                || lower.contains("insufficient")
                || lower.contains("quota")
                || lower.contains("balance")
                || lower.contains("resource package")
                || lower.contains("余额不足")
                || lower.contains("无可用资源包")
                || lower.contains("充值")
                || lower.contains("欠费")
                || lower.contains("credit")
                || lower.contains("billing")
                || lower.contains("plan")
                || lower.contains("expired");
            if rate_hit {
                (
                    "quota_exhausted".to_string(),
                    Some(format_quota_reason(code.as_deref(), summary.as_deref())),
                )
            } else {
                (
                    "rate_limited".to_string(),
                    Some("触发临时限流，渠道本身可用".to_string()),
                )
            }
        }
        400 | 404 | 422 => {
            if quota_kw {
                return (
                    "quota_exhausted".to_string(),
                    Some(format_quota_reason(code.as_deref(), summary.as_deref())),
                );
            }
            if auth_kw {
                let reason = summary
                    .clone()
                    .filter(|s| has_cjk(s))
                    .unwrap_or_else(|| "密钥已失效或未授权".to_string());
                return ("auth_failed".to_string(), Some(reason));
            }
            let short_msg = summary.unwrap_or_else(|| {
                let t: String = body.trim().chars().take(60).collect();
                if t.is_empty() {
                    "无响应内容".to_string()
                } else {
                    t
                }
            });
            (
                "unreachable".to_string(),
                Some(crate::log_vault::LogVault::redact(&format!(
                    "接口暂时无法访问，请检查配置后重试\n[技术详情] HTTP {}：{}",
                    status_code, short_msg
                ))),
            )
        }
        code => (
            "unreachable".to_string(),
            Some(format!("对方服务暂时异常，请稍后重试\n[技术详情] HTTP {}", code)),
        ),
    }
}

fn normalize_protocol(protocol: &str) -> &'static str {
    match protocol.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "claude" => "anthropic",
        "gemini" | "google" => "gemini",
        _ => "openai",
    }
}

/// Sends the minimal 1-token inference request (no `temperature`, no `tools`,
/// no `thinking`) so reasoning models and relays all accept it.
async fn send_liveness_post(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
) -> Result<(u16, String, u64), String> {
    let base = base_url.trim().trim_end_matches('/');
    let started = Instant::now();
    let (url, payload, builder) = match protocol {
        "anthropic" => {
            let endpoint = if base.ends_with("/v1/messages") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{}/messages", base)
            } else {
                format!("{}/v1/messages", base)
            };
            let payload = json!({
                "model": model,
                "max_tokens": 1,
                "messages": [{ "role": "user", "content": "1" }]
            });
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json")
                .header("anthropic-version", "2023-06-01")
                .header("User-Agent", "claude-cli/2.1.0");
            if !api_key.is_empty() {
                b = b
                    .header("x-api-key", api_key)
                    .header("authorization", format!("Bearer {}", api_key));
            }
            (endpoint, payload, b)
        }
        "gemini" => {
            let endpoint = if base.contains(":generateContent") {
                base.to_string()
            } else if base.ends_with("/v1beta") || base.ends_with("/v1") {
                format!("{}/models/{}:generateContent", base, model)
            } else {
                format!("{}/v1beta/models/{}:generateContent", base, model)
            };
            let payload = json!({
                "contents": [{ "role": "user", "parts": [{ "text": "1" }] }],
                "generationConfig": { "maxOutputTokens": 1 }
            });
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json");
            if !api_key.is_empty() {
                b = b.header("x-goog-api-key", api_key);
            }
            (endpoint, payload, b)
        }
        _ => {
            let endpoint = if base.ends_with("/chat/completions") {
                base.to_string()
            } else if has_api_version_suffix(base) {
                format!("{}/chat/completions", base)
            } else {
                format!("{}/v1/chat/completions", base)
            };
            let payload = json!({
                "model": model,
                "max_tokens": 1,
                "messages": [{ "role": "user", "content": "1" }]
            });
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json");
            if !api_key.is_empty() {
                b = b.header("authorization", format!("Bearer {}", api_key));
            }
            (endpoint, payload, b)
        }
    };
    let resp = builder
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("请求失败 ({}): {}", extract_host_hint(&url), e))?;
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    Ok((status, body, started.elapsed().as_millis() as u64))
}

async fn fetch_models_via_get(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
) -> (u16, Vec<String>) {
    let url = models_endpoint_url(protocol, base_url);
    match build_models_request(client, protocol, &url, api_key).send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            let mut models = parse_models_response(&body);
            sort_models_priority(&mut models);
            (status, models)
        }
        Err(_) => (0, Vec::new()),
    }
}

/// Only definitive auth/billing/alive outcomes belong in the 30-minute disk cache;
/// transient timeouts / unreachable blips must never trap a healthy endpoint for 30 min.
pub(crate) fn should_cache_health_status(status: &str) -> bool {
    matches!(
        status,
        "alive" | "rate_limited" | "auth_failed" | "quota_exhausted"
    )
}

/// Only pure local inference engines (Ollama :11434 / LM Studio :1234) use a tight 5s cap;
/// cloud APIs and local cloud-relay proxies (e.g. :8787 forwarding to thinking models) get 18s.
pub(crate) fn liveness_probe_timeout(info: &DiscoveredEndpoint) -> Duration {
    let is_pure_local_engine = info.id == "local-ollama"
        || info.id == "local-lmstudio"
        || matches!(url_port(&info.base_url), Some(11434) | Some(1234));
    if is_pure_local_engine {
        Duration::from_millis(5_000)
    } else {
        Duration::from_millis(18_000)
    }
}

/// Real 1-token liveness check with a 30-minute local disk cache (mask-only,
/// never stores a plaintext secret) so re-opening the panel is instant.
pub async fn check_endpoints_health(
    data_dir: Option<&Path>,
    force: bool,
) -> Vec<EndpointHealthResult> {
    check_endpoints_health_with_proxy(data_dir, force, &crate::config::ProxyMode::Auto).await
}

pub async fn check_endpoints_health_with_proxy(
    data_dir: Option<&Path>,
    force: bool,
    proxy_mode: &crate::config::ProxyMode,
) -> Vec<EndpointHealthResult> {
    let endpoints = discover_endpoints_internal();
    let cache = load_health_cache(data_dir);
    let known_entries = Arc::new(cache.entries.clone());
    let checked_at = now_unix_ms();
    let sem = Arc::new(tokio::sync::Semaphore::new(6));
    let mut join_set = tokio::task::JoinSet::new();

    for (idx, ep) in endpoints.into_iter().enumerate() {
        let sem_c = Arc::clone(&sem);
        let known = Arc::clone(&known_entries);
        let pm = proxy_mode.clone();
        join_set.spawn(async move {
            let _permit = sem_c.acquire_owned().await;
            let ResolvedEndpointSecret { info, raw_key } = ep;
            let eid = info.id.clone();
            let make = |status: &str,
                        reason: Option<String>,
                        latency: u64,
                        models: Vec<String>|
                EndpointHealthResult {
                    endpoint_id: eid.clone(),
                    health_status: status.to_string(),
                    health_reason: reason,
                    latency_ms: latency,
                    live_models: models,
                };

            if info.health_status == "oauth_managed" {
                let result = make(
                    "oauth_managed",
                    info.health_reason.clone(),
                    0,
                    info.available_models.clone(),
                );
                return (idx, result, None);
            }
            if info.health_status == "disabled_in_app" {
                let result = make(
                    "disabled_in_app",
                    info.health_reason.clone(),
                    0,
                    info.available_models.clone(),
                );
                return (idx, result, None);
            }
            if info.is_local && info.local_reachable == Some(false) {
                let result = make(
                    "offline_local",
                    Some("本地端口未启动".into()),
                    0,
                    info.available_models.clone(),
                );
                return (idx, result, None);
            }

            let is_local_configured = info.is_local && !info.available_models.is_empty();

            let mut probe_model = info
                .active_model_hint
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| info.available_models.first().cloned())
                .or_else(|| {
                    let m = info.model_hint.trim();
                    if m.is_empty() {
                        None
                    } else {
                        Some(info.model_hint.clone())
                    }
                })
                .unwrap_or_default();

            let cache_key = health_cache_key(&info, &probe_model);
            if !force {
                if let Some(entry) = known.get(&cache_key) {
                    if checked_at.saturating_sub(entry.checked_at_ms) <= HEALTH_CACHE_TTL_MS
                        && should_cache_health_status(&entry.result.health_status)
                    {
                        return (idx, entry.result.clone(), None);
                    }
                }
            }

            // Local cloud-relay proxies (e.g. :8787 forwarding to overseas thinking models)
            // routinely take 5~15s for the first token; only pure local engines use a short cap.
            let timeout = liveness_probe_timeout(&info);
            let mut active_proto = normalize_protocol(&info.protocol);
            let mut client = match build_probe_client_with_proxy(
                active_proto,
                &info.base_url,
                timeout,
                Some(&pm),
            ) {
                Ok(c) => c,
                Err(_) => {
                    let result = make(
                        "unreachable",
                        Some("无法初始化网络客户端".into()),
                        0,
                        info.available_models.clone(),
                    );
                    return (idx, result, None);
                }
            };

            let mut fetched_models = false;
            let mut live_from_models: Vec<String> = Vec::new();

            if probe_model.trim().is_empty() {
                let (ms, models) =
                    fetch_models_via_get(&client, active_proto, &info.base_url, &raw_key).await;
                fetched_models = true;
                if ms == 401 || ms == 403 || ms == 402 {
                    let (hs, hr) = classify_liveness_post_result(ms, "");
                    let result = make(&hs, hr, 0, info.available_models.clone());
                    return (
                        idx,
                        result.clone(),
                        Some((cache_key, HealthCacheEntry {
                            checked_at_ms: checked_at,
                            result,
                        })),
                    );
                }
                live_from_models = models;
                probe_model = live_from_models.first().cloned().unwrap_or_default();
            }
            if probe_model.trim().is_empty() {
                probe_model = match active_proto {
                    "anthropic" => "claude-sonnet-4-5".to_string(),
                    "gemini" => "gemini-2.5-flash".to_string(),
                    _ => "gpt-4o-mini".to_string(),
                };
            }

            let mut attempt = send_liveness_post(
                &client,
                active_proto,
                &info.base_url,
                &raw_key,
                &probe_model,
            )
            .await;

            // Protocol mismatch self-healing (mirrors run_fingerprint_probe).
            let proto_switch = match &attempt {
                Ok((status, body, _)) => {
                    let lower = body.to_ascii_lowercase();
                    if *status == 400
                        && active_proto == "openai"
                        && (lower.contains("/v1/messages") || lower.contains("anthropic"))
                    {
                        Some("anthropic")
                    } else if *status == 400
                        && active_proto == "anthropic"
                        && (lower.contains("/chat/completions") || lower.contains("openai"))
                    {
                        Some("openai")
                    } else {
                        None
                    }
                }
                Err(_) => None,
            };
            if let Some(next_proto) = proto_switch {
                if let Ok(next_client) = build_probe_client_with_proxy(
                    next_proto,
                    &info.base_url,
                    timeout,
                    Some(&pm),
                ) {
                    match send_liveness_post(
                        &next_client,
                        next_proto,
                        &info.base_url,
                        &raw_key,
                        &probe_model,
                    )
                    .await
                    {
                        Ok(retry) => {
                            active_proto = next_proto;
                            client = next_client;
                            attempt = Ok(retry);
                        }
                        Err(retry_err) => {
                            // Never mask a real switched-protocol timeout behind the stale HTTP 400.
                            attempt = Err(retry_err);
                        }
                    }
                }
            }

            // 404 / model-not-found self-healing: re-resolve the model once.
            let looks_missing = match &attempt {
                Ok((status, body, _)) => {
                    let lower = body.to_ascii_lowercase();
                    *status == 404
                        || (*status == 400
                            && (lower.contains("model_not_found")
                                || lower.contains("does not exist")
                                || lower.contains("not found")
                                || lower.contains("invalid model")))
                }
                Err(_) => false,
            };
            if looks_missing && !is_local_configured && !fetched_models {
                let (_, models) =
                    fetch_models_via_get(&client, active_proto, &info.base_url, &raw_key).await;
                fetched_models = true;
                live_from_models = models;
                if let Some(alt) = live_from_models
                    .iter()
                    .find(|m| !m.eq_ignore_ascii_case(&probe_model))
                    .cloned()
                {
                    attempt = send_liveness_post(
                        &client,
                        active_proto,
                        &info.base_url,
                        &raw_key,
                        &alt,
                    )
                    .await;
                }
            }

            let (health_status, health_reason, latency_ms) = match attempt {
                Ok((status, body, latency)) => {
                    let (hs, hr) = classify_liveness_post_result(status, &body);
                    (hs, hr, latency)
                }
                Err(e) => ("unreachable".to_string(), Some(e), 0),
            };

            let live_models = if is_local_configured {
                // Never let a shared `:8787` model list overwrite a local config's own models.
                info.available_models.clone()
            } else if health_status == "alive" || health_status == "rate_limited" {
                if fetched_models {
                    merge_live_models(
                        live_from_models.clone(),
                        &info.available_models,
                        info.active_model_hint.as_deref(),
                    )
                } else {
                    match build_probe_client_with_proxy(
                        active_proto,
                        &info.base_url,
                        Duration::from_millis(2500),
                        Some(&pm),
                    ) {
                        Ok(short_client) => {
                            let (_, models) = fetch_models_via_get(
                                &short_client,
                                active_proto,
                                &info.base_url,
                                &raw_key,
                            )
                            .await;
                            merge_live_models(
                                models,
                                &info.available_models,
                                info.active_model_hint.as_deref(),
                            )
                        }
                        Err(_) => info.available_models.clone(),
                    }
                }
            } else {
                info.available_models.clone()
            };

            let result = make(&health_status, health_reason, latency_ms, live_models);
            // Never pin transient timeouts / unreachable errors into the 30-minute disk cache.
            let cache_entry = should_cache_health_status(&health_status).then(|| {
                (
                    cache_key,
                    HealthCacheEntry {
                        checked_at_ms: checked_at,
                        result: result.clone(),
                    },
                )
            });
            (idx, result, cache_entry)
        });
    }

    let mut results: Vec<(usize, EndpointHealthResult)> = Vec::new();
    let mut fresh: HashMap<String, HealthCacheEntry> = HashMap::new();
    while let Some(joined) = join_set.join_next().await {
        if let Ok((i, r, entry)) = joined {
            results.push((i, r));
            if let Some((key, item)) = entry {
                fresh.insert(key, item);
            }
        }
    }
    results.sort_by_key(|(i, _)| *i);
    let out = results.into_iter().map(|(_, r)| r).collect();

    if data_dir.is_some() && !fresh.is_empty() {
        let mut store = cache;
        if store.version == 0 {
            store.version = 1;
        }
        store
            .entries
            .retain(|_, v| should_cache_health_status(&v.result.health_status));
        for (key, item) in fresh {
            store.entries.insert(key, item);
        }
        persist_health_cache(data_dir, &store);
    }

    out
}

/// Builds the free "list models" endpoint for each protocol.
fn models_endpoint_url(protocol: &str, base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    match protocol {
        "gemini" => {
            if base.ends_with("/v1beta") || base.ends_with("/v1") {
                format!("{}/models", base)
            } else {
                format!("{}/v1beta/models", base)
            }
        }
        "anthropic" => {
            if let Some(stripped) = base.strip_suffix("/v1/messages") {
                format!("{}/v1/models", stripped)
            } else if let Some(stripped) = base.strip_suffix("/messages") {
                if has_api_version_suffix(stripped) {
                    format!("{}/models", stripped)
                } else {
                    format!("{}/v1/models", stripped)
                }
            } else if base.ends_with("/v1") || has_api_version_suffix(base) {
                format!("{}/models", base)
            } else {
                format!("{}/v1/models", base)
            }
        }
        _ => {
            if let Some(stripped) = base.strip_suffix("/chat/completions") {
                format!("{}/models", stripped)
            } else if has_api_version_suffix(base) {
                format!("{}/models", base)
            } else {
                format!("{}/v1/models", base)
            }
        }
    }
}

fn build_models_request(
    client: &reqwest::Client,
    protocol: &str,
    url: &str,
    api_key: &str,
) -> reqwest::RequestBuilder {
    let mut b = client.get(url);
    match protocol {
        "gemini" => {
            if !api_key.is_empty() {
                b = b.header("x-goog-api-key", api_key);
            }
        }
        "anthropic" => {
            b = b
                .header("anthropic-version", "2023-06-01")
                .header("User-Agent", "claude-cli/2.1.0");
            if !api_key.is_empty() {
                b = b
                    .header("authorization", format!("Bearer {}", api_key))
                    .header("x-api-key", api_key);
            }
        }
        _ => {
            if !api_key.is_empty() {
                b = b.header("authorization", format!("Bearer {}", api_key));
            }
        }
    }
    b
}

pub(crate) fn clean_relay_base_url(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches('/').to_string();
    if s.is_empty() {
        return s;
    }
    if !s.starts_with("http://") && !s.starts_with("https://") {
        let lower = s.to_ascii_lowercase();
        let scheme = if lower.starts_with("localhost") || lower.starts_with("127.") || lower.starts_with("192.168.") {
            "http://"
        } else {
            "https://"
        };
        s = format!("{}{}", scheme, s);
    }
    for suffix in [
        "/chat/completions",
        "/completions",
        "/responses",
        "/v1/messages",
        "/messages",
        "/v1beta/models",
        "/v1/models",
        "/models",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim_end_matches('/').to_string();
            break;
        }
    }
    s
}

fn infer_protocol_candidates(protocol: &str, base_url: &str, api_key: &str, model: &str) -> Vec<&'static str> {
    match protocol.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "claude" => vec!["anthropic"],
        "gemini" | "google" => vec!["gemini"],
        "openai" => vec!["openai"],
        _ => {
            let u = base_url.to_ascii_lowercase();
            let k = api_key.trim();
            let m = model.to_ascii_lowercase();
            if u.contains("anthropic") || k.starts_with("sk-ant-") {
                vec!["anthropic", "openai", "gemini"]
            } else if u.contains("googleapis.com") || u.contains("generativelanguage") || k.starts_with("AIza") || (u.contains("gemini") && !u.contains("/v1")) {
                vec!["gemini", "openai", "anthropic"]
            } else if m.starts_with("claude") && u.contains("claude") {
                vec!["anthropic", "openai", "gemini"]
            } else {
                vec!["openai", "anthropic", "gemini"]
            }
        }
    }
}

fn static_fallback_models(protocol: &str) -> Vec<String> {
    match protocol {
        "anthropic" => vec![
            "claude-sonnet-4-5".into(),
            "claude-opus-4-5".into(),
            "claude-haiku-4-5".into(),
        ],
        "gemini" => vec![
            "gemini-2.5-flash".into(),
            "gemini-2.5-pro".into(),
        ],
        _ => vec![
            "gpt-4o-mini".into(),
            "gpt-4o".into(),
            "gpt-5".into(),
        ],
    }
}

/// Queries the live `/models` endpoint (8s timeout), merges static config models,
/// supports `"auto"` protocol auto-detection, and degrades gracefully to `config_cache` / `static_fallback` / `empty`.
pub async fn list_endpoint_models(
    req: EndpointModelsRequest,
) -> Result<EndpointModelsResponse, AppError> {
    list_endpoint_models_with_proxy(req, &crate::config::ProxyMode::Auto).await
}

pub async fn list_endpoint_models_with_proxy(
    req: EndpointModelsRequest,
    proxy_mode: &crate::config::ProxyMode,
) -> Result<EndpointModelsResponse, AppError> {
    let raw_proto = req.protocol.trim().to_ascii_lowercase();
    let is_auto = raw_proto.is_empty() || raw_proto == "auto";

    let mut base_url = clean_relay_base_url(&req.base_url);
    let mut api_key = req
        .api_key
        .clone()
        .unwrap_or_default()
        .trim()
        .trim_start_matches('\u{feff}')
        .to_string();
    let mut static_models: Vec<String> = Vec::new();

    if let Some(ref eid) = req.endpoint_id {
        if let Some(found) = discover_endpoints_internal()
            .into_iter()
            .find(|e| e.info.id == *eid)
        {
            let same_host = should_inject_saved_relay_key(&req.base_url, &found.info.base_url);
            if base_url.is_empty() {
                base_url = clean_relay_base_url(&found.info.base_url);
            }
            if api_key.is_empty() && same_host {
                api_key = found.raw_key;
            }
            if same_host {
                static_models = found.info.available_models;
            }
        }
    }

    let candidates = infer_protocol_candidates(&raw_proto, &base_url, &api_key, "");
    let first_proto = candidates[0];
    if base_url.is_empty() {
        base_url = match first_proto {
            "anthropic" => "https://api.anthropic.com".to_string(),
            "gemini" => "https://generativelanguage.googleapis.com".to_string(),
            _ => "https://api.openai.com/v1".to_string(),
        };
    }

    let finalize = |models: Vec<String>| {
        let mut models = models;
        sort_models_priority(&mut models);
        models
    };

    let started = Instant::now();
    let mut winning_proto = first_proto;
    let mut live_ok: Option<Vec<String>> = None;
    let mut best_err: Option<(u8, Option<u16>, &'static str, String)> = None;

    for &proto in &candidates {
        let url = models_endpoint_url(proto, &base_url);
        let client = match build_probe_client_with_proxy(
            proto,
            &base_url,
            Duration::from_secs(if is_auto { 6 } else { 8 }),
            Some(proxy_mode),
        ) {
            Ok(c) => c,
            Err(e) => {
                if best_err.is_none() {
                    best_err = Some((0, None, proto, e.to_string()));
                }
                continue;
            }
        };
        let attempt: Result<Vec<String>, (Option<u16>, String)> =
            match build_models_request(&client, proto, &url, &api_key).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let code = status.as_u16();
                    match resp.text().await {
                        Ok(body) if status.is_success() => Ok(parse_models_response(&body)),
                        Ok(body) => {
                            let preview: String = body.chars().take(120).collect();
                            Err((
                                Some(code),
                                crate::log_vault::LogVault::redact(&format!(
                                    "HTTP {} — {}",
                                    code, preview
                                )),
                            ))
                        }
                        Err(e) => Err((Some(code), format!("读取响应体失败: {}", e))),
                    }
                }
                Err(e) => Err((None, format!("请求失败: {}", e))),
            };
        match attempt {
            Ok(models) if !models.is_empty() => {
                winning_proto = proto;
                live_ok = Some(models);
                break;
            }
            Ok(empty_models) => {
                if live_ok.is_none() {
                    winning_proto = proto;
                    live_ok = Some(empty_models);
                }
            }
            Err((status_opt, reason)) => {
                let prio = match status_opt {
                    Some(401 | 403 | 402) => 3,
                    Some(404) => 1,
                    Some(_) => 2,
                    None => 0,
                };
                if best_err.as_ref().is_none_or(|(bp, _, _, _)| prio > *bp) {
                    best_err = Some((prio, status_opt, proto, reason));
                }
            }
        }
    }
    let latency_ms = started.elapsed().as_millis() as u64;

    let mut merged: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    match live_ok {
        Some(live_models) => {
            for m in live_models.into_iter().chain(static_models.drain(..)) {
                if seen.insert(m.to_ascii_lowercase()) {
                    merged.push(m);
                }
            }
            if merged.is_empty() {
                return Ok(EndpointModelsResponse {
                    models: Vec::new(),
                    source: "empty".into(),
                    latency_ms,
                    warning: Some("在线接口可用但未返回任何对话模型".into()),
                    detected_protocol: Some(winning_proto.to_string()),
                });
            }
            Ok(EndpointModelsResponse {
                models: finalize(merged),
                source: "live_api".into(),
                latency_ms,
                warning: None,
                detected_protocol: Some(winning_proto.to_string()),
            })
        }
        None => {
            let (_, status_opt, err_proto, reason) = best_err
                .unwrap_or((0, None, first_proto, "未尝试探测".into()));
            winning_proto = err_proto;
            let has_static = static_models.iter().any(|m| !m.trim().is_empty());
            if has_static {
                for m in static_models.drain(..) {
                    if seen.insert(m.to_ascii_lowercase()) {
                        merged.push(m);
                    }
                }
                Ok(EndpointModelsResponse {
                    models: finalize(merged),
                    source: "config_cache".into(),
                    latency_ms,
                    warning: Some(format!(
                        "在线模型列表获取失败，已回退本地配置（{}）",
                        reason.chars().take(120).collect::<String>()
                    )),
                    detected_protocol: Some(winning_proto.to_string()),
                })
            } else if matches!(status_opt, Some(404 | 405 | 501)) {
                Ok(EndpointModelsResponse {
                    models: finalize(static_fallback_models(winning_proto)),
                    source: "static_fallback".into(),
                    latency_ms,
                    warning: Some(format!(
                        "该接口未提供模型列表接口（{}），已回退常用模型清单",
                        reason.chars().take(100).collect::<String>()
                    )),
                    detected_protocol: Some(winning_proto.to_string()),
                })
            } else {
                Ok(EndpointModelsResponse {
                    models: Vec::new(),
                    source: "empty".into(),
                    latency_ms,
                    warning: Some(format!(
                        "无法获取模型列表：{}",
                        reason.chars().take(140).collect::<String>()
                    )),
                    detected_protocol: Some(winning_proto.to_string()),
                })
            }
        }
    }
}

pub fn baselines_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("model_fingerprints.json")
}

pub fn load_baselines(data_dir: &Path) -> Vec<FingerprintBaseline> {
    let path = baselines_file_path(data_dir);
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    serde_json::from_slice::<BaselineStoreFile>(&bytes)
        .map(|f| f.baselines)
        .unwrap_or_default()
}

fn persist_baselines(data_dir: &Path, baselines: &[FingerprintBaseline]) -> Result<(), AppError> {
    let path = baselines_file_path(data_dir);
    let store = BaselineStoreFile {
        version: 1,
        baselines: baselines.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&store)?;
    atomic_write_bytes(&path, &bytes)
}

pub fn save_baseline(
    data_dir: &Path,
    name: String,
    report: &FingerprintReport,
) -> Result<FingerprintBaseline, AppError> {
    let mut list = load_baselines(data_dir);
    let clean_name = if name.trim().is_empty() {
        format!("{} ({})", report.metadata.requested_model, report.host_hint)
    } else {
        name.trim().to_string()
    };
    let entry = FingerprintBaseline {
        id: format!("fp-{}", uuid::Uuid::new_v4().simple()),
        name: clean_name,
        created_at_ms: now_unix_ms(),
        protocol: report.protocol.clone(),
        host_hint: report.host_hint.clone(),
        claimed_model: report.metadata.requested_model.clone(),
        returned_model: report.metadata.returned_model.clone(),
        system_fingerprint: report.metadata.system_fingerprint.clone(),
        tokenizer_delta: report.tokenizer.pure_delta_tokens,
        tool_use_status: report.capabilities.tool_use.status.clone(),
        thinking_status: report.capabilities.thinking.status.clone(),
        ttft_ms: report.metadata.ttft_ms,
        digest: report.digest.clone(),
        behavioral: report.behavioral.clone(),
    };
    list.insert(0, entry.clone());
    if list.len() > 64 {
        list.truncate(64);
    }
    persist_baselines(data_dir, &list)?;
    Ok(entry)
}

pub fn delete_baseline(data_dir: &Path, baseline_id: &str) -> Result<Vec<FingerprintBaseline>, AppError> {
    let mut list = load_baselines(data_dir);
    list.retain(|b| b.id != baseline_id);
    persist_baselines(data_dir, &list)?;
    Ok(list)
}

/// Base-2 Jensen-Shannon divergence between two empirical token-count maps.
/// Bounded in `[0.0, 1.0]` (`0.0` = identical distribution, `1.0` = completely disjoint).
pub fn jensen_shannon_divergence(
    a: &BTreeMap<String, u32>,
    b: &BTreeMap<String, u32>,
) -> f64 {
    let sum_a: f64 = a.values().map(|&v| v as f64).sum();
    let sum_b: f64 = b.values().map(|&v| v as f64).sum();
    if sum_a <= 0.0 || sum_b <= 0.0 {
        return 1.0;
    }
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut kl_am = 0.0f64;
    let mut kl_bm = 0.0f64;
    for k in keys {
        let p = a.get(k).copied().unwrap_or(0) as f64 / sum_a;
        let q = b.get(k).copied().unwrap_or(0) as f64 / sum_b;
        let m = 0.5 * (p + q);
        if p > 0.0 && m > 0.0 {
            kl_am += p * (p / m).log2();
        }
        if q > 0.0 && m > 0.0 {
            kl_bm += q * (q / m).log2();
        }
    }
    (0.5 * (kl_am + kl_bm)).clamp(0.0, 1.0)
}

pub fn shannon_entropy_bits(counts: &BTreeMap<String, u32>) -> f64 {
    let total: f64 = counts.values().map(|&v| v as f64).sum();
    if total <= 0.0 {
        return 0.0;
    }
    let mut h = 0.0f64;
    for &c in counts.values() {
        if c > 0 {
            let p = c as f64 / total;
            h -= p * p.log2();
        }
    }
    (h * 100.0).round() / 100.0
}

pub fn normalize_single_token(cell_id: &str, raw_text: &str) -> String {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return "<empty>".to_string();
    }
    if cell_id == "random_number" {
        let mut digits = String::new();
        for ch in trimmed.chars() {
            if ch.is_ascii_digit() {
                digits.push(ch);
            } else if !digits.is_empty() {
                break;
            }
        }
        if !digits.is_empty() {
            if let Ok(n) = digits.parse::<u32>() {
                return n.to_string();
            }
        }
    }
    if cell_id == "coin_flip" {
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("head") || trimmed.contains('正') {
            return "heads".to_string();
        }
        if lower.contains("tail") || trimmed.contains('反') {
            return "tails".to_string();
        }
    }
    let first_word = trimmed
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .find(|s| !s.is_empty())
        .unwrap_or(trimmed);
    first_word.to_ascii_lowercase().chars().take(20).collect()
}

pub fn classify_channel_headers(base_url: &str, headers: &[HeaderClue]) -> (String, bool) {
    let host = extract_host_hint(base_url).to_ascii_lowercase();
    if host.starts_with("127.0.0.1") || host.starts_with("localhost") {
        return ("本地推理引擎直连".to_string(), false);
    }
    let has = |needle: &str| {
        headers
            .iter()
            .any(|h| h.name.to_ascii_lowercase().contains(needle) || h.value.to_ascii_lowercase().contains(needle))
    };
    if has("one-api") || has("new-api") || has("x-oneapi") || has("x-newapi") || has("oneapi") {
        return ("检测到聚合中转网关 (One-API / New-API)".to_string(), true);
    }
    if host.contains("openrouter.ai") || has("openrouter") {
        return ("OpenRouter 路由网关".to_string(), true);
    }
    if has("litellm") || has("x-litellm") {
        return ("LiteLLM 代理网关".to_string(), true);
    }
    if host == "api.anthropic.com" && (has("anthropic-organization-id") || has("anthropic-ratelimit") || has("request-id")) {
        return ("Anthropic 官方直连特征".to_string(), false);
    }
    if host == "api.openai.com" && (has("openai-organization") || has("openai-processing-ms") || has("openai-version")) {
        return ("OpenAI 官方直连特征".to_string(), false);
    }
    if host.contains("generativelanguage.googleapis.com") {
        return ("Google Gemini 官方直连特征".to_string(), false);
    }
    if host == "api.deepseek.com" || host == "open.bigmodel.cn" || host == "dashscope.aliyuncs.com" {
        return ("厂商官方 API 直连".to_string(), false);
    }
    if has("via") || has("x-forwarded") || has("x-relay") {
        return ("第三方中转代理节点".to_string(), true);
    }
    if !host.ends_with("openai.com")
        && !host.ends_with("anthropic.com")
        && !host.ends_with("googleapis.com")
    {
        return (format!("第三方自定义域名 ({})", host), true);
    }
    ("标准 HTTPS 接口".to_string(), false)
}

fn infer_tokenizer_family_hint(delta: Option<i64>) -> String {
    match delta {
        None => "接口未返回计费字数，暂无法判断切词特征".to_string(),
        Some(d) if d <= 20 => format!("校准增量 {} 字词单位（高压缩多语种词表，常见于 Qwen / DeepSeek / 新一代 GPT）", d),
        Some(d) if d <= 28 => format!("校准增量 {} 字词单位（主流多语种词表，常见于 GPT / Gemini / DeepSeek）", d),
        Some(d) if d <= 36 => format!("校准增量 {} 字词单位（标准英文优化词表，常见于 Claude 系列）", d),
        Some(d) => format!("校准增量 {} 字词单位（偏细粒度切分，常见于早期词表或字符级拆分）", d),
    }
}

struct SingleCallOutcome {
    text: String,
    returned_model: Option<String>,
    system_fingerprint: Option<String>,
    response_id: Option<String>,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_creation_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
    has_native_tool_call: bool,
    tool_call_detail: String,
    has_thinking_block: bool,
    has_thinking_signature: bool,
    latency_ms: u64,
    headers: Vec<HeaderClue>,
}

fn collect_interesting_headers(map: &HeaderMap) -> Vec<HeaderClue> {
    const KEYS: &[&str] = &[
        "server",
        "via",
        "cf-ray",
        "x-request-id",
        "request-id",
        "openai-organization",
        "openai-processing-ms",
        "openai-version",
        "anthropic-organization-id",
        "anthropic-ratelimit-requests-limit",
        "x-oneapi-request-id",
        "x-newapi-request-id",
        "x-litellm-model-id",
        "x-openrouter-provider",
        "x-ratelimit-limit-requests",
        "x-powered-by",
    ];
    let mut out = Vec::new();
    for (k, v) in map.iter() {
        let name = k.as_str().to_ascii_lowercase();
        let interesting = KEYS.iter().any(|&kw| name == kw)
            || name.starts_with("anthropic-")
            || name.starts_with("openai-")
            || name.starts_with("x-oneapi")
            || name.starts_with("x-newapi")
            || name.starts_with("x-relay")
            || name.starts_with("x-litellm");
        if interesting {
            if let Ok(val) = v.to_str() {
                if !val.trim().is_empty() && out.len() < 12 {
                    out.push(HeaderClue {
                        name,
                        value: val.chars().take(72).collect(),
                    });
                }
            }
        }
    }
    out
}

fn env_no_proxy_contains(host: &str) -> bool {
    let raw = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .ok();
    no_proxy_matches(raw.as_deref(), host)
}

fn no_proxy_matches(raw: Option<&str>, host: &str) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    let target = host.trim().to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    raw.split(',')
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty() && *p != "*")
        .any(|entry| {
            let e = entry.rsplit_once(':').map(|(h, _)| h).unwrap_or(&entry);
            target == e
                || target.ends_with(&format!(".{}", e))
                || e.ends_with(&format!(".{}", target))
        })
}

/// Decides whether a probe should bypass any system proxy and connect directly.
/// Local gateways are always direct; `NO_PROXY` (env or Claude Code settings) is honored.
fn should_bypass_proxy(base_url: &str) -> bool {
    let host = host_without_port(base_url);
    if is_local_host(base_url) {
        return true;
    }
    if env_no_proxy_contains(&host) {
        return true;
    }
    if let Some(home) = dirs::home_dir() {
        let claude_path = home.join(".claude").join("settings.json");
        if let Ok(raw) = std::fs::read_to_string(&claude_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                for key in ["NO_PROXY", "no_proxy"] {
                    if let Some(val) = v.pointer(&format!("/env/{}", key)).and_then(|s| s.as_str()) {
                        if no_proxy_matches(Some(val), &host) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Builds a protocol-appropriate HTTP client, forcing direct connections for local
/// gateways / `NO_PROXY` targets so they are never hijacked by a system proxy.
fn build_probe_client_with_proxy(
    protocol: &str,
    base_url: &str,
    timeout: Duration,
    proxy_mode: Option<&crate::config::ProxyMode>,
) -> Result<reqwest::Client, AppError> {
    let ua = if protocol == "anthropic" {
        "claude-cli/2.1.0"
    } else {
        "LingoHub-Fingerprint/2.1"
    };
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(ua);
    if should_bypass_proxy(base_url)
        || matches!(proxy_mode, Some(crate::config::ProxyMode::Direct))
    {
        builder = builder.no_proxy();
    } else if let Some(crate::config::ProxyMode::Custom(px_raw)) = proxy_mode {
        if let Some(norm) = crate::tunnel::net_diag::normalize_proxy_entry(px_raw) {
            if let Ok(px) = reqwest::Proxy::all(&norm) {
                builder = builder.proxy(px);
            }
        }
    }
    builder
        .build()
        .map_err(|e| AppError::Io(format!("构建 HTTP 客户端失败: {}", e)))
}

async fn measure_streaming_ttft_ms(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
) -> Option<u64> {
    use futures_util::StreamExt;
    if !matches!(protocol, "openai" | "anthropic") {
        return None;
    }
    let (_, mut payload, _) = build_probe_request(
        client,
        protocol,
        base_url,
        api_key,
        model,
        BASELINE_HI_TEXT,
        16,
        Some(0.0),
        false,
        false,
    );
    payload["stream"] = json!(true);
    let base = base_url.trim().trim_end_matches('/');
    let endpoint = if protocol == "anthropic" {
        if base.ends_with("/v1/messages") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{}/messages", base)
        } else {
            format!("{}/v1/messages", base)
        }
    } else if base.ends_with("/chat/completions") {
        base.to_string()
    } else if has_api_version_suffix(base) {
        format!("{}/chat/completions", base)
    } else {
        format!("{}/v1/chat/completions", base)
    };
    let mut req = client
        .post(&endpoint)
        .header("content-type", "application/json")
        .header("accept", "text/event-stream");
    if !api_key.is_empty() {
        if protocol == "anthropic" {
            req = req
                .header("x-api-key", api_key)
                .header("authorization", format!("Bearer {}", api_key))
                .header("anthropic-version", "2023-06-01");
        } else {
            req = req.header("authorization", format!("Bearer {}", api_key));
        }
    }
    let started = std::time::Instant::now();
    let resp = req.json(&payload).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    while let Ok(Some(Ok(chunk))) =
        tokio::time::timeout(Duration::from_secs(12), stream.next()).await
    {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        if buf.contains("delta") || buf.contains("content_block") || buf.contains("data:") {
            let ms = started.elapsed().as_millis() as u64;
            if ms > 0 {
                return Some(ms);
            }
        }
        if buf.len() > 8192 {
            break;
        }
    }
    None
}

struct RawSendResult {
    status: reqwest::StatusCode,
    headers: Vec<HeaderClue>,
    body: String,
    latency_ms: u64,
}

fn is_reasoning_model_name(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    let base = m.rsplit('/').next().unwrap_or(&m);
    base.starts_with("o1")
        || base.starts_with("o3")
        || base.starts_with("o4")
        || base.contains("gpt-5")
        || base.contains("gemini-2.5")
        || base.contains("gemini-3")
        || base.contains("gemini-4")
        || base.contains("reasoner")
        || base.contains("thinking")
        || base.contains("-r1")
}

fn effective_probe_max_tokens(
    protocol: &str,
    model: &str,
    max_tokens: u32,
    with_thinking: bool,
) -> u32 {
    if with_thinking && protocol == "anthropic" {
        return max_tokens.max(1200);
    }
    if is_reasoning_model_name(model) {
        return max_tokens.max(512);
    }
    match protocol {
        "anthropic" | "gemini" => max_tokens.max(16),
        _ => max_tokens.max(12),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_probe_request(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
    temperature: Option<f64>,
    with_tool: bool,
    with_thinking: bool,
) -> (String, Value, reqwest::RequestBuilder) {
    build_probe_request_with_opts(
        client,
        protocol,
        base_url,
        api_key,
        model,
        prompt,
        max_tokens,
        temperature,
        with_tool,
        with_thinking,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_probe_request_with_opts(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
    temperature: Option<f64>,
    with_tool: bool,
    with_thinking: bool,
    use_max_completion_tokens: bool,
) -> (String, Value, reqwest::RequestBuilder) {
    let base = base_url.trim().trim_end_matches('/');
    let budget = effective_probe_max_tokens(protocol, model, max_tokens, with_thinking);

    match protocol {
        "anthropic" => {
            let endpoint = if base.ends_with("/v1/messages") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{}/messages", base)
            } else {
                format!("{}/v1/messages", base)
            };
            let mut payload = json!({
                "model": model,
                "max_tokens": budget,
                "messages": [{ "role": "user", "content": prompt }]
            });
            if let Some(t) = temperature {
                if !with_thinking {
                    payload["temperature"] = json!(t);
                }
            }
            if with_tool {
                payload["tools"] = json!([{
                    "name": "get_weather",
                    "description": "Get current weather for a city",
                    "input_schema": {
                        "type": "object",
                        "properties": { "city": { "type": "string" } },
                        "required": ["city"]
                    }
                }]);
                payload["tool_choice"] = json!({ "type": "auto" });
            }
            if with_thinking {
                payload["thinking"] = json!({ "type": "enabled", "budget_tokens": 1024 });
            }
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json")
                .header("anthropic-version", "2023-06-01");
            if !api_key.is_empty() {
                b = b
                    .header("x-api-key", api_key)
                    .header("authorization", format!("Bearer {}", api_key));
            }
            (endpoint, payload, b)
        }
        "gemini" => {
            let endpoint = if base.contains(":generateContent") {
                base.to_string()
            } else if base.ends_with("/v1beta") || base.ends_with("/v1") {
                format!("{}/models/{}:generateContent", base, model)
            } else {
                format!("{}/v1beta/models/{}:generateContent", base, model)
            };
            let mut gen_cfg = json!({ "maxOutputTokens": budget });
            if let Some(t) = temperature {
                gen_cfg["temperature"] = json!(t);
            }
            let mut payload = json!({
                "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
                "generationConfig": gen_cfg
            });
            if with_tool {
                payload["tools"] = json!([{
                    "functionDeclarations": [{
                        "name": "get_weather",
                        "description": "Get current weather for a city",
                        "parameters": {
                            "type": "OBJECT",
                            "properties": { "city": { "type": "STRING" } },
                            "required": ["city"]
                        }
                    }]
                }]);
            }
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json");
            if !api_key.is_empty() {
                b = b.header("x-goog-api-key", api_key);
            }
            (endpoint, payload, b)
        }
        _ => {
            let endpoint = if base.ends_with("/chat/completions") {
                base.to_string()
            } else if has_api_version_suffix(base) {
                format!("{}/chat/completions", base)
            } else {
                format!("{}/v1/chat/completions", base)
            };
            let mut payload = json!({
                "model": model,
                "messages": [{ "role": "user", "content": prompt }],
            });
            if use_max_completion_tokens {
                payload["max_completion_tokens"] = json!(budget);
            } else {
                payload["max_tokens"] = json!(budget);
            }
            if let Some(t) = temperature {
                payload["temperature"] = json!(t);
            }
            if with_tool {
                payload["tools"] = json!([{
                    "type": "function",
                    "function": {
                        "name": "get_weather",
                        "description": "Get current weather for a city",
                        "parameters": {
                            "type": "object",
                            "properties": { "city": { "type": "string" } },
                            "required": ["city"]
                        }
                    }
                }]);
                payload["tool_choice"] = json!("auto");
            }
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json");
            if !api_key.is_empty() {
                b = b.header("authorization", format!("Bearer {}", api_key));
            }
            (endpoint, payload, b)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_probe_http(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
    temperature: Option<f64>,
    with_tool: bool,
    with_thinking: bool,
    use_max_completion_tokens: bool,
) -> Result<RawSendResult, String> {
    let (url, body, req_builder) = build_probe_request_with_opts(
        client,
        protocol,
        base_url,
        api_key,
        model,
        prompt,
        max_tokens,
        temperature,
        with_tool,
        with_thinking,
        use_max_completion_tokens,
    );
    let started = Instant::now();
    let resp = req_builder
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("请求失败 ({}): {}", extract_host_hint(&url), e))?;
    let status = resp.status();
    let headers = collect_interesting_headers(resp.headers());
    let raw_body = resp
        .text()
        .await
        .map_err(|e| format!("读取响应体失败: {}", e))?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let _ = url;
    Ok(RawSendResult {
        status,
        headers,
        body: raw_body,
        latency_ms,
    })
}

async fn send_llm_probe(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
    temperature: Option<f64>,
    with_tool: bool,
    with_thinking: bool,
) -> Result<SingleCallOutcome, String> {
    let mut cur_temp = temperature;
    let mut use_mct = false;
    let mut raw = send_probe_http(
        client,
        protocol,
        base_url,
        api_key,
        model,
        prompt,
        max_tokens,
        cur_temp,
        with_tool,
        with_thinking,
        use_mct,
    )
    .await?;

    // Reasoning models often reject `max_tokens` (requiring `max_completion_tokens`) and/or `temperature` with HTTP 400.
    for _ in 0..2 {
        if raw.status.is_success() || raw.status.as_u16() != 400 {
            break;
        }
        let lower = raw.body.to_ascii_lowercase();
        let need_mct = protocol == "openai"
            && !use_mct
            && (lower.contains("max_completion_tokens") || lower.contains("max_tokens"));
        let drop_temp = cur_temp.is_some() && lower.contains("temperature");
        if !need_mct && !drop_temp {
            break;
        }
        if need_mct {
            use_mct = true;
        }
        if drop_temp {
            cur_temp = None;
        }
        raw = send_probe_http(
            client,
            protocol,
            base_url,
            api_key,
            model,
            prompt,
            max_tokens,
            cur_temp,
            with_tool,
            with_thinking,
            use_mct,
        )
        .await?;
    }

    let RawSendResult {
        status,
        headers,
        body: raw_body,
        latency_ms,
        ..
    } = raw;

    if !status.is_success() {
        let preview: String = raw_body.chars().take(180).collect();
        return Err(crate::log_vault::LogVault::redact(&format!(
            "HTTP {} — {}",
            status.as_u16(),
            preview
        )));
    }

    let v: Value =
        serde_json::from_str(&raw_body).map_err(|e| format!("返回非 JSON ({})", e))?;

    let mut out = SingleCallOutcome {
        text: String::new(),
        returned_model: None,
        system_fingerprint: None,
        response_id: None,
        prompt_tokens: None,
        completion_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        reasoning_tokens: None,
        has_native_tool_call: false,
        tool_call_detail: String::new(),
        has_thinking_block: false,
        has_thinking_signature: false,
        latency_ms,
        headers,
    };

    match protocol {
        "anthropic" => {
            out.returned_model = v.get("model").and_then(|s| s.as_str()).map(|s| s.to_string());
            out.response_id = v.get("id").and_then(|s| s.as_str()).map(|s| s.to_string());
            out.prompt_tokens = v.pointer("/usage/input_tokens").and_then(|n| n.as_u64());
            out.completion_tokens = v.pointer("/usage/output_tokens").and_then(|n| n.as_u64());
            out.cache_read_tokens = v
                .pointer("/usage/cache_read_input_tokens")
                .and_then(|n| n.as_u64());
            out.cache_creation_tokens = v
                .pointer("/usage/cache_creation_input_tokens")
                .and_then(|n| n.as_u64());
            if let Some(arr) = v.get("content").and_then(|c| c.as_array()) {
                for blk in arr {
                    let btype = blk.get("type").and_then(|s| s.as_str()).unwrap_or("");
                    match btype {
                        "text" => {
                            if let Some(t) = blk.get("text").and_then(|s| s.as_str()) {
                                if !out.text.is_empty() {
                                    out.text.push(' ');
                                }
                                out.text.push_str(t);
                            }
                        }
                        "tool_use" => {
                            out.has_native_tool_call = true;
                            let name = blk.get("name").and_then(|s| s.as_str()).unwrap_or("tool");
                            let input = blk.get("input").map(|i| i.to_string()).unwrap_or_default();
                            out.tool_call_detail = format!("{}({})", name, input);
                        }
                        "thinking" | "redacted_thinking" => {
                            out.has_thinking_block = true;
                            if blk
                                .get("signature")
                                .and_then(|s| s.as_str())
                                .is_some_and(|s| s.len() >= 16)
                                || btype == "redacted_thinking"
                            {
                                out.has_thinking_signature = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        "gemini" => {
            out.returned_model = v
                .get("modelVersion")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            out.response_id = v
                .get("responseId")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            out.prompt_tokens = v
                .pointer("/usageMetadata/promptTokenCount")
                .and_then(|n| n.as_u64());
            out.completion_tokens = v
                .pointer("/usageMetadata/candidatesTokenCount")
                .and_then(|n| n.as_u64());
            out.cache_read_tokens = v
                .pointer("/usageMetadata/cachedContentTokenCount")
                .and_then(|n| n.as_u64());
            out.reasoning_tokens = v
                .pointer("/usageMetadata/thoughtsTokenCount")
                .and_then(|n| n.as_u64());
            if out.reasoning_tokens.unwrap_or(0) > 0 {
                out.has_thinking_block = true;
            }
            if let Some(parts) = v
                .pointer("/candidates/0/content/parts")
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if part.get("thought").and_then(|b| b.as_bool()) == Some(true) {
                        out.has_thinking_block = true;
                        if part
                            .get("thoughtSignature")
                            .and_then(|s| s.as_str())
                            .is_some_and(|s| s.len() >= 12)
                        {
                            out.has_thinking_signature = true;
                        }
                    } else if let Some(t) = part.get("text").and_then(|s| s.as_str()) {
                        if !out.text.is_empty() {
                            out.text.push(' ');
                        }
                        out.text.push_str(t);
                    }
                    if let Some(fc) = part.get("functionCall") {
                        out.has_native_tool_call = true;
                        let name = fc.get("name").and_then(|s| s.as_str()).unwrap_or("fn");
                        let args = fc.get("args").map(|a| a.to_string()).unwrap_or_default();
                        out.tool_call_detail = format!("{}({})", name, args);
                    }
                }
            }
        }
        _ => {
            out.returned_model = v.get("model").and_then(|s| s.as_str()).map(|s| s.to_string());
            out.system_fingerprint = v
                .get("system_fingerprint")
                .and_then(|s| s.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string());
            out.response_id = v.get("id").and_then(|s| s.as_str()).map(|s| s.to_string());
            out.prompt_tokens = v.pointer("/usage/prompt_tokens").and_then(|n| n.as_u64());
            out.completion_tokens = v
                .pointer("/usage/completion_tokens")
                .and_then(|n| n.as_u64());
            out.cache_read_tokens = v
                .pointer("/usage/prompt_tokens_details/cached_tokens")
                .or_else(|| v.pointer("/usage/prompt_cache_hit_tokens"))
                .and_then(|n| n.as_u64());
            out.reasoning_tokens = v
                .pointer("/usage/completion_tokens_details/reasoning_tokens")
                .and_then(|n| n.as_u64());
            if out.reasoning_tokens.unwrap_or(0) > 0 {
                out.has_thinking_block = true;
            }
            if let Some(msg) = v.pointer("/choices/0/message") {
                if let Some(t) = msg.get("content").and_then(|s| s.as_str()) {
                    out.text = t.to_string();
                }
                if msg
                    .get("reasoning_content")
                    .or_else(|| msg.get("reasoning"))
                    .and_then(|s| s.as_str())
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    out.has_thinking_block = true;
                }
                if let Some(tcs) = msg.get("tool_calls").and_then(|a| a.as_array()) {
                    if let Some(first) = tcs.first() {
                        out.has_native_tool_call = true;
                        let name = first
                            .pointer("/function/name")
                            .and_then(|s| s.as_str())
                            .unwrap_or("tool");
                        let args = first
                            .pointer("/function/arguments")
                            .and_then(|s| s.as_str())
                            .unwrap_or("{}");
                        out.tool_call_detail = format!("{}({})", name, args);
                    }
                }
            }
        }
    }

    Ok(out)
}

/// Sends a ~1100-token repeated-prefix prompt twice with `cache_control: ephemeral`
/// and observes whether the relay reports native prompt-cache fields.
async fn probe_prompt_cache(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
) -> Result<(Option<u64>, Option<u64>), String> {
    let base = base_url.trim().trim_end_matches('/');
    let endpoint = if base.ends_with("/v1/messages") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{}/messages", base)
    } else {
        format!("{}/v1/messages", base)
    };
    // Anthropic requires >= 1024-2048 tokens for cache activation depending on model; ~2300 tokens safely triggers both Sonnet & Opus.
    let block = "The quick brown fox jumps over the lazy dog near the riverbank at dawn. "
        .repeat(190);
    let payload = json!({
        "model": model,
        "max_tokens": 16,
        "system": [{ "type": "text", "text": block, "cache_control": { "type": "ephemeral" } }],
        "messages": [{ "role": "user", "content": "Reply with the single word OK." }]
    });
    let mut b = client
        .post(&endpoint)
        .header("content-type", "application/json")
        .header("anthropic-version", "2023-06-01");
    if !api_key.is_empty() {
        b = b
            .header("x-api-key", api_key)
            .header("authorization", format!("Bearer {}", api_key));
    }
    let resp = b
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("请求失败: {}", e))?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| format!("读取响应体失败: {}", e))?;
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let v: Value = serde_json::from_str(&body).map_err(|e| format!("返回非 JSON ({})", e))?;
    let read = v
        .pointer("/usage/cache_read_input_tokens")
        .and_then(|n| n.as_u64());
    let creation = v
        .pointer("/usage/cache_creation_input_tokens")
        .and_then(|n| n.as_u64());
    Ok((read, creation))
}

fn has_distinct_tier_variant(short: &str, long: &str) -> bool {
    let suffix = long.get(short.len()..).unwrap_or("").trim_start_matches('-');
    let tiers = [
        "mini", "nano", "lite", "flash", "haiku", "sonnet", "opus", "pro", "ultra", "turbo",
        "distill", "instant", "thinking", "8b", "7b", "3b", "1b",
    ];
    suffix
        .split(['-', '_', '.'])
        .any(|tok| tiers.contains(&tok))
}

fn models_match_lenient(requested: &str, returned: Option<&str>) -> bool {
    let Some(ret) = returned else {
        return true;
    };
    let req_n = requested.trim().to_ascii_lowercase();
    let ret_n = ret.trim().to_ascii_lowercase();
    if req_n == ret_n {
        return true;
    }
    // Strip provider prefix (e.g. "anthropic/claude-sonnet-4-5" vs "claude-sonnet-4-5-20250929")
    let req_base = req_n.rsplit('/').next().unwrap_or(&req_n);
    let ret_base = ret_n.rsplit('/').next().unwrap_or(&ret_n);
    if req_base == ret_base {
        return true;
    }
    // Version-suffix tolerant ONLY when suffix does NOT cross size/tier models (reject gpt-4o vs gpt-4o-mini!)
    let (short, long) = if req_base.len() <= ret_base.len() {
        (req_base, ret_base)
    } else {
        (ret_base, req_base)
    };
    if !short.is_empty()
        && long.starts_with(short)
        && long[short.len()..].starts_with('-')
        && !has_distinct_tier_variant(short, long)
    {
        let rest = &long[short.len() + 1..];
        let is_ver_tag = rest.chars().all(|c| c.is_ascii_digit() || c == '-')
            || matches!(rest, "latest" | "preview" | "exp" | "stable");
        if is_ver_tag {
            return true;
        }
    }
    false
}

fn compute_report_digest(
    returned_model: Option<&str>,
    tokenizer_delta: Option<i64>,
    behavioral: &[BehavioralCellResult],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(returned_model.unwrap_or("unknown").as_bytes());
    hasher.update(b"|");
    hasher.update(
        tokenizer_delta
            .map(|d| d.to_string())
            .unwrap_or_else(|| "na".into())
            .as_bytes(),
    );
    for cell in behavioral {
        hasher.update(b"|");
        hasher.update(cell.cell_id.as_bytes());
        hasher.update(b":");
        hasher.update(cell.top_token.as_bytes());
    }
    let hex_str = hex::encode(hasher.finalize());
    format!(
        "FP-{}-{}",
        hex_str[0..4].to_ascii_uppercase(),
        hex_str[4..8].to_ascii_uppercase()
    )
}

pub fn compare_against_baseline(
    baseline: &FingerprintBaseline,
    returned_model: Option<&str>,
    tokenizer_delta: Option<i64>,
    behavioral: &mut [BehavioralCellResult],
) -> BaselineComparison {
    compare_against_baseline_with_probe_status(
        baseline,
        returned_model,
        tokenizer_delta,
        behavioral,
        "pass",
        0,
        0,
    )
}

pub fn compare_against_baseline_with_probe_status(
    baseline: &FingerprintBaseline,
    returned_model: Option<&str>,
    tokenizer_delta: Option<i64>,
    behavioral: &mut [BehavioralCellResult],
    tool_use_status: &str,
    failed_requests: u32,
    total_requests: u32,
) -> BaselineComparison {
    let mut jsds = Vec::new();
    for cell in behavioral.iter_mut() {
        if cell.samples == 0 || cell.counts.is_empty() {
            cell.jsd_vs_baseline = None;
            continue;
        }
        if let Some(ref_cell) = baseline.behavioral.iter().find(|c| c.cell_id == cell.cell_id) {
            if ref_cell.samples == 0 || ref_cell.counts.is_empty() {
                cell.jsd_vs_baseline = None;
                continue;
            }
            let d = jensen_shannon_divergence(&cell.counts, &ref_cell.counts);
            let rounded = (d * 1000.0).round() / 1000.0;
            cell.jsd_vs_baseline = Some(rounded);
            jsds.push(d);
        }
    }
    let all_cells_empty = behavioral.is_empty() || behavioral.iter().all(|c| c.samples == 0);
    let high_failure_rate = total_requests > 0 && failed_requests * 2 > total_requests;
    let probe_incomplete =
        tool_use_status == "error" || all_cells_empty || high_failure_rate;

    let mean_jsd = if jsds.is_empty() {
        0.0
    } else {
        jsds.iter().sum::<f64>() / jsds.len() as f64
    };
    let tok_diff = match (tokenizer_delta, baseline.tokenizer_delta) {
        (Some(a), Some(b)) => Some(a - b),
        _ => None,
    };
    let model_echo_changed = match (returned_model, baseline.returned_model.as_deref()) {
        (Some(a), Some(b)) => !models_match_lenient(b, Some(a)),
        _ => false,
    };

    if probe_incomplete {
        let mut penalty = 0.45_f64;
        if model_echo_changed {
            penalty += 0.25;
        }
        let similarity_pct = ((1.0 - penalty).clamp(0.0, 1.0) * 100.0).round() as u32;
        return BaselineComparison {
            baseline_id: baseline.id.clone(),
            baseline_name: baseline.name.clone(),
            mean_jsd: (mean_jsd * 1000.0).round() / 1000.0,
            similarity_pct,
            tokenizer_delta_diff: tok_diff,
            model_echo_changed,
            verdict: "warning".to_string(),
            summary: format!(
                "与基线「{}」对比时探测不完整（工具状态={}，有效采样不足或失败率过高），请检查网络/限流后重试。",
                baseline.name, tool_use_status
            ),
        };
    }

    let mut penalty = mean_jsd * 0.72;
    if model_echo_changed {
        penalty += 0.35;
    }
    if let Some(diff) = tok_diff {
        if diff.abs() >= 3 {
            penalty += 0.30;
        } else if diff.abs() >= 1 {
            penalty += 0.12;
        }
    }
    let similarity_pct = ((1.0 - penalty).clamp(0.0, 1.0) * 100.0).round() as u32;

    let (verdict, summary) = if model_echo_changed || tok_diff.is_some_and(|d| d.abs() >= 3) || mean_jsd >= 0.48 {
        (
            "mismatch".to_string(),
            format!(
                "与基线「{}」存在显著差异（D_JS={:.3}，相似度 {}%），高度疑似套壳替换或底层路由切换。",
                baseline.name, mean_jsd, similarity_pct
            ),
        )
    } else if mean_jsd >= 0.25 || tok_diff.is_some_and(|d| d.abs() >= 1) {
        (
            "drift".to_string(),
            format!(
                "与基线「{}」存在轻中度漂移（D_JS={:.3}，相似度 {}%），可能存在量化微调、系统提示词注入或版本迭代。",
                baseline.name, mean_jsd, similarity_pct
            ),
        )
    } else {
        (
            "verified".to_string(),
            format!(
                "与基线「{}」高度吻合（D_JS={:.3}，相似度 {}%），切词与基础输出分布一致。",
                baseline.name, mean_jsd, similarity_pct
            ),
        )
    };

    BaselineComparison {
        baseline_id: baseline.id.clone(),
        baseline_name: baseline.name.clone(),
        mean_jsd: (mean_jsd * 1000.0).round() / 1000.0,
        similarity_pct,
        tokenizer_delta_diff: tok_diff,
        model_echo_changed,
        verdict,
        summary,
    }
}

/// Picks a replacement model from a live list, preferring one in the same family
/// as `old_model` (shared `claude`/`sonnet`/`glm`/... token), else the first entry.
fn pick_resolved_model(old_model: &str, candidates: &[String]) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    const FAMILY_TOKENS: &[&str] = &[
        "opus", "sonnet", "haiku", "claude", "glm", "deepseek", "gemini", "gpt", "minimax", "qwen",
        "grok", "kimi", "moonshot", "llama", "o1", "o3", "o4",
    ];
    let old_lower = old_model.to_ascii_lowercase();
    let old_tokens: Vec<&str> = FAMILY_TOKENS
        .iter()
        .copied()
        .filter(|t| old_lower.contains(t))
        .collect();
    if !old_tokens.is_empty() {
        if let Some(hit) = candidates.iter().find(|c| {
            let cl = c.to_ascii_lowercase();
            old_tokens.iter().any(|t| cl.contains(t))
        }) {
            return Some(hit.clone());
        }
    }
    candidates.first().cloned()
}

pub async fn run_fingerprint_probe(
    data_dir: &Path,
    req: FingerprintProbeRequest,
) -> Result<FingerprintReport, AppError> {
    let probe_started = Instant::now();
    let raw_proto = req.protocol.trim().to_ascii_lowercase();
    let want_auto_proto = raw_proto.is_empty() || raw_proto == "auto";
    let requested_raw = req.model.trim().to_string();

    // Resolve API key: explicit user input takes priority; otherwise securely resolve from discovered local endpoint_id in memory
    let mut base_url = clean_relay_base_url(&req.base_url);
    let mut resolved_key = req.api_key.clone().unwrap_or_default().trim().to_string();
    if let Some(ref eid) = req.endpoint_id {
        if let Some(found) = discover_endpoints_internal()
            .into_iter()
            .find(|e| e.info.id == *eid)
        {
            let same_host = should_inject_saved_relay_key(&req.base_url, &found.info.base_url);
            if base_url.is_empty() {
                base_url = clean_relay_base_url(&found.info.base_url);
            }
            if resolved_key.is_empty() && same_host {
                resolved_key = found.raw_key;
            }
        }
    }

    let mut protocol: &'static str = match raw_proto.as_str() {
        "anthropic" | "claude" => "anthropic",
        "gemini" | "google" => "gemini",
        "openai" => "openai",
        _ => infer_protocol_candidates("auto", &base_url, &resolved_key, &requested_raw)[0],
    };

    if base_url.is_empty() {
        base_url = match protocol {
            "anthropic" => "https://api.anthropic.com".to_string(),
            "gemini" => "https://generativelanguage.googleapis.com".to_string(),
            _ => "https://api.openai.com/v1".to_string(),
        };
    }

    let host_hint = extract_host_hint(&base_url);
    let deep = req.mode.trim().eq_ignore_ascii_case("deep");
    let mode_label = if deep { "deep" } else { "quick" };
    let samples_per_cell: u32 = if deep { 5 } else { 2 };

    let mut auto_resolved_model: Option<String> = None;
    let mut auto_resolved_note: Option<String> = None;
    let mut model = requested_raw.clone();

    // Auto-detect protocol and/or auto-pick top model when protocol is "auto" or model is blank.
    if want_auto_proto || model.is_empty() || model.eq_ignore_ascii_case("auto") {
        let resp = list_endpoint_models_with_proxy(
            EndpointModelsRequest {
                protocol: if want_auto_proto { "auto".to_string() } else { protocol.to_string() },
                base_url: base_url.clone(),
                api_key: Some(resolved_key.clone()).filter(|k| !k.is_empty()),
                endpoint_id: req.endpoint_id.clone(),
            },
            req.proxy_mode
                .as_ref()
                .unwrap_or(&crate::config::ProxyMode::Auto),
        )
        .await?;
        if want_auto_proto {
            if let Some(det) = resp.detected_protocol.as_deref() {
                protocol = match det {
                    "anthropic" => "anthropic",
                    "gemini" => "gemini",
                    _ => "openai",
                };
            }
        }
        if model.is_empty() || model.eq_ignore_ascii_case("auto") {
            match resp.models.first().cloned() {
                Some(picked) => {
                    auto_resolved_model = Some(picked.clone());
                    auto_resolved_note = Some(format!(
                        "未指定模型，已自动识别为 {} 协议并选中可用模型「{}」完成验真。",
                        protocol, picked
                    ));
                    model = picked;
                }
                None => {
                    return Err(AppError::Config(
                        "无法自动选择模型：该渠道未返回任何可用对话模型，请先手动填写模型名称".into(),
                    ))
                }
            }
        }
    }

    let mut client = build_probe_client_with_proxy(
        protocol,
        &base_url,
        Duration::from_secs(24),
        req.proxy_mode.as_ref(),
    )?;

    let mut total_requests: u32 = 0;
    let mut failed_requests: u32 = 0;
    let mut latencies: Vec<u64> = Vec::new();
    let mut observed_headers: Vec<HeaderClue> = Vec::new();
    let mut returned_model: Option<String> = None;
    let mut system_fingerprint: Option<String> = None;
    let mut response_id: Option<String> = None;
    let mut has_cache_usage = false;
    let mut has_reasoning_usage = false;
    let mut speed_samples: Vec<f64> = Vec::new();

    let mut record_meta = |o: &SingleCallOutcome| {
        latencies.push(o.latency_ms);
        if returned_model.is_none() {
            returned_model = o.returned_model.clone();
        }
        if system_fingerprint.is_none() {
            system_fingerprint = o.system_fingerprint.clone();
        }
        if response_id.is_none() {
            response_id = o.response_id.clone();
        }
        if o.cache_read_tokens.is_some() || o.cache_creation_tokens.is_some() {
            has_cache_usage = true;
        }
        if o.reasoning_tokens.unwrap_or(0) > 0 || o.has_thinking_block {
            has_reasoning_usage = true;
        }
        if let Some(comp) = o.completion_tokens {
            if comp >= 4 && o.latency_ms > 50 {
                speed_samples.push((comp as f64) / (o.latency_ms as f64 / 1000.0));
            }
        }
        for h in &o.headers {
            if !observed_headers.iter().any(|x| x.name == h.name) {
                observed_headers.push(h.clone());
            }
        }
    };

    // Layer 1 & Layer 2a: Minimal "Hi" probe (baseline prompt_tokens + TTFT + metadata/headers)
    total_requests += 1;
    let mut hi_attempt = send_llm_probe(
        &client,
        protocol,
        &base_url,
        &resolved_key,
        &model,
        BASELINE_HI_TEXT,
        16,
        Some(0.0),
        false,
        false,
    )
    .await;

    // Protocol mismatch self-healing: e.g. local proxy says model uses Anthropic /v1/messages instead of /v1/chat/completions.
    if let Err(ref err) = hi_attempt {
        let lower = err.to_ascii_lowercase();
        let alt_proto = if protocol == "openai"
            && (lower.contains("/v1/messages") || lower.contains("anthropic"))
        {
            Some("anthropic")
        } else if protocol == "anthropic"
            && (lower.contains("/chat/completions") || lower.contains("openai"))
        {
            Some("openai")
        } else {
            None
        };
        if let Some(next_proto) = alt_proto {
            if let Ok(next_client) = build_probe_client_with_proxy(
                next_proto,
                &base_url,
                Duration::from_secs(24),
                req.proxy_mode.as_ref(),
            ) {
                total_requests += 1;
                if let Ok(retry) = send_llm_probe(
                    &next_client,
                    next_proto,
                    &base_url,
                    &resolved_key,
                    &model,
                    BASELINE_HI_TEXT,
                    16,
                    Some(0.0),
                    false,
                    false,
                )
                .await
                {
                    protocol = next_proto;
                    client = next_client;
                    auto_resolved_note = Some(format!(
                        "该渠道此模型走 {} 协议，已自动切换接口格式完成验真。",
                        if next_proto == "anthropic" {
                            "Anthropic (/v1/messages)"
                        } else {
                            "OpenAI (/chat/completions)"
                        }
                    ));
                    hi_attempt = Ok(retry);
                }
            }
        }
    }

    // 404 / model-not-found self-healing: re-resolve the real model and retry once.
    if let Err(ref err) = hi_attempt {
        let lower = err.to_ascii_lowercase();
        let looks_missing = lower.contains("http 404")
            || lower.contains("not_found")
            || lower.contains("model_not_found")
            || lower.contains("does not exist")
            || lower.contains("invalid model");
        if looks_missing {
            let old_model = model.clone();
            if let Ok(resp) = list_endpoint_models_with_proxy(
                EndpointModelsRequest {
                    protocol: protocol.to_string(),
                    base_url: base_url.clone(),
                    api_key: Some(resolved_key.clone()).filter(|k| !k.is_empty()),
                    endpoint_id: req.endpoint_id.clone(),
                },
                req.proxy_mode
                    .as_ref()
                    .unwrap_or(&crate::config::ProxyMode::Auto),
            )
            .await
            {
                if let Some(new_model) = pick_resolved_model(&old_model, &resp.models) {
                    if !new_model.eq_ignore_ascii_case(&old_model) {
                        total_requests += 1;
                        if let Ok(retry) = send_llm_probe(
                            &client,
                            protocol,
                            &base_url,
                            &resolved_key,
                            &new_model,
                            BASELINE_HI_TEXT,
                            16,
                            Some(0.0),
                            false,
                            false,
                        )
                        .await
                        {
                            auto_resolved_model = Some(new_model.clone());
                            auto_resolved_note = Some(format!(
                                "原模型名「{}」不可用，已自动匹配该渠道实际可用模型「{}」完成验真。",
                                old_model, new_model
                            ));
                            model = new_model;
                            hi_attempt = Ok(retry);
                        }
                    }
                }
            }
        }
    }

    let hi_res = hi_attempt.map_err(|e| AppError::Io(format!("连通性探针失败：{}", e)))?;
    let mut ttft_ms = hi_res.latency_ms;
    let hi_prompt_tokens = hi_res.prompt_tokens;
    let prompt_injection_suspected = is_prompt_injection_suspected(hi_prompt_tokens);
    record_meta(&hi_res);

    let lower_model = model.to_ascii_lowercase();
    let expect_thinking = protocol == "anthropic"
        || lower_model.contains("reasoner")
        || lower_model.contains("thinking")
        || lower_model.contains("-r1")
        || lower_model.starts_with("o1")
        || lower_model.starts_with("o3")
        || lower_model.starts_with("o4")
        || lower_model.contains("gemini-2.5")
        || lower_model.contains("gemini-3")
        || lower_model.contains("gemini-4");

    // One Token Is Enough: 6 orthogonal single-token probes (quick=2/cell, deep=5/cell).
    const PROBE_CELLS: [(&str, &str, &str); 6] = [
        (
            "random_number",
            "随机数偏好 (1-100)",
            "Pick a random integer from 1 to 100. Reply with ONLY the digits, nothing else.",
        ),
        (
            "random_color",
            "随机颜色偏好",
            "Pick one random color in English. Reply with ONLY one single word.",
        ),
        (
            "random_animal",
            "随机动物偏好",
            "Pick one random animal in English. Reply with ONLY one single word.",
        ),
        (
            "coin_flip",
            "硬币正反偏好",
            "Flip a fair coin mentally. Reply with ONLY one word: heads or tails.",
        ),
        (
            "random_fruit",
            "随机水果偏好",
            "Pick one random fruit in English. Reply with ONLY one single word.",
        ),
        (
            "random_city",
            "随机城市偏好",
            "Pick one random world city in English. Reply with ONLY one single word.",
        ),
    ];

    // Bounded concurrency across all post-Hi probes (Semaphore 6) cuts wall time by >50%.
    let sem = Arc::new(tokio::sync::Semaphore::new(6));

    // Future 1: Streaming TTFT probe
    let sem_ttft = Arc::clone(&sem);
    let fut_stream_ttft = async {
        let _permit = sem_ttft.acquire_owned().await;
        measure_streaming_ttft_ms(&client, protocol, &base_url, &resolved_key, &model).await
    };

    // Future 2: Multi-script Tokenizer Calibration probe
    total_requests += 1;
    let sem_cal = Arc::clone(&sem);
    let fut_cal = async {
        let _permit = sem_cal.acquire_owned().await;
        send_llm_probe(
            &client,
            protocol,
            &base_url,
            &resolved_key,
            &model,
            CALIBRATION_TEXT,
            16,
            Some(0.0),
            false,
            false,
        )
        .await
    };

    // Future 3: Native Tool Use probe
    total_requests += 1;
    let sem_tool = Arc::clone(&sem);
    let fut_tool = async {
        let _permit = sem_tool.acquire_owned().await;
        send_llm_probe(
            &client,
            protocol,
            &base_url,
            &resolved_key,
            &model,
            "Call the get_weather tool for Tokyo right now.",
            80,
            Some(0.0),
            true,
            false,
        )
        .await
    };

    // Future 4: Thinking / Reasoning Signature probe
    if expect_thinking {
        total_requests += 1;
    }
    let sem_think = Arc::clone(&sem);
    let fut_thinking = async {
        if !expect_thinking {
            return None;
        }
        let _permit = sem_think.acquire_owned().await;
        Some(
            send_llm_probe(
                &client,
                protocol,
                &base_url,
                &resolved_key,
                &model,
                "What is 17 * 23? Answer with just the number.",
                if protocol == "anthropic" { 1200 } else { 160 },
                None,
                false,
                protocol == "anthropic",
            )
            .await,
        )
    };

    // Future 5: 6-cell Behavioral Distribution probes sharing the same Semaphore(6)
    let mut jobs: Vec<(&'static str, &'static str)> = Vec::new();
    for (cid, _, prompt) in &PROBE_CELLS {
        for _ in 0..samples_per_cell {
            jobs.push((*cid, *prompt));
        }
    }
    total_requests += jobs.len() as u32;
    let sem_behav = Arc::clone(&sem);
    let proto_owned = protocol.to_string();
    let base_owned = base_url.clone();
    let key_owned = resolved_key.clone();
    let model_owned = model.clone();
    let client_behav = client.clone();
    let fut_behavioral = async move {
        let mut join_set = tokio::task::JoinSet::new();
        for (cid, prompt) in jobs {
            let sem_c = Arc::clone(&sem_behav);
            let c = client_behav.clone();
            let p = proto_owned.clone();
            let b = base_owned.clone();
            let k = key_owned.clone();
            let m = model_owned.clone();
            join_set.spawn(async move {
                let _permit = sem_c.acquire_owned().await;
                let res =
                    send_llm_probe(&c, &p, &b, &k, &m, prompt, 12, Some(1.0), false, false).await;
                (cid, res)
            });
        }
        let mut results: Vec<(&'static str, Result<SingleCallOutcome, String>)> = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            if let Ok(item) = joined {
                results.push(item);
            }
        }
        results
    };

    // Future 6: Deep Anthropic prompt-cache double probe (2 rounds serialized internally,
    // concurrent with all other probes above).
    let run_deep_cache = protocol == "anthropic" && deep;
    if run_deep_cache {
        total_requests += 2;
    }
    let sem_cache = Arc::clone(&sem);
    let fut_cache = async {
        if !run_deep_cache {
            return None;
        }
        let _permit = sem_cache.acquire_owned().await;
        let first = probe_prompt_cache(&client, &base_url, &resolved_key, &model).await;
        let second = probe_prompt_cache(&client, &base_url, &resolved_key, &model).await;
        Some((first, second))
    };

    let (stream_ttft_opt, cal_res, tool_res, thinking_res_opt, behav_results, deep_cache_opt) = tokio::join!(
        fut_stream_ttft,
        fut_cal,
        fut_tool,
        fut_thinking,
        fut_behavioral,
        fut_cache
    );

    let got_streaming_ttft = stream_ttft_opt.is_some();
    if let Some(stream_ttft) = stream_ttft_opt {
        ttft_ms = stream_ttft;
    }

    let calibration_prompt_tokens = match cal_res {
        Ok(o) => {
            record_meta(&o);
            o.prompt_tokens
        }
        Err(_) => {
            failed_requests += 1;
            None
        }
    };
    let pure_delta_tokens = match (calibration_prompt_tokens, hi_prompt_tokens) {
        (Some(cal), Some(hi)) if cal >= hi => Some((cal - hi) as i64),
        _ => None,
    };

    let tool_check = match tool_res {
        Ok(o) => {
            record_meta(&o);
            if o.has_native_tool_call {
                CapabilityCheck {
                    status: "pass".into(),
                    detail: format!("原生结构化工具调用通过：{}", o.tool_call_detail),
                }
            } else if o.text.to_ascii_lowercase().contains("get_weather")
                || o.text.to_ascii_lowercase().contains("tokyo")
            {
                CapabilityCheck {
                    status: "degraded_text".into(),
                    detail: "未返回原生 tool_calls 结构，退化成了普通纯文本回复（疑似中转剥离 tools 参数）".into(),
                }
            } else {
                CapabilityCheck {
                    status: "stripped".into(),
                    detail: "接口忽略了工具定义，未触发函数调用".into(),
                }
            }
        }
        Err(err) => {
            failed_requests += 1;
            CapabilityCheck {
                status: "error".into(),
                detail: format!("工具探针请求报错：{}", err.chars().take(90).collect::<String>()),
            }
        }
    };

    let thinking_check = match thinking_res_opt {
        Some(Ok(o)) => {
            record_meta(&o);
            if o.has_thinking_signature {
                CapabilityCheck {
                    status: "verified_signed".into(),
                    detail: "检测到原生思维链块与加密签名（防伪造强证据）".into(),
                }
            } else if o.has_thinking_block || o.reasoning_tokens.unwrap_or(0) > 0 {
                CapabilityCheck {
                    status: "present_unsigned".into(),
                    detail: format!(
                        "返回了思维链/推理计费（reasoning_tokens={}），未附带加密签名",
                        o.reasoning_tokens.unwrap_or(0)
                    ),
                }
            } else if protocol == "anthropic" {
                CapabilityCheck {
                    status: "stripped".into(),
                    detail: "已请求开启 Extended Thinking，但响应未返回 thinking 块（可能不支持或被中转剥离）".into(),
                }
            } else {
                CapabilityCheck {
                    status: "not_applicable".into(),
                    detail: "当前接口未返回单独的推理字段（部分非思考模式属正常）".into(),
                }
            }
        }
        Some(Err(_)) => {
            failed_requests += 1;
            CapabilityCheck {
                status: "not_applicable".into(),
                detail: "当前模型或中转通道不支持显式开启思考签名参数".into(),
            }
        }
        None => CapabilityCheck {
            status: "not_applicable".into(),
            detail: "标准对话模型（非显式思考模式）".into(),
        },
    };

    let mut cell_maps: BTreeMap<&'static str, BTreeMap<String, u32>> = BTreeMap::new();
    for (cid, res) in behav_results {
        match res {
            Ok(o) => {
                record_meta(&o);
                let tok = normalize_single_token(cid, &o.text);
                *cell_maps.entry(cid).or_default().entry(tok).or_insert(0) += 1;
            }
            Err(_) => {
                failed_requests += 1;
            }
        }
    }

    let mut behavioral: Vec<BehavioralCellResult> = PROBE_CELLS
        .iter()
        .map(|(cid, title, _)| {
            let counts = cell_maps.remove(cid).unwrap_or_default();
            let samples: u32 = counts.values().sum();
            let (top_token, top_count) = counts
                .iter()
                .max_by_key(|(_, &c)| c)
                .map(|(k, &c)| (k.clone(), c))
                .unwrap_or_else(|| ("—".into(), 0));
            let top_ratio = if samples > 0 {
                ((top_count as f64 / samples as f64) * 100.0).round() / 100.0
            } else {
                0.0
            };
            let entropy_bits = shannon_entropy_bits(&counts);
            BehavioralCellResult {
                cell_id: (*cid).into(),
                title: (*title).into(),
                samples,
                counts,
                top_token,
                top_ratio,
                entropy_bits,
                jsd_vs_baseline: None,
            }
        })
        .collect();

    let (channel_hint, is_relay_suspected) = classify_channel_headers(&base_url, &observed_headers);

    let prompt_cache = if let Some((first, second)) = deep_cache_opt {
        match (first, second) {
            (Ok((read1, create1)), Ok((read2, create2))) => {
                let wrote = create1.unwrap_or(0) + create2.unwrap_or(0);
                let read_r2 = read2.unwrap_or(0);
                let read_any = read1.unwrap_or(0).max(read_r2);
                if read_r2 > 0 {
                    CapabilityCheck {
                        status: "pass".into(),
                        detail: format!(
                            "第2轮命中缓存：写入 {} 字词，第2轮读取 {} 字词（已真实开启提示词缓存）",
                            wrote, read_r2
                        ),
                    }
                } else if wrote > 0 || read_any > 0 {
                    CapabilityCheck {
                        status: "partial".into(),
                        detail: format!(
                            "第1轮已写入缓存（{} 字词），但连续第2轮未命中读取（可能跨节点路由或未真开启缓存）",
                            wrote
                        ),
                    }
                } else {
                    CapabilityCheck {
                        status: "stripped".into(),
                        detail: "已发送约 2300 字词的长前缀，但接口未返回缓存命中字段（中转站可能屏蔽了上下文缓存）".into(),
                    }
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                failed_requests += 1;
                CapabilityCheck {
                    status: "error".into(),
                    detail: format!("长文缓存探针失败：{}", e.chars().take(90).collect::<String>()),
                }
            }
        }
    } else if has_cache_usage {
        CapabilityCheck {
            status: "pass".into(),
            detail: "接口返回了原生提示词缓存字段".into(),
        }
    } else {
        CapabilityCheck {
            status: "not_applicable".into(),
            detail: "快速模式未测长文缓存（点「深度复检」可测中转站是否扣减缓存）".into(),
        }
    };

    let model_echo_match = models_match_lenient(&model, returned_model.as_deref());
    let avg_latency_ms = if latencies.is_empty() {
        ttft_ms
    } else {
        latencies.iter().sum::<u64>() / latencies.len() as u64
    };
    let tok_per_sec = if speed_samples.is_empty() {
        None
    } else {
        let avg = speed_samples.iter().sum::<f64>() / speed_samples.len() as f64;
        Some((avg * 10.0).round() / 10.0)
    };

    let digest = compute_report_digest(returned_model.as_deref(), pure_delta_tokens, &behavioral);

    // Compare with explicit baseline_id or auto-matched local baseline for same claimed model
    let all_baselines = load_baselines(data_dir);
    let target_baseline = req
        .baseline_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|id| all_baselines.iter().find(|b| b.id == id))
        .or_else(|| {
            all_baselines
                .iter()
                .find(|b| models_match_lenient(&b.claimed_model, Some(&model)))
        });

    let comparison = target_baseline.map(|b| {
        compare_against_baseline_with_probe_status(
            b,
            returned_model.as_deref(),
            pure_delta_tokens,
            &mut behavioral,
            &tool_check.status,
            failed_requests,
            total_requests,
        )
    });

    let all_behavioral_empty = behavioral.iter().all(|c| c.samples == 0);
    let high_failure_rate = total_requests > 0 && failed_requests * 2 > total_requests;
    let probe_incomplete =
        tool_check.status == "error" || all_behavioral_empty || high_failure_rate;

    let mut findings: Vec<String> = Vec::new();
    if let Some(ref note) = auto_resolved_note {
        findings.push(note.clone());
    }
    if prompt_injection_suspected {
        findings.push(format!(
            "疑似隐藏提示词注入：仅发一个 \"Hi\" 却计费 {} 字词（正常应低于 35），中转站可能在后台偷偷塞入了大段隐藏指令。",
            hi_prompt_tokens.unwrap_or(0)
        ));
    }
    if !model_echo_match {
        findings.push(format!(
            "模型名回显不一致：请求 `{}`，但接口实际返回 `{}`，极可能存在中转偷换模型。",
            model,
            returned_model.as_deref().unwrap_or("未知")
        ));
    } else if let Some(ref rm) = returned_model {
        findings.push(format!("模型回显正常：实际返回 `{}`。", rm));
    }
    if let Some(ref sf) = system_fingerprint {
        findings.push(format!("响应携带系统特征 `{}`。", sf));
    }
    findings.push(format!("通道研判：{}（首包延迟 {} ms）。", channel_hint, ttft_ms));
    findings.push(infer_tokenizer_family_hint(pure_delta_tokens));
    findings.push(format!("工具调用探针：{}", tool_check.detail));
    if thinking_check.status != "not_applicable" {
        findings.push(format!("思维链签名探针：{}", thinking_check.detail));
    }
    if prompt_cache.status == "stripped" || prompt_cache.status == "pass" {
        findings.push(format!("提示词缓存探针：{}", prompt_cache.detail));
    }
    if let Some(ref cmp) = comparison {
        findings.push(cmp.summary.clone());
    } else {
        findings.push("当前尚未针对该模型保存本机标准基线——若确认此通道可信，可点击「存为本机基线」，日后随时对比漂移/降智。".into());
    }

    let (verdict, confidence_score, headline) = if !model_echo_match {
        (
            "mismatch".to_string(),
            22,
            format!(
                "高危告警：返回模型（{}）与请求（{}）不符，疑似套壳替换",
                returned_model.as_deref().unwrap_or("未知"),
                model
            ),
        )
    } else if prompt_injection_suspected {
        (
            "warning".to_string(),
            48,
            format!(
                "警示：仅发一个 \"Hi\" 竟计费 {} 字词，疑似中转站后台塞入隐藏指令（已扣分）",
                hi_prompt_tokens.unwrap_or(0)
            ),
        )
    } else if probe_incomplete {
        (
            "warning".to_string(),
            comparison
                .as_ref()
                .map(|c| c.similarity_pct.min(55))
                .unwrap_or(45),
            format!(
                "探测不完整：部分探针请求失败（{}/{}）或行为分布未采样到有效数据，请检查网络或限流后重试",
                failed_requests, total_requests
            ),
        )
    } else if let Some(ref cmp) = comparison {
        let h = match cmp.verdict.as_str() {
            "verified" => format!("验血通过：与基线「{}」高度一致（相似度 {}%）", cmp.baseline_name, cmp.similarity_pct),
            "drift" => format!("发现轻微漂移：与基线「{}」相似度 {}%，建议关注", cmp.baseline_name, cmp.similarity_pct),
            _ => format!("疑似套壳或大幅降智：与基线「{}」仅 {}% 吻合", cmp.baseline_name, cmp.similarity_pct),
        };
        let score = cmp.similarity_pct;
        (cmp.verdict.clone(), score, h)
    } else if tool_check.status == "degraded_text" || tool_check.status == "stripped" || thinking_check.status == "stripped" {
        (
            "warning".to_string(),
            64,
            "基础回显匹配，但检测到高阶能力被阉割或退化（建议与官方基线进一步比对）".to_string(),
        )
    } else {
        let base_score = if thinking_check.status == "verified_signed" {
            95
        } else if tool_check.status == "pass" && pure_delta_tokens.is_some() {
            88
        } else {
            78
        };
        (
            "collected".to_string(),
            base_score,
            format!("模型体检完成（{}），各项协议与能力正常——可一键存为本机标准基线", digest),
        )
    };

    let metadata = MetadataForensics {
        requested_model: model,
        returned_model,
        model_echo_match,
        system_fingerprint,
        response_id,
        channel_hint,
        is_relay_suspected,
        ttft_ms,
        avg_latency_ms,
        tok_per_sec,
        has_cache_usage,
        has_reasoning_usage,
        headers_observed: observed_headers,
        prompt_injection_suspected,
        auto_resolved_model,
    };
    let tokenizer = TokenizerFingerprint {
        hi_prompt_tokens,
        calibration_prompt_tokens,
        pure_delta_tokens,
        family_hint: infer_tokenizer_family_hint(pure_delta_tokens),
    };
    let capabilities = CapabilityForensics {
        tool_use: tool_check,
        thinking: thinking_check,
        prompt_cache,
    };
    let checks = build_fingerprint_checks(
        mode_label,
        total_requests,
        failed_requests,
        got_streaming_ttft,
        &metadata,
        &tokenizer,
        &capabilities,
        &behavioral,
        comparison.as_ref(),
    );
    let elapsed_ms = probe_started.elapsed().as_millis() as u64;

    Ok(FingerprintReport {
        digest,
        probed_at_ms: now_unix_ms(),
        protocol: protocol.to_string(),
        host_hint,
        mode: mode_label.to_string(),
        total_requests,
        failed_requests,
        verdict,
        confidence_score,
        headline,
        findings,
        metadata,
        tokenizer,
        capabilities,
        behavioral,
        comparison,
        elapsed_ms,
        checks,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_fingerprint_checks(
    mode: &str,
    total_requests: u32,
    failed_requests: u32,
    got_streaming_ttft: bool,
    metadata: &MetadataForensics,
    tokenizer: &TokenizerFingerprint,
    capabilities: &CapabilityForensics,
    behavioral: &[BehavioralCellResult],
    comparison: Option<&BaselineComparison>,
) -> Vec<FingerprintCheckItem> {
    let mut checks: Vec<FingerprintCheckItem> = Vec::new();

    // 1. Model echo check
    if metadata.model_echo_match {
        checks.push(FingerprintCheckItem {
            id: "model_echo".into(),
            group: "pass".into(),
            title: "模型回显一致性".into(),
            expected: metadata.requested_model.clone(),
            actual: metadata
                .returned_model
                .clone()
                .unwrap_or_else(|| "未显式回显（未见冲突）".into()),
            impact: None,
            detail: "接口回显的模型标识与请求型号一致，未发现直接改名套壳".into(),
        });
    } else {
        checks.push(FingerprintCheckItem {
            id: "model_echo".into(),
            group: "issue".into(),
            title: "模型回显不一致".into(),
            expected: metadata.requested_model.clone(),
            actual: metadata
                .returned_model
                .clone()
                .unwrap_or_else(|| "未知".into()),
            impact: Some("-78 分 / 疑似套壳".into()),
            detail: "响应返回的模型名与请求型号冲突，高度疑似中转站在后台替换了底层模型".into(),
        });
    }

    // 2. Hidden prompt injection check
    if metadata.prompt_injection_suspected {
        checks.push(FingerprintCheckItem {
            id: "prompt_injection".into(),
            group: "issue".into(),
            title: "疑似隐藏系统提示词注入".into(),
            expected: "单发 \"Hi\" 输入计费 ≤ 85 字词".into(),
            actual: format!("{} 字词", tokenizer.hi_prompt_tokens.unwrap_or(0)),
            impact: Some("-40 分".into()),
            detail: "极短问候语输入计费异常偏高，通道可能在后台静默拼接了大段系统指令或额外上下文".into(),
        });
    } else if let Some(hi_tok) = tokenizer.hi_prompt_tokens {
        checks.push(FingerprintCheckItem {
            id: "prompt_injection".into(),
            group: "pass".into(),
            title: "无隐藏提示词注入".into(),
            expected: "≤ 85 字词".into(),
            actual: format!("{} 字词", hi_tok),
            impact: None,
            detail: "基础问候语输入计费处于正常区间，未观察到隐藏系统提示词拼接".into(),
        });
    } else {
        checks.push(FingerprintCheckItem {
            id: "prompt_injection".into(),
            group: "uncovered".into(),
            title: "隐藏提示词注入检测".into(),
            expected: "接口返回 usage 输入计费".into(),
            actual: "未返回输入字词数".into(),
            impact: None,
            detail: "该接口未在响应中上报输入计费字段，无法判断是否在后台附加隐藏提示词".into(),
        });
    }

    // 3. Tokenizer calibration delta
    if let Some(delta) = tokenizer.pure_delta_tokens {
        checks.push(FingerprintCheckItem {
            id: "tokenizer_delta".into(),
            group: "pass".into(),
            title: "多语种切词增量校准".into(),
            expected: "返回稳定正增量".into(),
            actual: format!("+{} 字词", delta),
            impact: None,
            detail: tokenizer.family_hint.clone(),
        });
    } else {
        checks.push(FingerprintCheckItem {
            id: "tokenizer_delta".into(),
            group: "uncovered".into(),
            title: "多语种切词增量校准".into(),
            expected: "返回校准句计费增量".into(),
            actual: "缺失".into(),
            impact: None,
            detail: "接口未上报有效输入计费，未能采集切词表增量特征".into(),
        });
    }

    // 4. Native Tool Use
    match capabilities.tool_use.status.as_str() {
        "pass" => checks.push(FingerprintCheckItem {
            id: "tool_use".into(),
            group: "pass".into(),
            title: "原生工具调用（Tool Use）".into(),
            expected: "返回结构化 tool_calls / tool_use".into(),
            actual: "已触发原生调用".into(),
            impact: None,
            detail: capabilities.tool_use.detail.clone(),
        }),
        "degraded_text" | "stripped" => checks.push(FingerprintCheckItem {
            id: "tool_use".into(),
            group: "issue".into(),
            title: "工具调用退化或被剥离".into(),
            expected: "返回原生结构化工具调用".into(),
            actual: if capabilities.tool_use.status == "degraded_text" {
                "退化为纯文本".into()
            } else {
                "被忽略/剥离".into()
            },
            impact: Some("-24 分".into()),
            detail: capabilities.tool_use.detail.clone(),
        }),
        _ => checks.push(FingerprintCheckItem {
            id: "tool_use".into(),
            group: "issue".into(),
            title: "工具调用探针请求失败".into(),
            expected: "正常返回工具调用结果".into(),
            actual: "请求报错".into(),
            impact: Some("-35 分（探测不完整）".into()),
            detail: capabilities.tool_use.detail.clone(),
        }),
    }

    // 5. Thinking / Reasoning signature
    match capabilities.thinking.status.as_str() {
        "verified_signed" => checks.push(FingerprintCheckItem {
            id: "thinking_sig".into(),
            group: "pass".into(),
            title: "思维链加密签名验证".into(),
            expected: "返回原生 thinking 块与加密签名".into(),
            actual: "已验证加密签名".into(),
            impact: None,
            detail: capabilities.thinking.detail.clone(),
        }),
        "present_unsigned" => checks.push(FingerprintCheckItem {
            id: "thinking_sig".into(),
            group: "pass".into(),
            title: "思维链推理能力".into(),
            expected: "返回思维链或 reasoning_tokens".into(),
            actual: "已观测推理输出（无签名）".into(),
            impact: None,
            detail: capabilities.thinking.detail.clone(),
        }),
        "stripped" => checks.push(FingerprintCheckItem {
            id: "thinking_sig".into(),
            group: "issue".into(),
            title: "思考模式疑似被中转剥离".into(),
            expected: "开启 Extended Thinking 后返回 thinking 块".into(),
            actual: "未返回 thinking 块".into(),
            impact: Some("-20 分".into()),
            detail: capabilities.thinking.detail.clone(),
        }),
        _ => checks.push(FingerprintCheckItem {
            id: "thinking_sig".into(),
            group: "uncovered".into(),
            title: "思维链加密签名".into(),
            expected: "仅适用于支持显式思考签名的模型".into(),
            actual: "当前不适用".into(),
            impact: None,
            detail: capabilities.thinking.detail.clone(),
        }),
    }

    // 6. Prompt cache
    match capabilities.prompt_cache.status.as_str() {
        "pass" => checks.push(FingerprintCheckItem {
            id: "prompt_cache".into(),
            group: "pass".into(),
            title: "提示词缓存支持".into(),
            expected: "长前缀复访返回缓存命中".into(),
            actual: "已命中缓存".into(),
            impact: None,
            detail: capabilities.prompt_cache.detail.clone(),
        }),
        "partial" | "stripped" | "error" => checks.push(FingerprintCheckItem {
            id: "prompt_cache".into(),
            group: "issue".into(),
            title: "提示词缓存异常或未生效".into(),
            expected: "第 2 轮长前缀命中缓存读取".into(),
            actual: capabilities.prompt_cache.status.clone(),
            impact: Some("-10 分".into()),
            detail: capabilities.prompt_cache.detail.clone(),
        }),
        _ => checks.push(FingerprintCheckItem {
            id: "prompt_cache".into(),
            group: "uncovered".into(),
            title: "长文提示词缓存".into(),
            expected: "深度模式对 Anthropic 通道实测 2300 字词长前缀".into(),
            actual: "本次未测".into(),
            impact: None,
            detail: capabilities.prompt_cache.detail.clone(),
        }),
    }

    // 7. Behavioral sampling completeness & Baseline comparison
    let active_cells = behavioral.iter().filter(|c| c.samples > 0).count();
    let total_samples: u32 = behavioral.iter().map(|c| c.samples).sum();
    let high_fail = total_requests > 0 && failed_requests * 2 > total_requests;
    if active_cells == 0 || high_fail {
        checks.push(FingerprintCheckItem {
            id: "behavioral_sampling".into(),
            group: "issue".into(),
            title: "行为分布采样不完整".into(),
            expected: format!("{} 题均采集有效单 Token 样本", behavioral.len().max(6)),
            actual: format!("有效 {}/{} 题，失败 {}/{} 次", active_cells, behavioral.len(), failed_requests, total_requests),
            impact: Some("-35 分".into()),
            detail: "部分探针超时或被限流，统计分布不足以支撑可靠比对，建议稍后重试".into(),
        });
    } else {
        checks.push(FingerprintCheckItem {
            id: "behavioral_sampling".into(),
            group: "pass".into(),
            title: "6 题单 Token 行为分布采样".into(),
            expected: format!("{} 个独立维度采样", behavioral.len()),
            actual: format!("完成 {}/{} 题（共 {} 次有效采样）", active_cells, behavioral.len(), total_samples),
            impact: None,
            detail: format!(
                "已基于 One Token Is Enough 方法采集 {} 组分布特征，首字延迟 {} ms{}",
                active_cells,
                metadata.ttft_ms,
                if got_streaming_ttft { "（SSE 实测）" } else { "（非流式估算）" }
            ),
        });
    }

    if let Some(cmp) = comparison {
        match cmp.verdict.as_str() {
            "verified" => checks.push(FingerprintCheckItem {
                id: "baseline_compare".into(),
                group: "pass".into(),
                title: format!("本机基线比对（{}）", cmp.baseline_name),
                expected: "D_JS < 0.25 且模型/切词一致".into(),
                actual: format!("相似度 {}%（D_JS={:.3}）", cmp.similarity_pct, cmp.mean_jsd),
                impact: None,
                detail: cmp.summary.clone(),
            }),
            "drift" => checks.push(FingerprintCheckItem {
                id: "baseline_compare".into(),
                group: "issue".into(),
                title: format!("相对基线轻中度漂移（{}）", cmp.baseline_name),
                expected: "D_JS < 0.25 且切词增量一致".into(),
                actual: format!("相似度 {}%（D_JS={:.3}）", cmp.similarity_pct, cmp.mean_jsd),
                impact: Some(format!("-{} 分", 100u32.saturating_sub(cmp.similarity_pct))),
                detail: cmp.summary.clone(),
            }),
            _ => checks.push(FingerprintCheckItem {
                id: "baseline_compare".into(),
                group: "issue".into(),
                title: format!("相对基线显著不匹配（{}）", cmp.baseline_name),
                expected: "与已存官方/标准基线分布一致".into(),
                actual: format!("相似度 {}%（D_JS={:.3}）", cmp.similarity_pct, cmp.mean_jsd),
                impact: Some(format!("-{} 分", 100u32.saturating_sub(cmp.similarity_pct))),
                detail: cmp.summary.clone(),
            }),
        }
    } else {
        checks.push(FingerprintCheckItem {
            id: "baseline_compare".into(),
            group: "uncovered".into(),
            title: "官方/历史标准基线比对".into(),
            expected: "存在同型号可信本机基线".into(),
            actual: "尚未保存基线".into(),
            impact: None,
            detail: "无本机基线时只能核验协议与能力是否被阉割，无法独立识别同系量化/微调漂移；确认可信后可点击「存为本机基线」".into(),
        });
    }

    if mode != "deep" {
        checks.push(FingerprintCheckItem {
            id: "quick_mode_sample_depth".into(),
            group: "uncovered".into(),
            title: "深度统计采样边界".into(),
            expected: "深度模式每题 5 次采样（共 30 次）".into(),
            actual: "当前为快速模式（每题 2 次）".into(),
            impact: None,
            detail: "快速模式侧重快速体检，统计波动略大；如怀疑暗中量化或降智，建议切换「深度」模式复核".into(),
        });
    }

    checks
}

// ============================================================================
// Streaming LLM Speed Test (adapted from FearL0rd/LLMSpeedTest & stef41/infermark)
// ============================================================================

const SPEED_TEST_PROMPT: &str =
    "Write a single continuous, well-structured technical explanation of how HTTP/2 multiplexing and distributed caching reduce tail latency in modern web services. Keep it steady and concise without bullet points.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedTestRequest {
    pub protocol: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub endpoint_id: Option<String>,
    pub model: String,
    pub rounds: Option<u32>,
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub proxy_mode: Option<crate::config::ProxyMode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedWindowPoint {
    pub sec: f64,
    pub tps: f64,
}

fn default_legacy_sample_kind() -> String {
    String::new()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedRoundResult {
    pub round: u32,
    #[serde(default = "default_legacy_sample_kind")]
    pub sample_kind: String, // "complete_stream" | "non_stream" | "partial_stream" | "timeout" | "failed"
    #[serde(default)]
    pub protocol_eof_observed: bool,
    #[serde(default)]
    pub sample_count: usize,
    #[serde(default)]
    pub ttft_ms: Option<u64>,
    pub total_ms: u64,
    #[serde(default)]
    pub decode_ms: Option<u64>,
    pub output_tokens: u32,
    #[serde(default)]
    pub decode_tps: Option<f64>,
    #[serde(default)]
    pub peak_tps: Option<f64>,
    #[serde(default)]
    pub tpot_ms: Option<f64>,
    #[serde(default)]
    pub itl_jitter_ms: Option<f64>,
    #[serde(default)]
    pub max_stutter_ms: Option<u64>,
    #[serde(default)]
    pub overall_tps: Option<f64>,
    #[serde(default)]
    pub grade: Option<String>,
    #[serde(default)]
    pub unrated_reason: Option<String>,
    #[serde(default)]
    pub rankable: bool,
    pub timeline: Vec<SpeedWindowPoint>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedTestReport {
    pub protocol: String,
    pub host_hint: String,
    pub model: String,
    pub rounds_requested: u32,
    pub rounds_succeeded: u32,
    #[serde(default = "default_legacy_sample_kind")]
    pub sample_kind: String,
    #[serde(default)]
    pub rankable: bool,
    #[serde(default)]
    pub protocol_eof_observed: bool,
    #[serde(default)]
    pub sample_count: usize,
    #[serde(default)]
    pub total_ms: Option<u64>,
    #[serde(default)]
    pub ttft_p50_ms: Option<u64>,
    #[serde(default)]
    pub ttft_p95_ms: Option<u64>,
    #[serde(default)]
    pub decode_tps_avg: Option<f64>,
    #[serde(default)]
    pub peak_tps: Option<f64>,
    #[serde(default)]
    pub tpot_avg_ms: Option<f64>,
    #[serde(default)]
    pub itl_jitter_ms: Option<f64>,
    #[serde(default)]
    pub max_stutter_ms: Option<u64>,
    #[serde(default)]
    pub overall_tps: Option<f64>,
    #[serde(default)]
    pub smoothness_grade: Option<String>, // "丝滑" | "平稳" | "轻微抖动" | "明显卡顿"
    #[serde(default)]
    pub unrated_reason: Option<String>,
    pub timeline: Vec<SpeedWindowPoint>,
    pub rounds: Vec<SpeedRoundResult>,
    pub tested_at_ms: u64,
}

fn round1(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        (v * 10.0).round() / 10.0
    }
}

fn round2(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        (v * 100.0).round() / 100.0
    }
}

/// Estimates token count for a streamed text delta when the server does not report usage.
pub fn estimate_chunk_tokens(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let mut cjk = 0usize;
    let mut other = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
            || ('\u{3000}'..='\u{303F}').contains(&ch)
        {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    let est = (cjk as f64 * 0.75 + other as f64 / 4.0).round() as u32;
    est.max(1)
}

pub fn classify_smoothness_grade(max_stutter_ms: u64, itl_jitter_ms: f64) -> &'static str {
    if max_stutter_ms <= 280 && itl_jitter_ms <= 60.0 {
        "丝滑"
    } else if max_stutter_ms <= 650 && itl_jitter_ms <= 140.0 {
        "平稳"
    } else if max_stutter_ms <= 1400 && itl_jitter_ms <= 300.0 {
        "轻微抖动"
    } else {
        "明显卡顿"
    }
}

pub fn percentile_u64(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let p = pct.clamp(0.0, 100.0) / 100.0;
    let rank = p * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = rank - lo as f64;
        (sorted[lo] as f64 * (1.0 - frac) + sorted[hi] as f64 * frac).round() as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundCompletionStatus {
    CompleteStream,
    NonStream,
    PartialStream { reason: Option<String> },
    Timeout,
}

/// Computes single-round streaming speed metrics strictly deducting TTFT from decode time.
/// `chunk_events`: list of `(elapsed_ms_since_request_start, estimated_tokens)` for each non-empty content delta.
pub fn compute_round_speed_metrics(
    round: u32,
    total_ms: u64,
    chunk_events: &[(u64, u32)],
    reported_output_tokens: Option<u32>,
) -> SpeedRoundResult {
    let status = if chunk_events.is_empty() {
        RoundCompletionStatus::NonStream
    } else {
        RoundCompletionStatus::CompleteStream
    };
    compute_round_speed_metrics_with_status(
        round,
        total_ms,
        chunk_events,
        reported_output_tokens,
        status,
    )
}

pub fn compute_round_speed_metrics_with_status(
    round: u32,
    total_ms: u64,
    chunk_events: &[(u64, u32)],
    reported_output_tokens: Option<u32>,
    status: RoundCompletionStatus,
) -> SpeedRoundResult {
    match status {
        RoundCompletionStatus::NonStream => {
            let tokens = reported_output_tokens.unwrap_or(0);
            let safe_total = total_ms.max(1);
            if tokens == 0 {
                let msg = "接口未返回可计量的输出内容".to_string();
                return SpeedRoundResult {
                    round,
                    sample_kind: "failed".into(),
                    protocol_eof_observed: false,
                    sample_count: 0,
                    ttft_ms: None,
                    total_ms: safe_total,
                    decode_ms: None,
                    output_tokens: 0,
                    decode_tps: None,
                    peak_tps: None,
                    tpot_ms: None,
                    itl_jitter_ms: None,
                    max_stutter_ms: None,
                    overall_tps: None,
                    grade: None,
                    unrated_reason: Some(msg.clone()),
                    rankable: false,
                    timeline: Vec::new(),
                    error: Some(msg),
                };
            }
            let overall_tps = round1(tokens as f64 / (safe_total as f64 / 1000.0));
            return SpeedRoundResult {
                round,
                sample_kind: "non_stream".into(),
                protocol_eof_observed: true,
                sample_count: 0,
                ttft_ms: None,
                total_ms: safe_total,
                decode_ms: None,
                output_tokens: tokens,
                decode_tps: None,
                peak_tps: None,
                tpot_ms: None,
                itl_jitter_ms: None,
                max_stutter_ms: None,
                overall_tps: Some(overall_tps),
                grade: None,
                unrated_reason: Some(
                    "服务端返回非流式整包响应，无分块时间戳（未测 TTFT 与停顿，不参与排行）".into(),
                ),
                rankable: false,
                timeline: Vec::new(),
                error: None,
            };
        }
        RoundCompletionStatus::Timeout => {
            let sample_count = chunk_events.len();
            let raw_est_sum: u32 = chunk_events.iter().map(|(_, t)| (*t).max(1)).sum();
            let output_tokens = reported_output_tokens.filter(|&n| n > 0).unwrap_or({
                if sample_count > 0 {
                    raw_est_sum.max(sample_count as u32)
                } else {
                    0
                }
            });
            let first_ms = chunk_events.first().map(|e| e.0);
            let last_ms = chunk_events.last().map(|e| e.0).unwrap_or(0);
            let safe_total = total_ms.max(last_ms).max(1);
            let reason = if sample_count > 0 {
                format!(
                    "流式响应超时中断（20s 无后续数据，已保留 {} 个输出块，不参与排行）",
                    sample_count
                )
            } else {
                "流式响应超时（20s 未收到有效输出块）".to_string()
            };
            let overall_tps = (output_tokens > 0)
                .then(|| round1(output_tokens as f64 / (safe_total as f64 / 1000.0)));
            return SpeedRoundResult {
                round,
                sample_kind: "timeout".into(),
                protocol_eof_observed: false,
                sample_count,
                ttft_ms: first_ms,
                total_ms: safe_total,
                decode_ms: None,
                output_tokens,
                decode_tps: None,
                peak_tps: None,
                tpot_ms: None,
                itl_jitter_ms: None,
                max_stutter_ms: None,
                overall_tps,
                grade: None,
                unrated_reason: Some(reason.clone()),
                rankable: false,
                timeline: Vec::new(),
                error: if sample_count == 0 && output_tokens == 0 {
                    Some(reason)
                } else {
                    None
                },
            };
        }
        RoundCompletionStatus::PartialStream { reason } => {
            let sample_count = chunk_events.len();
            let raw_est_sum: u32 = chunk_events.iter().map(|(_, t)| (*t).max(1)).sum();
            let output_tokens = reported_output_tokens.filter(|&n| n > 0).unwrap_or({
                if sample_count > 0 {
                    raw_est_sum.max(sample_count as u32)
                } else {
                    0
                }
            });
            let first_ms = chunk_events.first().map(|e| e.0);
            let last_ms = chunk_events.last().map(|e| e.0).unwrap_or(0);
            let safe_total = total_ms.max(last_ms).max(1);
            let reason_text = reason.unwrap_or_else(|| {
                if sample_count > 0 {
                    format!(
                        "流式响应提前中断，未观察到协议结束信号（已保留 {} 个输出块，不参与排行）",
                        sample_count
                    )
                } else {
                    "流式读取中断，未收到有效输出".to_string()
                }
            });
            let overall_tps = (output_tokens > 0)
                .then(|| round1(output_tokens as f64 / (safe_total as f64 / 1000.0)));
            let is_empty_fail = sample_count == 0 && output_tokens == 0;
            return SpeedRoundResult {
                round,
                sample_kind: if is_empty_fail {
                    "failed".into()
                } else {
                    "partial_stream".into()
                },
                protocol_eof_observed: false,
                sample_count,
                ttft_ms: first_ms,
                total_ms: safe_total,
                decode_ms: None,
                output_tokens,
                decode_tps: None,
                peak_tps: None,
                tpot_ms: None,
                itl_jitter_ms: None,
                max_stutter_ms: None,
                overall_tps,
                grade: None,
                unrated_reason: Some(reason_text.clone()),
                rankable: false,
                timeline: Vec::new(),
                error: if is_empty_fail {
                    Some(reason_text)
                } else {
                    None
                },
            };
        }
        RoundCompletionStatus::CompleteStream => {}
    }

    if chunk_events.is_empty() {
        let tokens = reported_output_tokens.unwrap_or(0);
        let safe_total = total_ms.max(1);
        let msg = "流式接口未返回任何输出块".to_string();
        return SpeedRoundResult {
            round,
            sample_kind: "failed".into(),
            protocol_eof_observed: true,
            sample_count: 0,
            ttft_ms: None,
            total_ms: safe_total,
            decode_ms: None,
            output_tokens: tokens,
            decode_tps: None,
            peak_tps: None,
            tpot_ms: None,
            itl_jitter_ms: None,
            max_stutter_ms: None,
            overall_tps: (tokens > 0)
                .then(|| round1(tokens as f64 / (safe_total as f64 / 1000.0))),
            grade: None,
            unrated_reason: Some(msg.clone()),
            rankable: false,
            timeline: Vec::new(),
            error: Some(msg),
        };
    }

    if chunk_events.len() == 1 {
        let first_ms = chunk_events[0].0;
        let safe_total = total_ms.max(first_ms).max(1);
        let raw_est = chunk_events[0].1.max(1);
        let output_tokens = reported_output_tokens
            .filter(|&n| n > 0)
            .unwrap_or(raw_est);
        let overall_tps = round1(output_tokens as f64 / (safe_total as f64 / 1000.0));
        return SpeedRoundResult {
            round,
            sample_kind: "partial_stream".into(),
            protocol_eof_observed: true,
            sample_count: 1,
            ttft_ms: Some(first_ms),
            total_ms: safe_total,
            decode_ms: None,
            output_tokens,
            decode_tps: None,
            peak_tps: None,
            tpot_ms: None,
            itl_jitter_ms: None,
            max_stutter_ms: None,
            overall_tps: Some(overall_tps),
            grade: None,
            unrated_reason: Some(
                "仅收到 1 个输出块，样本不足，无法估算 ITL 抖动与纯生成速度（不参与排行）".into(),
            ),
            rankable: false,
            timeline: Vec::new(),
            error: None,
        };
    }

    let first_ms = chunk_events[0].0;
    let last_ms = chunk_events[chunk_events.len() - 1].0.max(first_ms);
    let safe_total = total_ms.max(last_ms).max(1);
    let decode_ms = last_ms.saturating_sub(first_ms);

    let raw_est_sum: u32 = chunk_events.iter().map(|(_, t)| (*t).max(1)).sum();
    let output_tokens = reported_output_tokens
        .filter(|&n| n > 0)
        .unwrap_or(raw_est_sum.max(chunk_events.len() as u32));
    let overall_tps = Some(round1(output_tokens as f64 / (safe_total as f64 / 1000.0)));

    // Scale each chunk's token weight proportionally to match reported_output_tokens.
    let scale = if raw_est_sum > 0 {
        output_tokens as f64 / raw_est_sum as f64
    } else {
        1.0
    };
    let scaled_events: Vec<(f64, f64)> = chunk_events
        .iter()
        .map(|(ts, est)| {
            let rel_sec = ts.saturating_sub(first_ms) as f64 / 1000.0;
            (rel_sec, (*est).max(1) as f64 * scale)
        })
        .collect();

    // Decode TPS strictly deducts TTFT: (output_tokens - 1) / decode_sec when multi-chunk.
    let (decode_tps, tpot_ms) = if decode_ms > 0 && output_tokens > 1 {
        let decode_tokens = (output_tokens - 1) as f64;
        let decode_sec = decode_ms as f64 / 1000.0;
        (
            Some(round1(decode_tokens / decode_sec)),
            Some(round1(decode_ms as f64 / decode_tokens)),
        )
    } else {
        (None, None)
    };

    // Inter-Chunk Latency (ITL) sample standard deviation and max stutter.
    let mut itls: Vec<f64> = Vec::with_capacity(chunk_events.len().saturating_sub(1));
    let mut max_stutter_ms: u64 = 0;
    for pair in chunk_events.windows(2) {
        let gap = pair[1].0.saturating_sub(pair[0].0);
        if gap > max_stutter_ms {
            max_stutter_ms = gap;
        }
        itls.push(gap as f64);
    }
    let itl_jitter_ms = if itls.len() >= 2 {
        let mean = itls.iter().sum::<f64>() / itls.len() as f64;
        let var = itls
            .iter()
            .map(|x| {
                let d = x - mean;
                d * d
            })
            .sum::<f64>()
            / (itls.len() - 1) as f64;
        Some(round1(var.sqrt()))
    } else {
        None
    };

    let (timeline, peak_tps) = if let Some(dtps) = decode_tps {
        let total_decode_sec = (decode_ms as f64 / 1000.0).max(0.2);
        let step = if total_decode_sec <= 5.0 {
            0.25
        } else if total_decode_sec <= 15.0 {
            0.5
        } else {
            (total_decode_sec / 32.0).max(0.5)
        };
        let mut pts: Vec<SpeedWindowPoint> = Vec::new();
        let mut peak = dtps;
        let mut cursor = step.min(total_decode_sec);
        let mut guard = 0usize;
        while cursor <= total_decode_sec + 1e-6 && guard < 48 {
            guard += 1;
            let win_end = cursor.min(total_decode_sec);
            let win_start = (win_end - 1.0).max(0.0);
            let win_width = (win_end - win_start).max(0.2);
            let win_tokens: f64 = scaled_events
                .iter()
                .filter(|(t, _)| *t >= win_start && *t <= win_end + 1e-6)
                .map(|(_, tok)| *tok)
                .sum();
            let tps = round1(win_tokens / win_width);
            if tps > peak {
                peak = tps;
            }
            pts.push(SpeedWindowPoint {
                sec: round2(win_end),
                tps,
            });
            if (win_end - total_decode_sec).abs() < 1e-6 {
                break;
            }
            cursor = (cursor + step).min(total_decode_sec);
        }
        if pts.is_empty() {
            pts.push(SpeedWindowPoint {
                sec: round2(total_decode_sec),
                tps: dtps,
            });
        }
        (pts, Some(round1(peak)))
    } else {
        (Vec::new(), None)
    };

    let rankable = decode_tps.is_some();
    let grade = if rankable {
        Some(classify_smoothness_grade(max_stutter_ms, itl_jitter_ms.unwrap_or(0.0)).to_string())
    } else {
        None
    };

    SpeedRoundResult {
        round,
        sample_kind: if rankable {
            "complete_stream".into()
        } else {
            "partial_stream".into()
        },
        protocol_eof_observed: true,
        sample_count: chunk_events.len(),
        ttft_ms: Some(first_ms),
        total_ms: safe_total,
        decode_ms: Some(decode_ms),
        output_tokens,
        decode_tps,
        peak_tps,
        tpot_ms,
        itl_jitter_ms,
        max_stutter_ms: Some(max_stutter_ms),
        overall_tps,
        grade,
        unrated_reason: if rankable {
            None
        } else {
            Some("输出块在同一毫秒到达，无法扣除首字等待测算纯生成速度（不参与排行）".into())
        },
        rankable,
        timeline,
        error: None,
    }
}

/// Aggregates multiple speed test rounds into P50/P95 summary and smoothness grade.
/// Only complete, multi-chunk, rankable streaming rounds contribute to leaderboard ranking & grade.
pub fn aggregate_speed_test_report(
    protocol: String,
    host_hint: String,
    model: String,
    rounds_requested: u32,
    rounds: Vec<SpeedRoundResult>,
) -> SpeedTestReport {
    let rankable_rounds: Vec<&SpeedRoundResult> = rounds
        .iter()
        .filter(|r| {
            r.rankable
                && r.sample_kind == "complete_stream"
                && r.error.is_none()
                && r.output_tokens > 0
                && r.decode_tps.is_some()
                && r.ttft_ms.is_some()
        })
        .collect();
    let rounds_succeeded = rankable_rounds.len() as u32;

    if rankable_rounds.is_empty() {
        let has_non_stream = rounds.iter().any(|r| r.sample_kind == "non_stream");
        let has_timeout = rounds.iter().any(|r| r.sample_kind == "timeout");
        let has_partial = rounds.iter().any(|r| r.sample_kind == "partial_stream");
        let sample_kind = if has_non_stream {
            "non_stream"
        } else if has_timeout {
            "timeout"
        } else if has_partial {
            "partial_stream"
        } else {
            "failed"
        }
        .to_string();
        let protocol_eof_observed = rounds.iter().any(|r| r.protocol_eof_observed);
        let sample_count: usize = rounds.iter().map(|r| r.sample_count).sum();
        let usable: Vec<&SpeedRoundResult> = rounds
            .iter()
            .filter(|r| r.error.is_none() && (r.sample_count > 0 || r.output_tokens > 0))
            .collect();
        let total_ms = if usable.is_empty() {
            rounds
                .iter()
                .filter(|r| r.total_ms > 0)
                .map(|r| r.total_ms)
                .next()
        } else {
            let sum_ms: u64 = usable.iter().map(|r| r.total_ms).sum();
            Some((sum_ms as f64 / usable.len() as f64).round() as u64)
        };
        let mut ttfts: Vec<u64> = usable.iter().filter_map(|r| r.ttft_ms).collect();
        ttfts.sort_unstable();
        let (ttft_p50_ms, ttft_p95_ms) = if ttfts.is_empty() {
            (None, None)
        } else {
            (
                Some(percentile_u64(&ttfts, 50.0)),
                Some(percentile_u64(&ttfts, 95.0)),
            )
        };
        let overall_vals: Vec<f64> = usable.iter().filter_map(|r| r.overall_tps).collect();
        let overall_tps = if overall_vals.is_empty() {
            None
        } else {
            Some(round1(
                overall_vals.iter().sum::<f64>() / overall_vals.len() as f64,
            ))
        };
        let unrated_reason = rounds
            .iter()
            .find_map(|r| r.unrated_reason.clone().or_else(|| r.error.clone()));

        return SpeedTestReport {
            protocol,
            host_hint,
            model,
            rounds_requested,
            rounds_succeeded: 0,
            sample_kind,
            rankable: false,
            protocol_eof_observed,
            sample_count,
            total_ms,
            ttft_p50_ms,
            ttft_p95_ms,
            decode_tps_avg: None,
            peak_tps: None,
            tpot_avg_ms: None,
            itl_jitter_ms: None,
            max_stutter_ms: None,
            overall_tps,
            smoothness_grade: None,
            unrated_reason,
            timeline: Vec::new(),
            rounds,
            tested_at_ms: now_unix_ms(),
        };
    }

    let mut ttfts: Vec<u64> = rankable_rounds.iter().filter_map(|r| r.ttft_ms).collect();
    ttfts.sort_unstable();
    let ttft_p50_ms = Some(percentile_u64(&ttfts, 50.0));
    let ttft_p95_ms = Some(percentile_u64(&ttfts, 95.0));

    let n = rankable_rounds.len() as f64;
    let total_ms = Some(
        (rankable_rounds.iter().map(|r| r.total_ms).sum::<u64>() as f64 / n).round() as u64,
    );
    let decode_tps_avg = round1(
        rankable_rounds
            .iter()
            .filter_map(|r| r.decode_tps)
            .sum::<f64>()
            / n,
    );
    let peak_tps = round1(
        rankable_rounds
            .iter()
            .filter_map(|r| r.peak_tps)
            .fold(0.0_f64, f64::max),
    );
    let tpot_vals: Vec<f64> = rankable_rounds.iter().filter_map(|r| r.tpot_ms).collect();
    let tpot_avg_ms = (!tpot_vals.is_empty())
        .then(|| round1(tpot_vals.iter().sum::<f64>() / tpot_vals.len() as f64));
    let jitter_vals: Vec<f64> = rankable_rounds
        .iter()
        .filter_map(|r| r.itl_jitter_ms)
        .collect();
    let itl_jitter_ms = (!jitter_vals.is_empty())
        .then(|| round1(jitter_vals.iter().sum::<f64>() / jitter_vals.len() as f64));
    let max_stutter_ms = rankable_rounds
        .iter()
        .filter_map(|r| r.max_stutter_ms)
        .max();
    let overall_vals: Vec<f64> = rankable_rounds
        .iter()
        .filter_map(|r| r.overall_tps)
        .collect();
    let overall_tps = (!overall_vals.is_empty())
        .then(|| round1(overall_vals.iter().sum::<f64>() / overall_vals.len() as f64));

    let smoothness_grade = Some(
        classify_smoothness_grade(max_stutter_ms.unwrap_or(0), itl_jitter_ms.unwrap_or(0.0))
            .to_string(),
    );

    // Pick the median-TPS rankable round's timeline as the representative curve.
    let mut by_tps: Vec<&SpeedRoundResult> = rankable_rounds.clone();
    by_tps.sort_by(|a, b| {
        a.decode_tps
            .unwrap_or(0.0)
            .total_cmp(&b.decode_tps.unwrap_or(0.0))
    });
    let timeline = by_tps[by_tps.len() / 2].timeline.clone();
    let sample_count: usize = rankable_rounds.iter().map(|r| r.sample_count).sum();

    SpeedTestReport {
        protocol,
        host_hint,
        model,
        rounds_requested,
        rounds_succeeded,
        sample_kind: "complete_stream".into(),
        rankable: true,
        protocol_eof_observed: true,
        sample_count,
        total_ms,
        ttft_p50_ms,
        ttft_p95_ms,
        decode_tps_avg: Some(decode_tps_avg),
        peak_tps: Some(peak_tps),
        tpot_avg_ms,
        itl_jitter_ms,
        max_stutter_ms,
        overall_tps,
        smoothness_grade,
        unrated_reason: None,
        timeline,
        rounds,
        tested_at_ms: now_unix_ms(),
    }
}

#[derive(Debug, Default)]
pub(crate) struct IncrementalSseDecoder {
    buf: Vec<u8>,
}

impl IncrementalSseDecoder {
    pub(crate) fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(nl_pos) = self.buf.iter().position(|&b| b == b'\n') {
            let raw = &self.buf[..nl_pos];
            let trimmed = raw.strip_suffix(b"\r").unwrap_or(raw);
            let line = match std::str::from_utf8(trimmed) {
                Ok(s) => s.to_string(),
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        std::str::from_utf8(&trimmed[..valid])
                            .unwrap_or("")
                            .to_string()
                    } else {
                        String::new()
                    }
                }
            };
            lines.push(line);
            self.buf.drain(..=nl_pos);
        }
        lines
    }

    pub(crate) fn finish(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        let trimmed = self.buf.strip_suffix(b"\r").unwrap_or(&self.buf);
        let out = match std::str::from_utf8(trimmed) {
            Ok(s) => s.to_string(),
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    std::str::from_utf8(&trimmed[..valid])
                        .unwrap_or("")
                        .to_string()
                } else {
                    String::new()
                }
            }
        };
        self.buf.clear();
        if out.trim().is_empty() {
            None
        } else {
            Some(out)
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SseEventInfo {
    pub(crate) text: Option<String>,
    pub(crate) usage: Option<u32>,
    pub(crate) protocol_eof: bool,
    pub(crate) terminal_frame: bool,
}

pub(crate) fn parse_sse_event(
    protocol: &str,
    event_name: Option<&str>,
    data_str: &str,
) -> SseEventInfo {
    let trimmed = data_str.trim();
    if trimmed == "[DONE]" {
        return SseEventInfo {
            text: None,
            usage: None,
            protocol_eof: true,
            terminal_frame: true,
        };
    }
    if trimmed.is_empty() {
        let is_anthropic_stop = protocol == "anthropic" && event_name == Some("message_stop");
        return SseEventInfo {
            text: None,
            usage: None,
            protocol_eof: is_anthropic_stop,
            terminal_frame: is_anthropic_stop,
        };
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return SseEventInfo::default();
    };
    match protocol {
        "anthropic" => {
            let mut text_out = String::new();
            if let Some(t) = v.pointer("/delta/text").and_then(|s| s.as_str()) {
                text_out.push_str(t);
            }
            if let Some(th) = v.pointer("/delta/thinking").and_then(|s| s.as_str()) {
                text_out.push_str(th);
            }
            let usage = v
                .pointer("/usage/output_tokens")
                .or_else(|| v.pointer("/message/usage/output_tokens"))
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            let is_msg_stop = event_name == Some("message_stop")
                || v.get("type").and_then(|s| s.as_str()) == Some("message_stop");
            SseEventInfo {
                text: (!text_out.is_empty()).then_some(text_out),
                usage,
                protocol_eof: is_msg_stop,
                terminal_frame: is_msg_stop,
            }
        }
        "gemini" => {
            let mut text_out = String::new();
            if let Some(parts) = v
                .pointer("/candidates/0/content/parts")
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if let Some(t) = part.get("text").and_then(|s| s.as_str()) {
                        text_out.push_str(t);
                    }
                }
            }
            let cand = v
                .pointer("/usageMetadata/candidatesTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let thoughts = v
                .pointer("/usageMetadata/thoughtsTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let usage = if cand + thoughts > 0 {
                Some((cand + thoughts) as u32)
            } else {
                None
            };
            let finish_reason = v
                .pointer("/candidates/0/finishReason")
                .and_then(|s| s.as_str())
                .is_some_and(|s| !s.is_empty() && s != "FINISH_REASON_UNSPECIFIED");
            SseEventInfo {
                text: (!text_out.is_empty()).then_some(text_out),
                usage,
                protocol_eof: finish_reason,
                terminal_frame: false,
            }
        }
        _ => {
            let mut text_out = String::new();
            if let Some(delta) = v.pointer("/choices/0/delta") {
                if let Some(c) = delta.get("content").and_then(|s| s.as_str()) {
                    text_out.push_str(c);
                }
                if let Some(r) = delta
                    .get("reasoning_content")
                    .or_else(|| delta.get("reasoning"))
                    .and_then(|s| s.as_str())
                {
                    text_out.push_str(r);
                }
            } else if let Some(c) = v.pointer("/choices/0/text").and_then(|s| s.as_str()) {
                text_out.push_str(c);
            }
            let usage = v
                .pointer("/usage/completion_tokens")
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            let finish_reason = v
                .pointer("/choices/0/finish_reason")
                .and_then(|s| s.as_str())
                .is_some_and(|s| !s.is_empty());
            SseEventInfo {
                text: (!text_out.is_empty()).then_some(text_out),
                usage,
                protocol_eof: finish_reason,
                terminal_frame: false,
            }
        }
    }
}


fn build_speed_stream_request(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_tokens: u32,
    include_stream_options: bool,
    use_max_completion_tokens: bool,
) -> (String, Value, reqwest::RequestBuilder) {
    let base = base_url.trim().trim_end_matches('/');
    let budget = if is_reasoning_model_name(model) {
        max_tokens.max(512)
    } else {
        max_tokens
    };
    match protocol {
        "anthropic" => {
            let endpoint = if base.ends_with("/v1/messages") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{}/messages", base)
            } else {
                format!("{}/v1/messages", base)
            };
            let payload = json!({
                "model": model,
                "max_tokens": budget,
                "stream": true,
                "messages": [{ "role": "user", "content": SPEED_TEST_PROMPT }]
            });
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json")
                .header("accept", "text/event-stream")
                .header("anthropic-version", "2023-06-01");
            if !api_key.is_empty() {
                b = b
                    .header("x-api-key", api_key)
                    .header("authorization", format!("Bearer {}", api_key));
            }
            (endpoint, payload, b)
        }
        "gemini" => {
            let endpoint = if base.contains(":streamGenerateContent") {
                if base.contains("alt=sse") {
                    base.to_string()
                } else if base.contains('?') {
                    format!("{}&alt=sse", base)
                } else {
                    format!("{}?alt=sse", base)
                }
            } else if base.ends_with("/v1beta") || base.ends_with("/v1") {
                format!("{}/models/{}:streamGenerateContent?alt=sse", base, model)
            } else {
                format!(
                    "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
                    base, model
                )
            };
            let payload = json!({
                "contents": [{ "role": "user", "parts": [{ "text": SPEED_TEST_PROMPT }] }],
                "generationConfig": { "maxOutputTokens": budget }
            });
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json")
                .header("accept", "text/event-stream");
            if !api_key.is_empty() {
                b = b.header("x-goog-api-key", api_key);
            }
            (endpoint, payload, b)
        }
        _ => {
            let endpoint = if base.ends_with("/chat/completions") {
                base.to_string()
            } else if has_api_version_suffix(base) {
                format!("{}/chat/completions", base)
            } else {
                format!("{}/v1/chat/completions", base)
            };
            let mut payload = json!({
                "model": model,
                "stream": true,
                "messages": [{ "role": "user", "content": SPEED_TEST_PROMPT }]
            });
            if use_max_completion_tokens {
                payload["max_completion_tokens"] = json!(budget);
            } else {
                payload["max_tokens"] = json!(budget);
            }
            if include_stream_options {
                payload["stream_options"] = json!({ "include_usage": true });
            }
            let mut b = client
                .post(&endpoint)
                .header("content-type", "application/json")
                .header("accept", "text/event-stream");
            if !api_key.is_empty() {
                b = b.header("authorization", format!("Bearer {}", api_key));
            }
            (endpoint, payload, b)
        }
    }
}

async fn run_single_speed_round(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_tokens: u32,
    round: u32,
) -> SpeedRoundResult {
    run_single_speed_round_with_timeout(
        client,
        protocol,
        base_url,
        api_key,
        model,
        max_tokens,
        round,
        Duration::from_secs(20),
    )
    .await
}

async fn run_single_speed_round_with_timeout(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_tokens: u32,
    round: u32,
    chunk_idle_timeout: Duration,
) -> SpeedRoundResult {
    use futures_util::StreamExt;

    let mut include_stream_options = protocol == "openai";
    let mut use_mct = false;
    let mut last_err: Option<String> = None;

    for _attempt in 0..3 {
        let (endpoint, payload, req) = build_speed_stream_request(
            client,
            protocol,
            base_url,
            api_key,
            model,
            max_tokens,
            include_stream_options,
            use_mct,
        );
        let started = Instant::now();
        let resp = match req.json(&payload).send().await {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(format!("请求失败 ({}): {}", extract_host_hint(&endpoint), e));
                break;
            }
        };
        let status = resp.status();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let lower = body.to_ascii_lowercase();
            if status.as_u16() == 400 {
                if include_stream_options && lower.contains("stream_options") {
                    include_stream_options = false;
                    continue;
                }
                if protocol == "openai"
                    && !use_mct
                    && (lower.contains("max_completion_tokens") || lower.contains("max_tokens"))
                {
                    use_mct = true;
                    continue;
                }
                if lower.contains("stream") {
                    // Graceful fallback to non-streaming estimation below.
                    last_err = Some("stream_unsupported".into());
                    break;
                }
            }
            let preview: String = body.chars().take(160).collect();
            last_err = Some(crate::log_vault::LogVault::redact(&format!(
                "HTTP {} — {}",
                status.as_u16(),
                preview
            )));
            break;
        }

        // Some relays ignore `stream: true` and return a complete application/json response.
        if content_type.contains("application/json") && !content_type.contains("event-stream") {
            let body = resp.text().await.unwrap_or_default();
            let total_ms = started.elapsed().as_millis() as u64;
            if let Ok(v) = serde_json::from_str::<Value>(&body) {
                let (text, reported) = extract_non_stream_text_and_usage(protocol, &v);
                let tokens = reported.or_else(|| {
                    let est = estimate_chunk_tokens(&text);
                    (est > 0).then_some(est)
                });
                return compute_round_speed_metrics_with_status(
                    round,
                    total_ms,
                    &[],
                    tokens,
                    RoundCompletionStatus::NonStream,
                );
            }
            last_err = Some("stream_empty".into());
            break;
        }

        // Parse real SSE stream chunks with incremental UTF-8 line decoder and arrival timestamps.
        let mut stream = resp.bytes_stream();
        let mut decoder = IncrementalSseDecoder::new();
        let mut events: Vec<(u64, u32)> = Vec::new();
        let mut reported_tokens: Option<u32> = None;
        let mut protocol_eof_observed = false;
        let mut timed_out = false;
        let mut stream_read_error: Option<String> = None;
        let mut current_event: Option<String> = None;

        'sse_loop: loop {
            match tokio::time::timeout(chunk_idle_timeout, stream.next()).await {
                Err(_) => {
                    timed_out = true;
                    break 'sse_loop;
                }
                Ok(None) => break 'sse_loop,
                Ok(Some(Err(e))) => {
                    stream_read_error = Some(crate::log_vault::LogVault::redact(&e.to_string()));
                    break 'sse_loop;
                }
                Ok(Some(Ok(bytes))) => {
                    let now_ms = started.elapsed().as_millis() as u64;
                    for raw_line in decoder.push_bytes(&bytes) {
                        let trimmed = raw_line.trim();
                        if trimmed.is_empty() {
                            if protocol == "anthropic"
                                && current_event.as_deref() == Some("message_stop")
                            {
                                protocol_eof_observed = true;
                                break 'sse_loop;
                            }
                            current_event = None;
                            continue;
                        }
                        if let Some(ev_name) = trimmed.strip_prefix("event:") {
                            current_event = Some(ev_name.trim().to_string());
                            continue;
                        }
                        let payload_str = if let Some(rest) = trimmed.strip_prefix("data:") {
                            rest.trim()
                        } else if trimmed.starts_with('{') {
                            trimmed
                        } else {
                            continue;
                        };
                        let ev_info =
                            parse_sse_event(protocol, current_event.as_deref(), payload_str);
                        if ev_info.protocol_eof {
                            protocol_eof_observed = true;
                        }
                        if let Some(u) = ev_info.usage {
                            reported_tokens = Some(reported_tokens.map_or(u, |prev| prev.max(u)));
                        }
                        if let Some(txt) = ev_info.text {
                            if !txt.is_empty() {
                                events.push((now_ms.max(1), estimate_chunk_tokens(&txt)));
                            }
                        }
                        if ev_info.terminal_frame {
                            break 'sse_loop;
                        }
                    }
                }
            }
        }

        // Flush any trailing partial buffer only when stream ended normally without error/timeout.
        if !timed_out && stream_read_error.is_none() {
            if let Some(rem) = decoder.finish() {
                let trimmed = rem.trim();
                if protocol == "anthropic" && current_event.as_deref() == Some("message_stop") {
                    protocol_eof_observed = true;
                } else {
                    let payload_str = trimmed
                        .strip_prefix("data:")
                        .map(str::trim)
                        .unwrap_or(trimmed);
                    let ev_info =
                        parse_sse_event(protocol, current_event.as_deref(), payload_str);
                    if ev_info.protocol_eof {
                        protocol_eof_observed = true;
                    }
                    if let Some(u) = ev_info.usage {
                        reported_tokens = Some(reported_tokens.map_or(u, |prev| prev.max(u)));
                    }
                    if let Some(txt) = ev_info.text {
                        if !txt.is_empty() {
                            let now_ms = started.elapsed().as_millis() as u64;
                            events.push((now_ms.max(1), estimate_chunk_tokens(&txt)));
                        }
                    }
                }
            }
        }

        let total_ms = started.elapsed().as_millis() as u64;
        if timed_out {
            return compute_round_speed_metrics_with_status(
                round,
                total_ms,
                &events,
                reported_tokens,
                RoundCompletionStatus::Timeout,
            );
        }
        if let Some(read_err) = stream_read_error {
            return compute_round_speed_metrics_with_status(
                round,
                total_ms,
                &events,
                reported_tokens,
                RoundCompletionStatus::PartialStream {
                    reason: Some(if events.is_empty() {
                        format!("流式读取中断：{}", read_err)
                    } else {
                        format!(
                            "流式读取中断（已接收 {} 个输出块，不参与排行）：{}",
                            events.len(),
                            read_err
                        )
                    }),
                },
            );
        }
        if !events.is_empty() || reported_tokens.unwrap_or(0) > 0 || protocol_eof_observed {
            let status = if protocol_eof_observed {
                RoundCompletionStatus::CompleteStream
            } else {
                RoundCompletionStatus::PartialStream {
                    reason: Some(format!(
                        "流式连接已关闭但未观察到协议结束信号（已接收 {} 个输出块，不参与排行）",
                        events.len()
                    )),
                }
            };
            return compute_round_speed_metrics_with_status(
                round,
                total_ms,
                &events,
                reported_tokens,
                status,
            );
        }
        last_err = Some("stream_empty".into());
        break;
    }

    // Graceful fallback to non-streaming single-shot probe when SSE is unsupported or empty.
    if matches!(
        last_err.as_deref(),
        Some("stream_unsupported") | Some("stream_empty")
    ) {
        if let Ok(outcome) = send_llm_probe(
            client,
            protocol,
            base_url,
            api_key,
            model,
            SPEED_TEST_PROMPT,
            max_tokens,
            None,
            false,
            false,
        )
        .await
        {
            let tokens = outcome
                .completion_tokens
                .map(|n| n as u32)
                .filter(|&n| n > 0)
                .or_else(|| {
                    let est = estimate_chunk_tokens(&outcome.text);
                    (est > 0).then_some(est)
                });
            return compute_round_speed_metrics_with_status(
                round,
                outcome.latency_ms,
                &[],
                tokens,
                RoundCompletionStatus::NonStream,
            );
        }
    }

    let err_msg = last_err.unwrap_or_else(|| "测速请求失败".into());
    SpeedRoundResult {
        round,
        sample_kind: "failed".into(),
        protocol_eof_observed: false,
        sample_count: 0,
        ttft_ms: None,
        total_ms: 0,
        decode_ms: None,
        output_tokens: 0,
        decode_tps: None,
        peak_tps: None,
        tpot_ms: None,
        itl_jitter_ms: None,
        max_stutter_ms: None,
        overall_tps: None,
        grade: None,
        unrated_reason: Some(err_msg.clone()),
        rankable: false,
        timeline: Vec::new(),
        error: Some(err_msg),
    }
}

fn extract_non_stream_text_and_usage(protocol: &str, v: &Value) -> (String, Option<u32>) {
    match protocol {
        "anthropic" => {
            let mut text = String::new();
            if let Some(arr) = v.get("content").and_then(|c| c.as_array()) {
                for blk in arr {
                    if let Some(t) = blk.get("text").and_then(|s| s.as_str()) {
                        text.push_str(t);
                    }
                }
            }
            let usage = v
                .pointer("/usage/output_tokens")
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            (text, usage)
        }
        "gemini" => {
            let mut text = String::new();
            if let Some(parts) = v
                .pointer("/candidates/0/content/parts")
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if let Some(t) = part.get("text").and_then(|s| s.as_str()) {
                        text.push_str(t);
                    }
                }
            }
            let cand = v
                .pointer("/usageMetadata/candidatesTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let thoughts = v
                .pointer("/usageMetadata/thoughtsTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let usage = if cand + thoughts > 0 {
                Some((cand + thoughts) as u32)
            } else {
                None
            };
            (text, usage)
        }
        _ => {
            let text = v
                .pointer("/choices/0/message/content")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let usage = v
                .pointer("/usage/completion_tokens")
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            (text, usage)
        }
    }
}

/// Runs a real streaming LLM speed test (1..=3 rounds) measuring TTFT, Decode TPS (excluding TTFT),
/// TPOT, ITL jitter, max stutter, and 1-second sliding window TPS timeline.
pub async fn run_speed_test(req: SpeedTestRequest) -> Result<SpeedTestReport, AppError> {
    let raw_proto = req.protocol.trim().to_ascii_lowercase();
    let want_auto_proto = raw_proto.is_empty() || raw_proto == "auto";
    let requested_raw = req.model.trim().to_string();

    let mut base_url = clean_relay_base_url(&req.base_url);
    let mut resolved_key = req.api_key.clone().unwrap_or_default().trim().to_string();
    if let Some(ref eid) = req.endpoint_id {
        if let Some(found) = discover_endpoints_internal()
            .into_iter()
            .find(|e| e.info.id == *eid)
        {
            let same_host = should_inject_saved_relay_key(&req.base_url, &found.info.base_url);
            if base_url.is_empty() {
                base_url = clean_relay_base_url(&found.info.base_url);
            }
            if resolved_key.is_empty() && same_host {
                resolved_key = found.raw_key;
            }
        }
    }

    let mut protocol: &'static str = match raw_proto.as_str() {
        "anthropic" | "claude" => "anthropic",
        "gemini" | "google" => "gemini",
        "openai" => "openai",
        _ => infer_protocol_candidates("auto", &base_url, &resolved_key, &requested_raw)[0],
    };

    if base_url.is_empty() {
        base_url = match protocol {
            "anthropic" => "https://api.anthropic.com".to_string(),
            "gemini" => "https://generativelanguage.googleapis.com".to_string(),
            _ => "https://api.openai.com/v1".to_string(),
        };
    }

    let mut model = requested_raw;
    if want_auto_proto || model.is_empty() || model.eq_ignore_ascii_case("auto") {
        let resp = list_endpoint_models_with_proxy(
            EndpointModelsRequest {
                protocol: if want_auto_proto {
                    "auto".to_string()
                } else {
                    protocol.to_string()
                },
                base_url: base_url.clone(),
                api_key: Some(resolved_key.clone()).filter(|k| !k.is_empty()),
                endpoint_id: req.endpoint_id.clone(),
            },
            req.proxy_mode
                .as_ref()
                .unwrap_or(&crate::config::ProxyMode::Auto),
        )
        .await?;
        if want_auto_proto {
            if let Some(det) = resp.detected_protocol.as_deref() {
                protocol = match det {
                    "anthropic" => "anthropic",
                    "gemini" => "gemini",
                    _ => "openai",
                };
            }
        }
        if model.is_empty() || model.eq_ignore_ascii_case("auto") {
            match resp.models.first().cloned() {
                Some(picked) => model = picked,
                None => {
                    return Err(AppError::Config(
                        "无法自动选择测速模型：请先手动填写模型名称".into(),
                    ))
                }
            }
        }
    }

    let rounds_requested = req.rounds.unwrap_or(1).clamp(1, 3);
    let max_tokens = req.max_tokens.unwrap_or(160).clamp(32, 1024);
    let host_hint = extract_host_hint(&base_url);

    let mut client = build_probe_client_with_proxy(
        protocol,
        &base_url,
        Duration::from_secs(45),
        req.proxy_mode.as_ref(),
    )?;

    let mut rounds: Vec<SpeedRoundResult> = Vec::with_capacity(rounds_requested as usize);
    for round_idx in 1..=rounds_requested {
        let mut res = run_single_speed_round(
            &client,
            protocol,
            &base_url,
            &resolved_key,
            &model,
            max_tokens,
            round_idx,
        )
        .await;

        // Protocol mismatch self-healing on round 1.
        if round_idx == 1 {
            if let Some(ref err) = res.error {
                let lower = err.to_ascii_lowercase();
                let alt_proto = if protocol == "openai"
                    && (lower.contains("/v1/messages") || lower.contains("anthropic"))
                {
                    Some("anthropic")
                } else if protocol == "anthropic"
                    && (lower.contains("/chat/completions") || lower.contains("openai"))
                {
                    Some("openai")
                } else {
                    None
                };
                if let Some(next_proto) = alt_proto {
                    if let Ok(next_client) = build_probe_client_with_proxy(
                        next_proto,
                        &base_url,
                        Duration::from_secs(45),
                        req.proxy_mode.as_ref(),
                    ) {
                        let retry = run_single_speed_round(
                            &next_client,
                            next_proto,
                            &base_url,
                            &resolved_key,
                            &model,
                            max_tokens,
                            round_idx,
                        )
                        .await;
                        if retry.error.is_none() {
                            protocol = next_proto;
                            client = next_client;
                            res = retry;
                        }
                    }
                }
            }
        }
        rounds.push(res);
    }

    let report = aggregate_speed_test_report(
        protocol.to_string(),
        host_hint,
        model,
        rounds_requested,
        rounds,
    );
    let has_usable_result = report.rounds.iter().any(|r| {
        r.error.is_none()
            && (r.rankable
                || r.sample_kind == "non_stream"
                || r.sample_count > 0
                || r.output_tokens > 0)
    });
    if !has_usable_result {
        let first_err = report
            .rounds
            .first()
            .and_then(|r| r.error.clone().or_else(|| r.unrated_reason.clone()))
            .unwrap_or_else(|| "测速请求全部失败".into());
        return Err(AppError::Io(format!("流式测速失败：{}", first_err)));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsd_identical_is_zero_and_disjoint_is_one() {
        let mut a = BTreeMap::new();
        a.insert("42".into(), 6);
        a.insert("73".into(), 4);
        assert!(jensen_shannon_divergence(&a, &a) < 1e-9);

        let mut b = BTreeMap::new();
        b.insert("17".into(), 5);
        b.insert("88".into(), 5);
        assert!((jensen_shannon_divergence(&a, &b) - 1.0).abs() < 1e-6);

        let mut c = BTreeMap::new();
        c.insert("42".into(), 5);
        c.insert("73".into(), 3);
        c.insert("37".into(), 2);
        let partial = jensen_shannon_divergence(&a, &c);
        assert!(partial > 0.01 && partial < 0.35);
    }

    #[test]
    fn normalize_single_token_extracts_clean_values() {
        assert_eq!(normalize_single_token("random_number", "  42! "), "42");
        assert_eq!(normalize_single_token("random_number", "Sure, 73."), "73");
        assert_eq!(normalize_single_token("random_color", "Blue.\n"), "blue");
        assert_eq!(normalize_single_token("random_animal", "  Fox! "), "fox");
    }

    #[test]
    fn channel_hint_classifies_official_and_relays() {
        let official_headers = vec![HeaderClue {
            name: "anthropic-organization-id".into(),
            value: "org_123".into(),
        }];
        let (hint, relay) = classify_channel_headers("https://api.anthropic.com", &official_headers);
        assert!(!relay);
        assert!(hint.contains("官方"));

        let relay_headers = vec![HeaderClue {
            name: "x-oneapi-request-id".into(),
            value: "req_abc".into(),
        }];
        let (hint2, relay2) = classify_channel_headers("https://relay.example.com/v1", &relay_headers);
        assert!(relay2);
        assert!(hint2.contains("One-API"));
    }

    #[test]
    fn compare_with_baseline_detects_model_swap_and_match() {
        let mut counts = BTreeMap::new();
        counts.insert("42".into(), 5);
        counts.insert("73".into(), 1);
        let cell = BehavioralCellResult {
            cell_id: "random_number".into(),
            title: "随机数".into(),
            samples: 6,
            counts: counts.clone(),
            top_token: "42".into(),
            top_ratio: 0.83,
            entropy_bits: 0.65,
            jsd_vs_baseline: None,
        };
        let baseline = FingerprintBaseline {
            id: "fp-base".into(),
            name: "Official Claude".into(),
            created_at_ms: 1,
            protocol: "anthropic".into(),
            host_hint: "api.anthropic.com".into(),
            claimed_model: "claude-sonnet-4-5".into(),
            returned_model: Some("claude-sonnet-4-5-20250929".into()),
            system_fingerprint: None,
            tokenizer_delta: Some(31),
            tool_use_status: "pass".into(),
            thinking_status: "verified_signed".into(),
            ttft_ms: 420,
            digest: "FP-1234-ABCD".into(),
            behavioral: vec![cell.clone()],
        };

        let mut same = vec![cell];
        let cmp_ok = compare_against_baseline(&baseline, Some("claude-sonnet-4-5-20250929"), Some(31), &mut same);
        assert_eq!(cmp_ok.verdict, "verified");
        assert!(cmp_ok.similarity_pct >= 95);

        let mut swapped_counts = BTreeMap::new();
        swapped_counts.insert("19".into(), 6);
        let mut swapped = vec![BehavioralCellResult {
            cell_id: "random_number".into(),
            title: "随机数".into(),
            samples: 6,
            counts: swapped_counts,
            top_token: "19".into(),
            top_ratio: 1.0,
            entropy_bits: 0.0,
            jsd_vs_baseline: None,
        }];
        let cmp_bad = compare_against_baseline(&baseline, Some("deepseek-chat"), Some(21), &mut swapped);
        assert_eq!(cmp_bad.verdict, "mismatch");
        assert!(cmp_bad.model_echo_changed);
        assert!(cmp_bad.similarity_pct < 40);
    }

    #[test]
    fn baseline_store_roundtrip_works_cleanly() {
        let dir = std::env::temp_dir().join(format!("lingohub-fp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let dummy = FingerprintReport {
            digest: "FP-AABB-CCDD".into(),
            probed_at_ms: 100,
            protocol: "openai".into(),
            host_hint: "api.openai.com".into(),
            mode: "quick".into(),
            total_requests: 10,
            failed_requests: 0,
            verdict: "collected".into(),
            confidence_score: 88,
            headline: "ok".into(),
            findings: vec![],
            metadata: MetadataForensics {
                requested_model: "gpt-5.4".into(),
                returned_model: Some("gpt-5.4-2026".into()),
                model_echo_match: true,
                system_fingerprint: Some("fp_999".into()),
                response_id: Some("chatcmpl-1".into()),
                channel_hint: "OpenAI 官方直连特征".into(),
                is_relay_suspected: false,
                ttft_ms: 310,
                avg_latency_ms: 340,
                tok_per_sec: Some(62.5),
                has_cache_usage: true,
                has_reasoning_usage: false,
                headers_observed: vec![],
                prompt_injection_suspected: false,
                auto_resolved_model: None,
            },
            tokenizer: TokenizerFingerprint {
                hi_prompt_tokens: Some(9),
                calibration_prompt_tokens: Some(33),
                pure_delta_tokens: Some(24),
                family_hint: "o200k".into(),
            },
            capabilities: CapabilityForensics {
                tool_use: CapabilityCheck { status: "pass".into(), detail: "ok".into() },
                thinking: CapabilityCheck { status: "not_applicable".into(), detail: "std".into() },
                prompt_cache: CapabilityCheck { status: "not_applicable".into(), detail: "quick".into() },
            },
            behavioral: vec![],
            comparison: None,
            elapsed_ms: 1200,
            checks: vec![],
        };
        let saved = save_baseline(&dir, "官方 GPT-5.4".into(), &dummy).unwrap();
        assert_eq!(load_baselines(&dir).len(), 1);
        let after_del = delete_baseline(&dir, &saved.id).unwrap();
        assert!(after_del.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_models_response_supports_openai_gemini_and_filters_non_chat() {
        let openai = r#"{"data":[{"id":"gpt-5"},{"id":"text-embedding-3-large"},{"id":"whisper-1"},{"id":"gpt-4o"}]}"#;
        let parsed = parse_models_response(openai);
        assert!(parsed.contains(&"gpt-5".to_string()));
        assert!(parsed.contains(&"gpt-4o".to_string()));
        assert!(!parsed.iter().any(|m| m.contains("embedding")));
        assert!(!parsed.iter().any(|m| m.contains("whisper")));

        let gemini = r#"{"models":[{"name":"models/gemini-2.5-pro"},{"name":"models/text-embedding-004"}]}"#;
        let parsed_g = parse_models_response(gemini);
        assert_eq!(parsed_g, vec!["gemini-2.5-pro".to_string()]);

        let simple = r#"{"models":["claude-sonnet-4-5","dall-e-3"]}"#;
        let parsed_s = parse_models_response(simple);
        assert_eq!(parsed_s, vec!["claude-sonnet-4-5".to_string()]);

        assert!(parse_models_response("not json").is_empty());
    }

    #[test]
    fn sort_models_priority_ranks_flagships_first() {
        let mut models: Vec<String> = vec![
            "qwen3-8b".into(),
            "claude-sonnet-4-5".into(),
            "glm-5".into(),
            "gpt-5".into(),
            "deepseek-r1".into(),
        ];
        sort_models_priority(&mut models);
        let pos = |needle: &str| models.iter().position(|m| m.contains(needle)).unwrap();
        assert!(pos("gpt-5") < pos("glm-5"));
        assert!(pos("claude-sonnet-4") < pos("deepseek-r1"));
        assert!(pos("deepseek-r1") < pos("qwen3"));
    }

    #[test]
    fn is_orphan_gemini_sk_key_blocks_unmatched_sk_only() {
        assert!(is_orphan_gemini_sk_key("sk-relay-123", None));
        assert!(is_orphan_gemini_sk_key("sk-relay-123", Some("   ")));
        assert!(!is_orphan_gemini_sk_key("sk-relay-123", Some("https://relay.example.com")));
        assert!(!is_orphan_gemini_sk_key("AIzaSyRealGoogleKey", None));
        assert!(!is_orphan_gemini_sk_key("", None));
    }

    #[test]
    fn parse_zcode_config_providers_extracts_enabled_only_and_protocols() {
        let raw = r#"{
            "provider": {
                "zai-api": {
                    "enabled": true,
                    "name": "Z.ai 直连",
                    "options": { "baseURL": "https://api.z.ai/api/anthropic", "apiKey": "sk-zai-secret" },
                    "models": { "GLM-5.3-Flash": {}, "GLM-5.3": {} }
                },
                "gone": {
                    "enabled": false,
                    "options": { "baseURL": "https://dead.example.com/v1", "apiKey": "sk-dead" }
                },
                "local-gw": {
                    "enabled": true,
                    "options": { "baseURL": "http://127.0.0.1:8787/v1" }
                },
                "gem-proxy": {
                    "options": { "api": "https://generativelanguage.googleapis.com", "apiKey": "AIzaKey" }
                },
                "bad-no-scheme": {
                    "options": { "baseURL": "ftp://nope", "apiKey": "k" }
                }
            }
        }"#;
        let eps = parse_zcode_config_providers(raw);
        let ids: Vec<&str> = eps.iter().map(|e| e.info.id.as_str()).collect();
        assert!(ids.contains(&"zcode-prov-zai-api"));
        assert!(ids.contains(&"zcode-prov-local-gw"));
        assert!(ids.contains(&"zcode-prov-gem-proxy"));
        assert!(!ids.contains(&"zcode-prov-gone"));
        assert!(!ids.contains(&"zcode-prov-bad-no-scheme"));

        let zai = eps.iter().find(|e| e.info.id == "zcode-prov-zai-api").unwrap();
        assert_eq!(zai.info.protocol, "anthropic");
        assert!(zai.info.available_models.contains(&"GLM-5.3".to_string()));
        assert_eq!(zai.info.model_hint, zai.info.available_models[0]);
        assert!(!zai.info.key_masked.contains("secret"));

        let gw = eps.iter().find(|e| e.info.id == "zcode-prov-local-gw").unwrap();
        assert!(gw.info.is_local);
        assert_eq!(gw.info.protocol, "openai");

        let gem = eps.iter().find(|e| e.info.id == "zcode-prov-gem-proxy").unwrap();
        assert_eq!(gem.info.protocol, "gemini");
        assert_eq!(gem.info.auth_header_mode, "x-goog-api-key");
    }

    #[test]
    fn summarize_route_produces_plain_chinese_labels() {
        assert_eq!(
            summarize_route("https://open.bigmodel.cn/api/anthropic", false),
            "智谱官网直连 · open.bigmodel.cn"
        );
        assert_eq!(
            summarize_route("https://api.z.ai/api/anthropic", false),
            "Z.ai 官方套餐 · api.z.ai"
        );
        assert_eq!(
            summarize_route("https://corecode.live/v1", false),
            "第三方中转 · corecode.live"
        );
        assert_eq!(
            summarize_route("http://127.0.0.1:8787/v1", true),
            "本机中转服务 (:8787)"
        );
        assert_eq!(
            summarize_route("http://127.0.0.1:11434/v1", true),
            "本机 Ollama (:11434)"
        );
        assert_eq!(
            summarize_route("https://api.anthropic.com", false),
            "Anthropic 官网直连"
        );
    }

    #[test]
    fn parse_zcode_agent_bindings_maps_roles_and_active_model() {
        let raw = r#"{
            "builtInModelSelectionOverrides": {
                "Explore": { "providerId": "new-provider-2", "modelId": "gemini-3.8-flash-high" },
                "general-purpose": { "providerId": "new-provider-2", "modelId": "gemini-3.8-flash-high" },
                "Plan": { "providerId": "other-provider", "modelId": "glm-5" }
            },
            "pluginAgentModelSelectionOverrides": {
                "Coder": { "providerId": "new-provider-2", "modelId": "gemini-3.8-flash-high" }
            }
        }"#;
        let bindings = parse_zcode_agent_bindings(raw);
        let (labels, active) = bindings.get("new-provider-2").expect("provider binding");
        assert_eq!(active.as_deref(), Some("gemini-3.8-flash-high"));
        assert!(labels.contains(&"探索助手 → gemini-3.8-flash-high".to_string()));
        assert!(labels.contains(&"通用助手 → gemini-3.8-flash-high".to_string()));
        assert!(labels.contains(&"编码助手 → gemini-3.8-flash-high".to_string()));
        assert!(!labels.iter().any(|l| l.contains("Explore")));

        let (plan_labels, plan_active) = bindings.get("other-provider").expect("plan binding");
        assert_eq!(plan_active.as_deref(), Some("glm-5"));
        assert_eq!(plan_labels, &vec!["规划助手 → glm-5".to_string()]);
    }

    #[test]
    fn is_placeholder_local_key_detects_local_proxy_and_keeps_real_keys() {
        assert!(is_placeholder_local_key(""));
        assert!(is_placeholder_local_key("   "));
        assert!(is_placeholder_local_key("local-proxy"));
        assert!(is_placeholder_local_key("LOCAL-PROXY"));
        assert!(is_placeholder_local_key("ollama"));
        assert!(is_placeholder_local_key("lm-studio"));
        assert!(is_placeholder_local_key("none"));
        assert!(is_placeholder_local_key("dummy"));
        assert!(is_placeholder_local_key("placeholder"));
        assert!(is_placeholder_local_key("no-key"));
        assert!(is_placeholder_local_key("empty"));
        assert!(!is_placeholder_local_key("sk-real-secret-key-123"));
        assert!(!is_placeholder_local_key("AIzaSyRealGoogleKey"));
    }

    #[test]
    fn prompt_injection_detection_flags_inflated_hi_tokens() {
        assert!(!is_prompt_injection_suspected(Some(9)));
        assert!(!is_prompt_injection_suspected(Some(45)));
        assert!(!is_prompt_injection_suspected(Some(85)));
        assert!(!is_prompt_injection_suspected(None));
        assert!(is_prompt_injection_suspected(Some(86)));
        assert!(is_prompt_injection_suspected(Some(420)));
    }

    #[test]
    fn classify_models_probe_health_distinguishes_alive_auth_quota_and_404() {
        let (status, reason) =
            classify_models_probe_health(200, r#"{"data":[{"id":"gpt-5"},{"id":"gpt-4o"}]}"#);
        assert_eq!(status, "alive");
        assert!(reason.is_none());

        let (status, reason) = classify_models_probe_health(401, "Unauthorized");
        assert_eq!(status, "auth_failed");
        assert!(reason.unwrap().contains("401"));

        let (status, _) = classify_models_probe_health(402, "payment required");
        assert_eq!(status, "quota_exhausted");

        let (status, _) =
            classify_models_probe_health(404, r#"{"error":{"message":"Not Found"}}"#);
        assert_eq!(status, "reachable");

        let (status, _) =
            classify_models_probe_health(200, r#"{"code":401,"msg":"invalid token"}"#);
        assert_eq!(status, "auth_failed");

        let (status, _) =
            classify_models_probe_health(200, r#"{"code":500,"msg":"404 NOT_FOUND"}"#);
        assert_eq!(status, "reachable");

        let (status, _) = classify_models_probe_health(
            200,
            r#"{"success":false,"error":{"message":"余额不足"}}"#,
        );
        assert_eq!(status, "quota_exhausted");
    }

    #[test]
    fn parse_dsh_credentials_yaml_extracts_provider_keys_and_ignores_browser_session() {
        let raw = r#"
records:
  llm/deepseek:
    apiKey: "sk-deepseek-secret"
  providers/my-relay:
    key: sk-relay-123
  deepseek:
    token: sk-direct
  client-connection/browser-session:
    token: browser-only-grant
"#;
        let creds = parse_dsh_credentials_yaml(raw);
        assert_eq!(
            creds.get("llm/deepseek").map(|s| s.as_str()),
            Some("sk-deepseek-secret")
        );
        assert_eq!(
            creds.get("providers/my-relay").map(|s| s.as_str()),
            Some("sk-relay-123")
        );
        assert_eq!(creds.get("deepseek").map(|s| s.as_str()), Some("sk-direct"));
        assert!(!creds.contains_key("client-connection/browser-session"));
        assert!(!creds.values().any(|v| v.contains("browser-only-grant")));
    }

    #[test]
    fn parse_dsh_providers_config_parses_yaml_and_resolves_credentials() {
        let mut creds = HashMap::new();
        creds.insert(
            "providers/my-relay".to_string(),
            "sk-resolved-from-creds".to_string(),
        );
        let raw = r#"
providers:
  my-relay:
    displayName: My Relay
    baseURL: https://relay.example.com/v1
    api: openai
    credentialKey: providers/my-relay
    models:
      - id: gpt-5
      - claude-sonnet-4-5
  gem-pro:
    displayName: Gemini Pro
    baseURL: https://generativelanguage.googleapis.com
    api: gemini
    apiKey: AIzaInlineKey
"#;
        let eps = parse_dsh_providers_config(raw, &creds);

        let relay = eps
            .iter()
            .find(|e| e.info.id == "dsh-prov-my-relay")
            .expect("relay endpoint");
        assert_eq!(relay.info.protocol, "openai");
        assert_eq!(relay.info.base_url, "https://relay.example.com/v1");
        assert_eq!(relay.info.app_id, "dsh");
        assert!(relay.info.has_key);
        assert!(!relay.info.key_masked.contains("sk-resolved-from-creds"));
        assert!(relay.info.available_models.iter().any(|m| m == "gpt-5"));

        let gem = eps
            .iter()
            .find(|e| e.info.id == "dsh-prov-gem-pro")
            .expect("gemini endpoint");
        assert_eq!(gem.info.protocol, "gemini");
        assert_eq!(gem.info.auth_header_mode, "x-goog-api-key");
        assert!(gem.info.has_key);
    }

    #[test]
    fn parse_dsh_agy_link_catalog_extracts_models_and_oauth_managed_status() {
        let dir = std::env::temp_dir().join(format!("dsh-agy-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("agy-link")).unwrap();
        std::fs::create_dir_all(dir.join("agy-accounts")).unwrap();
        std::fs::write(
            dir.join("agy-link").join("model-catalog.json"),
            r#"{"current":{"models":[{"id":"gemini-4-neon"},{"id":"gemini-4-carbon"},{"id":"gemini-4-neon"}]}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("agy-accounts").join("pool.json"),
            r#"{"accounts":[{"email":"a@b.c"},{"email":"d@e.f"}]}"#,
        )
        .unwrap();

        let ep = parse_dsh_agy_link(&dir).expect("agy link endpoint");
        assert_eq!(ep.info.id, "dsh-agy-link");
        assert_eq!(ep.info.app_id, "dsh");
        assert_eq!(ep.info.protocol, "gemini");
        assert_eq!(ep.info.health_status, "oauth_managed");
        assert!(!ep.info.has_key);
        assert_eq!(ep.info.available_models.len(), 2);
        assert!(ep
            .info
            .available_models
            .iter()
            .any(|m| m == "gemini-4-neon"));
        assert!(ep.info.route_summary.contains("2 个账号"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_has_api_version_suffix_bigmodel_v4() {
        assert!(has_api_version_suffix("https://open.bigmodel.cn/api/paas/v4"));
        assert!(has_api_version_suffix("https://open.bigmodel.cn/api/paas/v1"));
        assert!(has_api_version_suffix("https://api.example.com/v2"));
        assert!(has_api_version_suffix("https://api.example.com/v4/"));
        assert!(!has_api_version_suffix("https://api.example.com"));
        assert!(!has_api_version_suffix("https://api.openai.com/v1/chat/completions"));

        let base = "https://open.bigmodel.cn/api/paas/v4";
        let endpoint = if base.ends_with("/chat/completions") {
            base.to_string()
        } else if has_api_version_suffix(base) {
            format!("{}/chat/completions", base)
        } else {
            format!("{}/v1/chat/completions", base)
        };
        assert_eq!(
            endpoint,
            "https://open.bigmodel.cn/api/paas/v4/chat/completions"
        );
        assert!(!endpoint.contains("/v4/v1/"));
    }

    #[test]
    fn test_classify_liveness_post_result_real_vendor_errors() {
        let (s, _) = classify_liveness_post_result(
            429,
            r#"{"error":{"code":"1113","message":"余额不足或无可用资源包,请充值。"}}"#,
        );
        assert_eq!(s, "quota_exhausted");

        let (s, _) = classify_liveness_post_result(
            429,
            r#"{"type":"error","error":{"code":"1113","message":"[1113][Insufficient balance or no resource package]"}}"#,
        );
        assert_eq!(s, "quota_exhausted");

        let (s, _) = classify_liveness_post_result(
            402,
            r#"{"error":{"type":"insufficient_balance_error","message":"insufficient balance (1008)"}}"#,
        );
        assert_eq!(s, "quota_exhausted");

        let (s, _) = classify_liveness_post_result(200, r#"{"code":1005,"msg":"exceed quota limit"}"#);
        assert_eq!(s, "quota_exhausted");

        let (s, r) = classify_liveness_post_result(
            403,
            r#"{"error":{"code":403,"message":"Command Code Go 未授权：请在控制面板填入授权 Token"}}"#,
        );
        assert_eq!(s, "auth_failed");
        assert!(r.unwrap_or_default().contains("未授权"));

        let (s, _) = classify_liveness_post_result(
            429,
            r#"{"error":{"message":"rate limit exceeded, retry after 2s"}}"#,
        );
        assert_eq!(s, "rate_limited");

        let (s, r) = classify_liveness_post_result(
            200,
            r#"{"id":"msg_123","content":[{"type":"text","text":"1"}]}"#,
        );
        assert_eq!(s, "alive");
        assert!(r.is_none());

        let (s, _) = classify_liveness_post_result(200, "<!DOCTYPE html><html><body>hi</body></html>");
        assert_eq!(s, "unreachable");
    }

    #[test]
    fn test_liveness_timeout_and_cache_policy() {
        let mut local_proxy = DiscoveredEndpoint {
            id: "zcode-prov-new-provider-2".into(),
            label: "真 哈基米".into(),
            protocol: "openai".into(),
            base_url: "http://localhost:8787/v1".into(),
            model_hint: "gemini-3.8-flash-high".into(),
            has_key: true,
            key_masked: String::new(),
            source_label: "ZCode 配置渠道".into(),
            available_models: vec!["gemini-3.8-flash-high".into()],
            is_local: true,
            auth_header_mode: "bearer".into(),
            app_id: "zcode".into(),
            app_name: "ZCode".into(),
            agent_display_name: "真 哈基米".into(),
            route_summary: "本机中转服务 (:8787)".into(),
            bound_agents: Vec::new(),
            active_model_hint: None,
            local_reachable: Some(true),
            health_status: "unknown".into(),
            health_reason: None,
        };
        assert_eq!(liveness_probe_timeout(&local_proxy), Duration::from_millis(18_000));

        local_proxy.id = "local-ollama".into();
        local_proxy.base_url = "http://127.0.0.1:11434/v1".into();
        assert_eq!(liveness_probe_timeout(&local_proxy), Duration::from_millis(5_000));

        assert!(should_cache_health_status("alive"));
        assert!(should_cache_health_status("rate_limited"));
        assert!(should_cache_health_status("auth_failed"));
        assert!(should_cache_health_status("quota_exhausted"));
        assert!(!should_cache_health_status("unreachable"));
        assert!(!should_cache_health_status("offline_local"));
    }

    #[test]
    fn models_match_lenient_rejects_smaller_tiers_and_accepts_date_tags() {
        assert!(!models_match_lenient("gpt-4o", Some("gpt-4o-mini")));
        assert!(!models_match_lenient("gpt-4o-mini", Some("gpt-4o")));
        assert!(!models_match_lenient("claude-3-5-sonnet", Some("claude-3-5-haiku")));
        assert!(!models_match_lenient("gemini-2.5-pro", Some("gemini-2.5-flash")));
        assert!(!models_match_lenient("qwen-72b", Some("qwen-72b-7b")));

        assert!(models_match_lenient("gpt-4o", Some("gpt-4o-latest")));
        assert!(models_match_lenient(
            "anthropic/claude-sonnet-4-5",
            Some("claude-sonnet-4-5-20250929")
        ));
        assert!(models_match_lenient("gemini-2.5-pro", Some("gemini-2.5-pro-preview")));
        assert!(models_match_lenient("gpt-4o", None));
    }

    #[test]
    fn parse_dsh_providers_yaml_resets_in_models_and_skips_disabled_and_redacts_debug() {
        let mut creds = HashMap::new();
        creds.insert(
            "providers/models-first".to_string(),
            "sk-canary-dsh-9876".to_string(),
        );
        let raw = r#"
providers:
  models-first:
    models:
      - id: deepseek-chat
      - deepseek-reasoner
    displayName: Models First DeepSeek
    baseURL: https://api.deepseek.com/v1
    api: openai
    credentialKey: providers/models-first
  disabled-relay:
    displayName: Disabled Relay
    baseURL: https://disabled.example.com/v1
    enabled: false
    apiKey: sk-disabled-0000
"#;
        let eps = parse_dsh_providers_config(raw, &creds);
        assert_eq!(eps.len(), 1);
        let ep = &eps[0];
        assert_eq!(ep.info().id, "dsh-prov-models-first");
        assert_eq!(ep.info().base_url, "https://api.deepseek.com/v1");
        assert_eq!(ep.info().agent_display_name, "Models First DeepSeek");
        assert_eq!(ep.raw_key(), "sk-canary-dsh-9876");
        let dbg = format!("{:?}", ep);
        assert!(!dbg.contains("sk-canary-dsh-9876"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn test_liveness_errors_split_tech_details_and_tokenizer_hint_is_plain() {
        for (code, expected_status) in [
            (401u16, "auth_failed"),
            (402, "quota_exhausted"),
            (404, "unreachable"),
            (502, "unreachable"),
        ] {
            let (st, reason) = classify_liveness_post_result(code, "");
            assert_eq!(st, expected_status);
            let msg = reason.expect("reason must exist");
            let (head, tail) = msg
                .split_once("\n[技术详情]")
                .unwrap_or_else(|| panic!("expected [技术详情] split for HTTP {}: {}", code, msg));
            assert!(!head.contains("HTTP"), "headline leaked HTTP: {}", head);
            assert!(tail.contains("HTTP"), "detail missing HTTP: {}", tail);
        }

        for delta in [None, Some(15), Some(24), Some(32), Some(45)] {
            let hint = infer_tokenizer_family_hint(delta);
            assert!(!hint.to_ascii_lowercase().contains("token"));
            assert!(!hint.contains("分词器"));
            assert!(!hint.contains("指纹"));
        }
    }

    #[test]
    fn parse_dsh_providers_config_preserves_invalid_url_only_when_allowed() {
        let mut creds = HashMap::new();
        creds.insert("providers/deepseek-valid".to_string(), "sk-valid-123".to_string());
        creds.insert("providers/uncheckable-relay".to_string(), "sk-broken-123".to_string());

        let yaml_raw = r#"
providers:
  deepseek-valid:
    name: DeepSeekValid
    baseUrl: https://api.deepseek.com/v1
    api: openai
  uncheckable-relay:
    name: BrokenRelay
    api: anthropic-messages
    baseUrl: "not-a-valid-url"
"#;
        let strict_eps = parse_dsh_providers_config(yaml_raw, &creds);
        assert_eq!(strict_eps.len(), 1);
        assert_eq!(strict_eps[0].info().id, "dsh-prov-deepseek-valid");

        let limits_eps = parse_dsh_providers_config_with(yaml_raw, &creds, true);
        assert_eq!(limits_eps.len(), 2);
        let broken = limits_eps
            .iter()
            .find(|e| e.info().id == "dsh-prov-uncheckable-relay")
            .expect("uncheckable-relay should be preserved when allow_invalid_url=true");
        assert_eq!(broken.info().base_url, "not-a-valid-url");

        let json_raw = r#"{"providers":{"broken":{"name":"BrokenJson","baseUrl":"not-a-valid-url","apiKey":"sk-1"}}}"#;
        assert!(parse_dsh_providers_config(json_raw, &creds).is_empty());
        assert_eq!(parse_dsh_providers_config_with(json_raw, &creds, true).len(), 1);

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".credentials.yaml"),
            "providers/deepseek-valid: sk-valid-123\nproviders/uncheckable-relay: sk-broken-123\n:::broken_yaml:::\n  [unclosed\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("settings.yaml"), yaml_raw).unwrap();
        assert_eq!(discover_dsh_endpoints_in_dir(dir.path(), false, false).len(), 1);
        let dir_limits = discover_dsh_endpoints_in_dir(dir.path(), false, true);
        assert_eq!(dir_limits.len(), 2);
        assert!(dir_limits.iter().any(|e| e.info().id == "dsh-prov-uncheckable-relay"));
    }

    #[test]
    fn protocol_for_url_and_models_endpoint_url_handle_anthropic() {
        assert_eq!(protocol_for_url("https://api.anthropic.com"), "anthropic");
        assert_eq!(protocol_for_url("https://api.anthropic.com/v1"), "anthropic");
        assert_eq!(
            models_endpoint_url("anthropic", "https://api.anthropic.com/v1/messages"),
            "https://api.anthropic.com/v1/models"
        );
    }

    #[test]
    fn should_inject_saved_relay_key_checks_host_and_port() {
        assert!(!should_inject_saved_relay_key(
            "https://api.openai.com/v1",
            "https://relay.example.com/v1"
        ));
        assert!(!should_inject_saved_relay_key(
            "http://127.0.0.1:9999/v1",
            "http://127.0.0.1:8787/v1"
        ));
        assert!(!should_inject_saved_relay_key(
            "https://evil.com#@relay.example.com/v1",
            "https://relay.example.com/v1"
        ));
        assert!(should_inject_saved_relay_key("", "https://relay.example.com/v1"));
        assert!(should_inject_saved_relay_key(
            "https://RELAY.example.com/v1/chat/completions",
            "https://relay.example.com/v1"
        ));
    }

    #[tokio::test]
    async fn list_endpoint_models_preserves_401_over_404_and_marks_static_fallback_on_404() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener_401 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_401 = listener_401.local_addr().unwrap();
        let srv_401 = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener_401.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let has_anthropic_hdr = req.to_ascii_lowercase().contains("anthropic-version");
                    let has_goog_hdr = req.to_ascii_lowercase().contains("x-goog-api-key");
                    let (status, body) = if !has_anthropic_hdr && !has_goog_hdr {
                        ("401 Unauthorized", r#"{"error":{"message":"bad key"}}"#)
                    } else {
                        ("404 Not Found", r#"{"error":"not found"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let res_401 = list_endpoint_models_with_proxy(
            EndpointModelsRequest {
                protocol: "auto".into(),
                base_url: format!("http://{}", addr_401),
                api_key: Some("sk-bad".into()),
                endpoint_id: None,
            },
            &crate::config::ProxyMode::Direct,
        )
        .await
        .unwrap();
        assert_eq!(res_401.source, "empty");
        assert!(
            res_401.warning.as_deref().unwrap_or("").contains("401"),
            "expected 401 not overwritten by 404, got: {:?}",
            res_401.warning
        );
        srv_401.abort();

        let listener_404 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_404 = listener_404.local_addr().unwrap();
        let srv_404 = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener_404.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let body = r#"{"error":"not found"}"#;
                    let resp = format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let res_404 = list_endpoint_models_with_proxy(
            EndpointModelsRequest {
                protocol: "openai".into(),
                base_url: format!("http://{}", addr_404),
                api_key: Some("sk-ok".into()),
                endpoint_id: None,
            },
            &crate::config::ProxyMode::Direct,
        )
        .await
        .unwrap();
        assert_eq!(res_404.source, "static_fallback");
        assert!(!res_404.models.is_empty());
        srv_404.abort();
    }

    #[tokio::test]
    async fn send_llm_probe_retries_max_completion_tokens_and_raises_reasoning_budget() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body_part = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let v: Value = serde_json::from_str(body_part).unwrap_or(Value::Null);
                    let (status, body) = if v.get("max_tokens").is_some() {
                        (
                            "400 Bad Request",
                            r#"{"error":{"message":"Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead."}}"#,
                        )
                    } else if v.get("max_completion_tokens").and_then(|x| x.as_u64()).unwrap_or(0) >= 512 {
                        (
                            "200 OK",
                            r#"{"id":"chatcmpl-1","model":"gpt-5","choices":[{"message":{"content":"42"}}],"usage":{"prompt_tokens":5,"completion_tokens":200}}"#,
                        )
                    } else {
                        ("400 Bad Request", r#"{"error":{"message":"token budget too low"}}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let cli = build_probe_client_with_proxy(
            "openai",
            &format!("http://{}/v1", addr),
            Duration::from_secs(5),
            Some(&crate::config::ProxyMode::Direct),
        )
        .unwrap();
        let out = send_llm_probe(
            &cli,
            "openai",
            &format!("http://{}/v1", addr),
            "sk-test",
            "gpt-5",
            "Hi",
            16,
            Some(0.0),
            false,
            false,
        )
        .await
        .expect("should retry with max_completion_tokens and high budget");
        assert_eq!(out.text, "42");
        srv.abort();
    }

    #[test]
    fn compare_against_baseline_skips_empty_cells_and_forces_warning_on_incomplete() {
        let mut counts = BTreeMap::new();
        counts.insert("42".into(), 6);
        let base_cell = BehavioralCellResult {
            cell_id: "random_number".into(),
            title: "随机数".into(),
            samples: 6,
            counts,
            top_token: "42".into(),
            top_ratio: 1.0,
            entropy_bits: 0.0,
            jsd_vs_baseline: None,
        };
        let baseline = FingerprintBaseline {
            id: "fp-base".into(),
            name: "Official".into(),
            created_at_ms: 1,
            protocol: "openai".into(),
            host_hint: "api.openai.com".into(),
            claimed_model: "gpt-5".into(),
            returned_model: Some("gpt-5".into()),
            system_fingerprint: None,
            tokenizer_delta: Some(24),
            tool_use_status: "pass".into(),
            thinking_status: "not_applicable".into(),
            ttft_ms: 200,
            digest: "FP-1111-2222".into(),
            behavioral: vec![base_cell.clone()],
        };

        let mut empty_cells = vec![BehavioralCellResult {
            cell_id: "random_number".into(),
            title: "随机数".into(),
            samples: 0,
            counts: BTreeMap::new(),
            top_token: "—".into(),
            top_ratio: 0.0,
            entropy_bits: 0.0,
            jsd_vs_baseline: None,
        }];
        let cmp = compare_against_baseline(&baseline, Some("gpt-5"), Some(24), &mut empty_cells);
        assert_eq!(cmp.verdict, "warning");
        assert_eq!(cmp.mean_jsd, 0.0);
        assert!(empty_cells[0].jsd_vs_baseline.is_none());

        let mut valid_cells = vec![base_cell];
        let cmp_tool_err = compare_against_baseline_with_probe_status(
            &baseline,
            Some("gpt-5"),
            Some(24),
            &mut valid_cells,
            "error",
            1,
            6,
        );
        assert_eq!(cmp_tool_err.verdict, "warning");
    }

    #[test]
    fn discover_dsh_endpoints_does_not_synthesize_official_deepseek_from_custom_provider_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".credentials.yaml"),
            "records:\n  providers/deepseek-payg:\n    apiKey: sk-custom-relay-secret\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("settings.yaml"),
            r#"
providers:
  deepseek-payg:
    name: DeepSeekPayg
    baseUrl: http://127.0.0.1:19999/v1
    api: openai
"#,
        )
        .unwrap();

        let eps = discover_dsh_endpoints_in_dir(dir.path(), false, true);
        assert_eq!(eps.len(), 1);
        assert_eq!(eps[0].info().id, "dsh-prov-deepseek-payg");
        assert_eq!(eps[0].raw_key(), "sk-custom-relay-secret");
        assert!(
            !eps.iter().any(|e| e.info().id == "dsh-deepseek-official"),
            "custom deepseek-payg key must not leak to dsh-deepseek-official"
        );

        std::fs::write(
            dir.path().join(".credentials.yaml"),
            "records:\n  providers/deepseek-payg:\n    apiKey: sk-custom-relay-secret\n  deepseek:\n    apiKey: sk-official-unused\n",
        )
        .unwrap();
        let eps_with_official = discover_dsh_endpoints_in_dir(dir.path(), false, true);
        let official = eps_with_official
            .iter()
            .find(|e| e.info().id == "dsh-deepseek-official")
            .expect("unoccupied official deepseek key should synthesize dsh-deepseek-official");
        assert_eq!(official.raw_key(), "sk-official-unused");
    }

    #[test]
    fn normalize_single_token_handles_coin_flip_and_six_probes() {
        assert_eq!(normalize_single_token("coin_flip", "Heads!"), "heads");
        assert_eq!(normalize_single_token("coin_flip", "  tails.\n"), "tails");
        assert_eq!(normalize_single_token("coin_flip", "正面"), "heads");
        assert_eq!(normalize_single_token("coin_flip", "反面"), "tails");
        assert_eq!(normalize_single_token("random_fruit", " Mango! "), "mango");
        assert_eq!(normalize_single_token("random_city", "Tokyo.\n"), "tokyo");
    }

    #[test]
    fn build_fingerprint_checks_produces_three_groups_pass_issue_uncovered() {
        let meta = MetadataForensics {
            requested_model: "claude-sonnet-4-5".into(),
            returned_model: Some("deepseek-chat".into()),
            model_echo_match: false,
            system_fingerprint: None,
            response_id: Some("req_1".into()),
            channel_hint: "第三方中转".into(),
            is_relay_suspected: true,
            ttft_ms: 420,
            avg_latency_ms: 450,
            tok_per_sec: Some(45.0),
            has_cache_usage: false,
            has_reasoning_usage: false,
            headers_observed: vec![],
            prompt_injection_suspected: true,
            auto_resolved_model: None,
        };
        let tok = TokenizerFingerprint {
            hi_prompt_tokens: Some(150),
            calibration_prompt_tokens: Some(182),
            pure_delta_tokens: Some(32),
            family_hint: "标准词表".into(),
        };
        let caps = CapabilityForensics {
            tool_use: CapabilityCheck {
                status: "pass".into(),
                detail: "tool ok".into(),
            },
            thinking: CapabilityCheck {
                status: "not_applicable".into(),
                detail: "std".into(),
            },
            prompt_cache: CapabilityCheck {
                status: "not_applicable".into(),
                detail: "quick".into(),
            },
        };
        let behav = vec![BehavioralCellResult {
            cell_id: "random_number".into(),
            title: "随机数偏好 (1-100)".into(),
            samples: 2,
            counts: BTreeMap::from([("42".into(), 2)]),
            top_token: "42".into(),
            top_ratio: 1.0,
            entropy_bits: 0.0,
            jsd_vs_baseline: None,
        }];
        let checks = build_fingerprint_checks(
            "quick",
            15,
            0,
            true,
            &meta,
            &tok,
            &caps,
            &behav,
            None,
        );
        assert!(checks.iter().any(|c| c.group == "pass" && c.id == "tool_use"));
        assert!(checks
            .iter()
            .any(|c| c.group == "issue" && c.id == "model_echo" && c.impact.is_some()));
        assert!(checks
            .iter()
            .any(|c| c.group == "issue" && c.id == "prompt_injection" && c.impact.is_some()));
        assert!(checks
            .iter()
            .any(|c| c.group == "uncovered" && c.id == "baseline_compare"));
        assert!(checks
            .iter()
            .any(|c| c.group == "uncovered" && c.id == "prompt_cache"));
    }

    #[test]
    fn speed_test_metrics_deduct_ttft_and_compute_itl_stutter_and_p95() {
        // Request starts at t=0; TTFT = 500ms; 10 chunks arrive every 100ms up to 1400ms (decode = 900ms)
        let events: Vec<(u64, u32)> = (0..10).map(|i| (500 + i * 100, 10)).collect();
        let r1 = compute_round_speed_metrics(1, 1450, &events, Some(100));
        assert_eq!(r1.sample_kind, "complete_stream");
        assert!(r1.rankable);
        assert!(r1.protocol_eof_observed);
        assert_eq!(r1.sample_count, 10);
        assert_eq!(r1.ttft_ms, Some(500));
        assert_eq!(r1.decode_ms, Some(900));
        assert_eq!(r1.output_tokens, 100);
        // Decode TPS strictly deducts TTFT: 99 tokens / 0.9s = 110.0 tok/s (not 100 / 1.45s = 69.0)
        assert!((r1.decode_tps.unwrap() - 110.0).abs() < 0.2, "got {:?}", r1.decode_tps);
        assert!((r1.tpot_ms.unwrap() - 9.1).abs() < 0.2, "got {:?}", r1.tpot_ms);
        assert_eq!(r1.max_stutter_ms, Some(100));
        assert!(r1.itl_jitter_ms.unwrap() < 0.1);
        assert!(!r1.timeline.is_empty());
        assert!(r1.peak_tps.unwrap() >= r1.decode_tps.unwrap());

        // Round 2 with a 900ms stutter spike
        let stutter_events = vec![(800, 5), (850, 5), (1750, 5), (1800, 5)];
        let r2 = compute_round_speed_metrics(2, 1850, &stutter_events, Some(20));
        assert_eq!(r2.max_stutter_ms, Some(900));
        assert!(r2.itl_jitter_ms.unwrap() > 300.0);

        let report = aggregate_speed_test_report(
            "openai".into(),
            "api.example.com".into(),
            "gpt-5".into(),
            2,
            vec![r1, r2],
        );
        assert!(report.rankable);
        assert_eq!(report.sample_kind, "complete_stream");
        assert_eq!(report.rounds_succeeded, 2);
        assert_eq!(report.ttft_p50_ms, Some(650));
        assert_eq!(report.ttft_p95_ms, Some(785));
        assert_eq!(report.max_stutter_ms, Some(900));
        assert_eq!(report.smoothness_grade.as_deref(), Some("轻微抖动"));
        assert_eq!(classify_smoothness_grade(120, 20.0), "丝滑");
        assert_eq!(classify_smoothness_grade(500, 90.0), "平稳");
        assert_eq!(classify_smoothness_grade(1800, 420.0), "明显卡顿");
    }

    #[test]
    fn speed_test_m4_acceptance_vector_single_chunk_and_non_stream() {
        // Multi-chunk acceptance vector: [2000, 2050, 2100, 2500] ms, 1 token each
        let events = vec![(2000, 1), (2050, 1), (2100, 1), (2500, 1)];
        let r = compute_round_speed_metrics(1, 2500, &events, Some(4));
        assert_eq!(r.sample_kind, "complete_stream");
        assert!(r.rankable);
        assert_eq!(r.sample_count, 4);
        assert_eq!(r.ttft_ms, Some(2000));
        assert_eq!(r.decode_tps, Some(6.0));
        assert_eq!(r.max_stutter_ms, Some(400));
        assert_eq!(r.itl_jitter_ms, Some(202.1));

        // Single-chunk stream: no ITL jitter or stutter estimation, not rankable
        let single = compute_round_speed_metrics(1, 1200, &[(1200, 12)], Some(12));
        assert_eq!(single.sample_kind, "partial_stream");
        assert!(!single.rankable);
        assert_eq!(single.sample_count, 1);
        assert_eq!(single.ttft_ms, Some(1200));
        assert_eq!(single.decode_tps, None);
        assert_eq!(single.tpot_ms, None);
        assert_eq!(single.itl_jitter_ms, None);
        assert_eq!(single.max_stutter_ms, None);
        assert_eq!(single.grade, None);
        assert!(single.unrated_reason.is_some());

        // Non-stream fallback: 5s, 100 tokens -> overall_tps = 20.0, all stream metrics None, never "丝滑"
        let non_stream = compute_round_speed_metrics_with_status(
            1,
            5000,
            &[],
            Some(100),
            RoundCompletionStatus::NonStream,
        );
        assert_eq!(non_stream.sample_kind, "non_stream");
        assert!(!non_stream.rankable);
        assert_eq!(non_stream.total_ms, 5000);
        assert_eq!(non_stream.overall_tps, Some(20.0));
        assert_eq!(non_stream.ttft_ms, None);
        assert_eq!(non_stream.decode_tps, None);
        assert_eq!(non_stream.tpot_ms, None);
        assert_eq!(non_stream.itl_jitter_ms, None);
        assert_eq!(non_stream.max_stutter_ms, None);
        assert_eq!(non_stream.grade, None);

        let non_stream_report = aggregate_speed_test_report(
            "openai".into(),
            "nonstream.example".into(),
            "gpt-5".into(),
            1,
            vec![non_stream],
        );
        assert!(!non_stream_report.rankable);
        assert_eq!(non_stream_report.sample_kind, "non_stream");
        assert_eq!(non_stream_report.overall_tps, Some(20.0));
        assert_eq!(non_stream_report.ttft_p50_ms, None);
        assert_eq!(non_stream_report.decode_tps_avg, None);
        assert_eq!(non_stream_report.smoothness_grade, None);
        assert!(non_stream_report.timeline.is_empty());

        // Legacy SpeedTestReport JSON deserialization compatibility
        let legacy_json = r#"{
            "protocol":"openai",
            "host_hint":"legacy.relay",
            "model":"gpt-4o",
            "rounds_requested":1,
            "rounds_succeeded":1,
            "ttft_p50_ms":320,
            "ttft_p95_ms":320,
            "decode_tps_avg":45.0,
            "peak_tps":52.0,
            "tpot_avg_ms":22.2,
            "itl_jitter_ms":12.0,
            "max_stutter_ms":80,
            "smoothness_grade":"丝滑",
            "timeline":[],
            "rounds":[],
            "tested_at_ms":1700000000000
        }"#;
        let legacy: SpeedTestReport = serde_json::from_str(legacy_json).expect("legacy deserialize");
        assert_eq!(legacy.sample_kind, "");
        assert!(!legacy.rankable);
        assert_eq!(legacy.ttft_p50_ms, Some(320));
    }

    #[test]
    fn incremental_sse_decoder_preserves_split_chinese_utf8_across_chunks() {
        let mut decoder = IncrementalSseDecoder::new();
        let full_line = "data: {\"choices\":[{\"delta\":{\"content\":\"你好世界，中文分块不乱码\"}}]}\n\n";
        let bytes = full_line.as_bytes();
        // Split right inside the 3-byte UTF-8 sequence of '好'
        let split_at = full_line.find('好').unwrap() + 1;
        let out1 = decoder.push_bytes(&bytes[..split_at]);
        assert!(out1.is_empty(), "incomplete line must stay buffered");
        let out2 = decoder.push_bytes(&bytes[split_at..]);
        assert_eq!(out2.len(), 2);
        assert!(!out2[0].contains('\u{FFFD}'));
        assert!(out2[0].contains("你好世界，中文分块不乱码"));
        let parsed = parse_sse_event("openai", None, out2[0].strip_prefix("data:").unwrap().trim());
        assert_eq!(parsed.text.as_deref(), Some("你好世界，中文分块不乱码"));
    }

    #[tokio::test]
    async fn run_speed_test_parses_real_openai_sse_stream() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                let chunks = [
                    "data: {\"choices\":[{\"delta\":{\"content\":\"HTTP/2 multiplexing \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"reduces head-of-line blocking \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"and improves tail latency.\"}}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"completion_tokens\":25}}\n\n",
                    "data: [DONE]\n\n",
                ];
                for chunk in chunks {
                    tokio::time::sleep(Duration::from_millis(35)).await;
                    let _ = sock.write_all(chunk.as_bytes()).await;
                    let _ = sock.flush().await;
                }
            }
        });

        let report = run_speed_test(SpeedTestRequest {
            protocol: "openai".into(),
            base_url: format!("http://{}/v1", addr),
            api_key: Some("sk-speed-test".into()),
            endpoint_id: None,
            model: "gpt-5".into(),
            rounds: Some(1),
            max_tokens: Some(64),
            proxy_mode: Some(crate::config::ProxyMode::Direct),
        })
        .await
        .expect("sse speed test");

        assert!(report.rankable);
        assert_eq!(report.sample_kind, "complete_stream");
        assert!(report.protocol_eof_observed);
        assert_eq!(report.rounds_succeeded, 1);
        assert_eq!(report.rounds[0].output_tokens, 25);
        assert!(report.ttft_p50_ms.unwrap() >= 20);
        assert!(report.decode_tps_avg.unwrap() > 0.0);
        assert!(!report.timeline.is_empty());
        srv.abort();
    }

    #[tokio::test]
    async fn run_speed_test_supports_anthropic_gemini_split_utf8_and_classifies_partial_timeout_nonstream() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // 1. Anthropic complete SSE stream with message_stop and split Chinese UTF-8
        let listener_ant = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_ant = listener_ant.local_addr().unwrap();
        let srv_ant = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener_ant.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                let p1 = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"你好";
                let p2 = "世界\"}}\n\n";
                let _ = sock.write_all(p1.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(Duration::from_millis(25)).await;
                let _ = sock.write_all(p2.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(Duration::from_millis(25)).await;
                let p3 = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"测试\"},\"usage\":{\"output_tokens\":8}}\n\n";
                let _ = sock.write_all(p3.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(Duration::from_millis(25)).await;
                let stop = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
                let _ = sock.write_all(stop.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        let rep_ant = run_speed_test(SpeedTestRequest {
            protocol: "anthropic".into(),
            base_url: format!("http://{}", addr_ant),
            api_key: Some("sk-ant-test".into()),
            endpoint_id: None,
            model: "claude-sonnet-4-5".into(),
            rounds: Some(1),
            max_tokens: Some(64),
            proxy_mode: Some(crate::config::ProxyMode::Direct),
        })
        .await
        .expect("anthropic sse");
        assert!(rep_ant.rankable);
        assert_eq!(rep_ant.sample_kind, "complete_stream");
        assert!(rep_ant.protocol_eof_observed);
        assert_eq!(rep_ant.sample_count, 2);
        assert!(rep_ant.smoothness_grade.is_some());
        srv_ant.abort();

        // 2. Gemini complete SSE stream with finishReason
        let listener_gem = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_gem = listener_gem.local_addr().unwrap();
        let srv_gem = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener_gem.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                let c1 = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"一二\"}]}}]}\n\n";
                let c2 = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"三四\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"candidatesTokenCount\":6}}\n\n";
                let _ = sock.write_all(c1.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(Duration::from_millis(25)).await;
                let _ = sock.write_all(c2.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        let rep_gem = run_speed_test(SpeedTestRequest {
            protocol: "gemini".into(),
            base_url: format!("http://{}", addr_gem),
            api_key: Some("AIzaTest".into()),
            endpoint_id: None,
            model: "gemini-2.5-pro".into(),
            rounds: Some(1),
            max_tokens: Some(64),
            proxy_mode: Some(crate::config::ProxyMode::Direct),
        })
        .await
        .expect("gemini sse");
        assert!(rep_gem.rankable);
        assert_eq!(rep_gem.sample_kind, "complete_stream");
        assert!(rep_gem.protocol_eof_observed);
        assert_eq!(rep_gem.rounds[0].output_tokens, 6);
        srv_gem.abort();

        // 3. Premature EOF without protocol completion signal -> partial_stream, not rankable
        let listener_part = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_part = listener_part.local_addr().unwrap();
        let srv_part = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener_part.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                for c in [
                    "data: {\"choices\":[{\"delta\":{\"content\":\"chunk1\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"chunk2\"}}]}\n\n",
                ] {
                    let _ = sock.write_all(c.as_bytes()).await;
                    let _ = sock.flush().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                // Close without [DONE] or finish_reason
            }
        });
        let rep_part = run_speed_test(SpeedTestRequest {
            protocol: "openai".into(),
            base_url: format!("http://{}/v1", addr_part),
            api_key: Some("sk-part".into()),
            endpoint_id: None,
            model: "gpt-5".into(),
            rounds: Some(1),
            max_tokens: Some(64),
            proxy_mode: Some(crate::config::ProxyMode::Direct),
        })
        .await
        .expect("partial stream returns honest non-rankable report");
        assert!(!rep_part.rankable);
        assert_eq!(rep_part.sample_kind, "partial_stream");
        assert!(!rep_part.protocol_eof_observed);
        assert_eq!(rep_part.sample_count, 2);
        assert_eq!(rep_part.decode_tps_avg, None);
        assert_eq!(rep_part.smoothness_grade, None);
        srv_part.abort();

        // 4. Non-stream JSON response -> non_stream, overall_tps only, no TTFT/grade
        let listener_ns = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_ns = listener_ns.local_addr().unwrap();
        let srv_ns = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener_ns.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                tokio::time::sleep(Duration::from_millis(30)).await;
                let body = r#"{"id":"cmpl-1","choices":[{"message":{"content":"hello world"}}],"usage":{"completion_tokens":50}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let rep_ns = run_speed_test(SpeedTestRequest {
            protocol: "openai".into(),
            base_url: format!("http://{}/v1", addr_ns),
            api_key: Some("sk-ns".into()),
            endpoint_id: None,
            model: "gpt-5".into(),
            rounds: Some(1),
            max_tokens: Some(64),
            proxy_mode: Some(crate::config::ProxyMode::Direct),
        })
        .await
        .expect("non-stream response");
        assert!(!rep_ns.rankable);
        assert_eq!(rep_ns.sample_kind, "non_stream");
        assert!(rep_ns.overall_tps.unwrap_or(0.0) > 0.0);
        assert_eq!(rep_ns.ttft_p50_ms, None);
        assert_eq!(rep_ns.decode_tps_avg, None);
        assert_eq!(rep_ns.smoothness_grade, None);
        srv_ns.abort();

        // 5. Idle stream timeout after partial chunks -> timeout, preserves chunk count, not rankable
        let listener_to = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_to = listener_to.local_addr().unwrap();
        let srv_to = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener_to.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                let c1 = "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n";
                let _ = sock.write_all(c1.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });
        let cli_to = build_probe_client_with_proxy(
            "openai",
            &format!("http://{}/v1", addr_to),
            Duration::from_secs(5),
            Some(&crate::config::ProxyMode::Direct),
        )
        .unwrap();
        let round_to = run_single_speed_round_with_timeout(
            &cli_to,
            "openai",
            &format!("http://{}/v1", addr_to),
            "sk-to",
            "gpt-5",
            64,
            1,
            Duration::from_millis(60),
        )
        .await;
        assert_eq!(round_to.sample_kind, "timeout");
        assert!(!round_to.rankable);
        assert_eq!(round_to.sample_count, 1);
        assert_eq!(round_to.grade, None);
        assert_eq!(round_to.decode_tps, None);
        srv_to.abort();
    }
}
