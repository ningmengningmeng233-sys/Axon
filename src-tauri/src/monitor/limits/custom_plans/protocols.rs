//! 多协议响应解析（SiliconFlow / OpenDesign / NewAPI / OpenAI Billing / Credits / JSON 路径推断）。

use super::creds_tx::is_sensitive_json_key;
use super::ssrf_guard::{validate_plan_probe_url, verify_response_same_origin};
use crate::log_vault::LogVault;
use crate::monitor::limits::http::{friendly_parse_error_hint, friendly_reqwest_error};
use crate::monitor::limits::{
    cred_fingerprint_for, default_console_url_for, error_status, finish_status, make_window,
    normalize_provider_base_url, num_f64, parse_timestamp_to_unix_secs,
};
use crate::monitor::{LimitProviderStatus, LimitWindowItem};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_FIELD_PREVIEWS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonFieldPreview {
    pub path: String,
    pub value_type: String,
    pub sample: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AutoDetectedJsonFields {
    pub plan_name_path: Option<String>,
    pub remaining_path: Option<String>,
    pub used_path: Option<String>,
    pub total_path: Option<String>,
    pub used_percent_path: Option<String>,
    pub reset_at_path: Option<String>,
    pub unit: String,
    pub detected_preset: Option<String>,
    pub field_previews: Vec<JsonFieldPreview>,
}

/// Extracts a nested JSON value using either JSON Pointer (`/a/b/0`)
/// or dot-notation (including array indices like `designPlanWindows.0.remainingCredits`
/// or `designPlanWindows[0].remainingCredits`).
pub fn extract_json_path<'a>(val: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('/') {
        return val.pointer(trimmed);
    }
    let cleaned = trimmed
        .strip_prefix("$.")
        .or_else(|| trimmed.strip_prefix('$'))
        .or_else(|| trimmed.strip_prefix('.'))
        .unwrap_or(trimmed);
    if cleaned.is_empty() {
        return Some(val);
    }

    let mut cur = val;
    for raw_seg in cleaned.split('.') {
        if raw_seg.is_empty() {
            continue;
        }
        // Support `arr[0]` syntax as well as `arr.0`
        if let Some(bracket_pos) = raw_seg.find('[') {
            let key = &raw_seg[..bracket_pos];
            if !key.is_empty() {
                cur = cur.as_object()?.get(key)?;
            }
            let mut rest = &raw_seg[bracket_pos..];
            while let Some(after_open) = rest.strip_prefix('[') {
                let close = after_open.find(']')?;
                let idx_str = &after_open[..close];
                let idx: usize = idx_str.parse().ok()?;
                cur = cur.as_array()?.get(idx)?;
                rest = &after_open[close + 1..];
            }
        } else {
            match cur {
                Value::Object(map) => {
                    cur = map.get(raw_seg)?;
                }
                Value::Array(arr) => {
                    let idx: usize = raw_seg.parse().ok()?;
                    cur = arr.get(idx)?;
                }
                _ => return None,
            }
        }
    }
    Some(cur)
}

fn collect_leaf_fields<'a>(
    val: &'a Value,
    prefix: &str,
    depth: usize,
    out: &mut Vec<(String, &'a Value)>,
) {
    if depth > 5 || out.len() >= 120 {
        return;
    }
    match val {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                let next_path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{}.{}", prefix, k)
                };
                collect_leaf_fields(&map[k], &next_path, depth + 1, out);
            }
        }
        Value::Array(arr) => {
            for (idx, item) in arr.iter().take(3).enumerate() {
                let next_path = if prefix.is_empty() {
                    idx.to_string()
                } else {
                    format!("{}.{}", prefix, idx)
                };
                collect_leaf_fields(item, &next_path, depth + 1, out);
            }
        }
        Value::Null => {}
        leaf => {
            if !prefix.is_empty() {
                out.push((prefix.to_string(), leaf));
            }
        }
    }
}

fn looks_like_timestamp_value(v: &Value) -> bool {
    if let Some(n) = v.as_i64() {
        return n >= 1_600_000_000;
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        return t.len() >= 10
            && t.as_bytes().get(4) == Some(&b'-')
            && t.as_bytes().get(7) == Some(&b'-');
    }
    false
}

