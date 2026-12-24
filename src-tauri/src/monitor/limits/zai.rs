use super::http::{friendly_parse_error_hint, friendly_reqwest_error};
use super::{
    env_nonempty, error_status, finish_status, make_window, normalize_provider_base_url, num_f64,
    parse_timestamp_to_unix_secs, resolve_stored_or_env, unconfigured,
};
use crate::config::StoredLimitCredential;
use crate::monitor::{LimitProviderStatus, LimitWindowItem};
use serde_json::Value;
use std::collections::HashMap;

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

pub(super) async fn fetch_zai_quota_lane(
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

pub(super) async fn probe_zai(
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

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::http::build_http_client;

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
}
