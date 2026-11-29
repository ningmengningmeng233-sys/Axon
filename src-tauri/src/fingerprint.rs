use crate::config::atomic_write_bytes;
use crate::monitor::zcode_discovery::discover_zcode_connection;
use crate::AppError;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CALIBRATION_TEXT: &str =
    "智枢LingoHub#2026: αβγ ∑(x²) -> [\"hello_world\", 3.14159] 🚀✨";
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
}

#[derive(Debug, Clone)]
struct ResolvedEndpointSecret {
    info: DiscoveredEndpoint,
    raw_key: String,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenizerFingerprint {
    pub hi_prompt_tokens: Option<u64>,
    pub calibration_prompt_tokens: Option<u64>,
    pub pure_delta_tokens: Option<i64>,
    pub family_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityCheck {
    pub status: String, // "pass" | "verified_signed" | "present_unsigned" | "degraded_text" | "stripped" | "not_applicable" | "error"
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityForensics {
    pub tool_use: CapabilityCheck,
    pub thinking: CapabilityCheck,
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

fn push_unique_endpoint(list: &mut Vec<ResolvedEndpointSecret>, item: ResolvedEndpointSecret) {
    let norm_url = item.info.base_url.trim_end_matches('/').to_ascii_lowercase();
    if list.iter().any(|e| {
        e.info.id == item.info.id
            || (e.info.protocol == item.info.protocol
                && e.info.base_url.trim_end_matches('/').to_ascii_lowercase() == norm_url
                && e.info.model_hint.eq_ignore_ascii_case(&item.info.model_hint))
    }) {
        return;
    }
    list.push(item);
}

fn discover_endpoints_internal() -> Vec<ResolvedEndpointSecret> {
    let mut out = Vec::new();
    let home = dirs::home_dir();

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
                let key = env_obj
                    .and_then(|e| {
                        e.get("ANTHROPIC_AUTH_TOKEN")
                            .or_else(|| e.get("ANTHROPIC_API_KEY"))
                    })
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let model = v
                    .get("model")
                    .and_then(|s| s.as_str())
                    .or_else(|| {
                        env_obj
                            .and_then(|e| e.get("ANTHROPIC_MODEL"))
                            .and_then(|s| s.as_str())
                    })
                    .unwrap_or("claude-sonnet-4-5")
                    .trim()
                    .to_string();
                if !key.is_empty() || base_url != "https://api.anthropic.com" {
                    push_unique_endpoint(
                        &mut out,
                        ResolvedEndpointSecret {
                            info: DiscoveredEndpoint {
                                id: "local-claude-code".into(),
                                label: format!("Claude Code ({})", extract_host_hint(&base_url)),
                                protocol: "anthropic".into(),
                                base_url,
                                model_hint: model,
                                has_key: !key.is_empty(),
                                key_masked: mask_secret(&key),
                                source_label: "Claude Code 本机配置".into(),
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
            let mut model = "gpt-5.4".to_string();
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
                    } else if let Some(rest) = l.strip_prefix("model ")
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
                push_unique_endpoint(
                    &mut out,
                    ResolvedEndpointSecret {
                        info: DiscoveredEndpoint {
                            id: "local-codex".into(),
                            label: format!("Codex ({})", extract_host_hint(&base_url)),
                            protocol: "openai".into(),
                            base_url,
                            model_hint: model,
                            has_key: !key.is_empty(),
                            key_masked: mask_secret(&key),
                            source_label: "Codex 本机配置".into(),
                        },
                        raw_key: key,
                    },
                );
            }
        }
    }

    // 3. ZCode local connection discovery (reusing existing zcode_discovery)
    let zc = discover_zcode_connection();
    if let Some(token) = zc.credential_token.filter(|s| !s.trim().is_empty()) {
        let z_url = if zc.family.eq_ignore_ascii_case("bigmodel") {
            "https://open.bigmodel.cn/api/paas/v4".to_string()
        } else {
            "https://api.z.ai/api/paas/v4".to_string()
        };
        push_unique_endpoint(
            &mut out,
            ResolvedEndpointSecret {
                info: DiscoveredEndpoint {
                    id: "local-zcode".into(),
                    label: format!("ZCode 智谱通道 ({})", extract_host_hint(&z_url)),
                    protocol: "openai".into(),
                    base_url: z_url,
                    model_hint: "glm-5".into(),
                    has_key: true,
                    key_masked: mask_secret(&token),
                    source_label: "ZCode 本地凭据".into(),
                },
                raw_key: token,
            },
        );
    }

    // 4. Environment variables (OPENAI_API_KEY / ANTHROPIC_API_KEY / GEMINI_API_KEY)
    if let Ok(key) = std::env::var("OPENAI_API_KEY") {
        if !key.trim().is_empty() {
            let base = std::env::var("OPENAI_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.openai.com/v1".into());
            push_unique_endpoint(
                &mut out,
                ResolvedEndpointSecret {
                    info: DiscoveredEndpoint {
                        id: "env-openai".into(),
                        label: format!("环境变量 OpenAI ({})", extract_host_hint(&base)),
                        protocol: "openai".into(),
                        base_url: base,
                        model_hint: "gpt-4o".into(),
                        has_key: true,
                        key_masked: mask_secret(&key),
                        source_label: "系统环境变量".into(),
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
            push_unique_endpoint(
                &mut out,
                ResolvedEndpointSecret {
                    info: DiscoveredEndpoint {
                        id: "env-anthropic".into(),
                        label: format!("环境变量 Claude ({})", extract_host_hint(&base)),
                        protocol: "anthropic".into(),
                        base_url: base,
                        model_hint: "claude-sonnet-4-5".into(),
                        has_key: true,
                        key_masked: mask_secret(&key),
                        source_label: "系统环境变量".into(),
                    },
                    raw_key: key.trim().to_string(),
                },
            );
        }
    }
    if let Ok(key) = std::env::var("GEMINI_API_KEY") {
        if !key.trim().is_empty() {
            let base = std::env::var("GEMINI_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://generativelanguage.googleapis.com".into());
            push_unique_endpoint(
                &mut out,
                ResolvedEndpointSecret {
                    info: DiscoveredEndpoint {
                        id: "env-gemini".into(),
                        label: format!("环境变量 Gemini ({})", extract_host_hint(&base)),
                        protocol: "gemini".into(),
                        base_url: base,
                        model_hint: "gemini-2.5-pro".into(),
                        has_key: true,
                        key_masked: mask_secret(&key),
                        source_label: "系统环境变量".into(),
                    },
                    raw_key: key.trim().to_string(),
                },
            );
        }
    }

    // 5. Built-in local engine presets (Ollama & LM Studio)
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
            },
            raw_key: "ollama".into(),
        },
    );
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
            },
            raw_key: "lm-studio".into(),
        },
    );

    out
}

pub fn discover_local_endpoints() -> Vec<DiscoveredEndpoint> {
    discover_endpoints_internal()
        .into_iter()
        .map(|e| e.info)
        .collect()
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
        None => "接口未返回 prompt_tokens（无法计算分词器指纹）".to_string(),
        Some(d) if d <= 20 => format!("纯校准增量 {} tokens（紧凑多语种高压缩词表，常见于 Qwen / DeepSeek / o200k）", d),
        Some(d) if d <= 28 => format!("纯校准增量 {} tokens（主流新一代多语种 BPE，常见于 GPT-4o/5 o200k / Gemini / DeepSeek）", d),
        Some(d) if d <= 36 => format!("纯校准增量 {} tokens（标准 BPE 词表，常见于 Claude / cl100k）", d),
        Some(d) => format!("纯校准增量 {} tokens（偏细粒度分词，常见于老一代 BPE 或字符级切分）", d),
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
    let base = base_url.trim().trim_end_matches('/');
    let started = Instant::now();

    let (url, body, mut req_builder) = match protocol {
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
                "max_tokens": if with_thinking { max_tokens.max(1200) } else { max_tokens.max(16) },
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
            let mut gen_cfg = json!({ "maxOutputTokens": max_tokens.max(16) });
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
            } else if base.ends_with("/v1") {
                format!("{}/chat/completions", base)
            } else {
                format!("{}/v1/chat/completions", base)
            };
            let mut payload = json!({
                "model": model,
                "messages": [{ "role": "user", "content": prompt }],
                "max_tokens": max_tokens.max(12)
            });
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
    };