/// Inspects an arbitrary JSON response body and recommends field paths
/// (`plan_name_path`, `remaining_path`, `used_path`, `total_path`, `used_percent_path`,
/// `reset_at_path`, `unit`) along with a redacted list of leaf field previews.
pub fn auto_detect_json_fields(body: &Value) -> AutoDetectedJsonFields {
    let mut leaves = Vec::new();
    collect_leaf_fields(body, "", 0, &mut leaves);

    let mut previews = Vec::new();
    let mut best_plan: Option<(u32, String)> = None;
    let mut best_rem: Option<(u32, String)> = None;
    let mut best_used: Option<(u32, String)> = None;
    let mut best_total: Option<(u32, String)> = None;
    let mut best_pct: Option<(u32, String)> = None;
    let mut best_reset: Option<(u32, String)> = None;

    let mut has_usd = false;
    let mut has_cny = false;
    let mut has_credits = false;
    let mut has_times = false;

    for (path, v) in &leaves {
        let leaf_key = path.rsplit('.').next().unwrap_or(path);
        let key_lower = leaf_key.to_ascii_lowercase();
        let path_lower = path.to_ascii_lowercase();
        let sensitive = is_sensitive_json_key(&key_lower);

        if previews.len() < MAX_FIELD_PREVIEWS {
            let (vtype, sample) = match v {
                Value::Number(n) => (
                    "number".to_string(),
                    if sensitive { "[REDACTED]".into() } else { n.to_string() },
                ),
                Value::Bool(b) => ("bool".to_string(), b.to_string()),
                Value::String(s) => (
                    "string".to_string(),
                    if sensitive {
                        "[REDACTED]".into()
                    } else {
                        let red = LogVault::redact(s);
                        if red.chars().count() > 64 {
                            format!("{}...", red.chars().take(61).collect::<String>())
                        } else {
                            red
                        }
                    },
                ),
                _ => ("other".to_string(), String::new()),
            };
            if !sample.is_empty() {
                previews.push(JsonFieldPreview {
                    path: path.clone(),
                    value_type: vtype,
                    sample,
                });
            }
        }

        if sensitive {
            continue;
        }

        if key_lower.contains("usd") || path_lower.contains("dollar") {
            has_usd = true;
        }
        if key_lower.contains("cny") || key_lower.contains("rmb") {
            has_cny = true;
        }
        if key_lower.contains("credit") {
            has_credits = true;
        }
        if key_lower.contains("times") || key_lower.contains("requests") {
            has_times = true;
        }
        if let Some(s) = v.as_str() {
            if key_lower.contains("currency") {
                if s.eq_ignore_ascii_case("USD") {
                    has_usd = true;
                } else if s.eq_ignore_ascii_case("CNY") || s.eq_ignore_ascii_case("RMB") {
                    has_cny = true;
                }
            }
        }

        let is_num = num_f64(Some(v)).is_some();

        // 1. Plan name candidate
        if let Some(s) = v.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 40
                && !trimmed.starts_with("http")
                && !looks_like_timestamp_value(v)
                && !is_num
            {
                let score = if matches!(
                    key_lower.as_str(),
                    "tier" | "plan_name" | "planname" | "plan" | "package_name" | "packagename"
                ) {
                    100
                } else if path_lower.contains("plan.") && matches!(key_lower.as_str(), "title" | "name") {
                    95
                } else if key_lower.contains("plan")
                    || key_lower.contains("tier")
                    || key_lower.contains("subscription")
                    || key_lower.contains("package")
                    || key_lower.contains("vip")
                {
                    80
                } else {
                    0
                };
                if score > 0 && best_plan.as_ref().is_none_or(|(bs, _)| score > *bs) {
                    best_plan = Some((score, path.clone()));
                }
            }
        }

        // 2. Reset timestamp candidate
        if looks_like_timestamp_value(v) {
            let score = if key_lower.contains("reset") {
                100
            } else if key_lower.contains("expire") || key_lower.contains("periodend") || key_lower.contains("end_time") {
                80
            } else {
                0
            };
            if score > 0 && best_reset.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best_reset = Some((score, path.clone()));
            }
        }

        if !is_num {
            continue;
        }

        // 3. Used percent candidate
        if (key_lower.contains("percent") || key_lower.contains("ratio") || key_lower.contains("utilization"))
            && !key_lower.contains("remain")
            && !key_lower.contains("left")
        {
            let score = if key_lower.contains("used") || key_lower.contains("usage") {
                100
            } else {
                80
            };
            if best_pct.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best_pct = Some((score, path.clone()));
            }
            continue;
        }

        // 4. Remaining / balance candidate
        let rem_score = if matches!(
            key_lower.as_str(),
            "totalbalance"
                | "total_balance"
                | "remainingcredits"
                | "remaining_credits"
                | "total_available"
                | "available_balance"
                | "balanceusd"
                | "balance_usd"
        ) {
            100
        } else if matches!(key_lower.as_str(), "remaining" | "remain" | "balance" | "available" | "quota") {
            90
        } else if key_lower.contains("remain")
            || key_lower.contains("balance")
            || key_lower.contains("available")
            || key_lower.contains("left")
        {
            75
        } else {
            0
        };
        if rem_score > 0 && best_rem.as_ref().is_none_or(|(bs, _)| rem_score > *bs) {
            best_rem = Some((rem_score, path.clone()));
        }

        // 5. Used candidate
        let used_score = if matches!(
            key_lower.as_str(),
            "total_used" | "total_usage" | "used_quota" | "used_credits" | "usedcredits"
        ) {
            100
        } else if matches!(key_lower.as_str(), "used" | "usage" | "consumed" | "spent") {
            90
        } else if key_lower.contains("used") || key_lower.contains("usage") || key_lower.contains("consumed") {
            70
        } else {
            0
        };
        if used_score > 0 && best_used.as_ref().is_none_or(|(bs, _)| used_score > *bs) {
            best_used = Some((used_score, path.clone()));
        }

        // 6. Total / limit candidate (exclude total_balance / total_used / total_usage)
        if !key_lower.contains("balance") && !key_lower.contains("used") && !key_lower.contains("usage") && !key_lower.contains("available") {
            let total_score = if matches!(
                key_lower.as_str(),
                "limitcredits"
                    | "limit_credits"
                    | "total_credits"
                    | "hard_limit_usd"
                    | "system_hard_limit_usd"
                    | "total_quota"
                    | "max_quota"
            ) {
                100
            } else if matches!(key_lower.as_str(), "limit" | "total" | "cap" | "granted" | "allowance") {
                88
            } else if key_lower.contains("limit") || key_lower.contains("total") || key_lower.contains("quota") {
                70
            } else {
                0
            };
            if total_score > 0 && best_total.as_ref().is_none_or(|(bs, _)| total_score > *bs) {
                best_total = Some((total_score, path.clone()));
            }
        }
    }

    let detected_preset = if body.get("designPlanWindows").is_some()
        || body.pointer("/data/designPlanWindows").is_some()
        || body.pointer("/apiWallet/balanceUsd").is_some()
    {
        Some("opendesign".to_string())
    } else if body.pointer("/data/totalBalance").is_some()
        || (body.pointer("/data/chargeBalance").is_some() && body.pointer("/data/balance").is_some())
    {
        Some("siliconflow".to_string())
    } else if body.pointer("/data/total_available").is_some()
        || body.pointer("/data/unlimited_quota").is_some()
        || (body.pointer("/data/quota").is_some() && body.pointer("/data/used_quota").is_some())
    {
        Some("newapi".to_string())
    } else if body.get("hard_limit_usd").is_some() || body.get("system_hard_limit_usd").is_some() {
        Some("openai_billing".to_string())
    } else if best_rem.is_some() || best_pct.is_some() || (best_used.is_some() && best_total.is_some()) {
        Some("generic".to_string())
    } else {
        None
    };

    let unit = if detected_preset.as_deref() == Some("siliconflow") {
        "cny".to_string()
    } else if has_usd {
        "usd".to_string()
    } else if has_cny {
        "cny".to_string()
    } else if has_credits {
        "credits".to_string()
    } else if has_times {
        "times".to_string()
    } else if best_pct.is_some() && best_rem.is_none() {
        "percent".to_string()
    } else {
        "auto".to_string()
    };

    AutoDetectedJsonFields {
        plan_name_path: best_plan.map(|(_, p)| p),
        remaining_path: best_rem.map(|(_, p)| p),
        used_path: best_used.map(|(_, p)| p),
        total_path: best_total.map(|(_, p)| p),
        used_percent_path: best_pct.map(|(_, p)| p),
        reset_at_path: best_reset.map(|(_, p)| p),
        unit,
        detected_preset,
        field_previews: previews,
    }
}

