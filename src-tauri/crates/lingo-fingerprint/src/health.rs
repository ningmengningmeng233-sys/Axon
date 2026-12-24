use crate::discovery::discover_endpoints_internal;
use crate::probe::build_probe_client_with_proxy;
use crate::{
    build_protocol_endpoint, build_protocol_post, fp_bearer, fp_req_err, has_api_version_suffix,
    normalize_url_key, now_unix_ms, parse_models_response, should_inject_saved_relay_key,
    sort_models_priority, url_port, DiscoveredEndpoint, EndpointHealthResult,
    EndpointModelsRequest, EndpointModelsResponse, ResolvedEndpointSecret,
};
use lingo_core::{atomic_write_bytes, AppError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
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
    let Ok(v) = serde_json::from_slice::<Value>(body.as_bytes()) else {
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
    if let Ok(bytes) = serde_json::to_vec(cache) {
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
    let Ok(v) = serde_json::from_slice::<Value>(body.as_bytes()) else {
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
    let parsed: Option<Value> = serde_json::from_slice(body.as_bytes()).ok();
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
                Some(lingo_core::redact::redact_sensitive_text(&format!(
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
    let url = build_protocol_endpoint(protocol, base, model, false);
    let mut builder = build_protocol_post(client, protocol, &url, api_key, false);
    if protocol == "anthropic" {
        builder = builder.header("User-Agent", "claude-cli/2.1.0");
    }
    let payload = if protocol == "gemini" {
        json!({
            "contents": [{ "role": "user", "parts": [{ "text": "1" }] }],
            "generationConfig": { "maxOutputTokens": 1 }
        })
    } else {
        json!({
            "model": model,
            "max_tokens": 1,
            "messages": [{ "role": "user", "content": "1" }]
        })
    };
    let resp = lingo_core::crypto_util::send_json_bytes(
        builder,
        serde_json::to_vec(&payload).unwrap_or_default(),
    )
    .await
    .map_err(|e| fp_req_err(Some(&url), &e))?;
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
    check_endpoints_health_with_proxy(data_dir, force, &lingo_core::ProxyMode::Auto).await
}

pub async fn check_endpoints_health_with_proxy(
    data_dir: Option<&Path>,
    force: bool,
    proxy_mode: &lingo_core::ProxyMode,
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
pub(crate) fn models_endpoint_url(protocol: &str, base_url: &str) -> String {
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
            b = fp_bearer(b, api_key);
        }
    }
    b
}

pub fn clean_relay_base_url(raw: &str) -> String {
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

pub(crate) fn infer_protocol_candidates(protocol: &str, base_url: &str, api_key: &str, model: &str) -> Vec<&'static str> {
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
    list_endpoint_models_with_proxy(req, &lingo_core::ProxyMode::Auto).await
}

pub async fn list_endpoint_models_with_proxy(
    req: EndpointModelsRequest,
    proxy_mode: &lingo_core::ProxyMode,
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
                                lingo_core::redact::redact_sensitive_text(&format!(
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
