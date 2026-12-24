use crate::config::StoredLimitCredential;
use crate::log_vault::LogVault;
use crate::monitor::{LimitProviderStatus, LimitWindowItem};
use futures_util::future::join_all;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LIMIT_TIMEOUT: Duration = Duration::from_secs(10);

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

pub fn default_unconfigured_limits() -> Vec<LimitProviderStatus> {
    PROVIDERS.iter().map(|p| unconfigured(p.id, p.label)).collect()
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn now_unix_secs() -> i64 {
    (now_unix_ms() / 1000) as i64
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

fn is_loopback_host(host: &str) -> bool {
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

fn is_loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|parsed| parsed.host_str().map(is_loopback_host))
        .unwrap_or(false)
}

fn build_http_client_with_timeouts(
    proxy_url: Option<&str>,
    connect_timeout: Duration,
    total_timeout: Duration,
) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(total_timeout)
        .no_proxy();
    if let Some(p) = proxy_url.filter(|s| !s.trim().is_empty()) {
        if let Ok(px) = reqwest::Proxy::all(p) {
            let px = px.no_proxy(reqwest::NoProxy::from_string("127.0.0.1,localhost,::1"));
            builder = builder.proxy(px);
        }
    }
    builder
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn build_http_client(proxy_url: Option<&str>) -> reqwest::Client {
    build_http_client_with_timeouts(proxy_url, Duration::from_secs(6), LIMIT_TIMEOUT)
}

fn build_short_http_client(proxy_url: Option<&str>) -> reqwest::Client {
    build_http_client_with_timeouts(proxy_url, Duration::from_secs(2), Duration::from_secs(3))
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

fn should_retry_direct_for_provider(
    id: &str,
    has_proxy: bool,
    fresh_status: &str,
    stored: &HashMap<String, StoredLimitCredential>,
) -> bool {
    if !has_proxy || fresh_status != "error" {
        return false;
    }
    if id == "antigravity" {
        return false;
    }
    if id == "ollama" {
        let has_cloud_cookie = resolve_stored_or_env(
            "ollama",
            &["OLLAMA_COOKIE", "TOKEN_MONITOR_OLLAMA_COOKIE"],
            stored,
        )
        .map(|(_, base, _)| !base.as_deref().is_some_and(is_loopback_url))
        .unwrap_or(false);
        if !has_cloud_cookie {
            return false;
        }
    }
    if stored
        .get(id)
        .and_then(|c| c.base_url.as_deref())
        .is_some_and(is_loopback_url)
    {
        return false;
    }
    true
}

pub async fn refresh_all_limits_with_options(
    stored: &HashMap<String, StoredLimitCredential>,
    previous: &[LimitProviderStatus],
    target_provider: Option<&str>,
    enabled_providers: &[String],
    proxy_mode: &crate::config::ProxyMode,
    allow_cred_scan: bool,
) -> Vec<LimitProviderStatus> {
    let pm = proxy_mode.clone();
    let proxy_url = tokio::task::spawn_blocking(move || {
        crate::tunnel::net_diag::resolve_proxy_url(&pm)
    })
    .await
    .ok()
    .flatten();
    let client = build_http_client(proxy_url.as_deref());
    let direct_client = build_http_client(None);
    let short_client = build_short_http_client(proxy_url.as_deref());
    let short_direct_client = build_short_http_client(None);
    let has_proxy = proxy_url.is_some();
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
        let cli = client.clone();
        let d_cli = direct_client.clone();
        let s_cli = short_client.clone();
        let s_d_cli = short_direct_client.clone();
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
            let mut fresh = probe_single_provider(&cli, &s_cli, id, label, &stored_clone).await;
            if should_retry_direct_for_provider(id, has_proxy, &fresh.status, &stored_clone) {
                let direct_retry =
                    probe_single_provider(&d_cli, &s_d_cli, id, label, &stored_clone).await;
                if direct_retry.status != "error" {
                    fresh = direct_retry;
                }
            }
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
        let dsh_eps =
            tokio::task::spawn_blocking(crate::fingerprint::discover_dsh_endpoints_for_limits)
                .await
                .unwrap_or_default();
        let mut dsh_tasks = Vec::new();
        for ep in dsh_eps {
            let info = ep.info();
            if info.id == "dsh-agy-link" {
                continue;
            }
            if let Some(t) = targeted {
                if info.id != t {
                    continue;
                }
            } else if !enabled_set.is_empty()
                && !enabled_set.contains(&info.id.to_ascii_lowercase())
                && !enabled_set.contains("dsh")
            {
                continue;
            }
            let host = extract_host_from_url(&info.base_url);
            let raw_key = ep.raw_key().trim().to_string();
            if !raw_key.is_empty() && !host.is_empty() {
                if !seen_host_keys.insert((host.clone(), key_fingerprint(&raw_key))) {
                    continue;
                }
            }
            let cli = client.clone();
            let d_cli = direct_client.clone();
            let s_cli = short_client.clone();
            let s_d_cli = short_direct_client.clone();
            let prev_opt = prev_map.get(info.id.as_str()).copied().cloned();
            let id = info.id.clone();
            let label = info.label.clone();
            let base_url = info.base_url.clone();
            let is_local = info.is_local;
            let has_key = info.has_key;
            dsh_tasks.push(async move {
                let mut fresh = probe_dsh_endpoint(
                    &cli, &s_cli, &id, &label, &base_url, is_local, has_key, &raw_key,
                )
                .await;
                if has_proxy && !is_local && !is_loopback_url(&base_url) && fresh.status == "error"
                {
                    let direct_retry = probe_dsh_endpoint(
                        &d_cli, &s_d_cli, &id, &label, &base_url, is_local, has_key, &raw_key,
                    )
                    .await;
                    if direct_retry.status != "error" {
                        fresh = direct_retry;
                    }
                }
                fallback_with_cache(fresh, prev_opt.as_ref())
            });
        }
        join_all(dsh_tasks).await
    };

    let (mut results, dsh_results) = tokio::join!(join_all(tasks), dsh_fut);
    results.extend(dsh_results);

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
        "claude" => Box::pin(probe_claude(client, stored)),
        "codex" => Box::pin(probe_codex(client, stored)),
        "antigravity" => Box::pin(probe_antigravity()),
        "cursor" => Box::pin(probe_cursor(client, stored)),
        "copilot" => Box::pin(probe_copilot(client, stored)),
        "deepseek" => Box::pin(probe_deepseek(client, stored)),
        "minimax" => Box::pin(probe_minimax(client, stored)),
        "kimi" => Box::pin(probe_kimi(client, stored)),
        "zai" => Box::pin(probe_zai(client, stored)),
        "openrouter" => Box::pin(probe_openrouter(client, stored)),
        "ollama" => Box::pin(probe_ollama(client, stored)),
        "thirdparty" => Box::pin(probe_thirdparty(short_client, stored)),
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
fn bearer_get(client: &reqwest::Client, url: &str, key: &str) -> reqwest::RequestBuilder {
    client
        .get(url)
        .header("Authorization", format!("Bearer {}", key))
        .header("Accept", "application/json")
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

fn friendly_reqwest_error(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "请求超时，请检查当前网络或代理连接"
    } else if e.is_connect() {
        "无法连接到目标服务器，请检查网络或代理设置"
    } else if e.is_decode() || e.is_body() {
        "读取服务器返回数据时中断或格式异常"
    } else if e.is_request() {
        "构造网络请求失败，请检查接口地址配置"
    } else {
        "网络通信异常，请稍后重试"
    }
}

fn friendly_parse_error_hint(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("timeout") || lower.contains("timed out") {
        "读取响应超时，请稍后重试"
    } else if lower.contains("eof") || lower.contains("empty") {
        "服务器返回空内容或连接提前断开"
    } else {
        "服务器返回数据格式非预期，暂无法解析余额"
    }
}

#[inline(never)]
async fn fetch_limit_response(
    req: reqwest::RequestBuilder,
    id: &str,
    label: &str,
    source: &str,
    net_hint: &str,
    status_hint: &str,
) -> Result<reqwest::Response, LimitProviderStatus> {
    let resp = req.send().await.map_err(|e| {
        error_status(
            id,
            label,
            source.to_string(),
            format!("{}（{}）", net_hint, friendly_reqwest_error(&e)),
        )
    })?;
    if !resp.status().is_success() {
        return Err(error_status(
            id,
            label,
            source.to_string(),
            format!("{}（接口返回状态码 {}）", status_hint, resp.status().as_u16()),
        ));
    }
    Ok(resp)
}

#[inline(never)]
async fn fetch_limit_json(
    req: reqwest::RequestBuilder,
    id: &str,
    label: &str,
    source: &str,
    net_hint: &str,
    status_hint: &str,
) -> Result<Value, LimitProviderStatus> {
    let resp = fetch_limit_response(req, id, label, source, net_hint, status_hint).await?;
    crate::crypto_util::read_json_value(resp).await.map_err(|e| {
        error_status(
            id,
            label,
            source.to_string(),
            format!("暂时无法读取余额结果（{}）", friendly_parse_error_hint(&e)),
        )
    })
}

async fn probe_claude(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let mut token_opt: Option<(String, Option<String>, String)> =
        resolve_stored_or_env("claude", &["CLAUDE_CODE_OAUTH_TOKEN"], stored);
    let mut plan_hint: Option<String> = None;

    if token_opt.is_none() {
        let cred_path = env_nonempty(&["CLAUDE_CONFIG_DIR"])
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
            .map(|d| d.join(".credentials.json"));
        if let Some(path) = cred_path.filter(|p| p.is_file()) {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(json) = serde_json::from_slice::<Value>(raw.as_bytes()) {
                    let oauth = json
                        .get("claudeAiOauth")
                        .or_else(|| json.get("oauth"))
                        .unwrap_or(&json);
                    if let Some(tok) = oauth.get("accessToken").and_then(|v| v.as_str()) {
                        if !tok.trim().is_empty() {
                            plan_hint = oauth
                                .get("subscriptionType")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            token_opt = Some((tok.trim().to_string(), None, "local_auto".into()));
                        }
                    }
                }
            }
        }
    }

    let Some((token, _, source)) = token_opt else {
        return unconfigured("claude", "Claude Code");
    };

    let req = client
        .get("https://api.anthropic.com/api/oauth/usage?cedar_ember=1")
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {}", token))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", "claude-cli/2.1.280 (external, cli)");
    let body = match fetch_limit_json(
        req,
        "claude",
        "Claude Code",
        &source,
        "查询余额失败，请检查网络或重新登录",
        "查询余额失败，请检查登录状态",
    )
    .await
    {
        Ok(v) => v,
        Err(st) => return st,
    };

    let mut windows = Vec::new();
    if let Some(five) = body.get("five_hour").or_else(|| body.get("fiveHour")) {
        if let Some(u) = num_f64(
            five.get("utilization")
                .or_else(|| five.get("usedPercent"))
                .or_else(|| five.get("used_percent")),
        ) {
            let reset = parse_timestamp_to_unix_secs(
                five.get("resets_at").or_else(|| five.get("resetsAt")),
            );
            windows.push(make_window("5h 窗口", u, reset, Some(5 * 3600), None));
        }
    }
    if let Some(seven) = body.get("seven_day").or_else(|| body.get("sevenDay")) {
        if let Some(u) = num_f64(
            seven
                .get("utilization")
                .or_else(|| seven.get("usedPercent"))
                .or_else(|| seven.get("used_percent")),
        ) {
            let reset = parse_timestamp_to_unix_secs(
                seven.get("resets_at").or_else(|| seven.get("resetsAt")),
            );
            windows.push(make_window("周额度", u, reset, Some(7 * 86400), None));
        }
    }

    finish_status("claude", "Claude Code", source, "subscription", plan_hint, windows, "未返回可用额度窗口", None, None, None)
}

