use super::keyed::{
    probe_deepseek_with_key, probe_kimi_with_key, probe_minimax_with_key,
    probe_moonshot_balance, probe_openrouter_with_key,
};
use super::zai::fetch_zai_quota_lane;
use super::{
    cred_fingerprint_for, env_nonempty, error_status, extract_host_from_url, finish_status,
    make_window, normalize_provider_base_url, now_unix_ms, num_f64, resolve_stored_or_env,
    unavailable_dsh_status, unconfigured,
};
use crate::config::StoredLimitCredential;
use crate::log_vault::LogVault;
use crate::monitor::LimitProviderStatus;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

pub(super) async fn probe_newapi_with_key_detailed(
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
            let mut st = finish_status(id, label, source.into(), "unlimited", Some("无限额度".into()), vec![make_window("账号余额", 0.0, None, None, Some("无限".into()))], "", None, None, None);
            if st.console_url.is_none() {
                st.console_url = super::custom_plans::derive_console_url_from_endpoint(&base_url);
            }
            return Ok(st);
        }
        if let Some(rem) = avail {
            let u = used.unwrap_or(0.0);
            let tot = rem + u;
            let pct = if tot > 0.0 { (u / tot) * 100.0 } else { 0.0 };
            let mut st = finish_status(id, label, source.into(), "payg", Some("NewAPI".into()), vec![make_window("账号余额", pct, None, None, Some(format!("${:.2}", rem)))], "", Some(rem), Some("USD".into()), Some(cred_fingerprint_for(key, Some(&base_url))));
            if st.console_url.is_none() {
                st.console_url = super::custom_plans::derive_console_url_from_endpoint(&base_url);
            }
            return Ok(st);
        }
    }
    Err("中转站未返回有效可用额度（可能不支持标准 NewAPI 余额查询）".into())
}

pub(super) async fn probe_newapi_with_key(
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

pub(super) async fn probe_thirdparty(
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

pub(super) async fn probe_dsh_endpoint(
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
                console_url: super::custom_plans::derive_console_url_from_endpoint(base_url)
                    .or_else(|| super::default_console_url_for("zai")),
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
    if host == "api.siliconflow.cn"
        || host == "api.siliconflow.com"
        || host.ends_with(".siliconflow.cn")
        || host.ends_with(".siliconflow.com")
        || id_lower.contains("siliconflow")
        || label_lower.contains("siliconflow")
    {
        let res = super::custom_plans::probe_siliconflow_with_key(
            client,
            id,
            label,
            "local_auto".into(),
            raw_key,
            Some(base_url),
        )
        .await;
        return if res.status == "ok" {
            res
        } else {
            unavailable_dsh_status(id, label, true, "这个渠道暂时查不到余额")
        };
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
    use super::super::http::{build_http_client, build_short_http_client};
    use std::time::Duration;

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

    #[tokio::test]
    async fn probe_dsh_endpoint_recognizes_siliconflow_balance() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, body) = if path == "/v1/user/info" {
                    (
                        "200 OK",
                        r#"{"code":20000,"status":true,"data":{"balance":"14.00","chargeBalance":"50.00","totalBalance":"64.00"}}"#,
                    )
                } else {
                    ("404 Not Found", r#"{"error":"not found"}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let cli = build_http_client(None);
        let short_cli = build_short_http_client(None);
        let base = format!("http://{}/v1", addr);
        let sf = probe_dsh_endpoint(
            &cli,
            &short_cli,
            "dsh-prov-siliconflow",
            "DSH · SiliconFlow",
            &base,
            true,
            true,
            "sk-sf-dsh-1234",
        )
        .await;
        assert_eq!(sf.status, "ok", "unexpected sf status: {:?}", sf);
        assert_eq!(sf.native_balance, Some(64.0));
        assert_eq!(sf.native_currency.as_deref(), Some("CNY"));

        srv.abort();
    }
}
