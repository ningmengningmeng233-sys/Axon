mod discovery;
mod health;
mod probe;
mod speed;

pub use discovery::{discover_dsh_endpoints_for_limits, discover_local_endpoints};
pub use health::{
    check_endpoints_health, check_endpoints_health_with_proxy, clean_relay_base_url,
    list_endpoint_models, list_endpoint_models_with_proxy,
};
pub use probe::{
    baselines_file_path, build_fingerprint_checks, classify_channel_headers,
    compare_against_baseline, compare_against_baseline_with_probe_status, delete_baseline,
    jensen_shannon_divergence, load_baselines, normalize_single_token, run_fingerprint_probe,
    save_baseline, shannon_entropy_bits,
};
pub use speed::{
    aggregate_speed_test_report, classify_smoothness_grade, compute_round_speed_metrics,
    compute_round_speed_metrics_with_status, estimate_chunk_tokens, percentile_u64, run_speed_test,
    RoundCompletionStatus, SpeedRoundResult, SpeedTestReport, SpeedTestRequest, SpeedWindowPoint,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};
#[inline(never)]
pub(crate) fn fp_bearer(b: reqwest::RequestBuilder, api_key: &str) -> reqwest::RequestBuilder {
    if api_key.is_empty() {
        b
    } else {
        b.header("authorization", format!("Bearer {}", api_key))
    }
}

#[inline(never)]
pub(crate) fn build_protocol_endpoint(protocol: &str, base: &str, model: &str, stream: bool) -> String {
    match protocol {
        "anthropic" => {
            if base.ends_with("/v1/messages") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{}/messages", base)
            } else {
                format!("{}/v1/messages", base)
            }
        }
        "gemini" => {
            let op = if stream { "streamGenerateContent" } else { "generateContent" };
            let raw = if base.contains(&format!(":{}", op)) {
                base.to_string()
            } else if base.ends_with("/v1beta") || base.ends_with("/v1") {
                format!("{}/models/{}:{}", base, model, op)
            } else {
                format!("{}/v1beta/models/{}:{}", base, model, op)
            };
            if !stream || raw.contains("alt=sse") {
                raw
            } else if raw.contains('?') {
                format!("{}&alt=sse", raw)
            } else {
                format!("{}?alt=sse", raw)
            }
        }
        _ => {
            if base.ends_with("/chat/completions") {
                base.to_string()
            } else if has_api_version_suffix(base) {
                format!("{}/chat/completions", base)
            } else {
                format!("{}/v1/chat/completions", base)
            }
        }
    }
}

#[inline(never)]
pub(crate) fn build_protocol_post(
    client: &reqwest::Client,
    protocol: &str,
    endpoint: &str,
    api_key: &str,
    stream: bool,
) -> reqwest::RequestBuilder {
    let mut b = client.post(endpoint).header("content-type", "application/json");
    if stream {
        b = b.header("accept", "text/event-stream");
    }
    match protocol {
        "anthropic" => {
            b = b.header("anthropic-version", "2023-06-01");
            if !api_key.is_empty() {
                b = fp_bearer(b.header("x-api-key", api_key), api_key);
            }
            b
        }
        "gemini" => {
            if !api_key.is_empty() {
                b = b.header("x-goog-api-key", api_key);
            }
            b
        }
        _ => fp_bearer(b, api_key),
    }
}

#[inline(never)]
pub(crate) fn fp_req_err(url: Option<&str>, err: &dyn std::fmt::Display) -> String {
    match url {
        Some(u) => format!("请求失败 ({}): {}", extract_host_hint(u), err),
        None => format!("请求失败: {}", err),
    }
}

#[inline(never)]
pub(crate) fn fp_read_err(err: &dyn std::fmt::Display) -> String {
    format!("读取响应体失败: {}", err)
}

#[inline(never)]
pub(crate) fn fp_json_err(err: &dyn std::fmt::Display) -> String {
    format!("返回非 JSON ({})", err)
}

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
pub struct ResolvedEndpointSecret {
    pub(crate) info: DiscoveredEndpoint,
    pub(crate) raw_key: String,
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
    pub fn info(&self) -> &DiscoveredEndpoint {
        &self.info
    }

    pub fn raw_key(&self) -> &str {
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
    pub proxy_mode: Option<lingo_core::ProxyMode>,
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

pub(crate) fn now_unix_ms() -> u64 {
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
pub(crate) fn url_port(base_url: &str) -> Option<u16> {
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

/// Placeholder keys that local gateways ship with; they carry no secret value.
pub fn is_placeholder_local_key(raw: &str) -> bool {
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

pub(crate) fn normalize_url_key(url: &str) -> String {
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
    let Ok(v) = serde_json::from_slice::<Value>(raw.as_bytes()) else {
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

pub(crate) fn protocol_for_url(url: &str) -> &'static str {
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

#[cfg(test)]
mod tests {
    use super::discovery::*;
    use super::health::*;
    use super::probe::*;
    use super::speed::*;
    use super::*;
    use std::collections::HashMap;
    use std::time::Duration;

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
            &lingo_core::ProxyMode::Direct,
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
            &lingo_core::ProxyMode::Direct,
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
            Some(&lingo_core::ProxyMode::Direct),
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
            proxy_mode: Some(lingo_core::ProxyMode::Direct),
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
            proxy_mode: Some(lingo_core::ProxyMode::Direct),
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
            proxy_mode: Some(lingo_core::ProxyMode::Direct),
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
            proxy_mode: Some(lingo_core::ProxyMode::Direct),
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
            proxy_mode: Some(lingo_core::ProxyMode::Direct),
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
            Some(&lingo_core::ProxyMode::Direct),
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
