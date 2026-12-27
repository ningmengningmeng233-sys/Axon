//! 通用多站 API Plan 监控引擎：SSRF 防护、cURL 导入解析、JSON 字段路径自动推断、
//! 多协议自动探测（SiliconFlow / OpenDesign / NewAPI / OpenAI Billing / Credits / 通用 JSON）与试测。

mod creds_tx;
mod protocols;
mod ssrf_guard;
#[cfg(test)]
mod tests;

pub use creds_tx::{parse_curl_to_plan_draft, ParsedCurlDraft, ParsedCurlDraftPreview};
pub(crate) use protocols::derive_console_url_from_endpoint;
pub use protocols::{
    auto_detect_json_fields, extract_json_path, parse_opendesign_billing_snapshot,
    parse_siliconflow_user_info, probe_siliconflow_with_key, AutoDetectedJsonFields,
    JsonFieldPreview,
};
pub use ssrf_guard::{build_safe_plan_http_client, validate_plan_probe_url};

use creds_tx::{
    build_plan_request, build_redacted_json_preview, sanitize_err_with_secret,
    suggest_label_from_url,
};
use protocols::{
    parse_credits_json, parse_json_with_paths, parse_newapi_or_user_self_json,
    parse_openai_billing_json,
};
use ssrf_guard::verify_response_same_origin;

use super::http::{friendly_parse_error_hint, friendly_reqwest_error, LIMIT_TIMEOUT};
use super::newapi::probe_newapi_with_key_detailed;
use super::{
    cred_fingerprint_for, error_status, extract_host_from_url, make_status,
    normalize_provider_base_url, unconfigured,
};
use crate::config::{CustomApiPlanConfig, ProxyMode};
use crate::infra::http::{
    classify_reqwest_probe_error, is_loopback_url, resolve_probe_proxy_plan_async,
    should_allow_auto_direct_fallback, ProbeFailureKind, ProbeProxyPlan,
};
use crate::log_vault::LogVault;
use crate::monitor::LimitProviderStatus;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomPlanTestResult {
    pub ok: bool,
    pub status: LimitProviderStatus,
    pub parsed_draft: Option<ParsedCurlDraftPreview>,
    pub detected_fields: Option<AutoDetectedJsonFields>,
    pub raw_json_preview: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct CustomPlanProbeOutcome {
    pub status: LimitProviderStatus,
    pub raw_body: Option<Value>,
    pub failure_kind: Option<ProbeFailureKind>,
}

async fn send_and_read_json_detailed(
    client: &reqwest::Client,
    via_proxy: bool,
    url: &str,
    method: &str,
    auth_kind: &str,
    auth_header: Option<&str>,
    secret_opt: Option<&str>,
    extra_headers: &HashMap<String, String>,
    request_body: Option<&str>,
) -> Result<Value, (ProbeFailureKind, String)> {
    let validated =
        validate_plan_probe_url(url).map_err(|e| (ProbeFailureKind::SecurityOrValidation, e))?;
    let req = build_plan_request(
        client,
        &validated,
        method,
        auth_kind,
        auth_header,
        secret_opt,
        extra_headers,
        request_body,
    );
    let resp = req.send().await.map_err(|e| {
        let kind = classify_reqwest_probe_error(&e, via_proxy);
        let msg = sanitize_err_with_secret(
            &format!("请求接口失败（{}）", friendly_reqwest_error(&e)),
            secret_opt,
        );
        (kind, msg)
    })?;
    verify_response_same_origin(&validated, resp.url())
        .map_err(|e| (ProbeFailureKind::SecurityOrValidation, e))?;
    let status = resp.status();
    if !status.is_success() {
        return Err((
            ProbeFailureKind::HttpStatus(status.as_u16()),
            format!("接口返回 HTTP {}", status.as_u16()),
        ));
    }
    crate::crypto_util::read_json_value(resp).await.map_err(|e| {
        (
            ProbeFailureKind::PostResponseOrParse,
            sanitize_err_with_secret(
                &format!("解析 JSON 失败（{}）", friendly_parse_error_hint(&e)),
                secret_opt,
            ),
        )
    })
}

fn is_base_like_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.query().is_some() {
        return false;
    }
    let path = parsed.path().trim_end_matches('/').to_ascii_lowercase();
    matches!(path.as_str(), "" | "/v1" | "/api" | "/api/v1")
}

