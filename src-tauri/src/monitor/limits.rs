use crate::config::StoredLimitCredential;
use crate::monitor::{LimitProviderStatus, LimitWindowItem};
use futures_util::future::join_all;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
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
    let now = now_unix_ms();
    PROVIDERS
        .iter()
        .map(|p| LimitProviderStatus {
            id: p.id.to_string(),
            label: p.label.to_string(),
            status: "unconfigured".to_string(),
            plan_label: None,
            windows: Vec::new(),
            error_message: None,
            updated_at_ms: now,
            has_credential: false,
            credential_source: "none".to_string(),
        })
        .collect()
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

fn build_http_client(proxy_url: Option<&str>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(LIMIT_TIMEOUT);
    if let Some(p) = proxy_url.filter(|s| !s.trim().is_empty()) {
        if let Ok(px) = reqwest::Proxy::all(p) {
            builder = builder.proxy(px);
        }
    }
    builder
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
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
                };
            }
        }
    }
    fresh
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
                    "已保护隐私：请在大盘「限额隐私开关」开启自动扫描，或手动填入该平台 Key".into(),
                );
                return uncfg;
            }
            let mut fresh = probe_single_provider(&cli, id, label, &stored_clone).await;
            if has_proxy && fresh.status == "error" {
                let direct_retry = probe_single_provider(&d_cli, id, label, &stored_clone).await;
                if direct_retry.status != "error" {
                    fresh = direct_retry;
                }
            }
            fallback_with_cache(fresh, prev_opt.as_ref())
        });
    }

    join_all(tasks).await
}

async fn probe_single_provider(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    match id {
        "claude" => probe_claude(client, stored).await,
        "codex" => probe_codex(client, stored).await,
        "antigravity" => probe_antigravity().await,
        "cursor" => probe_cursor(client, stored).await,
        "copilot" => probe_copilot(client, stored).await,
        "deepseek" => probe_deepseek(client, stored).await,
        "minimax" => probe_minimax(client, stored).await,
        "kimi" => probe_kimi(client, stored).await,
        "zai" => probe_zai(client, stored).await,
        "openrouter" => probe_openrouter(client, stored).await,
        "ollama" => probe_ollama(client, stored).await,
        "thirdparty" => probe_thirdparty(client, stored).await,
        _ => LimitProviderStatus {
            id: id.to_string(),
            label: label.to_string(),
            status: "unconfigured".to_string(),
            plan_label: None,
            windows: Vec::new(),
            error_message: None,
            updated_at_ms: now_unix_ms(),
            has_credential: false,
            credential_source: "none".to_string(),
        },
    }
}

fn unconfigured(id: &str, label: &str) -> LimitProviderStatus {
    LimitProviderStatus {
        id: id.to_string(),
        label: label.to_string(),
        status: "unconfigured".to_string(),
        plan_label: None,
        windows: Vec::new(),
        error_message: None,
        updated_at_ms: now_unix_ms(),
        has_credential: false,
        credential_source: "none".to_string(),
    }
}