async fn probe_codex(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let mut access_token: Option<String> = None;
    let mut account_id: Option<String> = None;
    let mut source = "none".to_string();

    if let Some((sec, _, src)) = resolve_stored_or_env("codex", &[], stored) {
        access_token = Some(sec);
        source = src;
    }

    let codex_home = env_nonempty(&["CODEX_HOME"])
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".codex")));

    if access_token.is_none() {
        if let Some(auth_path) = codex_home.as_ref().map(|d| d.join("auth.json")).filter(|p| p.is_file()) {
            if let Ok(raw) = fs::read_to_string(&auth_path) {
                if let Ok(json) = serde_json::from_slice::<Value>(raw.as_bytes()) {
                    let tokens = json.get("tokens").unwrap_or(&json);
                    if let Some(tok) = tokens
                        .get("access_token")
                        .or_else(|| json.get("access_token"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        access_token = Some(tok.to_string());
                        account_id = tokens
                            .get("account_id")
                            .or_else(|| json.get("account_id"))
                            .and_then(|v| v.as_str())
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                        source = "local_auto".into();
                    }
                }
            }
        }
    }

    let Some(token) = access_token else {
        return unconfigured("codex", "Codex");
    };

    let mut base_url = "https://chatgpt.com/backend-api".to_string();
    if let Some(cfg_path) = codex_home.as_ref().map(|d| d.join("config.toml")).filter(|p| p.is_file()) {
        if let Ok(raw) = fs::read_to_string(&cfg_path) {
            for line in raw.lines() {
                let clean = line.split('#').next().unwrap_or("").trim();
                if let Some(rest) = clean.strip_prefix("chatgpt_base_url") {
                    if let Some(eq) = rest.split_once('=') {
                        let candidate = eq.1.trim().trim_matches(['"', '\'']).trim_end_matches('/');
                        if !candidate.is_empty() {
                            base_url = if candidate.ends_with("chatgpt.com") {
                                format!("{}/backend-api", candidate)
                            } else {
                                candidate.to_string()
                            };
                        }
                    }
                }
            }
        }
    }

    let usage_path = if base_url.contains("/backend-api") {
        "/wham/usage"
    } else {
        "/api/codex/usage"
    };
    let mut req = client
        .get(format!("{}{}", base_url, usage_path))
        .header("Authorization", format!("Bearer {}", token))
        .header("Accept", "application/json")
        .header("User-Agent", "LingoHub/2.0");
    if let Some(ref acct) = account_id {
        req = req.header("chatgpt-account-id", acct);
    }

    let body = match fetch_limit_json(
        req,
        "codex",
        "Codex",
        &source,
        "查询余额失败，请检查网络或重新登录",
        "查询余额失败，请检查登录状态",
    )
    .await
    {
        Ok(v) => v,
        Err(st) => return st,
    };

    let plan = body
        .get("plan_type")
        .or_else(|| body.get("planType"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let rl = body
        .get("rate_limit")
        .or_else(|| body.get("rateLimit"))
        .or_else(|| body.get("rate_limits"))
        .or_else(|| body.get("rateLimits"));

    let mut windows = Vec::new();
    if let Some(rl_obj) = rl {
        for (keys, default_lbl, default_span) in [
            (&["primary_window", "primaryWindow", "primary"][..], "5h 窗口", 5 * 3600),
            (&["secondary_window", "secondaryWindow", "secondary"][..], "周额度", 7 * 86400),
        ] {
            if let Some(w) = keys.iter().find_map(|k| rl_obj.get(*k)) {
                if let Some(used) = num_f64(w.get("used_percent").or_else(|| w.get("usedPercent"))) {
                    let reset = parse_timestamp_to_unix_secs(
                        w.get("reset_at")
                            .or_else(|| w.get("resets_at"))
                            .or_else(|| w.get("resetsAt")),
                    );
                    let span = w
                        .get("limit_window_seconds")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(default_span);
                    windows.push(make_window(default_lbl, used, reset, Some(span), None));
                }
            }
        }
    }

    finish_status("codex", "Codex", source, "subscription", plan, windows, "未解析到 Codex 额度窗口", None, None, None)
}

#[cfg(windows)]
fn has_antigravity_process_fast() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return true;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                if exe.starts_with("language_server") || exe.starts_with("language-server") {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

#[allow(dead_code)]
struct AgProc {
    pid: u32,
    rank: u8,
    csrf: String,
    hub_port: Option<u16>,
    ext_port: Option<u16>,
    ext_csrf: Option<String>,
    has_stdin_bridge_token: bool,
}

fn extract_cli_flag(cmd: &str, flag: &str) -> Option<String> {
    let idx = cmd.find(flag)?;
    let rest = cmd[idx + flag.len()..].trim_start_matches(['=', ' ']);
    let val = rest.split_whitespace().next()?.trim_matches(['"', '\'']);
    (!val.is_empty()).then(|| val.to_string())
}

fn parse_antigravity_ps_line(line: &str) -> Option<(AgProc, Vec<u16>)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.splitn(3, '|');
    let pid_str = parts.next()?.trim();
    let ports_str = parts.next()?.trim();
    let cmd = parts.next()?.trim();
    let pid = pid_str.parse::<u32>().ok()?;
    let lower = cmd.to_ascii_lowercase();
    let is_ls = lower.contains("language_server") || lower.contains("language-server");
    let is_ag = lower.contains("antigravity") || lower.contains("\\agy") || lower.contains("/agy");
    if !is_ls || !is_ag {
        return None;
    }
    let csrf = extract_cli_flag(cmd, "--csrf_token").unwrap_or_default();
    let hub_port = extract_cli_flag(cmd, "--hub-port").and_then(|s| s.parse::<u16>().ok());
    let ext_port =
        extract_cli_flag(cmd, "--extension_server_port").and_then(|s| s.parse::<u16>().ok());
    let ext_csrf = extract_cli_flag(cmd, "--extension_server_csrf_token");
    let has_stdin_bridge_token = lower.contains("--read_host_bridge_token_from_stdin");
    let rank = if !csrf.is_empty() {
        0
    } else if lower.contains("--standalone") || lower.contains("agy") {
        1
    } else {
        2
    };
    let mut ports: Vec<u16> = ports_str
        .split(',')
        .filter_map(|s| s.trim().parse::<u16>().ok())
        .collect();
    ports.sort_unstable();
    ports.dedup();
    Some((
        AgProc {
            pid,
            rank,
            csrf,
            hub_port,
            ext_port,
            ext_csrf,
            has_stdin_bridge_token,
        },
        ports,
    ))
}

fn antigravity_timeout_status(process_present: bool) -> LimitProviderStatus {
    if process_present {
        error_status(
            "antigravity",
            "Antigravity",
            "local_auto".into(),
            "检测到 Antigravity 本地进程，但本次额度探测超时，稍后将自动重试".into(),
        )
    } else {
        unconfigured("antigravity", "Antigravity")
    }
}

fn classify_antigravity_probe_miss(attempted_classic_ide_rpc: bool) -> LimitProviderStatus {
    if attempted_classic_ide_rpc {
        antigravity_timeout_status(true)
    } else {
        // AGY Lab stdin-bridge-only processes have no legacy --csrf_token RPC; treat silently as unconfigured.
        unconfigured("antigravity", "Antigravity")
    }
}

const USAGE_MONITOR_CACHE_MAX_AGE_MS: u64 = 24 * 3600 * 1000;
const ANTIGRAVITY_PROBE_META_BODY: &str =
    r#"{"metadata":{"ideName":"antigravity","extensionName":"antigravity","ideVersion":"unknown","locale":"en"}}"#;

#[derive(Debug, Clone, PartialEq, Eq)]
struct DaemonHubEntry {
    https_port: Option<u16>,
    http_port: Option<u16>,
    csrf_token: String,
    mtime_secs: u64,
}

fn discover_usage_monitor_data_dirs_with_roots(
    roaming_app_data: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    if let Ok(explicit) = std::env::var("USAGE_MONITOR_DATA_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            dirs_out.push(PathBuf::from(trimmed));
        }
    }
    if let Some(roaming) = roaming_app_data {
        let agy_gemini = roaming.join("AGY Lab").join("gemini");
        dirs_out.push(
            agy_gemini
                .join("agy-lab")
                .join("sidecar_data")
                .join("usage-monitor")
                .join("panel")
                .join("data"),
        );
        dirs_out.push(
            agy_gemini
                .join("config")
                .join("plugins")
                .join("usage-monitor")
                .join("sidecars")
                .join("panel")
                .join(".data"),
        );
    }
    if let Some(home) = home_dir {
        let gem = home.join(".gemini");
        for product in ["antigravity", "antigravity-ide", "antigravity-cli"] {
            dirs_out.push(
                gem.join(product)
                    .join("sidecar_data")
                    .join("usage-monitor")
                    .join("panel")
                    .join("data"),
            );
        }
        dirs_out.push(
            gem.join("config")
                .join("plugins")
                .join("usage-monitor")
                .join("sidecars")
                .join("panel")
                .join(".data"),
        );
    }
    dirs_out
}

fn discover_usage_monitor_ports(data_dirs: &[PathBuf]) -> Vec<u16> {
    let mut ports: Vec<u16> = Vec::new();
    let mut push_unique = |p: u16| {
        if p > 0 && !ports.contains(&p) {
            ports.push(p);
        }
    };
    if let Ok(raw) = std::env::var("USAGE_MONITOR_STANDALONE_PORT") {
        if let Ok(p) = raw.trim().parse::<u16>() {
            push_unique(p);
        }
    }
    for dir in data_dirs {
        let settings = dir.join("settings.json");
        if let Ok(raw) = fs::read_to_string(&settings) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(p) = v
                    .get("standalonePort")
                    .and_then(|x| x.as_u64())
                    .and_then(|n| u16::try_from(n).ok())
                {
                    push_unique(p);
                }
            }
        }
    }
    push_unique(8788);
    push_unique(8787);
    ports
}

fn format_usage_monitor_plan(
    tier_name: Option<&str>,
    tier_multiplier: Option<&str>,
    plan_name: Option<&str>,
) -> Option<String> {
    let tn = tier_name.map(str::trim).filter(|s| !s.is_empty());
    let tm = tier_multiplier.map(str::trim).filter(|s| !s.is_empty());
    let pn = plan_name.map(str::trim).filter(|s| !s.is_empty());
    match (tn, tm) {
        (Some(t), Some(m)) => {
            if t.to_ascii_lowercase().contains(&m.to_ascii_lowercase()) {
                Some(t.to_string())
            } else {
                Some(format!("{} {}", t, m))
            }
        }
        (Some(t), None) => Some(t.to_string()),
        (None, Some(m)) => Some(m.to_string()),
        (None, None) => pn.map(str::to_string),
    }
}

fn append_usage_monitor_pool_windows(
    pool: &Value,
    out: &mut Vec<LimitWindowItem>,
    seen_labels: &mut HashSet<String>,
) {
    let Some(obj) = pool.as_object() else {
        return;
    };
    if obj.get("isAvailable").and_then(|v| v.as_bool()) == Some(false) {
        return;
    }
    let raw_label = obj
        .get("poolLabel")
        .or_else(|| obj.get("poolKey"))
        .or_else(|| obj.get("family"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if raw_label.is_empty() || raw_label.eq_ignore_ascii_case("unknown") {
        return;
    }

    // 5h window
    if obj.get("has5h").and_then(|v| v.as_bool()) != Some(false) {
        let rem_5h = num_f64(obj.get("remainingPct").or_else(|| obj.get("remaining5hPct")))
            .or_else(|| num_f64(obj.get("remainingFraction")).map(|f| f * 100.0))
            .or_else(|| num_f64(obj.get("usedPct")).map(|u| 100.0 - u));
        if let Some(rem) = rem_5h {
            let label_5h = format!("{} 5h", raw_label);
            if seen_labels.insert(label_5h.to_ascii_lowercase()) {
                let used = (100.0 - rem).clamp(0.0, 100.0);
                let reset = parse_timestamp_to_unix_secs(
                    obj.get("resetTime").or_else(|| obj.get("reset5h")),
                );
                out.push(make_window(&label_5h, used, reset, None, None));
            }
        }
    }

    // Weekly window
    if obj.get("hasWeekly").and_then(|v| v.as_bool()) != Some(false) {
        let rem_wk = num_f64(
            obj.get("weeklyRemainingPct")
                .or_else(|| obj.get("remainingWeeklyPct")),
        )
        .or_else(|| num_f64(obj.get("weeklyRemainingFraction")).map(|f| f * 100.0))
        .or_else(|| num_f64(obj.get("weeklyUsedPct")).map(|u| 100.0 - u));
        if let Some(rem) = rem_wk {
            let label_wk = format!("{} 周", raw_label);
            if seen_labels.insert(label_wk.to_ascii_lowercase()) {
                let used = (100.0 - rem).clamp(0.0, 100.0);
                let reset = parse_timestamp_to_unix_secs(
                    obj.get("weeklyResetTime").or_else(|| obj.get("resetWeekly")),
                );
                out.push(make_window(&label_wk, used, reset, None, None));
            }
        }
    }
}

fn parse_usage_monitor_telemetry_status(
    body: &Value,
    extra_history_pools: Option<&[Value]>,
) -> Option<LimitProviderStatus> {
    let quotas = body.get("quotas")?.as_object()?;
    let mut windows = Vec::new();
    let mut seen = HashSet::new();

    if let Some(pools) = quotas.get("pools").and_then(|v| v.as_array()) {
        for p in pools {
            append_usage_monitor_pool_windows(p, &mut windows, &mut seen);
        }
    }
    if let Some(active) = quotas.get("activePool") {
        append_usage_monitor_pool_windows(active, &mut windows, &mut seen);
    }
    if let Some(extra) = extra_history_pools {
        for p in extra {
            append_usage_monitor_pool_windows(p, &mut windows, &mut seen);
        }
    }
    if windows.is_empty() {
        return None;
    }

    let acct = body.get("account");
    let plan = format_usage_monitor_plan(
        acct.and_then(|a| a.get("tierName")).and_then(|v| v.as_str()),
        acct.and_then(|a| a.get("tierMultiplier"))
            .and_then(|v| v.as_str()),
        acct.and_then(|a| a.get("planName")).and_then(|v| v.as_str()),
    )
    .or_else(|| Some("Usage Monitor".into()));

    Some(finish_status(
        "antigravity",
        "Antigravity",
        "local_auto".into(),
        "subscription",
        plan,
        windows,
        "",
        None,
        None,
        None,
    ))
}

fn parse_usage_monitor_history_snapshot(
    body: &Value,
    now_ms: u64,
    max_age_ms: u64,
) -> Option<(u64, Option<String>, Vec<Value>)> {
    let accounts = body.get("accounts")?.as_object()?;
    let mut best: Option<(u64, Option<String>, Vec<Value>)> = None;
    for acct in accounts.values() {
        let Some(snap) = acct.get("latestSnapshot").and_then(|v| v.as_object()) else {
            continue;
        };
        let fetched_at = snap
            .get("fetchedAt")
            .and_then(|v| v.as_u64())
            .or_else(|| body.get("updatedAt").and_then(|v| v.as_u64()))
            .unwrap_or(0);
        if fetched_at > 0 && now_ms > fetched_at && now_ms - fetched_at > max_age_ms {
            continue;
        }
        let Some(pools) = snap.get("pools").and_then(|v| v.as_array()) else {
            continue;
        };
        if pools.is_empty() {
            continue;
        }
        let plan = format_usage_monitor_plan(
            snap.get("tierName").and_then(|v| v.as_str()),
            snap.get("tierMultiplier").and_then(|v| v.as_str()),
            snap.get("planName").and_then(|v| v.as_str()),
        );
        if best.as_ref().is_none_or(|b| fetched_at >= b.0) {
            best = Some((fetched_at, plan, pools.clone()));
        }
    }
    best
}

fn load_freshest_usage_monitor_cache_in_dirs(
    data_dirs: &[PathBuf],
    now_ms: u64,
) -> Option<(Option<String>, Vec<Value>)> {
    let mut best_hist: Option<(u64, Option<String>, Vec<Value>)> = None;
    for dir in data_dirs {
        let hist_path = dir.join("account_quota_history.json");
        if let Ok(raw) = fs::read_to_string(&hist_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(cand) =
                    parse_usage_monitor_history_snapshot(&v, now_ms, USAGE_MONITOR_CACHE_MAX_AGE_MS)
                {
                    if best_hist.as_ref().is_none_or(|b| cand.0 >= b.0) {
                        best_hist = Some(cand);
                    }
                }
            }
        }
    }
    if let Some((_, plan, pools)) = best_hist {
        return Some((plan, pools));
    }

    // Fallback: cli-status-snapshot.json
    let mut best_cli: Option<(u64, Value)> = None;
    for dir in data_dirs {
        let snap_path = dir.join("cli-status-snapshot.json");
        if let Ok(raw) = fs::read_to_string(&snap_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                let ts = v
                    .pointer("/quotas/meta/fetchedAtMs")
                    .or_else(|| v.get("updatedAtMs"))
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                if ts > 0 && now_ms > ts && now_ms - ts > USAGE_MONITOR_CACHE_MAX_AGE_MS {
                    continue;
                }
                if let Some(pool) = v.pointer("/quotas/activePool") {
                    if best_cli.as_ref().is_none_or(|b| ts >= b.0) {
                        best_cli = Some((ts, pool.clone()));
                    }
                }
            }
        }
    }
    best_cli.map(|(_, pool)| (Some("Usage Monitor".into()), vec![pool]))
}