fn current_month_billing_dates() -> (String, String) {
    let stamp = crate::token_stats::current_local_stamp();
    // stamp.date is "YYYY-MM-DD"
    let start = if stamp.date.len() >= 7 {
        format!("{}-01", &stamp.date[..7])
    } else {
        "2026-01-01".to_string()
    };
    let end = if stamp.date.len() >= 10 {
        stamp.date[..10].to_string()
    } else {
        "2026-01-31".to_string()
    };
    (start, end)
}

fn try_parse_known_json(
    plan: &CustomApiPlanConfig,
    body: &Value,
    source: &str,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    if let Some(st) = parse_opendesign_billing_snapshot(&plan.id, &plan.label, source, body) {
        return Some(st);
    }
    if let Some(st) = parse_siliconflow_user_info(&plan.id, &plan.label, source, body, fp.clone()) {
        return Some(st);
    }
    if let Some(st) = parse_newapi_or_user_self_json(
        &plan.id,
        &plan.label,
        source,
        body,
        plan.scale_divisor,
        fp.clone(),
    ) {
        return Some(st);
    }
    if let Some(st) = parse_credits_json(&plan.id, &plan.label, source, body, fp.clone()) {
        return Some(st);
    }
    if let Some(st) = parse_openai_billing_json(&plan.id, &plan.label, source, body, None, fp) {
        return Some(st);
    }
    None
}

async fn probe_custom_api_plan_detailed(
    client: &reqwest::Client,
    short_client: &reqwest::Client,
    via_proxy: bool,
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
) -> CustomPlanProbeOutcome {
    let mut out =
        probe_custom_api_plan_with_body_inner(client, short_client, via_proxy, plan, secret_opt)
            .await;
    if out.status.console_url.is_none() {
        out.status.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
    }
    out
}