fn capitalize_first(s: &str) -> String {
    let trimmed = s.trim();
    let mut chs = trimmed.chars();
    let Some(first) = chs.next() else {
        return String::new();
    };
    let mut out = String::new();
    out.extend(first.to_uppercase());
    out.push_str(chs.as_str());
    out
}

fn format_compact_num(v: f64) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let abs = v.abs();
    if abs >= 1_000_000.0 {
        format!("{:.1}M", v / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{:.1}k", v / 1_000.0)
    } else if (v - v.round()).abs() < 0.005 {
        format!("{:.0}", v.round())
    } else {
        format!("{:.2}", v)
    }
}

pub fn parse_siliconflow_user_info(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    cred_fingerprint: Option<String>,
) -> Option<LimitProviderStatus> {
    if body.get("status").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    if let Some(code) = body.get("code").and_then(|v| v.as_i64()) {
        if !matches!(code, 20000 | 200 | 0) {
            return None;
        }
    }
    let data = body.get("data").unwrap_or(body);
    let total_opt = num_f64(data.get("totalBalance")).filter(|v| *v >= 0.0);
    let gift_opt = num_f64(data.get("balance")).filter(|v| *v >= 0.0);
    let charge_opt = num_f64(data.get("chargeBalance")).filter(|v| *v >= 0.0);
    // Require at least one SiliconFlow-specific field so we don't misclassify generic `{ balance }`
    if total_opt.is_none() && charge_opt.is_none() {
        return None;
    }
    let total = total_opt
        .or_else(|| match (gift_opt, charge_opt) {
            (Some(g), Some(c)) => Some(g + c),
            (Some(g), None) => Some(g),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        })?;

    let mut windows = vec![make_window(
        "账户余额",
        if total > 0.0 { 0.0 } else { 100.0 },
        None,
        None,
        Some(format!("¥{:.2}", total)),
    )];
    if let (Some(charge), Some(gift)) = (charge_opt, gift_opt) {
        if charge > 0.0 && gift > 0.0 {
            windows.push(make_window(
                "充值/赠送",
                0.0,
                None,
                None,
                Some(format!("充 ¥{:.2} / 赠 ¥{:.2}", charge, gift)),
            ));
        }
    }
    let plan_label = match data.get("role").and_then(|v| v.as_str()).map(str::trim) {
        Some(role) if !role.is_empty() && role != "normal" => Some(capitalize_first(role)),
        _ => Some("按量计费".into()),
    };
    Some(finish_status(
        id,
        label,
        source.into(),
        "payg",
        plan_label,
        windows,
        "未返回硅基流动余额",
        Some(total),
        Some("CNY".into()),
        cred_fingerprint,
    ))
}