async fn probe_antigravity_via_usage_monitor_http(data_dirs: &[PathBuf]) -> Option<LimitProviderStatus> {
    let ports = discover_usage_monitor_ports(data_dirs);
    let cli = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(500))
        .timeout(Duration::from_millis(3500))
        .no_proxy()
        .build()
        .ok()?;
    let cached_pools =
        load_freshest_usage_monitor_cache_in_dirs(data_dirs, now_unix_ms()).map(|(_, p)| p);

    for port in ports {
        if !crate::hub::services::is_local_port_open(port) {
            continue;
        }
        let url = format!("http://127.0.0.1:{}/api/telemetry?scope=conversation", port);
        let Ok(resp) = cli.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = crate::crypto_util::read_json_value(resp).await else {
            continue;
        };
        if let Some(status) = parse_usage_monitor_telemetry_status(&body, cached_pools.as_deref()) {
            return Some(status);
        }
    }
    None
}

fn probe_antigravity_via_usage_monitor_cache(data_dirs: &[PathBuf]) -> Option<LimitProviderStatus> {
    let (plan, pools) = load_freshest_usage_monitor_cache_in_dirs(data_dirs, now_unix_ms())?;
    let mut windows = Vec::new();
    let mut seen = HashSet::new();
    for p in &pools {
        append_usage_monitor_pool_windows(p, &mut windows, &mut seen);
    }
    if windows.is_empty() {
        return None;
    }
    Some(finish_status(
        "antigravity",
        "Antigravity",
        "local_auto".into(),
        "subscription",
        plan.or_else(|| Some("Usage Monitor".into())),
        windows,
        "",
        None,
        None,
        None,
    ))
}

fn discover_antigravity_daemon_hubs_in_dirs(daemon_dirs: &[PathBuf]) -> Vec<DaemonHubEntry> {
    let mut out = Vec::new();
    for dir in daemon_dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !(name.starts_with("hub_") && name.ends_with(".json")) {
                continue;
            }
            let mtime_secs = ent
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let Ok(raw) = fs::read_to_string(&p) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let csrf = v
                .get("csrfToken")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let https_port = v
                .get("httpsPort")
                .and_then(|x| x.as_u64())
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&port| port > 0);
            let http_port = v
                .get("httpPort")
                .and_then(|x| x.as_u64())
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&port| port > 0);
            if https_port.is_none() && http_port.is_none() {
                continue;
            }
            out.push(DaemonHubEntry {
                https_port,
                http_port,
                csrf_token: csrf,
                mtime_secs,
            });
        }
    }
    out.sort_by(|a, b| b.mtime_secs.cmp(&a.mtime_secs));
    out
}