async fn probe_custom_api_plan_with_body_inner(
    client: &reqwest::Client,
    short_client: &reqwest::Client,
    via_proxy: bool,
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
) -> CustomPlanProbeOutcome {
    let label = if plan.label.trim().is_empty() {
        plan.id.as_str()
    } else {
        plan.label.as_str()
    };
    let mode = plan.mode.trim().to_ascii_lowercase();

    if mode == "browser_push" {
        let mut st = make_status(
            &plan.id,
            label,
            "unavailable",
            false,
            "browser_push".into(),
            "unknown",
        );
        st.unavailable_reason = Some(
            "等待网页桥扩展同步额度（打开控制台后点击扩展「同步当前页」或「自动同步此站」）"
                .into(),
        );
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let validated_url = match validate_plan_probe_url(&plan.endpoint_url) {
        Ok(u) => u,
        Err(e) => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::SecurityOrValidation),
            };
        }
    };

    let secret_clean = secret_opt.map(str::trim).filter(|s| !s.is_empty());
    if plan.auth_kind != "none" && secret_clean.is_none() {
        let mut st = unconfigured(&plan.id, label);
        st.error_message = Some("尚未配置凭据，请填写 API Key 或粘贴 cURL 导入".into());
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let fp = secret_clean.map(|s| cred_fingerprint_for(s, Some(&validated_url)));
    let source = "custom_plan";

    // Explicit JSON mapping mode
    if mode == "json" {
        match send_and_read_json_detailed(
            client,
            via_proxy,
            &validated_url,
            &plan.http_method,
            &plan.auth_kind,
            plan.auth_header.as_deref(),
            secret_clean,
            &plan.extra_headers,
            plan.request_body.as_deref(),
        )
        .await
        {
            Ok(body) => {
                match parse_json_with_paths(
                    &plan.id,
                    label,
                    source,
                    &body,
                    plan.plan_name_path.as_deref(),
                    plan.used_path.as_deref(),
                    plan.remaining_path.as_deref(),
                    plan.total_path.as_deref(),
                    plan.used_percent_path.as_deref(),
                    plan.reset_at_path.as_deref(),
                    plan.window_label.as_deref(),
                    &plan.unit,
                    plan.scale_divisor,
                    fp,
                ) {
                    Ok(st) => {
                        return CustomPlanProbeOutcome {
                            status: st,
                            raw_body: Some(body),
                            failure_kind: None,
                        };
                    }
                    Err(e) => {
                        return CustomPlanProbeOutcome {
                            status: error_status(
                                &plan.id,
                                label,
                                source.into(),
                                sanitize_err_with_secret(&e, secret_clean),
                            ),
                            raw_body: Some(body),
                            failure_kind: Some(ProbeFailureKind::PostResponseOrParse),
                        };
                    }
                }
            }
            Err((kind, e)) => {
                return CustomPlanProbeOutcome {
                    status: error_status(
                        &plan.id,
                        label,
                        source.into(),
                        sanitize_err_with_secret(&e, secret_clean),
                    ),
                    raw_body: None,
                    failure_kind: Some(kind),
                };
            }
        }
    }

    // Mode: "auto"
    let host = extract_host_from_url(&validated_url);

    // 1. Direct SiliconFlow host shortcut when URL is base-like
    if (host == "api.siliconflow.cn"
        || host == "api.siliconflow.com"
        || host.ends_with(".siliconflow.cn")
        || host.ends_with(".siliconflow.com"))
        && is_base_like_url(&validated_url)
    {
        if let Some(key) = secret_clean {
            let base =
                normalize_provider_base_url(Some(&validated_url), "https://api.siliconflow.cn");
            let sf_url = format!("{}/v1/user/info", base);
            match send_and_read_json_detailed(
                client,
                via_proxy,
                &sf_url,
                "GET",
                "bearer",
                None,
                Some(key),
                &plan.extra_headers,
                None,
            )
            .await
            {
                Ok(body) => {
                    if let Some(st) =
                        parse_siliconflow_user_info(&plan.id, label, source, &body, fp.clone())
                    {
                        return CustomPlanProbeOutcome {
                            status: st,
                            raw_body: Some(body),
                            failure_kind: None,
                        };
                    }
                }
                Err((ProbeFailureKind::ProxyPreSendConnect, msg)) => {
                    return CustomPlanProbeOutcome {
                        status: error_status(&plan.id, label, source.into(), msg),
                        raw_body: None,
                        failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
                    };
                }
                Err(_) => {}
            }
        }
    }

    // 2. If endpoint_url points to a specific API path (not just `/` or `/v1`), query it directly first
    if !is_base_like_url(&validated_url) {
        match send_and_read_json_detailed(
            client,
            via_proxy,
            &validated_url,
            &plan.http_method,
            &plan.auth_kind,
            plan.auth_header.as_deref(),
            secret_clean,
            &plan.extra_headers,
            plan.request_body.as_deref(),
        )
        .await
        {
            Ok(body) => {
                // If user pasted /v1/dashboard/billing/subscription directly, also try fetching usage on same origin
                if validated_url
                    .to_ascii_lowercase()
                    .contains("/dashboard/billing/subscription")
                {
                    if let Ok(parsed) = reqwest::Url::parse(&validated_url) {
                        if let Some(origin) =
                            parsed.origin().ascii_serialization().strip_prefix("http")
                        {
                            let origin_full = format!("http{}", origin);
                            let (start, end) = current_month_billing_dates();
                            let usage_url = format!(
                                "{}/v1/dashboard/billing/usage?start_date={}&end_date={}",
                                origin_full, start, end
                            );
                            let usage_opt = send_and_read_json_detailed(
                                short_client,
                                via_proxy,
                                &usage_url,
                                "GET",
                                &plan.auth_kind,
                                plan.auth_header.as_deref(),
                                secret_clean,
                                &plan.extra_headers,
                                None,
                            )
                            .await
                            .ok();
                            if let Some(st) = parse_openai_billing_json(
                                &plan.id,
                                label,
                                source,
                                &body,
                                usage_opt.as_ref(),
                                fp.clone(),
                            ) {
                                return CustomPlanProbeOutcome {
                                    status: st,
                                    raw_body: Some(body),
                                    failure_kind: None,
                                };
                            }
                        }
                    }
                }

                if let Some(st) = try_parse_known_json(plan, &body, source, fp.clone()) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }

                // Fallback: generic JSON auto field detection
                let detected = auto_detect_json_fields(&body);
                if let Ok(st) = parse_json_with_paths(
                    &plan.id,
                    label,
                    source,
                    &body,
                    plan.plan_name_path
                        .as_deref()
                        .or(detected.plan_name_path.as_deref()),
                    plan.used_path.as_deref().or(detected.used_path.as_deref()),
                    plan.remaining_path
                        .as_deref()
                        .or(detected.remaining_path.as_deref()),
                    plan.total_path.as_deref().or(detected.total_path.as_deref()),
                    plan.used_percent_path
                        .as_deref()
                        .or(detected.used_percent_path.as_deref()),
                    plan.reset_at_path
                        .as_deref()
                        .or(detected.reset_at_path.as_deref()),
                    plan.window_label.as_deref(),
                    if plan.unit == "auto" {
                        &detected.unit
                    } else {
                        &plan.unit
                    },
                    plan.scale_divisor,
                    fp,
                ) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }

                return CustomPlanProbeOutcome {
                    status: error_status(
                        &plan.id,
                        label,
                        source.into(),
                        "接口已返回 JSON，但未能自动识别余额字段，请切换到 JSON 路径模式指定字段"
                            .into(),
                    ),
                    raw_body: Some(body),
                    failure_kind: Some(ProbeFailureKind::PostResponseOrParse),
                };
            }
            Err((kind, e)) => {
                return CustomPlanProbeOutcome {
                    status: error_status(
                        &plan.id,
                        label,
                        source.into(),
                        sanitize_err_with_secret(&e, secret_clean),
                    ),
                    raw_body: None,
                    failure_kind: Some(kind),
                };
            }
        }
    }

    // 3. Base URL multi-protocol auto-discovery
    let base = normalize_provider_base_url(Some(&validated_url), "");
    if base.is_empty() {
        return CustomPlanProbeOutcome {
            status: error_status(&plan.id, label, source.into(), "站点基础地址无效".into()),
            raw_body: None,
            failure_kind: Some(ProbeFailureKind::SecurityOrValidation),
        };
    }

    let mut any_non_presend_activity = false;

    // 3a. `/api/user/self` & NewAPI (`/api/status` + `/api/usage/token/`)
    // 先通过带结构化分类的探测确认代理链路可达性，若代理连接本身未建立则立即返回 ProxyPreSendConnect，不重复轰炸死代理
    let user_self_url = format!("{}/api/user/self", base);
    match send_and_read_json_detailed(
        short_client,
        via_proxy,
        &user_self_url,
        "GET",
        &plan.auth_kind,
        plan.auth_header.as_deref(),
        secret_clean,
        &plan.extra_headers,
        None,
    )
    .await
    {
        Ok(body) => {
            any_non_presend_activity = true;
            if let Some(st) = parse_newapi_or_user_self_json(
                &plan.id,
                label,
                source,
                &body,
                plan.scale_divisor,
                fp.clone(),
            ) {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: Some(body),
                    failure_kind: None,
                };
            }
        }
        Err((ProbeFailureKind::ProxyPreSendConnect, msg)) => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, source.into(), msg),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
            };
        }
        Err((kind, _)) => {
            if kind != ProbeFailureKind::ProxyPreSendConnect {
                any_non_presend_activity = true;
            }
        }
    }

    // 3b. NewAPI / OneAPI (`/api/status` + `/api/usage/token/`)
    if plan.auth_kind == "bearer" {
        if let Some(key) = secret_clean {
            if let Ok(st) = probe_newapi_with_key_detailed(
                short_client,
                &plan.id,
                label,
                source,
                key,
                &base,
            )
            .await
            {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: None,
                    failure_kind: None,
                };
            }
            any_non_presend_activity = true;
        }
    }

    // 3c. OpenAI Billing (`/v1/dashboard/billing/subscription` + `usage`)
    let sub_url = format!("{}/v1/dashboard/billing/subscription", base);
    match send_and_read_json_detailed(
        short_client,
        via_proxy,
        &sub_url,
        "GET",
        &plan.auth_kind,
        plan.auth_header.as_deref(),
        secret_clean,
        &plan.extra_headers,
        None,
    )
    .await
    {
        Ok(sub_body) => {
            any_non_presend_activity = true;
            let (start, end) = current_month_billing_dates();
            let usage_url = format!(
                "{}/v1/dashboard/billing/usage?start_date={}&end_date={}",
                base, start, end
            );
            let usage_opt = send_and_read_json_detailed(
                short_client,
                via_proxy,
                &usage_url,
                "GET",
                &plan.auth_kind,
                plan.auth_header.as_deref(),
                secret_clean,
                &plan.extra_headers,
                None,
            )
            .await
            .ok();
            if let Some(st) = parse_openai_billing_json(
                &plan.id,
                label,
                source,
                &sub_body,
                usage_opt.as_ref(),
                fp.clone(),
            ) {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: Some(sub_body),
                    failure_kind: None,
                };
            }
        }
        Err((ProbeFailureKind::ProxyPreSendConnect, msg)) if !any_non_presend_activity => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, source.into(), msg),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
            };
        }
        Err(_) => {
            any_non_presend_activity = true;
        }
    }

    // 3d. `/v1/credits` and `/api/v1/credits`
    for path in ["/v1/credits", "/api/v1/credits"] {
        let credits_url = format!("{}{}", base, path);
        match send_and_read_json_detailed(
            short_client,
            via_proxy,
            &credits_url,
            "GET",
            &plan.auth_kind,
            plan.auth_header.as_deref(),
            secret_clean,
            &plan.extra_headers,
            None,
        )
        .await
        {
            Ok(body) => {
                any_non_presend_activity = true;
                if let Some(st) = parse_credits_json(&plan.id, label, source, &body, fp.clone()) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }
                if let Some(st) = try_parse_known_json(plan, &body, source, fp.clone()) {
                    return CustomPlanProbeOutcome {
                        status: st,
                        raw_body: Some(body),
                        failure_kind: None,
                    };
                }
            }
            Err((ProbeFailureKind::ProxyPreSendConnect, msg)) if !any_non_presend_activity => {
                return CustomPlanProbeOutcome {
                    status: error_status(&plan.id, label, source.into(), msg),
                    raw_body: None,
                    failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
                };
            }
            Err(_) => {
                any_non_presend_activity = true;
            }
        }
    }

    // 3e. `/v1/user/info` (SiliconFlow compatible)
    let user_info_url = format!("{}/v1/user/info", base);
    match send_and_read_json_detailed(
        short_client,
        via_proxy,
        &user_info_url,
        "GET",
        &plan.auth_kind,
        plan.auth_header.as_deref(),
        secret_clean,
        &plan.extra_headers,
        None,
    )
    .await
    {
        Ok(body) => {
            if let Some(st) = parse_siliconflow_user_info(&plan.id, label, source, &body, fp.clone())
            {
                return CustomPlanProbeOutcome {
                    status: st,
                    raw_body: Some(body),
                    failure_kind: None,
                };
            }
        }
        Err((ProbeFailureKind::ProxyPreSendConnect, msg)) if !any_non_presend_activity => {
            return CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, source.into(), msg),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyPreSendConnect),
            };
        }
        Err(_) => {}
    }

    CustomPlanProbeOutcome {
        status: error_status(
            &plan.id,
            label,
            source.into(),
            "未能自动探测到兼容的余额接口，请填写完整查额 URL 或粘贴浏览器 cURL 试测".into(),
        ),
        raw_body: None,
        failure_kind: Some(ProbeFailureKind::PostResponseOrParse),
    }
}