/// Probes SiliconFlow (`GET {base}/v1/user/info`) using a Bearer API key.
pub async fn probe_siliconflow_with_key(
    client: &reqwest::Client,
    id: &str,
    label: &str,
    source: String,
    key: &str,
    base_url: Option<&str>,
) -> LimitProviderStatus {
    let base = normalize_provider_base_url(base_url, "https://api.siliconflow.cn");
    let url = format!("{}/v1/user/info", base);
    if let Err(e) = validate_plan_probe_url(&url) {
        return error_status(id, label, source, e);
    }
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
                source,
                format!("查询硅基流动余额失败（{}）", friendly_reqwest_error(&e)),
            );
        }
    };
    if let Err(e) = verify_response_same_origin(&url, resp.url()) {
        return error_status(id, label, source, e);
    }
    if !resp.status().is_success() {
        return error_status(
            id,
            label,
            source,
            format!("查询硅基流动余额失败（HTTP {}）", resp.status().as_u16()),
        );
    }
    let body = match crate::crypto_util::read_json_value(resp).await {
        Ok(v) => v,
        Err(e) => {
            return error_status(
                id,
                label,
                source,
                format!("读取硅基流动余额失败（{}）", friendly_parse_error_hint(&e)),
            );
        }
    };
    let fp = Some(cred_fingerprint_for(key, Some(&base)));
    let mut st = parse_siliconflow_user_info(id, label, &source, &body, fp).unwrap_or_else(|| {
        error_status(id, label, source, "硅基流动未返回有效余额字段".into())
    });
    if st.console_url.is_none() {
        st.console_url = derive_console_url_from_endpoint(&base)
            .or_else(|| default_console_url_for("siliconflow"));
    }
    st
}