async fn probe_antigravity_via_daemon_hubs(
    roaming_app_data: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<LimitProviderStatus> {
    let mut daemon_dirs = Vec::new();
    if let Some(roaming) = roaming_app_data {
        daemon_dirs.push(roaming.join("AGY Lab").join("gemini").join("agy-lab").join("daemon"));
    }
    if let Some(home) = home_dir {
        let gem = home.join(".gemini");
        for product in ["antigravity", "antigravity-ide", "antigravity-cli"] {
            daemon_dirs.push(gem.join(product).join("daemon"));
        }
    }
    let hubs = discover_antigravity_daemon_hubs_in_dirs(&daemon_dirs);
    if hubs.is_empty() {
        return None;
    }

    let local_cli = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .connect_timeout(Duration::from_millis(500))
        .timeout(Duration::from_millis(1200))
        .no_proxy()
        .build()
        .ok()?;

    let mut probed = 0usize;
    for hub in hubs {
        if probed >= 4 {
            break;
        }
        let mut candidates: Vec<(&'static str, u16)> = Vec::new();
        if let Some(hp) = hub.https_port {
            if crate::hub::services::is_local_port_open(hp) {
                candidates.push(("https", hp));
            }
        }
        if let Some(p) = hub.http_port {
            if crate::hub::services::is_local_port_open(p) {
                candidates.push(("http", p));
            }
        }
        if candidates.is_empty() {
            continue;
        }
        probed += 1;
        for (scheme, port) in &candidates {
            if let Some(body) = call_antigravity_rpc(
                &local_cli,
                scheme,
                *port,
                &hub.csrf_token,
                "RetrieveUserQuotaSummary",
                r#"{"forceRefresh":false}"#,
            )
            .await
            {
                let windows = parse_antigravity_quota_windows(&body);
                if !windows.is_empty() {
                    let plan = call_antigravity_rpc(
                        &local_cli,
                        scheme,
                        *port,
                        &hub.csrf_token,
                        "GetUserStatus",
                        ANTIGRAVITY_PROBE_META_BODY,
                    )
                    .await
                    .and_then(|st| extract_antigravity_plan(&st))
                    .or_else(|| Some("Local RPC".into()));
                    return Some(finish_status(
                        "antigravity",
                        "Antigravity",
                        "local_auto".into(),
                        "subscription",
                        plan,
                        windows,
                        "",
                        None,
                        None,
                        None,
                    ));
                }
            }
        }
    }
    None
}

async fn probe_antigravity() -> LimitProviderStatus {
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    let home = dirs::home_dir();
    let um_dirs = discover_usage_monitor_data_dirs_with_roots(roaming.as_deref(), home.as_deref());

    // Tier 0: Live local usage-monitor standalone HTTP API (8788 / 8787 / configured standalonePort)
    if let Some(status) = probe_antigravity_via_usage_monitor_http(&um_dirs).await {
        return status;
    }

    // Tier 1: Millisecond native Antigravity 2.x daemon/hub_*.json discovery (zero PowerShell, cross-platform)
    if let Some(status) =
        probe_antigravity_via_daemon_hubs(roaming.as_deref(), home.as_deref()).await
    {
        return status;
    }

    // Tier 2: Zero-latency usage-monitor local plugin snapshot (works even without standalone HTTP)
    if let Some(status) = probe_antigravity_via_usage_monitor_cache(&um_dirs) {
        return status;
    }

    // Tier 3: Legacy Windows language_server CLI --csrf_token RPC fallback
    #[cfg(windows)]
    {
        if !has_antigravity_process_fast() {
            return unconfigured("antigravity", "Antigravity");
        }
        match tokio::time::timeout(Duration::from_secs(14), probe_antigravity_inner()).await {
            Ok(status) => status,
            // Do NOT silently swallow a genuine probe timeout when a local process is running.
            Err(_) => antigravity_timeout_status(true),
        }
    }
    #[cfg(not(windows))]
    {
        unconfigured("antigravity", "Antigravity")
    }
}

async fn probe_antigravity_inner() -> LimitProviderStatus {
    #[cfg(windows)]
    {
        use std::path::Path;
        if !has_antigravity_process_fast() {
            return unconfigured("antigravity", "Antigravity");
        }
        let ps = Path::new("powershell.exe");
        // Fast phase: inspect language_server command lines first without running a full netstat table
        // when only AGY Lab stdin-bridge processes (without legacy --csrf_token) are present.
        let script = r#"$procs = @(Get-CimInstance Win32_Process -Filter "Name LIKE 'language_server%' OR Name LIKE 'language-server%'"); $needPorts = $false; foreach ($p in $procs) { $c = "$($p.CommandLine)"; if ($c -match '--csrf_token|--extension_server_port|--hub-port') { $needPorts = $true; break } }; $ns = if ($needPorts) { netstat -ano -p tcp } else { @() }; foreach ($p in $procs) { $pidStr = "$($p.ProcessId)"; $ports = if ($needPorts) { ($ns | Select-String "LISTENING\s+$pidStr$" | ForEach-Object { if ($_ -match ':(\d+)\s+\S+\s+LISTENING') { $Matches[1] } } | Select-Object -Unique) -join ',' } else { '' }; "$($p.ProcessId)|$ports|$($p.CommandLine)" }"#;
        let stdout = match crate::monitor::tokscale::run_hidden_command_stdout(
            ps,
            &["-NoProfile", "-NonInteractive", "-Command", script],
            Duration::from_secs(10),
        )
        .await
        {
            Ok(out) => out,
            Err(_) => return antigravity_timeout_status(true),
        };

        let mut procs: Vec<(AgProc, Vec<u16>)> = stdout
            .lines()
            .filter_map(parse_antigravity_ps_line)
            .collect();

        if procs.is_empty() {
            return unconfigured("antigravity", "Antigravity");
        }
        procs.sort_by_key(|(p, _)| (p.rank, p.pid));

        let local_cli = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .connect_timeout(Duration::from_millis(600))
            .timeout(Duration::from_millis(1200))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        const PROBE_META_BODY: &str = r#"{"metadata":{"ideName":"antigravity","extensionName":"antigravity","ideVersion":"unknown","locale":"en"}}"#;

        let mut tried_stdin_bridge = false;
        let mut attempted_non_stdin_rpc = false;
        for (proc_info, ports) in procs.into_iter().take(4) {
            let stdin_bridge_no_csrf = proc_info.has_stdin_bridge_token
                && proc_info.csrf.is_empty()
                && proc_info.ext_port.is_none();
            if stdin_bridge_no_csrf {
                if tried_stdin_bridge {
                    continue;
                }
                tried_stdin_bridge = true;
            }
            let mut candidates: Vec<(&'static str, u16, String)> = Vec::new();
            if let Some(hp) = proc_info.hub_port {
                candidates.push(("https", hp, proc_info.csrf.clone()));
                candidates.push(("http", hp, proc_info.csrf.clone()));
            }
            let max_ports = if stdin_bridge_no_csrf { 2 } else { 6 };
            for p in ports.into_iter().take(max_ports) {
                candidates.push(("https", p, proc_info.csrf.clone()));
                candidates.push(("http", p, proc_info.csrf.clone()));
            }
            if let Some(ep) = proc_info.ext_port {
                let tok = proc_info
                    .ext_csrf
                    .clone()
                    .unwrap_or_else(|| proc_info.csrf.clone());
                candidates.push(("http", ep, tok));
            }

            if !candidates.is_empty() && !stdin_bridge_no_csrf {
                attempted_non_stdin_rpc = true;
            }

            // Tier 1: Grouped RetrieveUserQuotaSummary
            for (scheme, port, token) in &candidates {
                if let Some(body) = call_antigravity_rpc(
                    &local_cli,
                    scheme,
                    *port,
                    token,
                    "RetrieveUserQuotaSummary",
                    r#"{"forceRefresh":true}"#,
                )
                .await
                {
                    let windows = parse_antigravity_quota_windows(&body);
                    if !windows.is_empty() {
                        let plan = call_antigravity_rpc(
                            &local_cli,
                            scheme,
                            *port,
                            token,
                            "GetUserStatus",
                            PROBE_META_BODY,
                        )
                        .await
                        .and_then(|st| extract_antigravity_plan(&st))
                        .or_else(|| Some("Local RPC".into()));
                        return finish_status("antigravity", "Antigravity", "local_auto".into(), "subscription", plan, windows, "", None, None, None);
                    }
                }
            }

            if stdin_bridge_no_csrf {
                continue;
            }

            // Tier 2: Legacy GetUserStatus -> cascadeModelConfigData.clientModelConfigs
            for (scheme, port, token) in &candidates {
                if let Some(body) = call_antigravity_rpc(
                    &local_cli,
                    scheme,
                    *port,
                    token,
                    "GetUserStatus",
                    PROBE_META_BODY,
                )
                .await
                {
                    let windows = parse_antigravity_model_config_pools(
                        body.pointer("/userStatus/cascadeModelConfigData/clientModelConfigs"),
                    );
                    if !windows.is_empty() {
                        let plan = extract_antigravity_plan(&body).or_else(|| Some("Local RPC".into()));
                        return finish_status("antigravity", "Antigravity", "local_auto".into(), "subscription", plan, windows, "", None, None, None);
                    }
                }
            }

            // Tier 3: Fallback GetCommandModelConfigs
            for (scheme, port, token) in &candidates {
                if let Some(body) = call_antigravity_rpc(
                    &local_cli,
                    scheme,
                    *port,
                    token,
                    "GetCommandModelConfigs",
                    PROBE_META_BODY,
                )
                .await
                {
                    let windows =
                        parse_antigravity_model_config_pools(body.get("clientModelConfigs"));
                    if !windows.is_empty() {
                        return finish_status("antigravity", "Antigravity", "local_auto".into(), "subscription", Some("Local RPC".into()), windows, "", None, None, None);
                    }
                }
            }
        }

        classify_antigravity_probe_miss(attempted_non_stdin_rpc)
    }

    #[cfg(not(windows))]
    {
        unconfigured("antigravity", "Antigravity")
    }
}

async fn call_antigravity_rpc(
    client: &reqwest::Client,
    scheme: &str,
    port: u16,
    csrf: &str,
    method: &str,
    body_json: &str,
) -> Option<Value> {
    let url = format!(
        "{}://127.0.0.1:{}/exa.language_server_pb.LanguageServerService/{}",
        scheme, port, method
    );
    let mut req = client
        .post(&url)
        .header("content-type", "application/json")
        .header("connect-protocol-version", "1")
        .body(body_json.to_string());
    if !csrf.is_empty() {
        req = req.header("x-codeium-csrf-token", csrf);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    crate::crypto_util::read_json_value(resp).await.ok()
}

fn extract_antigravity_plan(body: &Value) -> Option<String> {
    let candidates = [
        body.pointer("/userStatus/userTier/name"),
        body.pointer("/userStatus/planStatus/planInfo/planDisplayName"),
        body.pointer("/userStatus/planStatus/planInfo/displayName"),
        body.pointer("/userStatus/planStatus/planInfo/planName"),
    ];
    candidates
        .into_iter()
        .flatten()
        .find_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_string)
}

#[cfg(windows)]
fn parse_antigravity_model_config_pools(configs: Option<&Value>) -> Vec<LimitWindowItem> {
    let Some(arr) = configs.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut pools: HashMap<&'static str, (f64, Option<i64>)> = HashMap::new();
    for cfg in arr {
        let model_id = cfg
            .pointer("/modelOrAlias/model")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if model_id.is_empty() || model_id.starts_with("MODEL_PLACEHOLDER_") {
            continue;
        }
        let Some(rem) = num_f64(cfg.pointer("/quotaInfo/remainingFraction")) else {
            continue;
        };
        let label = cfg
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or(model_id);
        let lc = format!("{} {}", label, model_id).to_ascii_lowercase();
        let pool_name = if lc.contains("gemini") && lc.contains("pro") {
            "Gemini Pro"
        } else if lc.contains("gemini") && lc.contains("flash") {
            "Gemini Flash"
        } else {
            "Claude"
        };
        let reset = parse_timestamp_to_unix_secs(cfg.pointer("/quotaInfo/resetTime"));
        let entry = pools.entry(pool_name).or_insert((rem, reset));
        if rem < entry.0 {
            *entry = (rem, reset);
        }
    }
    let mut out = Vec::new();
    for name in ["Gemini Pro", "Gemini Flash", "Claude"] {
        if let Some((rem, reset)) = pools.get(name) {
            let used = ((1.0 - *rem) * 100.0).clamp(0.0, 100.0);
            out.push(make_window(name, used, *reset, None, None));
        }
    }
    out
}

fn parse_antigravity_quota_windows(body: &Value) -> Vec<LimitWindowItem> {
    let summary = body
        .get("response")
        .or_else(|| body.get("summary"))
        .unwrap_or(body);
    let Some(groups) = summary.get("groups").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let now_s = now_unix_secs();
    let mut out = Vec::new();
    for g in groups {
        let gname = g
            .get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or("Quota")
            .trim();
        let Some(buckets) = g.get("buckets").and_then(|v| v.as_array()) else {
            continue;
        };
        for b in buckets {
            if b.get("disabled").and_then(|v| v.as_bool()) == Some(true) {
                continue;
            }
            let reset = parse_timestamp_to_unix_secs(b.get("resetTime"));
            let frac = num_f64(b.get("remainingFraction"))
                .or_else(|| {
                    b.get("remaining")
                        .and_then(|r| num_f64(r.get("remainingFraction").or_else(|| r.get("value"))))
                })
                // Proto3 omits numeric 0.0 when a quota bucket is fully exhausted; treat a valid future resetTime as 0% remaining.
                .or_else(|| reset.filter(|&ts| ts > now_s).map(|_| 0.0));
            let Some(rem_frac) = frac else {
                continue;
            };
            let used = ((1.0 - rem_frac) * 100.0).clamp(0.0, 100.0);
            let b_label = b
                .get("displayName")
                .or_else(|| b.get("window"))
                .and_then(|v| v.as_str())
                .unwrap_or("窗口");
            out.push(make_window(
                &format!("{} {}", gname, b_label),
                used,
                reset,
                None,
                None,
            ));
        }
    }
    out
}

fn cursor_credentials_path_with(
    xdg_config_home: Option<&str>,
    home_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    xdg_config_home
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir.map(|h| h.join(".config")))
        .map(|cfg| cfg.join("tokscale").join("cursor-credentials.json"))
}

async fn probe_cursor(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let mut token_opt = resolve_stored_or_env("cursor", &["CURSOR_SESSION_TOKEN"], stored);
    if token_opt.is_none() {
        let xdg_cfg = env_nonempty(&["XDG_CONFIG_HOME"]);
        if let Some(path) = cursor_credentials_path_with(xdg_cfg.as_deref(), dirs::home_dir()) {
            if path.is_file() {
                if let Ok(raw) = fs::read_to_string(&path) {
                    if let Ok(json) = serde_json::from_slice::<Value>(raw.as_bytes()) {
                        let active_id = json.get("activeAccountId").and_then(|v| v.as_str());
                        if let Some(accounts) = json.get("accounts").and_then(|v| v.as_object()) {
                            let picked = active_id
                                .and_then(|id| accounts.get(id))
                                .or_else(|| accounts.values().next());
                            if let Some(tok) = picked
                                .and_then(|a| a.get("sessionToken"))
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                token_opt = Some((tok.to_string(), None, "local_auto".into()));
                            }
                        }
                    }
                }
            }
        }
    }

    let Some((raw_tok, _, source)) = token_opt else {
        return unconfigured("cursor", "Cursor");
    };
    let cookie_val = if raw_tok.contains("WorkosCursorSessionToken=") {
        raw_tok
    } else {
        format!("WorkosCursorSessionToken={}", raw_tok)
    };

    let req = client
        .get("https://cursor.com/api/usage-summary")
        .header("Cookie", &cookie_val)
        .header("Referer", "https://cursor.com/dashboard")
        .header("Accept", "*/*");
    let body = match fetch_limit_json(
        req,
        "cursor",
        "Cursor",
        &source,
        "查询余额失败，请检查网络或重新登录",
        "查询余额失败，请检查登录状态",
    )
    .await
    {
        Ok(v) => v,
        Err(st) => return st,
    };

    let plan_label = body
        .get("membershipType")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let reset = parse_timestamp_to_unix_secs(body.get("billingCycleEnd"));
    let mut windows = Vec::new();
    if let Some(plan) = body.pointer("/individualUsage/plan") {
        let pct = num_f64(plan.get("totalPercentUsed")).or_else(|| {
            let u = num_f64(plan.get("used"))?;
            let l = num_f64(plan.get("limit"))?;
            (l > 0.0).then(|| (u / l) * 100.0)
        });
        if let Some(p) = pct {
            windows.push(make_window("套餐额度", p, reset, None, None));
        }
    }

    finish_status("cursor", "Cursor", source, "subscription", plan_label, windows, "未解析到 Cursor 套餐窗口", None, None, None)
}

async fn probe_copilot(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((token, base_url, source)) =
        resolve_stored_or_env("copilot", &["COPILOT_API_TOKEN", "GITHUB_COPILOT_TOKEN"], stored)
    else {
        return unconfigured("copilot", "GitHub Copilot");
    };

    let url = base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|h| format!("{}/copilot_internal/user", h.trim_end_matches('/')))
        .unwrap_or_else(|| "https://api.github.com/copilot_internal/user".to_string());

    let req = client
        .get(&url)
        .header("Accept", "application/json")
        .header("Authorization", format!("token {}", token))
        .header("Editor-Version", "vscode/1.96.2")
        .header("Editor-Plugin-Version", "copilot-chat/0.26.7")
        .header("User-Agent", "GitHubCopilotChat/0.26.7")
        .header("X-Github-Api-Version", "2025-04-01");
    let body = match fetch_limit_json(
        req,
        "copilot",
        "GitHub Copilot",
        &source,
        "查询余额失败，请检查网络或连接密码",
        "查询余额失败，请检查连接密码是否有效",
    )
    .await
    {
        Ok(v) => v,
        Err(st) => return st,
    };

    let plan = body
        .get("copilot_plan")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let reset = parse_timestamp_to_unix_secs(body.get("quota_reset_date"));
    let mut windows = Vec::new();
    if let Some(snaps) = body.get("quota_snapshots") {
        for (key, lbl) in [("premium_interactions", "高级请求"), ("chat", "Chat 对话")] {
            if let Some(q) = snaps.get(key) {
                let rem_pct = if q.get("unlimited").and_then(|v| v.as_bool()) == Some(true) {
                    Some(100.0)
                } else {
                    num_f64(q.get("percent_remaining")).or_else(|| {
                        let e = num_f64(q.get("entitlement"))?;
                        let r = num_f64(q.get("remaining"))?;
                        (e > 0.0).then(|| (r / e) * 100.0)
                    })
                };
                if let Some(rem) = rem_pct {
                    windows.push(make_window(lbl, 100.0 - rem, reset, None, None));
                }
            }
        }
    }

    finish_status("copilot", "GitHub Copilot", source, "subscription", plan, windows, "未解析到 Copilot 配额", None, None, None)
}

async fn probe_deepseek_with_key(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    source: String,
    key: &str,
    base_url: Option<&str>,
) -> LimitProviderStatus {
    let base = normalize_provider_base_url(base_url, "https://api.deepseek.com");
    let req = bearer_get(client, &format!("{}/user/balance", base), key);
    let body = match fetch_limit_json(
        req,
        id,
        label,
        &source,
        "查询余额失败，请检查网络",
        "查询余额失败，请检查连接密码",
    )
    .await
    {
        Ok(v) => v,
        Err(st) => return st,
    };

    let mut windows = Vec::new();
    let mut native_balance: Option<f64> = None;
    let mut native_currency: Option<String> = None;
    if let Some(rows) = body.get("balance_infos").and_then(|v| v.as_array()) {
        let parsed: Vec<(String, f64)> = rows
            .iter()
            .filter_map(|row| {
                let cur = row
                    .get("currency")
                    .and_then(|v| v.as_str())
                    .unwrap_or("CNY");
                let total = num_f64(row.get("total_balance")).filter(|v| *v >= 0.0)?;
                let norm_cur = if cur.eq_ignore_ascii_case("USD") {
                    "USD".to_string()
                } else {
                    "CNY".to_string()
                };
                Some((norm_cur, total))
            })
            .collect();
        let chosen = parsed
            .iter()
            .find(|(c, t)| c == "CNY" && *t > 0.0)
            .or_else(|| parsed.iter().find(|(_, t)| *t > 0.0))
            .or_else(|| parsed.iter().find(|(c, _)| c == "CNY"))
            .or_else(|| parsed.first());
        if let Some((cur, total)) = chosen {
            let sym = if cur == "USD" { "$" } else { "¥" };
            native_balance = Some(*total);
            native_currency = Some(cur.clone());
            windows.push(make_window(
                "账户余额",
                if *total > 0.0 { 0.0 } else { 100.0 },
                None,
                None,
                Some(format!("{}{:.2}", sym, total)),
            ));
        }
    }

    finish_status(id, label, source, "payg", Some("按量计费".into()), windows, "未返回余额信息", native_balance, native_currency, Some(cred_fingerprint_for(key, Some(&base))))
}

