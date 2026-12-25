use crate::discovery::discover_endpoints_internal;
use crate::health::{
    clean_relay_base_url, infer_protocol_candidates, list_endpoint_models_with_proxy,
};
use crate::{
    build_protocol_endpoint, build_protocol_post, extract_host_hint, fp_json_err, fp_read_err,
    fp_req_err, has_api_version_suffix, host_without_port, is_local_host, now_unix_ms, should_inject_saved_relay_key,
    BaselineComparison, BehavioralCellResult, CapabilityCheck, CapabilityForensics,
    EndpointModelsRequest, FingerprintBaseline, FingerprintCheckItem, FingerprintProbeRequest,
    FingerprintReport, HeaderClue, MetadataForensics, TokenizerFingerprint,
};
use lingo_core::{atomic_write_bytes, AppError};
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
const CALIBRATION_TEXT: &str =
    "智枢LingoHub#2026: αβγ ∑(x²) -> [\"hello_world\", 3.14159] \u{1F680}\u{2728}";
const BASELINE_HI_TEXT: &str = "Hi";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct BaselineStoreFile {
    version: u32,
    baselines: Vec<FingerprintBaseline>,
}

/// `"Hi"` should cost a handful of tokens; a wildly inflated count indicates the
/// relay silently injected hidden system prompts.
pub(crate) fn is_prompt_injection_suspected(hi_prompt_tokens: Option<u64>) -> bool {
    hi_prompt_tokens.unwrap_or(0) > 85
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
    let bytes = serde_json::to_vec(&store)?;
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

pub(crate) fn infer_tokenizer_family_hint(delta: Option<i64>) -> String {
    match delta {
        None => "接口未返回计费字数，暂无法判断切词特征".to_string(),
        Some(d) if d <= 20 => format!("校准增量 {} 字词单位（高压缩多语种词表，常见于 Qwen / DeepSeek / 新一代 GPT）", d),
        Some(d) if d <= 28 => format!("校准增量 {} 字词单位（主流多语种词表，常见于 GPT / Gemini / DeepSeek）", d),
        Some(d) if d <= 36 => format!("校准增量 {} 字词单位（标准英文优化词表，常见于 Claude 系列）", d),
        Some(d) => format!("校准增量 {} 字词单位（偏细粒度切分，常见于早期词表或字符级拆分）", d),
    }
}

pub(crate) struct SingleCallOutcome {
    pub(crate) text: String,
    returned_model: Option<String>,
    system_fingerprint: Option<String>,
    response_id: Option<String>,
    prompt_tokens: Option<u64>,
    pub(crate) completion_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_creation_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
    has_native_tool_call: bool,
    tool_call_detail: String,
    has_thinking_block: bool,
    has_thinking_signature: bool,
    pub(crate) latency_ms: u64,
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
            if let Ok(v) = serde_json::from_slice::<Value>(raw.as_bytes()) {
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
pub(crate) fn build_probe_client_with_proxy(
    protocol: &str,
    base_url: &str,
    timeout: Duration,
    proxy_mode: Option<&lingo_core::ProxyMode>,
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
        || matches!(proxy_mode, Some(lingo_core::ProxyMode::Direct))
    {
        builder = builder.no_proxy();
    } else if let Some(lingo_core::ProxyMode::Custom(px_raw)) = proxy_mode {
        if let Some(norm) = lingo_core::proxy::normalize_proxy_entry(px_raw) {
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
    let resp = lingo_core::crypto_util::send_json_bytes(
        req,
        serde_json::to_vec(&payload).unwrap_or_default(),
    )
    .await
    .ok()?;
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
    pub(crate) latency_ms: u64,
}

pub(crate) fn is_reasoning_model_name(model: &str) -> bool {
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

    let endpoint = build_protocol_endpoint(protocol, base, model, false);
    let b = build_protocol_post(client, protocol, &endpoint, api_key, false);
    let payload = match protocol {
        "anthropic" => {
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
            payload
        }
        "gemini" => {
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
            payload
        }
        _ => {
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
            payload
        }
    };
    (endpoint, payload, b)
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
    let resp = lingo_core::crypto_util::send_json_bytes(
        req_builder,
        serde_json::to_vec(&body).unwrap_or_default(),
    )
    .await
    .map_err(|e| fp_req_err(Some(&url), &e))?;
    let status = resp.status();
    let headers = collect_interesting_headers(resp.headers());
    let raw_body = resp
        .text()
        .await
        .map_err(|e| fp_read_err(&e))?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let _ = url;
    Ok(RawSendResult {
        status,
        headers,
        body: raw_body,
        latency_ms,
    })
}

pub(crate) async fn send_llm_probe(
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
        return Err(lingo_core::redact::redact_sensitive_text(&format!(
            "HTTP {} — {}",
            status.as_u16(),
            preview
        )));
    }

    let v: Value =
        serde_json::from_slice(raw_body.as_bytes()).map_err(|e| fp_json_err(&e))?;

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
    let endpoint = build_protocol_endpoint("anthropic", base, "", false);
    // Anthropic requires >= 1024-2048 tokens for cache activation depending on model; ~2300 tokens safely triggers both Sonnet & Opus.
    let block = "The quick brown fox jumps over the lazy dog near the riverbank at dawn. "
        .repeat(190);
    let payload = json!({
        "model": model,
        "max_tokens": 16,
        "system": [{ "type": "text", "text": block, "cache_control": { "type": "ephemeral" } }],
        "messages": [{ "role": "user", "content": "Reply with the single word OK." }]
    });
    let b = build_protocol_post(client, "anthropic", &endpoint, api_key, false);
    let resp = lingo_core::crypto_util::send_json_bytes(
        b,
        serde_json::to_vec(&payload).unwrap_or_default(),
    )
    .await
    .map_err(|e| fp_req_err(None, &e))?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| fp_read_err(&e))?;
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let v: Value = serde_json::from_slice(body.as_bytes()).map_err(|e| fp_json_err(&e))?;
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

pub(crate) fn models_match_lenient(requested: &str, returned: Option<&str>) -> bool {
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
    let mut hasher = lingo_core::crypto_util::sha256_context();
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
    let hex_str = lingo_core::crypto_util::hex_encode(hasher.finish().as_ref());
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

struct ProbeTarget {
    protocol: &'static str,
    base_url: String,
    resolved_key: String,
    host_hint: String,
    deep: bool,
    mode_label: &'static str,
    samples_per_cell: u32,
    model: String,
    auto_resolved_model: Option<String>,
    auto_resolved_note: Option<String>,
    client: reqwest::Client,
}

#[derive(Default)]
struct ProbeMetaAccumulator {
    latencies: Vec<u64>,
    observed_headers: Vec<HeaderClue>,
    returned_model: Option<String>,
    system_fingerprint: Option<String>,
    response_id: Option<String>,
    has_cache_usage: bool,
    has_reasoning_usage: bool,
    speed_samples: Vec<f64>,
}

impl ProbeMetaAccumulator {
    fn record(&mut self, o: &SingleCallOutcome) {
        self.latencies.push(o.latency_ms);
        if self.returned_model.is_none() {
            self.returned_model = o.returned_model.clone();
        }
        if self.system_fingerprint.is_none() {
            self.system_fingerprint = o.system_fingerprint.clone();
        }
        if self.response_id.is_none() {
            self.response_id = o.response_id.clone();
        }
        if o.cache_read_tokens.is_some() || o.cache_creation_tokens.is_some() {
            self.has_cache_usage = true;
        }
        if o.reasoning_tokens.unwrap_or(0) > 0 || o.has_thinking_block {
            self.has_reasoning_usage = true;
        }
        if let Some(comp) = o.completion_tokens {
            if comp >= 4 && o.latency_ms > 50 {
                self.speed_samples
                    .push((comp as f64) / (o.latency_ms as f64 / 1000.0));
            }
        }
        for h in &o.headers {
            if !self.observed_headers.iter().any(|x| x.name == h.name) {
                self.observed_headers.push(h.clone());
            }
        }
    }
}

struct ProbePromptPlan {
    expect_thinking: bool,
    run_deep_cache: bool,
    behavioral_jobs: Vec<(&'static str, &'static str)>,
    planned_requests: u32,
}

type PromptCacheRoundResult = Result<(Option<u64>, Option<u64>), String>;

struct ProbeRoundsRaw {
    stream_ttft_opt: Option<u64>,
    cal_res: Result<SingleCallOutcome, String>,
    tool_res: Result<SingleCallOutcome, String>,
    thinking_res_opt: Option<Result<SingleCallOutcome, String>>,
    behav_results: Vec<(&'static str, Result<SingleCallOutcome, String>)>,
    deep_cache_opt: Option<(PromptCacheRoundResult, PromptCacheRoundResult)>,
}

async fn resolve_probe_target(req: &FingerprintProbeRequest) -> Result<ProbeTarget, AppError> {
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
    let mut model = requested_raw;

    // Auto-detect protocol and/or auto-pick top model when protocol is "auto" or model is blank.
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
                .unwrap_or(&lingo_core::ProxyMode::Auto),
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
                        "无法自动选择模型：该渠道未返回任何可用对话模型，请先手动填写模型名称"
                            .into(),
                    ))
                }
            }
        }
    }

    let client = build_probe_client_with_proxy(
        protocol,
        &base_url,
        Duration::from_secs(24),
        req.proxy_mode.as_ref(),
    )?;

    Ok(ProbeTarget {
        protocol,
        base_url,
        resolved_key,
        host_hint,
        deep,
        mode_label,
        samples_per_cell,
        model,
        auto_resolved_model,
        auto_resolved_note,
        client,
    })
}