/// Derives a safe console URL from a custom plan / relay endpoint URL.
/// Maps known official API hosts to their web console pages; for generic API
/// endpoints (`/api/...` or `/v1/...`), collapses to the site root origin.
/// Always passes through `sanitize_console_url`.
pub(crate) fn derive_console_url_from_endpoint(endpoint_url: &str) -> Option<String> {
    let trimmed = endpoint_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();

    let mapped: Option<&'static str> = if host == "api.siliconflow.cn" || host.ends_with(".siliconflow.cn") {
        Some("https://cloud.siliconflow.cn/account/ak")
    } else if host == "api.siliconflow.com" || host.ends_with(".siliconflow.com") {
        Some("https://cloud.siliconflow.com/account/ak")
    } else if host == "open-design.ai" || host.ends_with(".open-design.ai") {
        Some("https://open-design.ai/cloud/dashboard")
    } else if host == "api.deepseek.com" || host.ends_with(".deepseek.com") {
        Some("https://platform.deepseek.com/usage")
    } else if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        Some("https://openrouter.ai/settings/credits")
    } else if host == "api.minimaxi.com" || host.ends_with(".minimaxi.com") {
        Some("https://platform.minimaxi.com/user-center/payment/balance")
    } else if host == "api.minimax.io" || host.ends_with(".minimax.io") {
        Some("https://platform.minimax.io/user-center/payment/balance")
    } else if host == "open.bigmodel.cn" || host.ends_with(".bigmodel.cn") {
        Some("https://open.bigmodel.cn/usercenter/proj-mgmt/apikeys")
    } else if host == "api.z.ai" || host == "zcode.z.ai" || host.ends_with(".z.ai") {
        Some("https://z.ai/manage-apikey/billing")
    } else if host == "api.kimi.com" || host == "api.moonshot.cn" {
        Some("https://platform.moonshot.cn/console/account")
    } else if host == "api.moonshot.ai" {
        Some("https://platform.moonshot.ai/console/account")
    } else {
        None
    };

    if let Some(known) = mapped {
        return crate::monitor::sanitize_console_url(known);
    }

    let path_lower = parsed.path().to_ascii_lowercase();
    let is_api_path = path_lower == "/api"
        || path_lower.starts_with("/api/")
        || path_lower == "/v1"
        || path_lower.starts_with("/v1/");
    if is_api_path {
        let mut root = parsed.clone();
        root.set_path("/");
        root.set_query(None);
        root.set_fragment(None);
        crate::monitor::sanitize_console_url(root.as_str())
    } else {
        crate::monitor::sanitize_console_url(trimmed)
    }
}