async fn probe_deepseek(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((key, base_opt, source)) =
        resolve_stored_or_env("deepseek", &["DEEPSEEK_API_KEY", "DEEPSEEK_KEY"], stored)
    else {
        return unconfigured("deepseek", "DeepSeek");
    };
    let base_url = base_opt.or_else(|| env_nonempty(&["DEEPSEEK_BASE_URL", "DEEPSEEK_API_BASE"]));
    probe_deepseek_with_key(
        client,
        "deepseek",
        "DeepSeek",
        source,
        &key,
        base_url.as_deref(),
    )
    .await
}

async fn probe_minimax_with_key(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    source: String,
    key: &str,
) -> LimitProviderStatus {
    let endpoints = [
        "https://api.minimaxi.com/v1/token_plan/remains",
        "https://api.minimaxi.com/v1/api/openplatform/coding_plan/remains",
        "https://api.minimax.io/v1/token_plan/remains",
        "https://api.minimax.io/v1/api/openplatform/coding_plan/remains",
    ];
    let mut last_err = "所有接口均不可达".to_string();

    for url in endpoints {
        let Ok(resp) = bearer_get(client, url, key).send().await
        else {
            continue;
        };
        if !resp.status().is_success() {
            last_err = format!("HTTP {}", resp.status().as_u16());
            continue;
        }
        let Ok(body) = crate::crypto_util::read_json_value(resp).await else {
            continue;
        };
        let rows = body
            .pointer("/data/model_remains")
            .or_else(|| body.get("model_remains"))
            .and_then(|v| v.as_array());
        if let Some(arr) = rows {
            if let Some(item) = arr
                .iter()
                .find(|r| r.get("model_name").and_then(|v| v.as_str()) == Some("general"))
                .or_else(|| arr.first())
            {
                let mut windows = Vec::new();
                if let Some(rem_5h) = num_f64(item.get("current_interval_remaining_percent")) {
                    let reset = parse_timestamp_to_unix_secs(item.get("end_time"));
                    windows.push(make_window("5h 窗口", 100.0 - rem_5h, reset, Some(5 * 3600), None));
                }
                if let Some(rem_w) = num_f64(item.get("current_weekly_remaining_percent")) {
                    let reset = parse_timestamp_to_unix_secs(item.get("weekly_end_time"));
                    windows.push(make_window("周额度", 100.0 - rem_w, reset, Some(7 * 86400), None));
                }
                if !windows.is_empty() {
                    return finish_status(id, label, source, "subscription", Some("包月用量额度".into()), windows, "", None, None, None);
                }
            }
        }
    }

    error_status(id, label, source, last_err)
}

async fn probe_minimax(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((key, _, source)) =
        resolve_stored_or_env("minimax", &["MINIMAX_CODING_API_KEY"], stored)
    else {
        return unconfigured("minimax", "MiniMax");
    };
    probe_minimax_with_key(client, "minimax", "MiniMax", source, &key).await
}

async fn probe_kimi_with_key(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    source: String,
    key: &str,
) -> LimitProviderStatus {
    let req = bearer_get(client, "https://api.kimi.com/coding/v1/usages", key);
    let body = match fetch_limit_json(
        req,
        id,
        label,
        &source,
        "查询余额失败，请检查网络",
        "查询余额失败，请检查连接密码",
    )
    .await
    {
        Ok(v) => v,
        Err(st) => return st,
    };

    let root = body.get("data").unwrap_or(&body);
    let mut windows = Vec::new();
    if let Some(usage) = root.get("usage") {
        let pct = num_f64(usage.get("used"))
            .zip(num_f64(usage.get("limit")))
            .and_then(|(u, l)| (l > 0.0).then(|| (u / l) * 100.0))
            .or_else(|| num_f64(usage.get("percent")));
        if let Some(p) = pct {
            let reset = parse_timestamp_to_unix_secs(
                usage.get("reset_at").or_else(|| usage.get("resetTime")),
            );
            windows.push(make_window("周额度", p, reset, Some(7 * 86400), None));
        }
    }
    if let Some(limits) = root.get("limits").and_then(|v| v.as_array()) {
        for item in limits {
            let detail = item.get("detail").unwrap_or(item);
            let pct = num_f64(detail.get("used"))
                .zip(num_f64(detail.get("limit")))
                .and_then(|(u, l)| (l > 0.0).then(|| (u / l) * 100.0))
                .or_else(|| num_f64(detail.get("percent")));
            if let Some(p) = pct {
                let reset = parse_timestamp_to_unix_secs(
                    detail.get("resetTime").or_else(|| detail.get("reset_at")),
                );
                windows.push(make_window("5h 窗口", p, reset, Some(5 * 3600), None));
                break;
            }
        }
    }
    if let Some(pools) = root.get("usages") {
        if let Some(ratio) = num_f64(pools.pointer("/limit_5h/used_ratio")) {
            let reset = parse_timestamp_to_unix_secs(pools.pointer("/limit_5h/reset_time"));
            windows.push(make_window("5h 窗口", ratio * 100.0, reset, Some(5 * 3600), None));
        }
        if let Some(ratio) = num_f64(pools.pointer("/limit_month_total/used_ratio")) {
            let reset = parse_timestamp_to_unix_secs(pools.pointer("/limit_month_total/reset_time"));
            windows.push(make_window("月度额度", ratio * 100.0, reset, None, None));
        }
    }

    finish_status(id, label, source, "subscription", Some("Kimi Code".into()), windows, "未解析到 Kimi 配额", None, None, None)
}

async fn probe_kimi(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((key, _, source)) =
        resolve_stored_or_env("kimi", &["KIMI_CODE_API_KEY", "KIMI_AUTH_TOKEN"], stored)
    else {
        return unconfigured("kimi", "Kimi");
    };
    probe_kimi_with_key(client, "kimi", "Kimi", source, &key).await
}

fn zai_window_minutes(unit: Option<i64>, number: Option<i64>) -> Option<i64> {
    let (u, n) = (unit?, number?);
    if n <= 0 {
        return None;
    }
    match u {
        5 => Some(n),
        3 => Some(n * 60),
        1 => Some(n * 24 * 60),
        6 => Some(n * 7 * 24 * 60),
        _ => None,
    }
}

fn parse_zai_quota_windows(quota_body: &Value) -> (Option<String>, Vec<LimitWindowItem>) {
    let plan = quota_body
        .pointer("/data/planName")
        .or_else(|| quota_body.pointer("/data/plan_name"))
        .or_else(|| quota_body.pointer("/data/packageName"))
        .or_else(|| quota_body.pointer("/data/level"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let Some(limits) = quota_body.pointer("/data/limits").and_then(|v| v.as_array()) else {
        return (plan, Vec::new());
    };

    let mut token_limits: Vec<(&Value, i64, f64)> = Vec::new();
    let mut time_limit: Option<(&Value, f64)> = None;

    for lim in limits {
        let total = num_f64(lim.get("usage"));
        let rem = num_f64(lim.get("remaining"));
        let pct = num_f64(lim.get("percentage")).or_else(|| {
            total
                .zip(rem)
                .and_then(|(t, r)| (t > 0.0).then(|| ((t - r).max(0.0) / t) * 100.0))
        });
        let Some(used_pct) = pct else {
            continue;
        };
        let ltype = lim
            .get("type")
            .or_else(|| lim.get("limit_type"))
            .and_then(|v| v.as_str())
            .unwrap_or("TOKENS_LIMIT")
            .trim()
            .to_ascii_uppercase();
        if ltype == "TIME_LIMIT" {
            time_limit = Some((lim, used_pct));
        } else if ltype == "TOKENS_LIMIT" || ltype == "CREDIT_LIMIT" {
            let mins = zai_window_minutes(
                lim.get("unit").and_then(|v| v.as_i64()),
                lim.get("number").and_then(|v| v.as_i64()),
            )
            .unwrap_or(i64::MAX);
            token_limits.push((lim, mins, used_pct));
        }
    }

    token_limits.sort_by_key(|(_, mins, _)| *mins);
    let mut windows = Vec::new();
    for (idx, (lim, mins, pct)) in token_limits.iter().enumerate() {
        let reset = parse_timestamp_to_unix_secs(
            lim.get("nextResetTime").or_else(|| lim.get("next_reset_time")),
        );
        let is_session = if token_limits.len() >= 2 {
            idx == 0
        } else {
            *mins <= 6 * 60
        };
        let (lbl, span) = if is_session {
            ("5h 窗口", Some(5 * 3600))
        } else {
            ("周额度", Some(7 * 86400))
        };
        windows.push(make_window(lbl, *pct, reset, span, None));
    }

    if let Some((lim, pct)) = time_limit {
        let reset = parse_timestamp_to_unix_secs(
            lim.get("nextResetTime").or_else(|| lim.get("next_reset_time")),
        );
        let rem_text = num_f64(lim.get("remaining")).map(|r| format!("余 {} 次", r.round() as u64));
        windows.push(make_window("月度套餐", pct, reset, None, rem_text));
    }

    (plan, windows)
}

fn parse_zcode_billing_windows(payload: &Value) -> (Option<String>, Vec<LimitWindowItem>) {
    let data = payload.get("data").unwrap_or(payload);
    let plan = data
        .get("active_plan")
        .or_else(|| data.get("plan"))
        .and_then(|p| {
            p.get("show_name")
                .or_else(|| p.get("plan_name"))
                .or_else(|| p.get("name"))
        })
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let Some(balances) = data.get("balances").and_then(|v| v.as_array()) else {
        return (plan, Vec::new());
    };
    let mut windows = Vec::new();
    for b in balances {
        let total = num_f64(b.get("total_units"));
        let mut used = num_f64(b.get("used_units"));
        let mut rem = num_f64(b.get("remaining_units"));
        if used.is_none() {
            if let (Some(t), Some(r)) = (total, rem) {
                used = Some((t - r).max(0.0));
            }
        }
        if rem.is_none() {
            if let (Some(t), Some(u)) = (total, used) {
                rem = Some((t - u).max(0.0));
            }
        }
        let used_pct = total
            .filter(|t| *t > 0.0)
            .and_then(|t| {
                rem.map(|r| (100.0 - (r / t) * 100.0).clamp(0.0, 100.0))
                    .or_else(|| used.map(|u| ((u / t) * 100.0).clamp(0.0, 100.0)))
            })
            .or_else(|| num_f64(b.get("percentage")));
        let Some(pct) = used_pct else {
            continue;
        };
        let lbl = b
            .get("show_name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Start Plan");
        let reset = parse_timestamp_to_unix_secs(b.get("expires_at").or_else(|| b.get("period_end")));
        let bal_text = rem.map(|r| format!("余 {:.0}", r));
        windows.push(make_window(lbl, pct, reset, None, bal_text));
    }
    (plan, windows)
}

async fn fetch_zai_quota_lane(
    client: &reqwest::Client,
    hosts: &[&str],
    key: &str,
) -> Result<(Option<String>, Vec<LimitWindowItem>), String> {
    let mut last_err = "Z.ai/GLM 接口无响应".to_string();
    let mut biz_err: Option<String> = None;
    let mut auth_err: Option<String> = None;
    for host in hosts {
        let resp = match client
            .get(format!("{}/api/monitor/usage/quota/limit", host))
            .header("Authorization", format!("Bearer {}", key))
            .header("Accept", "application/json")
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("连接失败: {}", e);
                continue;
            }
        };
        if !resp.status().is_success() {
            last_err = format!("HTTP {}", resp.status().as_u16());
            continue;
        }
        let Ok(body) = crate::crypto_util::read_json_value(resp).await else {
            continue;
        };
        if let Some(code) = body.get("code").and_then(|v| v.as_i64()) {
            if code == 401 || code == 403 {
                let msg = format!("认证已过期 (code {})", code);
                if auth_err.is_none() {
                    auth_err = Some(msg.clone());
                }
                last_err = msg;
                continue;
            }
            if code != 0 && code != 200 {
                let msg = body
                    .get("msg")
                    .or_else(|| body.get("message"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("业务错误 (code {})", code));
                if biz_err.is_none() {
                    biz_err = Some(msg.clone());
                }
                last_err = msg;
                continue;
            }
        }
        let (mut plan, windows) = parse_zai_quota_windows(&body);
        if !windows.is_empty() {
            if plan.is_none() {
                if let Ok(sub_resp) = client
                    .get(format!("{}/api/biz/subscription/list", host))
                    .header("Authorization", format!("Bearer {}", key))
                    .header("Accept", "application/json")
                    .send()
                    .await
                {
                    if sub_resp.status().is_success() {
                        if let Ok(sub_json) = crate::crypto_util::read_json_value(sub_resp).await {
                            if let Some(rows) = sub_json.get("data").and_then(|v| v.as_array()) {
                                plan = rows
                                    .iter()
                                    .find(|r| {
                                        r.get("inCurrentPeriod").and_then(|v| v.as_bool()) == Some(true)
                                    })
                                    .or_else(|| rows.first())
                                    .and_then(|r| {
                                        r.get("product_name")
                                            .or_else(|| r.get("productName"))
                                            .or_else(|| r.get("plan_name"))
                                            .or_else(|| r.get("planName"))
                                    })
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string);
                            }
                        }
                    }
                }
            }
            return Ok((plan, windows));
        }
    }
    Err(biz_err.or(auth_err).unwrap_or(last_err))
}