    req_builder = req_builder.json(&body);
    let resp = req_builder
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

    if !status.is_success() {
        let preview: String = raw_body.chars().take(180).collect();
        return Err(format!("HTTP {} — {}", status.as_u16(), preview));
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

fn models_match_lenient(requested: &str, returned: Option<&str>) -> bool {
    let Some(ret) = returned else {
        return true;
    };
    let req_n = requested.trim().to_ascii_lowercase();
    let ret_n = ret.trim().to_ascii_lowercase();
    if req_n == ret_n || ret_n.starts_with(&req_n) || req_n.starts_with(&ret_n) {
        return true;
    }
    // Strip provider prefix (e.g. "anthropic/claude-sonnet-4-5" vs "claude-sonnet-4-5-20250929")
    let req_base = req_n.rsplit('/').next().unwrap_or(&req_n);
    let ret_base = ret_n.rsplit('/').next().unwrap_or(&ret_n);
    req_base == ret_base || ret_base.starts_with(req_base) || req_base.starts_with(ret_base)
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
    let mut jsds = Vec::new();
    for cell in behavioral.iter_mut() {
        if let Some(ref_cell) = baseline.behavioral.iter().find(|c| c.cell_id == cell.cell_id) {
            let d = jensen_shannon_divergence(&cell.counts, &ref_cell.counts);
            let rounded = (d * 1000.0).round() / 1000.0;
            cell.jsd_vs_baseline = Some(rounded);
            jsds.push(d);
        }
    }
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
                "与基线「{}」高度吻合（D_JS={:.3}，相似度 {}%），分词器与单 Token 行为分布一致。",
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

pub async fn run_fingerprint_probe(
    data_dir: &Path,
    req: FingerprintProbeRequest,
) -> Result<FingerprintReport, AppError> {
    let protocol = match req.protocol.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "claude" => "anthropic",
        "gemini" | "google" => "gemini",
        _ => "openai",
    };
    let model = req.model.trim().to_string();
    if model.is_empty() {
        return Err(AppError::Config("请先填写要验货的模型名称".into()));
    }

    // Resolve API key: explicit user input takes priority; otherwise securely resolve from discovered local endpoint_id in memory
    let mut base_url = req.base_url.trim().to_string();
    let mut resolved_key = req.api_key.clone().unwrap_or_default().trim().to_string();
    if let Some(ref eid) = req.endpoint_id {
        if let Some(found) = discover_endpoints_internal()
            .into_iter()
            .find(|e| e.info.id == *eid)
        {
            if base_url.is_empty() {
                base_url = found.info.base_url;
            }
            if resolved_key.is_empty() {
                resolved_key = found.raw_key;
            }
        }
    }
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
    let samples_per_cell: u32 = if deep { 6 } else { 2 };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(24))
        .user_agent("LingoHub-Fingerprint/2.0")
        .build()
        .map_err(|e| AppError::Io(format!("构建 HTTP 客户端失败: {}", e)))?;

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
        if o.cache_read_tokens.is_some() {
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
    let hi_res = send_llm_probe(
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
    .await
    .map_err(|e| AppError::Io(format!("连通性探针失败：{}", e)))?;
    let ttft_ms = hi_res.latency_ms;
    let hi_prompt_tokens = hi_res.prompt_tokens;
    record_meta(&hi_res);

    // Layer 2b: Multi-script Tokenizer Calibration probe
    total_requests += 1;
    let cal_res = send_llm_probe(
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
    .await;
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

    // Layer 3a: Native Tool Use probe
    total_requests += 1;
    let tool_check = match send_llm_probe(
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
    {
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

    // Layer 3b: Thinking / Reasoning Signature probe (for Anthropic or reasoning-class models)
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

    let thinking_check = if expect_thinking {
        total_requests += 1;
        match send_llm_probe(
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
        .await
        {
            Ok(o) => {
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
            Err(_) => {
                failed_requests += 1;
                CapabilityCheck {
                    status: "not_applicable".into(),
                    detail: "当前模型或中转通道不支持显式开启思考签名参数".into(),
                }
            }
        }
    } else {
        CapabilityCheck {
            status: "not_applicable".into(),
            detail: "标准对话模型（非显式思考模式）".into(),
        }
    };

    // Layer 4: Single-Token Behavioral Distribution probes (bounded concurrency 4)
    let probe_cells: [(&str, &str, &str); 3] = [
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
    ];

    let mut jobs: Vec<(&'static str, &'static str)> = Vec::new();
    for (cid, _, prompt) in &probe_cells {
        for _ in 0..samples_per_cell {
            jobs.push((*cid, *prompt));
        }
    }
    total_requests += jobs.len() as u32;

    let proto_owned = protocol.to_string();
    let base_owned = base_url.clone();
    let key_owned = resolved_key.clone();
    let model_owned = model.clone();

    let sem = Arc::new(tokio::sync::Semaphore::new(4));
    let mut join_set = tokio::task::JoinSet::new();
    for (cid, prompt) in jobs {
        let sem_c = Arc::clone(&sem);
        let c = client.clone();
        let p = proto_owned.clone();
        let b = base_owned.clone();
        let k = key_owned.clone();
        let m = model_owned.clone();
        join_set.spawn(async move {
            let _permit = sem_c.acquire_owned().await;
            let res = send_llm_probe(&c, &p, &b, &k, &m, prompt, 12, Some(1.0), false, false).await;
            (cid, res)
        });
    }
    let mut results: Vec<(&'static str, Result<SingleCallOutcome, String>)> = Vec::new();
    while let Some(joined) = join_set.join_next().await {
        if let Ok(item) = joined {
            results.push(item);
        }
    }

    let mut cell_maps: BTreeMap<&'static str, BTreeMap<String, u32>> = BTreeMap::new();
    for (cid, res) in results {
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

    let mut behavioral: Vec<BehavioralCellResult> = probe_cells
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

    let comparison = target_baseline
        .map(|b| compare_against_baseline(b, returned_model.as_deref(), pure_delta_tokens, &mut behavioral));

    let mut findings: Vec<String> = Vec::new();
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
        findings.push(format!("响应携带系统指纹 `{}`。", sf));
    }
    findings.push(format!("通道研判：{}（首包延迟 {} ms）。", channel_hint, ttft_ms));
    findings.push(infer_tokenizer_family_hint(pure_delta_tokens));
    findings.push(format!("工具调用探针：{}", tool_check.detail));
    if thinking_check.status != "not_applicable" {
        findings.push(format!("思维链签名探针：{}", thinking_check.detail));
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
    } else if let Some(ref cmp) = comparison {
        let h = match cmp.verdict.as_str() {
            "verified" => format!("验血通过：与基线「{}」高度一致（相似度 {}%）", cmp.baseline_name, cmp.similarity_pct),
            "drift" => format!("发现轻微漂移：与基线「{}」相似度 {}%，建议关注", cmp.baseline_name, cmp.similarity_pct),
            _ => format!("疑似套壳或大幅降智：与基线「{}」仅 {}% 吻合", cmp.baseline_name, cmp.similarity_pct),
        };
        (cmp.verdict.clone(), cmp.similarity_pct, h)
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
            format!("指纹采集完成（{}），各项协议与能力正常——可一键存为本机标准基线", digest),
        )
    };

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
        metadata: MetadataForensics {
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
        },
        tokenizer: TokenizerFingerprint {
            hi_prompt_tokens,
            calibration_prompt_tokens,
            pure_delta_tokens,
            family_hint: infer_tokenizer_family_hint(pure_delta_tokens),
        },
        capabilities: CapabilityForensics {
            tool_use: tool_check,
            thinking: thinking_check,
        },
        behavioral,
        comparison,
    })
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
            },
            behavioral: vec![],
            comparison: None,
        };
        let saved = save_baseline(&dir, "官方 GPT-5.4".into(), &dummy).unwrap();
        assert_eq!(load_baselines(&dir).len(), 1);
        let after_del = delete_baseline(&dir, &saved.id).unwrap();
        assert!(after_del.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
