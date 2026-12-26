use super::http::{bearer_get, fetch_limit_json};
use super::{
    cred_fingerprint_for, env_nonempty, error_status, finish_status, make_window,
    normalize_provider_base_url, num_f64, parse_timestamp_to_unix_secs, resolve_stored_or_env,
    unavailable_dsh_status, unconfigured,
};
use crate::config::StoredLimitCredential;
use crate::monitor::LimitProviderStatus;
use std::collections::HashMap;

pub(super) async fn probe_deepseek_with_key(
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

    let mut st = finish_status(id, label, source, "payg", Some("按量计费".into()), windows, "未返回余额信息", native_balance, native_currency, Some(cred_fingerprint_for(key, Some(&base))));
    if st.console_url.is_none() {
        st.console_url = super::default_console_url_for("deepseek");
    }
    st
}

pub(super) async fn probe_deepseek(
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

pub(super) async fn probe_minimax_with_key(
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
                    let mut st = finish_status(id, label, source, "subscription", Some("包月用量额度".into()), windows, "", None, None, None);
                    if st.console_url.is_none() {
                        st.console_url = super::default_console_url_for("minimax");
                    }
                    return st;
                }
            }
        }
    }

    error_status(id, label, source, last_err)
}

pub(super) async fn probe_minimax(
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

pub(super) async fn probe_kimi_with_key(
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

    let mut st = finish_status(id, label, source, "subscription", Some("Kimi Code".into()), windows, "未解析到 Kimi 配额", None, None, None);
    if st.console_url.is_none() {
        st.console_url = super::default_console_url_for("kimi");
    }
    st
}

pub(super) async fn probe_kimi(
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

pub(super) async fn probe_openrouter_with_key(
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
    let mut st = finish_status(id, label, source, "payg", plan_label, windows, "未能获取 OpenRouter 余额或限额", native_balance, nat_cur, Some(cred_fingerprint_for(key, Some(&base))));
    if st.console_url.is_none() {
        st.console_url = super::default_console_url_for("openrouter");
    }
    st
}

pub(super) async fn probe_openrouter(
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

pub(super) async fn probe_moonshot_balance(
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
    let mut st = finish_status(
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
    );
    if st.console_url.is_none() {
        st.console_url = if host.ends_with("moonshot.ai") {
            Some("https://platform.moonshot.ai/console/account".into())
        } else {
            super::default_console_url_for("kimi")
        };
    }
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::http::build_http_client;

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
}