fn effective_custom_plan_http_method<'a>(
    plan: &'a CustomApiPlanConfig,
    validated_url: &str,
) -> &'a str {
    if plan.mode.trim().eq_ignore_ascii_case("auto") && is_base_like_url(validated_url) {
        "GET"
    } else if plan.http_method.trim().is_empty() {
        "GET"
    } else {
        plan.http_method.trim()
    }
}

/// 统一执行自定义套餐探测（自定义定时/手动刷新入口与手动试测入口共用同一 R5 四模式代理调度与 POST 禁重发护栏）。
pub(crate) async fn execute_custom_plan_with_proxy_plan(
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
    proxy_plan: &ProbeProxyPlan,
) -> CustomPlanProbeOutcome {
    let label = if plan.label.trim().is_empty() {
        plan.id.as_str()
    } else {
        plan.label.as_str()
    };
    let mode = plan.mode.trim().to_ascii_lowercase();
    if mode == "browser_push" {
        let mut st = make_status(
            &plan.id,
            label,
            "unavailable",
            false,
            "browser_push".into(),
            "unknown",
        );
        st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
        st.unavailable_reason = Some(
            "等待网页桥扩展同步额度（打开控制台后点击扩展「同步当前页」或「自动同步此站」）"
                .into(),
        );
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let validated_url = match validate_plan_probe_url(&plan.endpoint_url) {
        Ok(u) => u,
        Err(e) => {
            let mut st = error_status(&plan.id, label, "custom_plan".into(), e);
            if st.console_url.is_none() {
                st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
            }
            return CustomPlanProbeOutcome {
                status: st,
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::SecurityOrValidation),
            };
        }
    };

    let secret_clean = secret_opt.map(str::trim).filter(|s| !s.is_empty());
    if plan.auth_kind != "none" && secret_clean.is_none() {
        let mut st = unconfigured(&plan.id, label);
        st.error_message = Some("尚未配置凭据，请填写 API Key 或粘贴 cURL 导入".into());
        if st.console_url.is_none() {
            st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
        }
        return CustomPlanProbeOutcome {
            status: st,
            raw_body: None,
            failure_kind: None,
        };
    }

    let target_is_loopback = is_loopback_url(&validated_url);
    let build_safe_pair = |px: Option<&str>| -> Result<(reqwest::Client, reqwest::Client), String> {
        let c = build_safe_plan_http_client(px, Duration::from_secs(6), LIMIT_TIMEOUT)?;
        let sc = build_safe_plan_http_client(px, Duration::from_secs(2), Duration::from_secs(4))?;
        Ok((c, sc))
    };

    if target_is_loopback {
        return match build_safe_pair(None) {
            Ok((cli, s_cli)) => {
                probe_custom_api_plan_detailed(&cli, &s_cli, false, plan, secret_clean).await
            }
            Err(e) => CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            },
        };
    }

    match proxy_plan {
        ProbeProxyPlan::BlockedExternal(cfg_err) => {
            let mut st = error_status(
                &plan.id,
                label,
                "custom_plan".into(),
                cfg_err.user_message(),
            );
            if st.console_url.is_none() {
                st.console_url = derive_console_url_from_endpoint(&plan.endpoint_url);
            }
            CustomPlanProbeOutcome {
                status: st,
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            }
        }
        ProbeProxyPlan::DirectOnly => match build_safe_pair(None) {
            Ok((cli, s_cli)) => {
                probe_custom_api_plan_detailed(&cli, &s_cli, false, plan, secret_clean).await
            }
            Err(e) => CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            },
        },
        ProbeProxyPlan::ProxyStrict { proxy_url } => match build_safe_pair(Some(proxy_url)) {
            Ok((cli, s_cli)) => {
                probe_custom_api_plan_detailed(&cli, &s_cli, true, plan, secret_clean).await
            }
            Err(e) => CustomPlanProbeOutcome {
                status: error_status(&plan.id, label, "custom_plan".into(), e),
                raw_body: None,
                failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
            },
        },
        ProbeProxyPlan::ProxyWithRestrictedAutoFallback { proxy_url } => {
            let (cli, s_cli) = match build_safe_pair(Some(proxy_url)) {
                Ok(pair) => pair,
                Err(e) => {
                    return CustomPlanProbeOutcome {
                        status: error_status(&plan.id, label, "custom_plan".into(), e),
                        raw_body: None,
                        failure_kind: Some(ProbeFailureKind::ProxyBlockedOrBuild),
                    };
                }
            };
            let primary =
                probe_custom_api_plan_detailed(&cli, &s_cli, true, plan, secret_clean).await;
            let method = effective_custom_plan_http_method(plan, &validated_url);
            let allow_direct_retry = primary.status.status == "error"
                && primary.failure_kind.is_some_and(|fk| {
                    should_allow_auto_direct_fallback(proxy_plan, false, method, fk)
                });
            if !allow_direct_retry {
                return primary;
            }
            match build_safe_pair(None) {
                Ok((d_cli, d_s_cli)) => {
                    probe_custom_api_plan_detailed(&d_cli, &d_s_cli, false, plan, secret_clean)
                        .await
                }
                Err(_) => primary,
            }
        }
    }
}