async fn run_initial_hi_probe(
    target: &mut ProbeTarget,
    req: &FingerprintProbeRequest,
    total_requests: &mut u32,
) -> Result<SingleCallOutcome, AppError> {
    // Layer 1 & Layer 2a: Minimal "Hi" probe (baseline prompt_tokens + TTFT + metadata/headers)
    *total_requests += 1;
    let mut hi_attempt = send_llm_probe(
        &target.client,
        target.protocol,
        &target.base_url,
        &target.resolved_key,
        &target.model,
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
        let alt_proto = if target.protocol == "openai"
            && (lower.contains("/v1/messages") || lower.contains("anthropic"))
        {
            Some("anthropic")
        } else if target.protocol == "anthropic"
            && (lower.contains("/chat/completions") || lower.contains("openai"))
        {
            Some("openai")
        } else {
            None
        };
        if let Some(next_proto) = alt_proto {
            if let Ok(next_client) = build_probe_client_with_proxy(
                next_proto,
                &target.base_url,
                Duration::from_secs(24),
                req.proxy_mode.as_ref(),
            ) {
                *total_requests += 1;
                if let Ok(retry) = send_llm_probe(
                    &next_client,
                    next_proto,
                    &target.base_url,
                    &target.resolved_key,
                    &target.model,
                    BASELINE_HI_TEXT,
                    16,
                    Some(0.0),
                    false,
                    false,
                )
                .await
                {
                    target.protocol = next_proto;
                    target.client = next_client;
                    target.auto_resolved_note = Some(format!(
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
            let old_model = target.model.clone();
            if let Ok(resp) = list_endpoint_models_with_proxy(
                EndpointModelsRequest {
                    protocol: target.protocol.to_string(),
                    base_url: target.base_url.clone(),
                    api_key: Some(target.resolved_key.clone()).filter(|k| !k.is_empty()),
                    endpoint_id: req.endpoint_id.clone(),
                },
                req.proxy_mode
                    .as_ref()
                    .unwrap_or(&lingo_core::ProxyMode::Auto),
            )
            .await
            {
                if let Some(new_model) = pick_resolved_model(&old_model, &resp.models) {
                    if !new_model.eq_ignore_ascii_case(&old_model) {
                        *total_requests += 1;
                        if let Ok(retry) = send_llm_probe(
                            &target.client,
                            target.protocol,
                            &target.base_url,
                            &target.resolved_key,
                            &new_model,
                            BASELINE_HI_TEXT,
                            16,
                            Some(0.0),
                            false,
                            false,
                        )
                        .await
                        {
                            target.auto_resolved_model = Some(new_model.clone());
                            target.auto_resolved_note = Some(format!(
                                "原模型名「{}」不可用，已自动匹配该渠道实际可用模型「{}」完成验真。",
                                old_model, new_model
                            ));
                            target.model = new_model;
                            hi_attempt = Ok(retry);
                        }
                    }
                }
            }
        }
    }

    hi_attempt.map_err(|e| AppError::Io(format!("连通性探针失败：{}", e)))
}

fn prepare_probe_prompts(
    protocol: &'static str,
    model: &str,
    deep: bool,
    samples_per_cell: u32,
) -> ProbePromptPlan {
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

    let mut behavioral_jobs: Vec<(&'static str, &'static str)> = Vec::new();
    for (cid, _, prompt) in &PROBE_CELLS {
        for _ in 0..samples_per_cell {
            behavioral_jobs.push((*cid, *prompt));
        }
    }

    let run_deep_cache = protocol == "anthropic" && deep;
    let planned_requests = 2
        + u32::from(expect_thinking)
        + (behavioral_jobs.len() as u32)
        + if run_deep_cache { 2 } else { 0 };

    ProbePromptPlan {
        expect_thinking,
        run_deep_cache,
        behavioral_jobs,
        planned_requests,
    }
}

async fn execute_probe_rounds(target: &ProbeTarget, plan: &ProbePromptPlan) -> ProbeRoundsRaw {
    // Bounded concurrency across all post-Hi probes (Semaphore 6) cuts wall time by >50%.
    let sem = Arc::new(tokio::sync::Semaphore::new(6));

    // Future 1: Streaming TTFT probe
    let sem_ttft = Arc::clone(&sem);
    let fut_stream_ttft = async {
        let _permit = sem_ttft.acquire_owned().await;
        measure_streaming_ttft_ms(
            &target.client,
            target.protocol,
            &target.base_url,
            &target.resolved_key,
            &target.model,
        )
        .await
    };

    // Future 2: Multi-script Tokenizer Calibration probe
    let sem_cal = Arc::clone(&sem);
    let fut_cal = async {
        let _permit = sem_cal.acquire_owned().await;
        send_llm_probe(
            &target.client,
            target.protocol,
            &target.base_url,
            &target.resolved_key,
            &target.model,
            CALIBRATION_TEXT,
            16,
            Some(0.0),
            false,
            false,
        )
        .await
    };

    // Future 3: Native Tool Use probe
    let sem_tool = Arc::clone(&sem);
    let fut_tool = async {
        let _permit = sem_tool.acquire_owned().await;
        send_llm_probe(
            &target.client,
            target.protocol,
            &target.base_url,
            &target.resolved_key,
            &target.model,
            "Call the get_weather tool for Tokyo right now.",
            80,
            Some(0.0),
            true,
            false,
        )
        .await
    };

    // Future 4: Thinking / Reasoning Signature probe
    let sem_think = Arc::clone(&sem);
    let fut_thinking = async {
        if !plan.expect_thinking {
            return None;
        }
        let _permit = sem_think.acquire_owned().await;
        Some(
            send_llm_probe(
                &target.client,
                target.protocol,
                &target.base_url,
                &target.resolved_key,
                &target.model,
                "What is 17 * 23? Answer with just the number.",
                if target.protocol == "anthropic" { 1200 } else { 160 },
                None,
                false,
                target.protocol == "anthropic",
            )
            .await,
        )
    };

    // Future 5: 6-cell Behavioral Distribution probes sharing the same Semaphore(6)
    let sem_behav = Arc::clone(&sem);
    let proto_owned = target.protocol.to_string();
    let base_owned = target.base_url.clone();
    let key_owned = target.resolved_key.clone();
    let model_owned = target.model.clone();
    let client_behav = target.client.clone();
    let jobs = plan.behavioral_jobs.clone();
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
    let sem_cache = Arc::clone(&sem);
    let fut_cache = async {
        if !plan.run_deep_cache {
            return None;
        }
        let _permit = sem_cache.acquire_owned().await;
        let first = probe_prompt_cache(
            &target.client,
            &target.base_url,
            &target.resolved_key,
            &target.model,
        )
        .await;
        let second = probe_prompt_cache(
            &target.client,
            &target.base_url,
            &target.resolved_key,
            &target.model,
        )
        .await;
        Some((first, second))
    };

    let (stream_ttft_opt, cal_res, tool_res, thinking_res_opt, behav_results, deep_cache_opt) =
        tokio::join!(
            fut_stream_ttft,
            fut_cal,
            fut_tool,
            fut_thinking,
            fut_behavioral,
            fut_cache
        );

    ProbeRoundsRaw {
        stream_ttft_opt,
        cal_res,
        tool_res,
        thinking_res_opt,
        behav_results,
        deep_cache_opt,
    }
}

fn evaluate_tool_check(
    tool_res: Result<SingleCallOutcome, String>,
    meta: &mut ProbeMetaAccumulator,
    failed_requests: &mut u32,
) -> CapabilityCheck {
    match tool_res {
        Ok(o) => {
            meta.record(&o);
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
                    detail:
                        "未返回原生 tool_calls 结构，退化成了普通纯文本回复（疑似中转剥离 tools 参数）"
                            .into(),
                }
            } else {
                CapabilityCheck {
                    status: "stripped".into(),
                    detail: "接口忽略了工具定义，未触发函数调用".into(),
                }
            }
        }
        Err(err) => {
            *failed_requests += 1;
            CapabilityCheck {
                status: "error".into(),
                detail: format!(
                    "工具探针请求报错：{}",
                    err.chars().take(90).collect::<String>()
                ),
            }
        }
    }
}

fn evaluate_thinking_check(
    thinking_res_opt: Option<Result<SingleCallOutcome, String>>,
    protocol: &str,
    meta: &mut ProbeMetaAccumulator,
    failed_requests: &mut u32,
) -> CapabilityCheck {
    match thinking_res_opt {
        Some(Ok(o)) => {
            meta.record(&o);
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
                    detail:
                        "已请求开启 Extended Thinking，但响应未返回 thinking 块（可能不支持或被中转剥离）"
                            .into(),
                }
            } else {
                CapabilityCheck {
                    status: "not_applicable".into(),
                    detail: "当前接口未返回单独的推理字段（部分非思考模式属正常）".into(),
                }
            }
        }
        Some(Err(_)) => {
            *failed_requests += 1;
            CapabilityCheck {
                status: "not_applicable".into(),
                detail: "当前模型或中转通道不支持显式开启思考签名参数".into(),
            }
        }
        None => CapabilityCheck {
            status: "not_applicable".into(),
            detail: "标准对话模型（非显式思考模式）".into(),
        },
    }
}