/// Parses an OpenDesign Cloud (`/api/v1/workspaces/<id>/billing/snapshot`) response payload.
pub fn parse_opendesign_billing_snapshot(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
) -> Option<LimitProviderStatus> {
    let root = if body.get("designPlanWindows").is_some()
        || body.get("apiWallet").is_some()
        || body.get("plan").is_some()
    {
        body
    } else if let Some(d) = body.get("data") {
        d
    } else {
        body
    };

    let raw_windows = root.get("designPlanWindows").and_then(|v| v.as_array());
    let wallet_bal = root
        .get("apiWallet")
        .and_then(|w| num_f64(w.get("balanceUsd")))
        .filter(|v| *v >= 0.0);

    if raw_windows.is_none() && wallet_bal.is_none() {
        return None;
    }

    let plan_label = root
        .pointer("/plan/tier")
        .and_then(|v| v.as_str())
        .map(capitalize_first)
        .filter(|s| !s.is_empty());

    let mut windows: Vec<LimitWindowItem> = Vec::new();
    let mut has_plan_window = false;

    if let Some(arr) = raw_windows {
        for item in arr {
            let Some(limit) = num_f64(item.get("limitCredits")).filter(|v| *v > 0.0) else {
                continue;
            };
            let Some(remaining) = num_f64(item.get("remainingCredits")).filter(|v| *v >= 0.0)
            else {
                continue;
            };
            let kind = item
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let (win_label, default_secs) = match kind.to_ascii_lowercase().as_str() {
                "7d" => ("7天窗口".to_string(), Some(7 * 86400)),
                "5h" => ("5h 窗口".to_string(), Some(5 * 3600)),
                "24h" | "1d" => ("24h 窗口".to_string(), Some(86400)),
                "" => ("套餐窗口".to_string(), None),
                other => (format!("{} 窗口", other), None),
            };
            let reset_at = parse_timestamp_to_unix_secs(item.get("resetsAt"));
            let start_at = parse_timestamp_to_unix_secs(item.get("windowStart"));
            let span_secs = default_secs.or_else(|| {
                reset_at
                    .zip(start_at)
                    .and_then(|(r, s)| (r > s).then_some(r - s))
            });
            let used_pct = (((limit - remaining).max(0.0) / limit) * 100.0).clamp(0.0, 100.0);
            let bal_text = Some(format!(
                "{} / {}",
                format_compact_num(remaining),
                format_compact_num(limit)
            ));
            windows.push(make_window(&win_label, used_pct, reset_at, span_secs, bal_text));
            has_plan_window = true;
        }
    }

    let mut native_balance = None;
    let mut native_currency = None;
    if let Some(bal) = wallet_bal {
        native_balance = Some(bal);
        native_currency = Some("USD".to_string());
        windows.push(make_window(
            "API 钱包",
            if bal > 0.0 { 0.0 } else { 100.0 },
            None,
            None,
            Some(format!("${:.2}", bal)),
        ));
    }

    if windows.is_empty() {
        return None;
    }

    let billing_mode = if has_plan_window { "subscription" } else { "payg" };
    Some(finish_status(
        id,
        label,
        source.into(),
        billing_mode,
        plan_label,
        windows,
        "未能解析 OpenDesign 套餐快照",
        native_balance,
        native_currency,
        None,
    ))
}

pub(super) fn parse_newapi_or_user_self_json(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    scale_divisor: Option<f64>,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    if body.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    let data = body.get("data").unwrap_or(body);
    let unit = scale_divisor.filter(|v| *v > 0.0).unwrap_or(500_000.0);

    // Format 1: /api/usage/token/
    if data.get("unlimited_quota").and_then(|v| v.as_bool()) == Some(true) {
        return Some(finish_status(
            id,
            label,
            source.into(),
            "unlimited",
            Some("无限额度".into()),
            vec![make_window("账号余额", 0.0, None, None, Some("无限".into()))],
            "",
            None,
            None,
            fp,
        ));
    }
    if let Some(avail_raw) = num_f64(data.get("total_available")).filter(|v| *v >= 0.0) {
        let rem = avail_raw / unit;
        let used = num_f64(data.get("total_used"))
            .filter(|v| *v >= 0.0)
            .map(|v| v / unit)
            .unwrap_or(0.0);
        let tot = rem + used;
        let pct = if tot > 0.0 { (used / tot) * 100.0 } else { 0.0 };
        return Some(finish_status(
            id,
            label,
            source.into(),
            "payg",
            Some("NewAPI".into()),
            vec![make_window("账号余额", pct, None, None, Some(format!("${:.2}", rem)))],
            "",
            Some(rem),
            Some("USD".into()),
            fp,
        ));
    }

    // Format 2: /api/user/self (`quota` + `used_quota`)
    if let Some(quota_raw) = num_f64(data.get("quota")).filter(|v| *v >= 0.0) {
        if data.get("used_quota").is_some() || data.get("username").is_some() {
            let rem = quota_raw / unit;
            let used = num_f64(data.get("used_quota"))
                .filter(|v| *v >= 0.0)
                .map(|v| v / unit)
                .unwrap_or(0.0);
            let tot = rem + used;
            let pct = if tot > 0.0 { (used / tot) * 100.0 } else { 0.0 };
            let group_label = data
                .get("group")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(capitalize_first)
                .or_else(|| Some("NewAPI".into()));
            return Some(finish_status(
                id,
                label,
                source.into(),
                "payg",
                group_label,
                vec![make_window("账号余额", pct, None, None, Some(format!("${:.2}", rem)))],
                "",
                Some(rem),
                Some("USD".into()),
                fp,
            ));
        }
    }
    None
}

