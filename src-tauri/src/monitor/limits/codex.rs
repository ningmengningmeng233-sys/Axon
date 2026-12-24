use super::http::fetch_limit_json;
use super::{
    env_nonempty, finish_status, make_window, num_f64, parse_timestamp_to_unix_secs,
    resolve_stored_or_env, unconfigured,
};
use crate::config::StoredLimitCredential;
use crate::monitor::LimitProviderStatus;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

pub(super) async fn probe_codex(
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