fn error_status(id: &str, label: &str, source: String, msg: String) -> LimitProviderStatus {
    LimitProviderStatus {
        id: id.to_string(),
        label: label.to_string(),
        status: "error".to_string(),
        plan_label: None,
        windows: Vec::new(),
        error_message: Some(msg),
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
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
                if let Ok(json) = serde_json::from_str::<Value>(&raw) {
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

    let resp = client
        .get("https://api.anthropic.com/api/oauth/usage?cedar_ember=1")
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {}", token))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", "claude-cli/2.1.280 (external, cli)")
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(e) => return error_status("claude", "Claude Code", source, format!("连接失败: {}", e)),
    };
    if !resp.status().is_success() {
        return error_status(
            "claude",
            "Claude Code",
            source,
            format!("接口返回 HTTP {}", resp.status().as_u16()),
        );
    }
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_status("claude", "Claude Code", source, format!("解析失败: {}", e)),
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

    LimitProviderStatus {
        id: "claude".into(),
        label: "Claude Code".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label: plan_hint,
        error_message: if windows.is_empty() {
            Some("未返回可用额度窗口".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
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
                if let Ok(json) = serde_json::from_str::<Value>(&raw) {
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

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return error_status("codex", "Codex", source, format!("连接失败: {}", e)),
    };
    if !resp.status().is_success() {
        return error_status(
            "codex",
            "Codex",
            source,
            format!("接口返回 HTTP {}", resp.status().as_u16()),
        );
    }
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_status("codex", "Codex", source, format!("解析失败: {}", e)),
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

    LimitProviderStatus {
        id: "codex".into(),
        label: "Codex".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label: plan,
        error_message: if windows.is_empty() {
            Some("未解析到 Codex 额度窗口".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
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
                if exe.starts_with("language_server")
                    || exe.starts_with("language-server")
                    || exe.starts_with("agy")
                    || exe.starts_with("antigravity")
                {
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

async fn probe_antigravity() -> LimitProviderStatus {
    #[cfg(windows)]
    {
        use std::path::Path;
        if !has_antigravity_process_fast() {
            return unconfigured("antigravity", "Antigravity");
        }
        let ps = Path::new("powershell.exe");
        let script = r#"Get-CimInstance Win32_Process | Where-Object { $_.Name -like 'language_server*' -or $_.Name -like 'language-server*' -or $_.Name -like 'agy*' -or $_.Name -like 'antigravity*' } | ForEach-Object { "$($_.ProcessId) $($_.CommandLine)" }"#;
        let Ok(stdout) = crate::monitor::tokscale::run_hidden_command_stdout(
            ps,
            &["-NoProfile", "-NonInteractive", "-Command", script],
            Duration::from_secs(8),
        )
        .await
        else {
            return unconfigured("antigravity", "Antigravity");
        };

        struct AgProc {
            pid: u32,
            rank: u8,
            csrf: String,
            hub_port: Option<u16>,
            ext_port: Option<u16>,
            ext_csrf: Option<String>,
        }

        let mut procs: Vec<AgProc> = Vec::new();
        for line in stdout.lines() {
            let trimmed = line.trim();
            let Some((pid_str, cmd)) = trimmed.split_once(' ') else {
                continue;
            };
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };
            let lower = cmd.to_ascii_lowercase();
            let is_ls = lower.contains("language_server") || lower.contains("language-server");
            let is_ag = lower.contains("antigravity") || lower.contains("\\agy") || lower.contains("/agy");
            if !is_ls || !is_ag {
                continue;
            }
            let csrf = extract_cli_flag(cmd, "--csrf_token").unwrap_or_default();
            let hub_port = extract_cli_flag(cmd, "--hub-port").and_then(|s| s.parse::<u16>().ok());
            let ext_port =
                extract_cli_flag(cmd, "--extension_server_port").and_then(|s| s.parse::<u16>().ok());
            let ext_csrf = extract_cli_flag(cmd, "--extension_server_csrf_token");
            let rank = if !csrf.is_empty() {
                0
            } else if lower.contains("--standalone") || lower.contains("agy") {
                1
            } else {
                2
            };
            procs.push(AgProc {
                pid,
                rank,
                csrf,
                hub_port,
                ext_port,
                ext_csrf,
            });
        }

        if procs.is_empty() {
            return unconfigured("antigravity", "Antigravity");
        }
        procs.sort_by_key(|p| (p.rank, p.pid));

        let local_cli = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(4))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        const PROBE_META_BODY: &str = r#"{"metadata":{"ideName":"antigravity","extensionName":"antigravity","ideVersion":"unknown","locale":"en"}}"#;

        for proc_info in procs.into_iter().take(4) {
            let port_script = format!(
                "Get-NetTCPConnection -OwningProcess {} -State Listen -ErrorAction SilentlyContinue | Select-Object -ExpandProperty LocalPort",
                proc_info.pid
            );
            let mut ports: Vec<u16> = crate::monitor::tokscale::run_hidden_command_stdout(
                ps,
                &["-NoProfile", "-NonInteractive", "-Command", &port_script],
                Duration::from_secs(4),
            )
            .await
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse::<u16>().ok())
            .collect();
            ports.sort_unstable();
            ports.dedup();

            let mut candidates: Vec<(&'static str, u16, String)> = Vec::new();
            if let Some(hp) = proc_info.hub_port {
                candidates.push(("https", hp, proc_info.csrf.clone()));
                candidates.push(("http", hp, proc_info.csrf.clone()));
            }
            for p in ports.into_iter().take(6) {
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
                        return LimitProviderStatus {
                            id: "antigravity".into(),
                            label: "Antigravity".into(),
                            status: "ok".into(),
                            plan_label: plan,
                            windows,
                            error_message: None,
                            updated_at_ms: now_unix_ms(),
                            has_credential: true,
                            credential_source: "local_auto".into(),
                        };
                    }
                }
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
                        return LimitProviderStatus {
                            id: "antigravity".into(),
                            label: "Antigravity".into(),
                            status: "ok".into(),
                            plan_label: plan,
                            windows,
                            error_message: None,
                            updated_at_ms: now_unix_ms(),
                            has_credential: true,
                            credential_source: "local_auto".into(),
                        };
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
                        return LimitProviderStatus {
                            id: "antigravity".into(),
                            label: "Antigravity".into(),
                            status: "ok".into(),
                            plan_label: Some("Local RPC".into()),
                            windows,
                            error_message: None,
                            updated_at_ms: now_unix_ms(),
                            has_credential: true,
                            credential_source: "local_auto".into(),
                        };
                    }
                }
            }
        }

        return unconfigured("antigravity", "Antigravity");
    }

    #[cfg(not(windows))]
    {
        unconfigured("antigravity", "Antigravity")
    }
}

#[cfg(windows)]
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
    resp.json::<Value>().await.ok()
}

#[cfg(windows)]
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

#[cfg(windows)]
fn extract_cli_flag(cmd: &str, flag: &str) -> Option<String> {
    let idx = cmd.find(flag)?;
    let rest = cmd[idx + flag.len()..].trim_start_matches(['=', ' ']);
    let val = rest.split_whitespace().next()?.trim_matches(['"', '\'']);
    (!val.is_empty()).then(|| val.to_string())
}

#[cfg(windows)]
fn parse_antigravity_quota_windows(body: &Value) -> Vec<LimitWindowItem> {
    let summary = body
        .get("response")
        .or_else(|| body.get("summary"))
        .unwrap_or(body);
    let Some(groups) = summary.get("groups").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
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
            let frac = num_f64(b.get("remainingFraction")).or_else(|| {
                b.get("remaining")
                    .and_then(|r| num_f64(r.get("remainingFraction").or_else(|| r.get("value"))))
            });
            let Some(rem_frac) = frac else {
                continue;
            };
            let used = ((1.0 - rem_frac) * 100.0).clamp(0.0, 100.0);
            let b_label = b
                .get("displayName")
                .or_else(|| b.get("window"))
                .and_then(|v| v.as_str())
                .unwrap_or("窗口");
            let reset = parse_timestamp_to_unix_secs(b.get("resetTime"));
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

async fn probe_cursor(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let mut token_opt = resolve_stored_or_env("cursor", &["CURSOR_SESSION_TOKEN"], stored);
    if token_opt.is_none() {
        if let Some(path) = dirs::home_dir().map(|h| h.join(".config").join("tokscale").join("cursor-credentials.json")) {
            if path.is_file() {
                if let Ok(raw) = fs::read_to_string(&path) {
                    if let Ok(json) = serde_json::from_str::<Value>(&raw) {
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

    let resp = match client
        .get("https://cursor.com/api/usage-summary")
        .header("Cookie", &cookie_val)
        .header("Referer", "https://cursor.com/dashboard")
        .header("Accept", "*/*")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return error_status("cursor", "Cursor", source, format!("连接失败: {}", e)),
    };
    if !resp.status().is_success() {
        return error_status(
            "cursor",
            "Cursor",
            source,
            format!("接口返回 HTTP {}", resp.status().as_u16()),
        );
    }
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_status("cursor", "Cursor", source, format!("解析失败: {}", e)),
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

    LimitProviderStatus {
        id: "cursor".into(),
        label: "Cursor".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label,
        error_message: if windows.is_empty() {
            Some("未解析到 Cursor 套餐窗口".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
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

    let resp = match client
        .get(&url)
        .header("Accept", "application/json")
        .header("Authorization", format!("token {}", token))
        .header("Editor-Version", "vscode/1.96.2")
        .header("Editor-Plugin-Version", "copilot-chat/0.26.7")
        .header("User-Agent", "GitHubCopilotChat/0.26.7")
        .header("X-Github-Api-Version", "2025-04-01")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return error_status("copilot", "GitHub Copilot", source, format!("连接失败: {}", e)),
    };
    if !resp.status().is_success() {
        return error_status(
            "copilot",
            "GitHub Copilot",
            source,
            format!("接口返回 HTTP {}", resp.status().as_u16()),
        );
    }
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_status("copilot", "GitHub Copilot", source, format!("解析失败: {}", e)),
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

    LimitProviderStatus {
        id: "copilot".into(),
        label: "GitHub Copilot".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label: plan,
        error_message: if windows.is_empty() {
            Some("未解析到 Copilot 配额".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
}

async fn probe_deepseek(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((key, _, source)) =
        resolve_stored_or_env("deepseek", &["DEEPSEEK_API_KEY", "DEEPSEEK_KEY"], stored)
    else {
        return unconfigured("deepseek", "DeepSeek");
    };

    let resp = match client
        .get("https://api.deepseek.com/user/balance")
        .header("Authorization", format!("Bearer {}", key))
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return error_status("deepseek", "DeepSeek", source, format!("连接失败: {}", e)),
    };
    if !resp.status().is_success() {
        return error_status(
            "deepseek",
            "DeepSeek",
            source,
            format!("接口返回 HTTP {}", resp.status().as_u16()),
        );
    }
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_status("deepseek", "DeepSeek", source, format!("解析失败: {}", e)),
    };

    let mut windows = Vec::new();
    if let Some(rows) = body.get("balance_infos").and_then(|v| v.as_array()) {
        for row in rows {
            let cur = row
                .get("currency")
                .and_then(|v| v.as_str())
                .unwrap_or("CNY");
            let total = num_f64(row.get("total_balance")).unwrap_or(0.0);
            let sym = if cur.eq_ignore_ascii_case("USD") { "$" } else { "¥" };
            windows.push(make_window(
                "账户余额",
                if total > 0.0 { 0.0 } else { 100.0 },
                None,
                None,
                Some(format!("{}{:.2}", sym, total)),
            ));
            break;
        }
    }

    LimitProviderStatus {
        id: "deepseek".into(),
        label: "DeepSeek".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label: Some("按量计费".into()),
        error_message: if windows.is_empty() {
            Some("未返回余额信息".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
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

    let endpoints = [
        "https://api.minimaxi.com/v1/token_plan/remains",
        "https://api.minimaxi.com/v1/api/openplatform/coding_plan/remains",
        "https://api.minimax.io/v1/token_plan/remains",
        "https://api.minimax.io/v1/api/openplatform/coding_plan/remains",
    ];
    let mut last_err = "所有接口均不可达".to_string();

    for url in endpoints {
        let Ok(resp) = client
            .get(url)
            .header("Authorization", format!("Bearer {}", key))
            .header("Accept", "application/json")
            .send()
            .await
        else {
            continue;
        };
        if !resp.status().is_success() {
            last_err = format!("HTTP {}", resp.status().as_u16());
            continue;
        }
        let Ok(body) = resp.json::<Value>().await else {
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
                    return LimitProviderStatus {
                        id: "minimax".into(),
                        label: "MiniMax".into(),
                        status: "ok".into(),
                        plan_label: Some("Token Plan".into()),
                        windows,
                        error_message: None,
                        updated_at_ms: now_unix_ms(),
                        has_credential: true,
                        credential_source: source,
                    };
                }
            }
        }
    }

    error_status("minimax", "MiniMax", source, last_err)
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

    let resp = match client
        .get("https://api.kimi.com/coding/v1/usages")
        .header("Authorization", format!("Bearer {}", key))
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return error_status("kimi", "Kimi", source, format!("连接失败: {}", e)),
    };
    if !resp.status().is_success() {
        return error_status(
            "kimi",
            "Kimi",
            source,
            format!("接口返回 HTTP {}", resp.status().as_u16()),
        );
    }
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return error_status("kimi", "Kimi", source, format!("解析失败: {}", e)),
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

    LimitProviderStatus {
        id: "kimi".into(),
        label: "Kimi".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label: Some("Kimi Code".into()),
        error_message: if windows.is_empty() {
            Some("未解析到 Kimi 配额".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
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
        windows.push(make_window("MCP 月度", pct, reset, None, rem_text));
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
        let Ok(body) = resp.json::<Value>().await else {
            continue;
        };
        if let Some(code) = body.get("code").and_then(|v| v.as_i64()) {
            if code == 401 || code == 403 {
                last_err = format!("认证已过期 (code {})", code);
                continue;
            }
            if code != 0 && code != 200 {
                if let Some(msg) = body
                    .get("msg")
                    .or_else(|| body.get("message"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    last_err = msg.to_string();
                }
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
                        if let Ok(sub_json) = sub_resp.json::<Value>().await {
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
    Err(last_err)
}

async fn fetch_zcode_billing_lane(
    client: &reqwest::Client,
    jwt: &str,
    device_mid: Option<&str>,
) -> Result<(Option<String>, Vec<LimitWindowItem>), String> {
    let mut req = client
        .get("https://zcode.z.ai/api/v1/zcode-plan/billing/balance")
        .header("Authorization", format!("Bearer {}", jwt))
        .header("Accept", "application/json");
    if let Some(mid) = device_mid.filter(|s| !s.trim().is_empty()) {
        req = req.header("X-Device-Mid", mid);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("ZCode 账单连接失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("ZCode 账单返回 HTTP {}", resp.status().as_u16()));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("ZCode 账单解析失败: {}", e))?;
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

    if let Some((ref key, ref base_opt, ref src)) = manual {
        attempted = true;
        source = src.clone();
        let hosts: Vec<&str> = match base_opt.as_deref().map(str::trim) {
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
                        let hosts: Vec<&str> = if disc.family == "bigmodel" {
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
        return LimitProviderStatus {
            id: "zai".into(),
            label: "Z.ai / GLM".into(),
            status: "ok".into(),
            plan_label,
            windows: all_windows,
            error_message: None,
            updated_at_ms: now_unix_ms(),
            has_credential: true,
            credential_source: source,
        };
    }

    if attempted {
        let err_text = last_err.unwrap_or_else(|| "Z.ai/GLM 接口无响应".into());
        // Local auto-discovered ZCode accounts without a paid coding plan return code 500
        // ("当前用户不存在coding plan"); treat as unconfigured instead of flashing a false error banner.
        if manual.is_none() && (err_text.contains("不存在") || err_text.contains("no active")) {
            return unconfigured("zai", "Z.ai / GLM");
        }
        return error_status("zai", "Z.ai / GLM", source, err_text);
    }

    unconfigured("zai", "Z.ai / GLM")
}

async fn probe_openrouter(
    client: &reqwest::Client,
    stored: &HashMap<String, StoredLimitCredential>,
) -> LimitProviderStatus {
    let Some((key, _, source)) = resolve_stored_or_env(
        "openrouter",
        &["TOKEN_MONITOR_OPENROUTER_API_KEY", "OPENROUTER_API_KEY"],
        stored,
    ) else {
        return unconfigured("openrouter", "OpenRouter");
    };

    let (key_res, cred_res) = tokio::join!(
        client
            .get("https://openrouter.ai/api/v1/key")
            .header("Authorization", format!("Bearer {}", key))
            .header("Accept", "application/json")
            .send(),
        client
            .get("https://openrouter.ai/api/v1/credits")
            .header("Authorization", format!("Bearer {}", key))
            .header("Accept", "application/json")
            .send(),
    );

    let mut windows = Vec::new();
    let mut plan_label = None;

    if let Ok(r) = cred_res {
        if r.status().is_success() {
            if let Ok(body) = r.json::<Value>().await {
                if let Some(d) = body.get("data") {
                    if let (Some(total), Some(used)) =
                        (num_f64(d.get("total_credits")), num_f64(d.get("total_usage")))
                    {
                        let rem = (total - used).max(0.0);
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

    if let Ok(r) = key_res {
        if r.status().is_success() {
            if let Ok(body) = r.json::<Value>().await {
                if let Some(d) = body.get("data") {
                    if d.get("is_free_tier").and_then(|v| v.as_bool()) == Some(true) {
                        plan_label = Some("Free".into());
                    } else if d.get("is_free_tier").and_then(|v| v.as_bool()) == Some(false) {
                        plan_label = Some("Pay-as-you-go".into());
                    }
                    if let Some(limit) = num_f64(d.get("limit")).filter(|l| *l > 0.0) {
                        let rem = num_f64(d.get("limit_remaining"))
                            .unwrap_or_else(|| (limit - num_f64(d.get("usage")).unwrap_or(0.0)).max(0.0));
                        let used_pct = ((limit - rem).max(0.0) / limit) * 100.0;
                        windows.push(make_window(
                            "API Key 限额",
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

    LimitProviderStatus {
        id: "openrouter".into(),
        label: "OpenRouter".into(),
        status: if windows.is_empty() { "error" } else { "ok" }.into(),
        plan_label,
        error_message: if windows.is_empty() {
            Some("未能获取 OpenRouter 余额或限额".into())
        } else {
            None
        },
        windows,
        updated_at_ms: now_unix_ms(),
        has_credential: true,
        credential_source: source,
    }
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
            if let Ok(body) = resp.json::<Value>().await {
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
    let resp = match client
        .get("https://ollama.com/settings")
        .header("Cookie", &cookie)
        .header("Accept", "text/html")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return error_status("ollama", "Ollama", source, format!("连接失败: {}", e)),
    };
    if !resp.status().is_success() {
        return error_status(
            "ollama",
            "Ollama",
            source,
            format!("HTTP {}", resp.status().as_u16()),
        );
    }
    let html = resp.text().await.unwrap_or_default();
    let re = regex::Regex::new(r"(?i)([0-9]+(?:\.[0-9]+)?)\s*%\s*used").ok();
    let mut windows = Vec::new();
    if let Some(re) = re {
        for (idx, cap) in re.captures_iter(&html).take(2).enumerate() {
            if let Ok(pct) = cap[1].parse::<f64>() {
                let lbl = if idx == 0 { "会话额度" } else { "周额度" };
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
    }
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
    let base = base_opt
        .or_else(|| env_nonempty(&["TOKEN_MONITOR_NEWAPI_BASE_URL"]))
        .map(|u| u.trim_end_matches('/').trim_end_matches("/v1").to_string())
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let Some(base_url) = base else {
        return error_status(
            "thirdparty",
            "第三方中转 API",
            source,
            "请填写中转站 Base URL（例如 https://api.example.com）".into(),
        );
    };

    // Query NewAPI / OneAPI `/api/usage/token/` first, fallback to `/user/balance`
    let mut unit = 500_000.0_f64;
    if let Ok(sr) = client.get(format!("{}/api/status", base_url)).send().await {
        if let Ok(sv) = sr.json::<Value>().await {
            if let Some(qpu) = num_f64(sv.pointer("/data/quota_per_unit")).filter(|v| *v > 0.0) {
                unit = qpu;
            }
        }
    }

    if let Ok(r) = client
        .get(format!("{}/api/usage/token/", base_url))
        .header("Authorization", format!("Bearer {}", key))
        .header("Accept", "application/json")
        .send()
        .await
    {
        if r.status().is_success() {
            if let Ok(body) = r.json::<Value>().await {
                if let Some(data) = body.get("data") {
                    let unlimited = data
                        .get("unlimited_quota")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let avail = num_f64(data.get("total_available")).map(|v| v / unit);
                    let used = num_f64(data.get("total_used")).map(|v| v / unit);
                    if unlimited {
                        return LimitProviderStatus {
                            id: "thirdparty".into(),
                            label: "第三方中转 API".into(),
                            status: "ok".into(),
                            plan_label: Some("无限额度".into()),
                            windows: vec![make_window("令牌额度", 0.0, None, None, Some("无限".into()))],
                            error_message: None,
                            updated_at_ms: now_unix_ms(),
                            has_credential: true,
                            credential_source: source,
                        };
                    }
                    if let Some(rem) = avail {
                        let u = used.unwrap_or(0.0);
                        let tot = rem + u;
                        let pct = if tot > 0.0 { (u / tot) * 100.0 } else { 0.0 };
                        return LimitProviderStatus {
                            id: "thirdparty".into(),
                            label: "第三方中转 API".into(),
                            status: "ok".into(),
                            plan_label: Some("NewAPI".into()),
                            windows: vec![make_window(
                                "令牌余额",
                                pct,
                                None,
                                None,
                                Some(format!("${:.2}", rem)),
                            )],
                            error_message: None,
                            updated_at_ms: now_unix_ms(),
                            has_credential: true,
                            credential_source: source,
                        };
                    }
                }
            }
        }
    }

    error_status(
        "thirdparty",
        "第三方中转 API",
        source,
        "未能从中转站读取令牌余额，请检查地址与密钥".into(),
    )
}