pub(super) fn parse_credits_json(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    let data = body.get("data").unwrap_or(body);
    // OpenRouter style: total_credits + total_usage
    if let (Some(total), Some(used)) = (
        num_f64(data.get("total_credits")).filter(|v| *v >= 0.0),
        num_f64(data.get("total_usage")).filter(|v| *v >= 0.0),
    ) {
        let rem = (total - used).max(0.0);
        let pct = if total > 0.0 { (used / total) * 100.0 } else { 100.0 };
        return Some(finish_status(
            id,
            label,
            source.into(),
            "payg",
            Some("Credits".into()),
            vec![make_window("账户余额", pct, None, None, Some(format!("${:.2}", rem)))],
            "",
            Some(rem),
            Some("USD".into()),
            fp,
        ));
    }
    // OpenAI legacy credit_grants style: total_granted / total_used / total_available
    if let Some(avail) = num_f64(data.get("total_available")).filter(|v| *v >= 0.0) {
        if data.get("total_granted").is_some() {
            let granted = num_f64(data.get("total_granted")).filter(|v| *v > 0.0);
            let used = num_f64(data.get("total_used")).filter(|v| *v >= 0.0).unwrap_or(0.0);
            let pct = match granted {
                Some(g) => (used / g) * 100.0,
                None => if avail > 0.0 { 0.0 } else { 100.0 },
            };
            return Some(finish_status(
                id,
                label,
                source.into(),
                "payg",
                Some("Credits".into()),
                vec![make_window("账户余额", pct, None, None, Some(format!("${:.2}", avail)))],
                "",
                Some(avail),
                Some("USD".into()),
                fp,
            ));
        }
    }
    None
}

pub(super) fn parse_openai_billing_json(
    id: &str,
    label: &str,
    source: &str,
    sub_body: &Value,
    usage_body: Option<&Value>,
    fp: Option<String>,
) -> Option<LimitProviderStatus> {
    let hard_limit = num_f64(sub_body.get("hard_limit_usd"))
        .or_else(|| num_f64(sub_body.get("system_hard_limit_usd")))
        .or_else(|| num_f64(sub_body.get("soft_limit_usd")))
        .filter(|v| *v > 0.0)?;
    let used_usd = usage_body
        .and_then(|u| num_f64(u.get("total_usage")))
        .filter(|v| *v >= 0.0)
        .map(|cents| cents / 100.0)
        .unwrap_or(0.0);
    let remaining = (hard_limit - used_usd).max(0.0);
    let pct = ((used_usd / hard_limit) * 100.0).clamp(0.0, 100.0);
    let plan_label = sub_body
        .pointer("/plan/title")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| Some("Billing".into()));
    let reset_at = parse_timestamp_to_unix_secs(sub_body.get("access_until"));
    Some(finish_status(
        id,
        label,
        source.into(),
        "payg",
        plan_label,
        vec![make_window(
            "账户余额",
            pct,
            reset_at,
            None,
            Some(format!("${:.2}", remaining)),
        )],
        "",
        Some(remaining),
        Some("USD".into()),
        fp,
    ))
}

