use super::http::{fetch_limit_json, fetch_limit_response};
use super::{
    env_nonempty, finish_status, make_window, now_unix_ms, num_f64,
    parse_timestamp_to_unix_secs, resolve_stored_or_env, unconfigured,
};
use crate::config::StoredLimitCredential;
use crate::monitor::LimitProviderStatus;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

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

pub(super) async fn probe_cursor(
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

pub(super) async fn probe_copilot(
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

pub(super) async fn probe_ollama(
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
                    console_url: None,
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
        console_url: Some("https://ollama.com/settings".into()),
        cred_fingerprint: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