fn aggregate_behavioral_cells(
    behav_results: Vec<(&'static str, Result<SingleCallOutcome, String>)>,
    meta: &mut ProbeMetaAccumulator,
    failed_requests: &mut u32,
) -> Vec<BehavioralCellResult> {
    let mut cell_maps: BTreeMap<&'static str, BTreeMap<String, u32>> = BTreeMap::new();
    for (cid, res) in behav_results {
        match res {
            Ok(o) => {
                meta.record(&o);
                let tok = normalize_single_token(cid, &o.text);
                *cell_maps.entry(cid).or_default().entry(tok).or_insert(0) += 1;
            }
            Err(_) => {
                *failed_requests += 1;
            }
        }
    }

    PROBE_CELLS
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
        .collect()
}

fn evaluate_prompt_cache_check(
    deep_cache_opt: Option<(PromptCacheRoundResult, PromptCacheRoundResult)>,
    has_cache_usage: bool,
    failed_requests: &mut u32,
) -> CapabilityCheck {
    if let Some((first, second)) = deep_cache_opt {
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
                *failed_requests += 1;
                CapabilityCheck {
                    status: "error".into(),
                    detail: format!(
                        "长文缓存探针失败：{}",
                        e.chars().take(90).collect::<String>()
                    ),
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
    }
}

#[allow(clippy::too_many_arguments)]
fn score_and_classify(
    data_dir: &Path,
    baseline_id: Option<&str>,
    target: ProbeTarget,
    hi_res: &SingleCallOutcome,
    rounds: ProbeRoundsRaw,
    mut meta: ProbeMetaAccumulator,
    total_requests: u32,
    probe_started: Instant,
) -> FingerprintReport {
    let mut failed_requests: u32 = 0;
    let hi_prompt_tokens = hi_res.prompt_tokens;
    let prompt_injection_suspected = is_prompt_injection_suspected(hi_prompt_tokens);

    let got_streaming_ttft = rounds.stream_ttft_opt.is_some();
    let ttft_ms = rounds.stream_ttft_opt.unwrap_or(hi_res.latency_ms);

    let calibration_prompt_tokens = match rounds.cal_res {
        Ok(o) => {
            meta.record(&o);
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

    let tool_check = evaluate_tool_check(rounds.tool_res, &mut meta, &mut failed_requests);
    let thinking_check = evaluate_thinking_check(
        rounds.thinking_res_opt,
        target.protocol,
        &mut meta,
        &mut failed_requests,
    );
    let mut behavioral =
        aggregate_behavioral_cells(rounds.behav_results, &mut meta, &mut failed_requests);

    let (channel_hint, is_relay_suspected) =
        classify_channel_headers(&target.base_url, &meta.observed_headers);
    let prompt_cache = evaluate_prompt_cache_check(
        rounds.deep_cache_opt,
        meta.has_cache_usage,
        &mut failed_requests,
    );

    let model_echo_match = models_match_lenient(&target.model, meta.returned_model.as_deref());
    let avg_latency_ms = if meta.latencies.is_empty() {
        ttft_ms
    } else {
        meta.latencies.iter().sum::<u64>() / meta.latencies.len() as u64
    };
    let tok_per_sec = if meta.speed_samples.is_empty() {
        None
    } else {
        let avg = meta.speed_samples.iter().sum::<f64>() / meta.speed_samples.len() as f64;
        Some((avg * 10.0).round() / 10.0)
    };

    let digest =
        compute_report_digest(meta.returned_model.as_deref(), pure_delta_tokens, &behavioral);

    // Compare with explicit baseline_id or auto-matched local baseline for same claimed model
    let all_baselines = load_baselines(data_dir);
    let target_baseline = baseline_id
        .filter(|s| !s.trim().is_empty())
        .and_then(|id| all_baselines.iter().find(|b| b.id == id))
        .or_else(|| {
            all_baselines
                .iter()
                .find(|b| models_match_lenient(&b.claimed_model, Some(&target.model)))
        });

    let comparison = target_baseline.map(|b| {
        compare_against_baseline_with_probe_status(
            b,
            meta.returned_model.as_deref(),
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
    if let Some(ref note) = target.auto_resolved_note {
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
            target.model,
            meta.returned_model.as_deref().unwrap_or("未知")
        ));
    } else if let Some(ref rm) = meta.returned_model {
        findings.push(format!("模型回显正常：实际返回 `{}`。", rm));
    }
    if let Some(ref sf) = meta.system_fingerprint {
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
                meta.returned_model.as_deref().unwrap_or("未知"),
                target.model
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
            "verified" => format!(
                "验血通过：与基线「{}」高度一致（相似度 {}%）",
                cmp.baseline_name, cmp.similarity_pct
            ),
            "drift" => format!(
                "发现轻微漂移：与基线「{}」相似度 {}%，建议关注",
                cmp.baseline_name, cmp.similarity_pct
            ),
            _ => format!(
                "疑似套壳或大幅降智：与基线「{}」仅 {}% 吻合",
                cmp.baseline_name, cmp.similarity_pct
            ),
        };
        let score = cmp.similarity_pct;
        (cmp.verdict.clone(), score, h)
    } else if tool_check.status == "degraded_text"
        || tool_check.status == "stripped"
        || thinking_check.status == "stripped"
    {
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
            format!(
                "模型体检完成（{}），各项协议与能力正常——可一键存为本机标准基线",
                digest
            ),
        )
    };

    let metadata = MetadataForensics {
        requested_model: target.model,
        returned_model: meta.returned_model,
        model_echo_match,
        system_fingerprint: meta.system_fingerprint,
        response_id: meta.response_id,
        channel_hint,
        is_relay_suspected,
        ttft_ms,
        avg_latency_ms,
        tok_per_sec,
        has_cache_usage: meta.has_cache_usage,
        has_reasoning_usage: meta.has_reasoning_usage,
        headers_observed: meta.observed_headers,
        prompt_injection_suspected,
        auto_resolved_model: target.auto_resolved_model,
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
        target.mode_label,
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

    FingerprintReport {
        digest,
        probed_at_ms: now_unix_ms(),
        protocol: target.protocol.to_string(),
        host_hint: target.host_hint,
        mode: target.mode_label.to_string(),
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
    }
}

pub async fn run_fingerprint_probe(
    data_dir: &Path,
    req: FingerprintProbeRequest,
) -> Result<FingerprintReport, AppError> {
    let probe_started = Instant::now();
    let mut target = resolve_probe_target(&req).await?;
    let mut total_requests: u32 = 0;
    let hi_res = run_initial_hi_probe(&mut target, &req, &mut total_requests).await?;

    let mut meta = ProbeMetaAccumulator::default();
    meta.record(&hi_res);

    let plan = prepare_probe_prompts(
        target.protocol,
        &target.model,
        target.deep,
        target.samples_per_cell,
    );
    total_requests += plan.planned_requests;

    let rounds = execute_probe_rounds(&target, &plan).await;
    Ok(score_and_classify(
        data_dir,
        req.baseline_id.as_deref(),
        target,
        &hi_res,
        rounds,
        meta,
        total_requests,
        probe_started,
    ))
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

#[cfg(test)]
#[path = "probe_tests.rs"]
mod probe_parse_tests;