/// Probes a single custom API plan according to its mode (`auto` | `json` | `browser_push`).
pub async fn probe_custom_api_plan(
    client: &reqwest::Client,
    short_client: &reqwest::Client,
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
) -> LimitProviderStatus {
    probe_custom_api_plan_detailed(client, short_client, false, plan, secret_opt)
        .await
        .status
}

/// Tests a custom plan configuration (or parses `curl_text` first) and returns a redacted
/// diagnostic result containing the parsed status, recommended JSON paths, and redacted JSON summary.
/// Never returns raw secrets.
pub async fn test_custom_api_plan_probe(
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
    curl_text: Option<&str>,
    proxy_mode: &ProxyMode,
) -> CustomPlanTestResult {
    let proxy_plan = resolve_probe_proxy_plan_async(proxy_mode).await;
    test_custom_api_plan_probe_with_proxy_plan(plan, secret_opt, curl_text, &proxy_plan).await
}

pub(crate) async fn test_custom_api_plan_probe_with_proxy_plan(
    plan: &CustomApiPlanConfig,
    secret_opt: Option<&str>,
    curl_text: Option<&str>,
    proxy_plan: &ProbeProxyPlan,
) -> CustomPlanTestResult {
    let mut effective_plan = plan.clone();
    if effective_plan.id.trim().is_empty() {
        effective_plan.id = "plan-preview".to_string();
    }
    let mut effective_secret = secret_opt
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut parsed_preview: Option<ParsedCurlDraftPreview> = None;

    if let Some(raw_curl) = curl_text.map(str::trim).filter(|s| !s.is_empty()) {
        match parse_curl_to_plan_draft(raw_curl) {
            Ok(draft) => {
                parsed_preview = Some(ParsedCurlDraftPreview::from(&draft));
                effective_plan.endpoint_url = draft.endpoint_url;
                effective_plan.http_method = draft.http_method;
                effective_plan.auth_kind = draft.auth_kind;
                effective_plan.auth_header = draft.auth_header;
                effective_plan.extra_headers = draft.extra_headers;
                effective_plan.request_body = draft.request_body;
                if effective_plan.label.trim().is_empty() {
                    effective_plan.label = draft.suggested_label;
                }
                if effective_secret.is_none() {
                    effective_secret = draft.secret;
                }
            }
            Err(err) => {
                let red_err = LogVault::redact(&err);
                let label = if effective_plan.label.trim().is_empty() {
                    "试测套餐"
                } else {
                    effective_plan.label.as_str()
                };
                let st = error_status(&effective_plan.id, label, "custom_plan".into(), red_err.clone());
                return CustomPlanTestResult {
                    ok: false,
                    status: st,
                    parsed_draft: None,
                    detected_fields: None,
                    raw_json_preview: None,
                    error_message: Some(red_err),
                };
            }
        }
    }

    if effective_plan.label.trim().is_empty() {
        effective_plan.label = suggest_label_from_url(&effective_plan.endpoint_url);
    }

    let outcome = execute_custom_plan_with_proxy_plan(
        &effective_plan,
        effective_secret.as_deref(),
        proxy_plan,
    )
    .await;
    let status = outcome.status;
    let raw_body = outcome.raw_body;

    let detected_fields = raw_body.as_ref().map(auto_detect_json_fields);
    let raw_json_preview = raw_body
        .as_ref()
        .map(|b| build_redacted_json_preview(b, effective_secret.as_deref()));
    let ok = status.status == "ok";
    let error_message = if ok {
        None
    } else {
        status
            .error_message
            .clone()
            .or_else(|| status.unavailable_reason.clone())
    };

    CustomPlanTestResult {
        ok,
        status,
        parsed_draft: parsed_preview,
        detected_fields,
        raw_json_preview,
        error_message,
    }
}