pub(super) fn parse_json_with_paths(
    id: &str,
    label: &str,
    source: &str,
    body: &Value,
    plan_name_path: Option<&str>,
    used_path: Option<&str>,
    remaining_path: Option<&str>,
    total_path: Option<&str>,
    used_percent_path: Option<&str>,
    reset_at_path: Option<&str>,
    window_label: Option<&str>,
    unit: &str,
    scale_divisor: Option<f64>,
    fp: Option<String>,
) -> Result<LimitProviderStatus, String> {
    let div = scale_divisor.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(1.0);
    let plan_label = plan_name_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let used_val = used_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .filter(|v| *v >= 0.0)
        .map(|v| v / div);
    let rem_val = remaining_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .filter(|v| *v >= 0.0)
        .map(|v| v / div);
    let total_val = total_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .filter(|v| *v > 0.0)
        .map(|v| v / div);
    let raw_pct = used_percent_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| num_f64(Some(v)))
        .map(|p| {
            let is_ratio = used_percent_path
                .is_some_and(|path| path.to_ascii_lowercase().contains("ratio"));
            if is_ratio && (0.0..=1.0).contains(&p) {
                p * 100.0
            } else {
                p
            }
        })
        .map(|p| p.clamp(0.0, 100.0));
    let reset_at = reset_at_path
        .and_then(|p| extract_json_path(body, p))
        .and_then(|v| parse_timestamp_to_unix_secs(Some(v)));

    let effective_rem = rem_val.or_else(|| {
        total_val
            .zip(used_val)
            .map(|(t, u)| (t - u).max(0.0))
    });

    let used_percent = if let Some(p) = raw_pct {
        p
    } else if let (Some(u), Some(t)) = (used_val, total_val) {
        ((u / t) * 100.0).clamp(0.0, 100.0)
    } else if let (Some(r), Some(t)) = (rem_val, total_val) {
        (((t - r).max(0.0) / t) * 100.0).clamp(0.0, 100.0)
    } else if let (Some(u), Some(r)) = (used_val, rem_val) {
        let tot = u + r;
        if tot > 0.0 { ((u / tot) * 100.0).clamp(0.0, 100.0) } else { 0.0 }
    } else if let Some(r) = effective_rem {
        if r > 0.0 { 0.0 } else { 100.0 }
    } else {
        return Err("未能按配置的 JSON 路径提取到有效余额或百分比数值".into());
    };

    let mut native_balance = None;
    let mut native_currency = None;
    let unit_norm = unit.trim().to_ascii_lowercase();
    let balance_text = match (unit_norm.as_str(), effective_rem) {
        ("usd", Some(r)) => {
            native_balance = Some(r);
            native_currency = Some("USD".into());
            Some(format!("${:.2}", r))
        }
        ("cny", Some(r)) => {
            native_balance = Some(r);
            native_currency = Some("CNY".into());
            Some(format!("¥{:.2}", r))
        }
        ("credits", Some(r)) => match total_val {
            Some(t) => Some(format!("{} / {}", format_compact_num(r), format_compact_num(t))),
            None => Some(format!("{} 积分", format_compact_num(r))),
        },
        ("times", Some(r)) => match total_val {
            Some(t) => Some(format!("{} / {} 次", format_compact_num(r), format_compact_num(t))),
            None => Some(format!("{} 次", format_compact_num(r))),
        },
        ("percent", _) => None,
        (_, Some(r)) => match total_val {
            Some(t) => Some(format!("{} / {}", format_compact_num(r), format_compact_num(t))),
            None => Some(format_compact_num(r)),
        },
        _ => None,
    };

    let billing_mode = if matches!(unit_norm.as_str(), "usd" | "cny") && reset_at.is_none() {
        "payg"
    } else if raw_pct.is_some()
        || reset_at.is_some()
        || matches!(unit_norm.as_str(), "percent" | "credits" | "times")
    {
        "subscription"
    } else {
        "payg"
    };

    let w_label = window_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("套餐额度");

    Ok(finish_status(
        id,
        label,
        source.into(),
        billing_mode,
        plan_label,
        vec![make_window(w_label, used_percent, reset_at, None, balance_text)],
        "未解析到有效窗口数据",
        native_balance,
        native_currency,
        fp,
    ))
}
