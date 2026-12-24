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

pub(super) async fn probe_claude(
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