async fn fetch_zcode_billing_lane(
    client: &reqwest::Client,
    jwt: &str,
    device_mid: Option<&str>,
) -> Result<(Option<String>, Vec<LimitWindowItem>), String> {
    let billing_base = normalize_provider_base_url(
        env_nonempty(&["ZCODE_API_BASE_URL", "ZAI_API_BASE_URL"]).as_deref(),
        "https://zcode.z.ai",
    );
    let mut req = client
        .get(format!("{}/api/v1/zcode-plan/billing/balance", billing_base))
        .header("Authorization", format!("Bearer {}", jwt))
        .header("Accept", "application/json");
    if let Some(mid) = device_mid.filter(|s| !s.trim().is_empty()) {
        req = req.header("X-Device-Mid", mid);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("ZCode 账单连接失败（{}）", friendly_reqwest_error(&e)))?;
    if !resp.status().is_success() {
        return Err(format!("ZCode 账单接口返回状态码 {}", resp.status().as_u16()));
    }
    let body: Value = crate::crypto_util::read_json_value(resp)
        .await
        .map_err(|e| format!("ZCode 账单解析失败（{}）", friendly_parse_error_hint(&e)))?;
    Ok(parse_zcode_billing_windows(&body))
}

async fn probe_zai(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let manual = resolve_stored_or_env(
        "zai",
        &["ZAI_API_KEY", "Z_AI_API_KEY", "GLM_API_KEY", "ZHIPU_API_KEY"],
        stored,
    );
    let zcode = tokio::task::spawn_blocking(crate::monitor::zcode_discovery::discover_zcode_connection)
        .await
        .ok();

    let mut all_windows: Vec<LimitWindowItem> = Vec::new();
    let mut plan_label: Option<String> = None;
    let mut last_err: Option<String> = None;
    let mut source = "none".to_string();
    let mut attempted = false;

    let env_zai_base = env_nonempty(&["ZAI_API_BASE_URL", "ZCODE_API_BASE_URL"]);

    if let Some((ref key, ref base_opt, ref src)) = manual {
        attempted = true;
        source = src.clone();
        let chosen_base = base_opt
            .as_deref()
            .or(env_zai_base.as_deref())
            .map(str::trim);
        let custom_base_owned: Option<String>;
        let hosts: Vec<&str> = match chosen_base {
            Some(h) if h.starts_with("http://") || h.starts_with("https://") => {
                custom_base_owned =
                    Some(normalize_provider_base_url(Some(h), "https://open.bigmodel.cn"));
                vec![custom_base_owned.as_deref().unwrap()]
            }
            Some(h) if h.contains("bigmodel") || h.eq_ignore_ascii_case("cn") => {
                vec!["https://open.bigmodel.cn"]
            }
            Some(h) if h.contains("z.ai") || h.eq_ignore_ascii_case("global") => {
                vec!["https://api.z.ai"]
            }
            _ => vec!["https://open.bigmodel.cn", "https://api.z.ai"],
        };
        match fetch_zai_quota_lane(client, &hosts, key).await {
            Ok((p, ws)) => {
                if plan_label.is_none() {
                    plan_label = p;
                }
                all_windows.extend(ws);
            }
            Err(e) => last_err = Some(e),
        }
    }

    if let Some(disc) = zcode {
        use crate::monitor::zcode_discovery::ZcodeConnectionKind;
        match disc.kind {
            ZcodeConnectionKind::CodingQuota if disc.entitled => {
                if let Some(ref token) = disc.credential_token {
                    let same_as_manual = manual
                        .as_ref()
                        .map(|(mk, _, _)| mk == token)
                        .unwrap_or(false);
                    if !same_as_manual {
                        attempted = true;
                        if source == "none" {
                            source = "local_auto".into();
                        }
                        let custom_disc_owned: Option<String>;
                        let hosts: Vec<&str> = if let Some(ref eb) = env_zai_base {
                            custom_disc_owned = Some(normalize_provider_base_url(
                                Some(eb.as_str()),
                                "https://open.bigmodel.cn",
                            ));
                            vec![custom_disc_owned.as_deref().unwrap()]
                        } else if disc.family == "bigmodel" {
                            vec!["https://open.bigmodel.cn", "https://api.z.ai"]
                        } else {
                            vec!["https://api.z.ai", "https://open.bigmodel.cn"]
                        };
                        match fetch_zai_quota_lane(client, &hosts, token).await {
                            Ok((p, ws)) => {
                                if plan_label.is_none() {
                                    plan_label = p.or_else(|| Some("ZCode Coding Plan".into()));
                                }
                                all_windows.extend(ws);
                            }
                            Err(e) => {
                                if last_err.is_none() {
                                    last_err = Some(e);
                                }
                            }
                        }
                    }
                }
                if let Some(ref jwt) = disc.billing_jwt {
                    attempted = true;
                    if source == "none" {
                        source = "local_auto".into();
                    }
                    if let Ok((p, ws)) =
                        fetch_zcode_billing_lane(client, jwt, disc.device_mid.as_deref()).await
                    {
                        if plan_label.is_none() {
                            plan_label = p;
                        }
                        all_windows.extend(ws);
                    }
                }
            }
            ZcodeConnectionKind::StartBilling if disc.entitled => {
                if let Some(ref jwt) = disc.credential_token {
                    attempted = true;
                    if source == "none" {
                        source = "local_auto".into();
                    }
                    match fetch_zcode_billing_lane(client, jwt, disc.device_mid.as_deref()).await {
                        Ok((p, ws)) => {
                            if plan_label.is_none() {
                                plan_label = p.or_else(|| Some("ZCode Start Plan".into()));
                            }
                            all_windows.extend(ws);
                        }
                        Err(e) => {
                            if last_err.is_none() {
                                last_err = Some(e);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if !all_windows.is_empty() {
        return finish_status("zai", "Z.ai / GLM", source, "subscription", plan_label, all_windows, "", None, None, None);
    }

    if attempted {
        let err_text = last_err.unwrap_or_else(|| "Z.ai/GLM 接口无响应".into());
        // Local auto-discovered ZCode accounts without a paid coding plan return code 500
        // ("当前用户不存在coding plan"); treat as unconfigured instead of flashing a false error banner.
        if manual.is_none()
            && (err_text.contains("不存在")
                || err_text.contains("no active")
                || err_text.contains("未开通"))
        {
            return unconfigured("zai", "Z.ai / GLM");
        }
        return error_status("zai", "Z.ai / GLM", source, err_text);
    }

    unconfigured("zai", "Z.ai / GLM")
}

async fn probe_openrouter_with_key(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    source: String,
    key: &str,
    base_url: Option<&str>,
) -> LimitProviderStatus {
    let base = normalize_provider_base_url(base_url, "https://openrouter.ai");
    let (key_res, cred_res) = tokio::join!(
        bearer_get(client, &format!("{}/api/v1/key", base), key).send(),
        bearer_get(client, &format!("{}/api/v1/credits", base), key).send(),
    );

    let mut windows = Vec::new();
    let mut plan_label = None;
    let mut native_balance: Option<f64> = None;

    if let Ok(r) = cred_res {
        if r.status().is_success() {
            if let Ok(body) = crate::crypto_util::read_json_value(r).await {
                if let Some(d) = body.get("data") {
                    if let (Some(total), Some(used)) = (
                        num_f64(d.get("total_credits")).filter(|v| *v >= 0.0),
                        num_f64(d.get("total_usage")).filter(|v| *v >= 0.0),
                    ) {
                        let rem = total - used;
                        if rem >= 0.0 {
                            native_balance = Some(rem);
                            let pct = if total > 0.0 {
                                (used / total) * 100.0
                            } else {
                                100.0
                            };
                            windows.push(make_window(
                                "账户余额",
                                pct,
                                None,
                                None,
                                Some(format!("${:.2}", rem)),
                            ));
                        }
                    }
                }
            }
        }
    }

    if let Ok(r) = key_res {
        if r.status().is_success() {
            if let Ok(body) = crate::crypto_util::read_json_value(r).await {
                if let Some(d) = body.get("data") {
                    if d.get("is_free_tier").and_then(|v| v.as_bool()) == Some(true) {
                        plan_label = Some("Free".into());
                    } else if d.get("is_free_tier").and_then(|v| v.as_bool()) == Some(false) {
                        plan_label = Some("Pay-as-you-go".into());
                    }
                    if let Some(limit) = num_f64(d.get("limit")).filter(|l| *l > 0.0) {
                        let rem_opt = if d.get("limit_remaining").is_some_and(|v| !v.is_null()) {
                            num_f64(d.get("limit_remaining")).filter(|v| *v >= 0.0)
                        } else if d.get("usage").is_some_and(|v| !v.is_null()) {
                            num_f64(d.get("usage"))
                                .filter(|v| *v >= 0.0)
                                .map(|u| limit - u)
                                .filter(|r| *r >= 0.0)
                        } else {
                            None
                        };
                        if let Some(rem) = rem_opt {
                            if native_balance.is_none() {
                                native_balance = Some(rem);
                            }
                            let used_pct = ((limit - rem).max(0.0) / limit) * 100.0;
                            windows.push(make_window(
                                "接口密钥额度",
                                used_pct,
                                None,
                                None,
                                Some(format!("${:.2}", rem)),
                            ));
                        }
                    }
                }
            }
        }
    }

    let nat_cur = native_balance.map(|_| "USD".to_string());
    finish_status(id, label, source, "payg", plan_label, windows, "未能获取 OpenRouter 余额或限额", native_balance, nat_cur, Some(cred_fingerprint_for(key, Some(&base))))
}

async fn probe_openrouter(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((key, base_opt, source)) = resolve_stored_or_env(
        "openrouter",
        &["TOKEN_MONITOR_OPENROUTER_API_KEY", "OPENROUTER_API_KEY"],
        stored,
    ) else {
        return unconfigured("openrouter", "OpenRouter");
    };
    let base_url = base_opt
        .or_else(|| env_nonempty(&["OPENROUTER_BASE_URL", "TOKEN_MONITOR_OPENROUTER_BASE_URL"]));
    probe_openrouter_with_key(
        client,
        "openrouter",
        "OpenRouter",
        source,
        &key,
        base_url.as_deref(),
    )
    .await
}

async fn probe_ollama(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    // Check local Ollama daemon first (zero-config local auto detection)
    let local_cli = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(800))
        .timeout(Duration::from_millis(1500))
        .no_proxy()
        .build()
        .unwrap_or_else(|_| client.clone());

    if let Ok(resp) = local_cli.get("http://127.0.0.1:11434/api/tags").send().await {
        if resp.status().is_success() {
            if let Ok(body) = crate::crypto_util::read_json_value(resp).await {
                let count = body
                    .get("models")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                return LimitProviderStatus {
                    id: "ollama".into(),
                    label: "Ollama".into(),
                    status: "ok".into(),
                    plan_label: Some("本地无限额度".into()),
                    windows: vec![make_window(
                        "本地模型服务",
                        0.0,
                        None,
                        None,
                        Some(format!("{} 个模型就绪", count)),
                    )],
                    error_message: None,
                    updated_at_ms: now_unix_ms(),
                    has_credential: true,
                    credential_source: "local_auto".into(),
                    unavailable_reason: None,
                    billing_mode: "unlimited".into(),
                    native_balance: None,
                    native_currency: None,
                    cred_fingerprint: None,
                };
            }
        }
    }

    // Fallback to Ollama Cloud cookie if configured
    let Some((cookie, _, source)) =
        resolve_stored_or_env("ollama", &["OLLAMA_COOKIE", "TOKEN_MONITOR_OLLAMA_COOKIE"], stored)
    else {
        return unconfigured("ollama", "Ollama");
    };
    let req = client
        .get("https://ollama.com/settings")
        .header("Cookie", &cookie)
        .header("Accept", "text/html");
    let resp = match fetch_limit_response(
        req,
        "ollama",
        "Ollama",
        &source,
        "查询余额失败，请检查网络",
        "查询余额失败，请检查登录状态",
    )
    .await
    {
        Ok(r) => r,
        Err(st) => return st,
    };
    let html = resp.text().await.unwrap_or_default();
    let re = regex::Regex::new(r"(?i)([0-9]+(?:\.[0-9]+)?)\s*%\s*used").ok();
    let mut windows = Vec::new();
    if let Some(re) = re {
        for (idx, cap) in re.captures_iter(&html).take(2).enumerate() {
            if let Ok(pct) = cap[1].parse::<f64>() {
                let lbl = if idx == 0 { "单次对话额度" } else { "周额度" };
                windows.push(make_window(lbl, pct, None, None, None));
            }
        }
    }

    LimitProviderStatus {
        id: "ollama".into(),
        label: "Ollama".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label: Some("Ollama Cloud".into()),
        error_message: if windows.is_empty() {
            Some("未解析到 Ollama Cloud 用量条".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
        unavailable_reason: None,
        billing_mode: "subscription".into(),
        native_balance: None,
        native_currency: None,
        cred_fingerprint: None,
    }
}

async fn probe_newapi_with_key_detailed(
    short_client: &reqwest::Client,
    id: &str,
    label: &str,
    source: &str,
    key: &str,
    raw_base: &str,
) -> Result<LimitProviderStatus, String> {
    let base_url = normalize_provider_base_url(Some(raw_base), "");
    if base_url.is_empty() {
        return Err("中转站网址格式无效（需以 http:// 或 https:// 开头）".into());
    }

    let mut unit = 500_000.0_f64;
    let status_res = tokio::time::timeout(Duration::from_millis(1500), async {
        let sr = short_client
            .get(format!("{}/api/status", base_url))
            .send()
            .await
            .map_err(|e| format!("连接中转站失败: {}", e))?;
        if sr.status().is_success() {
            if let Ok(sv) = crate::crypto_util::read_json_value(sr).await {
                if let Some(qpu) = num_f64(sv.pointer("/data/quota_per_unit")).filter(|v| *v > 0.0)
                {
                    return Ok(Some(qpu));
                }
            }
        }
        Ok::<Option<f64>, String>(None)
    })
    .await;

    match status_res {
        Ok(Ok(Some(qpu))) => unit = qpu,
        Ok(Ok(None)) => {}
        Ok(Err(e)) => return Err(LogVault::redact(&e)),
        Err(_) => return Err("连接中转站超时 (1.5s)".into()),
    }

    let tok_res = tokio::time::timeout(
        Duration::from_secs(3),
        short_client
            .get(format!("{}/api/usage/token/", base_url))
            .header("Authorization", format!("Bearer {}", key))
            .header("Accept", "application/json")
            .send(),
    )
    .await;

    let r = match tok_res {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => return Err(LogVault::redact(&format!("请求额度接口失败: {}", e))),
        Err(_) => return Err("查询中转站额度超时 (3s)".into()),
    };

    let status_code = r.status();
    if !status_code.is_success() {
        let raw_body = tokio::time::timeout(Duration::from_secs(1), r.text())
            .await
            .ok()
            .and_then(|res| res.ok())
            .unwrap_or_default();
        let msg_detail = serde_json::from_slice::<Value>(raw_body.as_bytes())
            .ok()
            .and_then(|v| {
                v.get("message")
                    .or_else(|| v.get("msg"))
                    .or_else(|| v.pointer("/error/message"))
                    .and_then(|m| m.as_str())
                    .map(|s| s.trim().to_string())
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| raw_body.trim().chars().take(120).collect());
        let detail = if msg_detail.is_empty() {
            status_code
                .canonical_reason()
                .unwrap_or("请求失败")
                .to_string()
        } else {
            msg_detail
        };
        return Err(LogVault::redact(&format!(
            "HTTP {}（{}）",
            status_code.as_u16(),
            detail
        )));
    }

    let body = match tokio::time::timeout(Duration::from_secs(2), crate::crypto_util::read_json_value(r)).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(format!("额度接口返回非 JSON 数据: {}", e)),
        Err(_) => return Err("读取中转站额度响应超时".into()),
    };

    if body.get("success").and_then(|v| v.as_bool()) == Some(false) {
        if let Some(msg) = body
            .get("message")
            .or_else(|| body.get("msg"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Err(LogVault::redact(&format!("中转站返回：{}", msg)));
        }
    }

    if let Some(data) = body.get("data") {
        let unlimited = data
            .get("unlimited_quota")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let avail = num_f64(data.get("total_available"))
            .map(|v| v / unit)
            .filter(|v| *v >= 0.0);
        let used = num_f64(data.get("total_used"))
            .map(|v| v / unit)
            .filter(|v| *v >= 0.0);
        if unlimited {
            return Ok(finish_status(id, label, source.into(), "unlimited", Some("无限额度".into()), vec![make_window("账号余额", 0.0, None, None, Some("无限".into()))], "", None, None, None));
        }
        if let Some(rem) = avail {
            let u = used.unwrap_or(0.0);
            let tot = rem + u;
            let pct = if tot > 0.0 { (u / tot) * 100.0 } else { 0.0 };
            return Ok(finish_status(id, label, source.into(), "payg", Some("NewAPI".into()), vec![make_window("账号余额", pct, None, None, Some(format!("${:.2}", rem)))], "", Some(rem), Some("USD".into()), Some(cred_fingerprint_for(key, Some(&base_url)))));
        }
    }
    Err("中转站未返回有效可用额度（可能不支持标准 NewAPI 余额查询）".into())
}

async fn probe_newapi_with_key(
    short_client: &reqwest::Client,
    id: &str,
    label: &str,
    source: &str,
    key: &str,
    raw_base: &str,
) -> Option<LimitProviderStatus> {
    probe_newapi_with_key_detailed(short_client, id, label, source, key, raw_base)
        .await
        .ok()
}

async fn probe_thirdparty(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((key, base_opt, source)) =
        resolve_stored_or_env("thirdparty", &["TOKEN_MONITOR_NEWAPI_API_KEY"], stored)
    else {
        return unconfigured("thirdparty", "第三方中转 API");
    };
    let raw_base = base_opt.or_else(|| env_nonempty(&["TOKEN_MONITOR_NEWAPI_BASE_URL"]));
    let base_url = normalize_provider_base_url(raw_base.as_deref(), "");
    if base_url.is_empty() {
        return error_status(
            "thirdparty",
            "第三方中转 API",
            source,
            "请填写中转站网址（例如 https://api.example.com）".into(),
        );
    }

    match probe_newapi_with_key_detailed(
        client,
        "thirdparty",
        "第三方中转 API",
        &source,
        &key,
        &base_url,
    )
    .await
    {
        Ok(ok_status) => ok_status,
        Err(reason) => error_status("thirdparty", "第三方中转 API", source, reason),
    }
}

async fn probe_moonshot_balance(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    host: &str,
    key: &str,
) -> LimitProviderStatus {
    let url = format!("https://{}/v1/users/me/balance", host);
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
                "local_auto".into(),
                format!("查询余额失败，请检查网络\n[技术详情] {}", e),
            );
        }
    };
    if !resp.status().is_success() {
        return unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额");
    }
    let Ok(body) = crate::crypto_util::read_json_value(resp).await else {
        return unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额");
    };
    let bal_opt = num_f64(body.pointer("/data/available_balance"))
        .or_else(|| num_f64(body.get("available_balance")))
        .filter(|v| *v >= 0.0);
    let Some(bal) = bal_opt else {
        return unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额");
    };
    finish_status(
        id,
        label,
        "local_auto".into(),
        "payg",
        Some("按量计费".into()),
        vec![make_window("账户余额", if bal > 0.0 { 0.0 } else { 100.0 }, None, None, Some(format!("¥{:.2}", bal)))],
        "",
        Some(bal),
        Some("CNY".into()),
        Some(cred_fingerprint_for(key, Some(host))),
    )
}

fn is_dsh_unsupported_host(host: &str) -> bool {
    matches!(
        host,
        "api.openai.com"
            | "api.anthropic.com"
            | "generativelanguage.googleapis.com"
            | "aiplatform.googleapis.com"
            | "api.x.ai"
            | "api.groq.com"
            | "api.mistral.ai"
    )
}

async fn probe_dsh_endpoint(
    client: &reqwest::Client,
    short_client: &reqwest::Client,
    id: &str,
    label: &str,
    base_url: &str,
    _is_local: bool,
    has_key: bool,
    raw_key: &str,
) -> LimitProviderStatus {
    if !has_key || crate::fingerprint::is_placeholder_local_key(raw_key) {
        return unavailable_dsh_status(id, label, has_key, "这个渠道暂时查不到余额");
    }
    let host = extract_host_from_url(base_url);
    if host.is_empty() || is_dsh_unsupported_host(&host) {
        return unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额");
    }

    let id_lower = id.to_ascii_lowercase();
    let label_lower = label.to_ascii_lowercase();

    if host == "api.deepseek.com"
        || host.ends_with(".deepseek.com")
        || id_lower.contains("deepseek")
        || label_lower.contains("deepseek")
    {
        return probe_deepseek_with_key(
            client,
            id,
            label,
            "local_auto".into(),
            raw_key,
            Some(base_url),
        )
        .await;
    }
    if host == "open.bigmodel.cn" || host.ends_with(".bigmodel.cn") || host == "api.z.ai" || host == "zcode.z.ai" {
        let custom = normalize_provider_base_url(Some(base_url), "https://open.bigmodel.cn");
        let hosts: Vec<&str> = if host == "open.bigmodel.cn" || host.ends_with(".bigmodel.cn") {
            vec![custom.as_str(), "https://open.bigmodel.cn", "https://api.z.ai"]
        } else {
            vec![custom.as_str(), "https://api.z.ai", "https://open.bigmodel.cn"]
        };
        return match fetch_zai_quota_lane(client, &hosts, raw_key).await {
            Ok((plan, windows)) => LimitProviderStatus {
                id: id.into(),
                label: label.into(),
                status: "ok".into(),
                plan_label: plan,
                windows,
                error_message: None,
                updated_at_ms: now_unix_ms(),
                has_credential: true,
                credential_source: "local_auto".into(),
                unavailable_reason: None,
                billing_mode: "subscription".into(),
                native_balance: None,
                native_currency: None,
                cred_fingerprint: None,
            },
            Err(_) => unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额"),
        };
    }
    if host.contains("minimaxi.com") || host.contains("minimax.io") || host.contains("minimax.chat") {
        let res = probe_minimax_with_key(client, id, label, "local_auto".into(), raw_key).await;
        return if res.status == "ok" {
            res
        } else {
            unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额")
        };
    }
    if host == "api.kimi.com" {
        let res = probe_kimi_with_key(client, id, label, "local_auto".into(), raw_key).await;
        return if res.status == "ok" {
            res
        } else {
            unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额")
        };
    }
    if host == "api.moonshot.cn" || host == "api.moonshot.ai" {
        return probe_moonshot_balance(client, id, label, &host, raw_key).await;
    }
    if host == "openrouter.ai"
        || host.ends_with(".openrouter.ai")
        || id_lower.contains("openrouter")
        || label_lower.contains("openrouter")
    {
        return probe_openrouter_with_key(
            client,
            id,
            label,
            "local_auto".into(),
            raw_key,
            Some(base_url),
        )
        .await;
    }

    if let Some(ok_status) =
        probe_newapi_with_key(short_client, id, label, "local_auto", raw_key, base_url).await
    {
        return ok_status;
    }

    unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_test_lim(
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
    async fn probe_dsh_endpoint_marks_unsupported_and_local_channels_unavailable() {
        let cli = build_http_client(None);
        let short_cli = build_short_http_client(None);
        let openai = probe_dsh_endpoint(
            &cli,
            &short_cli,
            "dsh-prov-oa",
            "DSH · OpenAI",
            "https://api.openai.com/v1",
            false,
            true,
            "sk-test-oa-123456",
        )
        .await;
        assert_eq!(openai.status, "unavailable");
        assert_eq!(
            openai.unavailable_reason.as_deref(),
            Some("这个渠道暂时查不到余额")
        );

        let local = probe_dsh_endpoint(
            &cli,
            &short_cli,
            "dsh-prov-local",
            "DSH · Local",
            "http://127.0.0.1:8080/v1",
            true,
            true,
            "sk-local",
        )
        .await;
        assert_eq!(local.status, "unavailable");
        assert_eq!(
            local.unavailable_reason.as_deref(),
            Some("这个渠道暂时查不到余额")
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
    async fn deepseek_multi_currency_prefers_cny_or_positive_balance() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            for idx in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let body = if idx == 0 {
                        r#"{"is_available":true,"balance_infos":[{"currency":"USD","total_balance":"0.00"},{"currency":"CNY","total_balance":"42.50"}]}"#
                    } else {
                        r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"0.00"},{"currency":"USD","total_balance":"12.00"}]}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let cli = build_http_client(None);
        let base = format!("http://{}/v1", addr);
        let r1 = probe_deepseek_with_key(&cli, "dsh-ds", "DS", "local_auto".into(), "key-test-1", Some(&base)).await;
        assert_eq!(r1.native_currency.as_deref(), Some("CNY"));
        assert_eq!(r1.native_balance, Some(42.5));

        let r2 = probe_deepseek_with_key(&cli, "dsh-ds", "DS", "local_auto".into(), "key-test-2", Some(&base)).await;
        assert_eq!(r2.native_currency.as_deref(), Some("USD"));
        assert_eq!(r2.native_balance, Some(12.0));

        srv.abort();
    }

    #[tokio::test]
    async fn probe_dsh_endpoint_allows_local_mock_with_real_key_and_blocks_placeholder() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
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
                        r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"42.50"}]}"#
                    } else if path == "/api/v1/credits" {
                        r#"{"data":{"total_credits":20.0,"total_usage":5.0}}"#
                    } else if path == "/api/v1/key" {
                        r#"{"data":{"is_free_tier":false}}"#
                    } else {
                        r#"{"error":"not found"}"#
                    };
                    let status = if body.contains("not found") {
                        "404 Not Found"
                    } else {
                        "200 OK"
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let cli = build_http_client(None);
        let short_cli = build_short_http_client(None);
        let base = format!("http://{}/v1", addr);

        // Placeholder key on loopback must still return unavailable
        let ph = probe_dsh_endpoint(
            &cli,
            &short_cli,
            "dsh-prov-deepseek",
            "DSH · DeepSeek",
            &base,
            true,
            true,
            "local-proxy",
        )
        .await;
        assert_eq!(ph.status, "unavailable");

        // Real key on loopback DeepSeek mock must probe {base}/user/balance
        let ds = probe_dsh_endpoint(
            &cli,
            &short_cli,
            "dsh-prov-deepseek",
            "DSH · DeepSeek",
            &base,
            true,
            true,
            "sk-mock-ds-1234",
        )
        .await;
        assert_eq!(ds.status, "ok", "unexpected ds status: {:?}", ds);
        assert_eq!(ds.native_balance, Some(42.5));
        assert_eq!(ds.native_currency.as_deref(), Some("CNY"));

        // Real key on loopback OpenRouter mock must probe {base}/api/v1/credits & /key
        let or = probe_dsh_endpoint(
            &cli,
            &short_cli,
            "dsh-prov-or",
            "DSH · OpenRouter",
            &base,
            true,
            true,
            "sk-or-v1-mock-1234",
        )
        .await;
        assert_eq!(or.status, "ok", "unexpected or status: {:?}", or);
        assert_eq!(or.native_balance, Some(15.0));
        assert_eq!(or.native_currency.as_deref(), Some("USD"));

        srv.abort();
    }

    #[test]
    fn cursor_credentials_path_prefers_xdg_config_home_over_home_dir() {
        let p = cursor_credentials_path_with(
            Some("  /sandbox/xdg-cfg  "),
            Some(PathBuf::from("/host/home")),
        )
        .unwrap();
        assert_eq!(
            p,
            PathBuf::from("/sandbox/xdg-cfg")
                .join("tokscale")
                .join("cursor-credentials.json")
        );

        let fb = cursor_credentials_path_with(Some("   "), Some(PathBuf::from("/host/home"))).unwrap();
        assert_eq!(
            fb,
            PathBuf::from("/host/home")
                .join(".config")
                .join("tokscale")
                .join("cursor-credentials.json")
        );
    }

    #[tokio::test]
    async fn probe_newapi_with_key_fails_fast_when_status_stalls() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        // Accept TCP connection and hold it open without responding so /api/status stalls.
        let srv = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = listener.accept().await {
                held.push(sock);
            }
        });

        let short_cli = build_short_http_client(None);
        let base = format!("http://{}/v1", addr);
        let started = std::time::Instant::now();
        let res = probe_newapi_with_key(
            &short_cli,
            "dsh-prov-stalled",
            "DSH · Stalled",
            "local_auto",
            "sk-stalled-test-key",
            &base,
        )
        .await;
        let elapsed = started.elapsed();

        assert!(res.is_none(), "stalled /api/status should fail fast and return None");
        assert!(
            elapsed < Duration::from_secs(3),
            "expected fast failure < 3s, got {:?}",
            elapsed
        );
        srv.abort();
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
    fn antigravity_timeout_returns_error_when_process_exists_and_parses_single_ps_line() {
        let err_st = antigravity_timeout_status(true);
        assert_eq!(err_st.status, "error");
        let prev = mk_test_lim("antigravity", "Antigravity", "ok", "subscription", Some(60.0), None, None, None);
        let cached = fallback_with_cache(err_st, Some(&prev));
        assert_eq!(cached.status, "cached");
        assert_eq!(cached.windows.len(), 1);

        let uncfg_st = antigravity_timeout_status(false);
        assert_eq!(uncfg_st.status, "unconfigured");

        let parsed = parse_antigravity_ps_line(
            r#"4242|50101,50102|"C:\Program Files\Antigravity\language_server_windows_x64.exe" --csrf_token tok123 --hub-port 50101"#,
        )
        .expect("expected parsed AgProc");
        assert_eq!(parsed.0.pid, 4242);
        assert_eq!(parsed.0.csrf, "tok123");
        assert_eq!(parsed.0.hub_port, Some(50101));
        assert_eq!(parsed.1, vec![50101, 50102]);

        // AGY Lab stdin-bridge-only (no --csrf_token) -> unconfigured; classic IDE RPC timeout -> error
        assert_eq!(classify_antigravity_probe_miss(false).status, "unconfigured");
        let ide_miss = classify_antigravity_probe_miss(true);
        assert_eq!(ide_miss.status, "error");
        assert!(ide_miss.error_message.as_deref().unwrap_or("").contains("探测超时"));
        assert!(!friendly_parse_error_hint("unexpected EOF").contains("EOF"));
    }

    #[tokio::test]
    async fn fetch_zai_quota_lane_preserves_business_error_against_subsequent_host_failure() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener.local_addr().unwrap();
        // Reserve and drop a listener to guarantee a closed port for host2
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let srv = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"code":500,"msg":"当前用户不存在coding plan"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let cli = build_http_client(None);
        let h1 = format!("http://{}", addr1);
        let h2 = format!("http://{}", addr2);
        let err = fetch_zai_quota_lane(&cli, &[h1.as_str(), h2.as_str()], "zai-key")
            .await
            .unwrap_err();
        assert!(
            err.contains("不存在"),
            "expected business error to be preserved over subsequent connection failure, got: {}",
            err
        );
        srv.abort();
    }

    #[tokio::test]
    async fn probe_newapi_with_key_detailed_normalizes_v1_and_surfaces_http_status() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, body) = if path == "/api/status" {
                        ("200 OK", r#"{"success":true,"data":{"quota_per_unit":500000}}"#)
                    } else if path == "/api/usage/token/" {
                        ("401 Unauthorized", r#"{"message":"invalid access token"}"#)
                    } else {
                        ("404 Not Found", r#"{"error":"wrong path"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let short_cli = build_short_http_client(None);
        let base = format!("http://{}/V1/", addr);
        let err = probe_newapi_with_key_detailed(
            &short_cli,
            "thirdparty",
            "第三方中转 API",
            "manual",
            "sk-bad",
            &base,
        )
        .await
        .unwrap_err();
        assert!(err.contains("HTTP 401"), "expected HTTP 401 in error, got: {}", err);
        assert!(err.contains("invalid access token"), "expected reason in error, got: {}", err);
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
    async fn build_http_client_bypasses_proxy_for_loopback_and_honors_none() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let active_addr = listener.local_addr().unwrap();

        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let body = "direct-ok";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let dead_proxy = format!("http://{}", dead_addr);
        let proxied_cli = build_http_client_with_timeouts(
            Some(&dead_proxy),
            Duration::from_millis(500),
            Duration::from_secs(2),
        );
        let resp1 = proxied_cli
            .get(format!("http://{}/ping", active_addr))
            .send()
            .await
            .expect("loopback must bypass configured proxy");
        assert_eq!(resp1.status().as_u16(), 200);
        assert_eq!(resp1.text().await.unwrap(), "direct-ok");

        let direct_cli = build_http_client_with_timeouts(
            None,
            Duration::from_millis(500),
            Duration::from_secs(2),
        );
        let resp2 = direct_cli
            .get(format!("http://{}/ping", active_addr))
            .send()
            .await
            .expect("no-proxy client must reach loopback");
        assert_eq!(resp2.status().as_u16(), 200);
        assert_eq!(resp2.text().await.unwrap(), "direct-ok");

        srv.abort();
    }

    #[test]
    fn parse_usage_monitor_telemetry_and_history_handles_multi_pool_and_rejects_unrelated_json() {
        // Non-usage-monitor response (e.g. cmdc-pak on 8787) must be ignored cleanly
        let unrelated = serde_json::json!({ "ok": true, "service": "cmdc-pak" });
        assert!(parse_usage_monitor_telemetry_status(&unrelated, None).is_none());

        let telemetry = serde_json::json!({
            "account": {
                "status": "signedIn",
                "tierName": "Google AI Ultra",
                "tierMultiplier": "20x",
                "planName": "20x"
            },
            "quotas": {
                "activePool": {
                    "poolKey": "Gemini",
                    "poolLabel": "Gemini",
                    "isAvailable": true,
                    "has5h": true,
                    "hasWeekly": true,
                    "remainingPct": 84.6,
                    "weeklyRemainingPct": 50.1,
                    "resetTime": "2026-12-24T11:27:12Z",
                    "weeklyResetTime": "2026-12-29T05:10:50Z"
                }
            }
        });
        let extra = vec![serde_json::json!({
            "poolKey": "Claude & GPT",
            "poolLabel": "Claude & GPT",
            "remainingPct": 0.0,
            "weeklyRemainingPct": 25.0,
            "weeklyResetTime": "2026-12-25T14:26:10.000Z"
        })];

        let st = parse_usage_monitor_telemetry_status(&telemetry, Some(&extra))
            .expect("expected parsed usage-monitor status");
        assert_eq!(st.id, "antigravity");
        assert_eq!(st.credential_source, "local_auto");
        assert_eq!(st.plan_label.as_deref(), Some("Google AI Ultra 20x"));
        assert_eq!(st.windows.len(), 4);
        assert_eq!(st.windows[0].label, "Gemini 5h");
        assert!((st.windows[0].used_percent - 15.4).abs() < 0.05);
        assert_eq!(st.windows[1].label, "Gemini 周");
        assert!((st.windows[1].used_percent - 49.9).abs() < 0.05);
        assert_eq!(st.windows[2].label, "Claude & GPT 5h");
        assert!((st.windows[2].used_percent - 100.0).abs() < 0.05);
        assert_eq!(st.windows[3].label, "Claude & GPT 周");
        assert!((st.windows[3].used_percent - 75.0).abs() < 0.05);

        // Fresh vs stale history snapshots
        let now_ms = 2_000_000_000_000u64;
        let hist = serde_json::json!({
            "accounts": {
                "stale@example.com": {
                    "latestSnapshot": {
                        "fetchedAt": now_ms - (30 * 3600 * 1000),
                        "tierName": "Old Tier",
                        "pools": [{ "poolKey": "Gemini", "remainingPct": 10.0 }]
                    }
                },
                "active@example.com": {
                    "latestSnapshot": {
                        "fetchedAt": now_ms - 60_000,
                        "tierName": "Google AI Ultra",
                        "tierMultiplier": "20x",
                        "pools": [{ "poolKey": "Gemini", "remainingPct": 80.0, "weeklyRemainingPct": 60.0 }]
                    }
                }
            }
        });
        let parsed_hist =
            parse_usage_monitor_history_snapshot(&hist, now_ms, USAGE_MONITOR_CACHE_MAX_AGE_MS)
                .expect("expected fresh snapshot");
        assert_eq!(parsed_hist.1.as_deref(), Some("Google AI Ultra 20x"));
        assert_eq!(parsed_hist.2.len(), 1);
    }

    #[test]
    fn parse_antigravity_quota_windows_handles_proto3_omitted_zero_and_daemon_hub_discovery() {
        let future_ts = now_unix_secs() + 7200;
        let rpc_body = serde_json::json!({
            "groups": [{
                "displayName": "Claude & GPT",
                "buckets": [{
                    "displayName": "5h",
                    "resetTime": future_ts
                }]
            }]
        });
        let windows = parse_antigravity_quota_windows(&rpc_body);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Claude & GPT 5h");
        assert!((windows[0].used_percent - 100.0).abs() < 0.01);

        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("daemon");
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("hub_19010.json"),
            r#"{"pid":1234,"httpsPort":19009,"httpPort":19010,"csrfToken":"tok_abc"}"#,
        )
        .unwrap();
        fs::write(d.join("unrelated.json"), r#"{"httpPort":9999}"#).unwrap();

        let hubs = discover_antigravity_daemon_hubs_in_dirs(&[d]);
        assert_eq!(hubs.len(), 1);
        assert_eq!(hubs[0].https_port, Some(19009));
        assert_eq!(hubs[0].http_port, Some(19010));
        assert_eq!(hubs[0].csrf_token, "tok_abc");
    }
}
