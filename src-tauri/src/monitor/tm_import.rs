use crate::config::{
    AppConfig, CurrencyCode, StoredLimitCredential, WindowBehavior, WindowsBackdrop,
};
use crate::monitor::tokscale::{
    infer_provider_from_model, normalize_client_id, DailyClientModelRecord,
};
use crate::monitor::{TokenMonitorImportInfo, TokenMonitorImportResult};
use crate::AppError;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub fn default_token_monitor_dir() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("TOKEN_MONITOR_SHARED_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    dirs::config_dir().map(|d| d.join("Token Monitor"))
}

fn num_u64(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0).round() as u64))
            .unwrap_or(0),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .map(|f| f.max(0.0).round() as u64)
            .unwrap_or(0),
        _ => 0,
    }
}

fn num_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).unwrap_or(0.0),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn parse_tm_daily_history(raw: &str) -> Result<Vec<DailyClientModelRecord>, AppError> {
    let val: Value = serde_json::from_str(raw)?;
    let mut records: HashMap<(String, String, String), DailyClientModelRecord> = HashMap::new();

    for section in ["days", "liveDays"] {
        let Some(days_obj) = val.get(section).and_then(|v| v.as_object()) else {
            continue;
        };
        for (date_key, day_val) in days_obj {
            let date: String = day_val
                .get("date")
                .and_then(|v| v.as_str())
                .unwrap_or(date_key.as_str())
                .chars()
                .take(10)
                .collect();
            if date.len() != 10 {
                continue;
            }
            let obs_iter: Vec<&Value> = match day_val.get("observations") {
                Some(Value::Object(map)) => map.values().collect(),
                Some(Value::Array(arr)) => arr.iter().collect(),
                _ => continue,
            };
            for obs in obs_iter {
                let client_id = normalize_client_id(
                    obs.get("client")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown"),
                );
                let model = obs
                    .get("modelId")
                    .or_else(|| obs.get("model"))
                    .or_else(|| obs.get("model_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown")
                    .to_string();
                let total = num_u64(obs.get("tokens").or_else(|| obs.get("totalTokens")));
                let cost = num_f64(obs.get("cost").or_else(|| obs.get("costUsd"))).max(0.0);
                let messages = num_u64(obs.get("messages").or_else(|| obs.get("messageCount")));
                if total == 0 && cost == 0.0 && messages == 0 {
                    continue;
                }
                let output = num_u64(
                    obs.get("outputTokens")
                        .or_else(|| obs.get("output_tokens")),
                );
                let cache_read = num_u64(
                    obs.get("cacheReadTokens")
                        .or_else(|| obs.get("cache_read_tokens")),
                );
                let cache_write = num_u64(
                    obs.get("cacheWriteTokens")
                        .or_else(|| obs.get("cache_write_tokens")),
                );
                let reasoning = num_u64(
                    obs.get("reasoningTokens")
                        .or_else(|| obs.get("reasoning_tokens")),
                );
                let known = output
                    .saturating_add(cache_read)
                    .saturating_add(cache_write);
                let input = total.saturating_sub(known);
                let provider = obs
                    .get("providerId")
                    .or_else(|| obs.get("provider"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"))
                    .map(ToString::to_string)
                    .unwrap_or_else(|| infer_provider_from_model(&model, &client_id));

                let key = (date.clone(), client_id.clone(), model.clone());
                let entry = records.entry(key).or_insert_with(|| DailyClientModelRecord {
                    date: date.clone(),
                    client_id: client_id.clone(),
                    model: model.clone(),
                    provider: provider.clone(),
                    input_tokens: 0,
                    output_tokens: 0,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    reasoning_tokens: 0,
                    total_tokens: 0,
                    cost_usd: 0.0,
                    message_count: 0,
                    source: "imported".to_string(),
                });
                if total >= entry.total_tokens {
                    entry.input_tokens = input;
                    entry.output_tokens = output;
                    entry.cache_read_tokens = cache_read;
                    entry.cache_write_tokens = cache_write;
                    entry.reasoning_tokens = reasoning;
                    entry.total_tokens = total;
                    entry.cost_usd = cost.max(entry.cost_usd);
                    entry.message_count = messages.max(entry.message_count);
                }
            }
        }
    }

    let mut list: Vec<DailyClientModelRecord> = records.into_values().collect();
    list.sort_by(|a, b| {
        a.date
            .cmp(&b.date)
            .then_with(|| a.client_id.cmp(&b.client_id))
            .then_with(|| a.model.cmp(&b.model))
    });
    Ok(list)
}

fn find_first_string(val: &Value, keys: &[&str]) -> Option<String> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let obj = val.as_object()?;
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    // Check one level deeper for named profiles (e.g. openrouterProfiles / thirdPartyProfiles)
    for v in obj.values() {
        if let Some(inner) = v.as_object() {
            for k in keys {
                if let Some(s) = inner.get(*k).and_then(|x| x.as_str()) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Extracts non-empty limit provider credentials from Token Monitor's `credentials.json`.
/// Never writes plaintext back; caller persists into DPAPI-encrypted `secrets.enc`.
pub fn extract_tm_credentials(raw: &str) -> HashMap<String, StoredLimitCredential> {
    let mut out = HashMap::new();
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return out;
    };
    let creds_root = root.get("credentials").unwrap_or(&root);
    let Some(obj) = creds_root.as_object() else {
        return out;
    };

    let secret_keys = &[
        "apiKey",
        "api_key",
        "token",
        "accessToken",
        "access_token",
        "cookie",
        "webCookie",
        "webAccessToken",
        "sessionToken",
        "sessionKey",
    ];
    let url_keys = &["baseUrl", "base_url", "apiHost", "enterpriseHost", "region"];

    let provider_aliases: &[(&str, &[&str])] = &[
        ("deepseek", &["deepseek", "deepseekApiKey"]),
        ("minimax", &["minimax", "minimaxApiKey"]),
        ("kimi", &["kimi", "kimiApiKey", "kimiWebAccessToken"]),
        ("zai", &["zai", "glm", "zaiApiKey"]),
        ("openrouter", &["openrouter", "openrouterProfiles", "openrouterApiKey"]),
        ("copilot", &["copilot", "copilotApiToken", "copilotToken"]),
        ("ollama", &["ollama", "ollamaCookie"]),
        ("claude", &["claude", "claudeWebCookie"]),
        ("cursor", &["cursor", "cursorSessionToken"]),
        ("thirdparty", &["thirdparty", "thirdParty", "thirdPartyProfiles"]),
    ];

    for (provider_id, keys) in provider_aliases {
        for key in *keys {
            if let Some(val) = obj.get(*key) {
                if let Some(secret) = find_first_string(val, secret_keys) {
                    let base_url = find_first_string(val, url_keys);
                    out.insert(
                        (*provider_id).to_string(),
                        StoredLimitCredential {
                            secret,
                            base_url,
                            source: "imported".to_string(),
                        },
                    );
                    break;
                }
            }
        }
    }

    out
}

pub fn apply_tm_settings_to_config(raw: &str, cfg: &mut AppConfig) -> bool {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    let Some(obj) = val.as_object() else {
        return false;
    };

    let mut applied = false;

    if let Some(cur) = obj.get("currency").and_then(|v| v.as_str()) {
        if cur.eq_ignore_ascii_case("USD") {
            cfg.monitor.currency = CurrencyCode::USD;
            applied = true;
        } else if cur.eq_ignore_ascii_case("CNY") {
            cfg.monitor.currency = CurrencyCode::CNY;
            applied = true;
        }
    }

    if let Some(op) = obj.get("glassOpacity").and_then(|v| v.as_f64()) {
        let pct = if op <= 1.0 && op >= 0.0 {
            (op * 100.0).round() as u8
        } else {
            op.clamp(0.0, 100.0).round() as u8
        };
        cfg.appearance.glass_opacity = pct;
        applied = true;
    }

    if let Some(blur) = obj.get("glassBlur").and_then(|v| v.as_f64()) {
        cfg.appearance.glass_blur = blur.clamp(0.0, 64.0).round() as u8;
        applied = true;
    }

    if let Some(zoom) = obj.get("zoomFactor").and_then(|v| v.as_f64()) {
        let pct = if zoom <= 3.0 {
            (zoom * 100.0).round() as u16
        } else {
            zoom.round() as u16
        };
        cfg.appearance.ui_zoom = pct.clamp(70, 160);
        applied = true;
    }

    if let Some(bd) = obj.get("windowsBackdrop").and_then(|v| v.as_str()) {
        let lower = bd.trim().to_ascii_lowercase();
        if lower.contains("blur") || lower.contains("accent") {
            cfg.appearance.windows_backdrop = WindowsBackdrop::Blur;
            applied = true;
        } else if lower.contains("acrylic") {
            cfg.appearance.windows_backdrop = WindowsBackdrop::Acrylic;
            applied = true;
        }
    }

    if let Some(wb) = obj.get("windowBehavior").and_then(|v| v.as_str()) {
        match wb.trim().to_ascii_lowercase().as_str() {
            "floating" | "topmost" => {
                cfg.window_behavior = WindowBehavior::Topmost;
                applied = true;
            }
            "desktop" => {
                cfg.window_behavior = WindowBehavior::Desktop;
                applied = true;
            }
            "normal" => {
                cfg.window_behavior = WindowBehavior::Normal;
                applied = true;
            }
            _ => {}
        }
    }

    if let Some(sc) = obj.get("windowToggleShortcut").and_then(|v| v.as_str()) {
        let trimmed = sc.trim();
        if !trimmed.is_empty() && trimmed.len() <= 40 {
            cfg.toggle_panel_shortcut = trimmed.to_string();
            applied = true;
        }
    }

    if let Some(side) = obj.get("edgeDockSide").and_then(|v| v.as_str()) {
        if side.eq_ignore_ascii_case("left") {
            cfg.edge_dock_side = "left".to_string();
            applied = true;
        } else if side.eq_ignore_ascii_case("right") {
            cfg.edge_dock_side = "right".to_string();
            applied = true;
        }
    }

    applied
}

pub fn detect_import_in_dir(dir: &Path, cfg: &AppConfig) -> TokenMonitorImportInfo {
    let history_path = dir.join("daily-history-archive.json");
    let settings_path = dir.join("settings.json");
    let creds_path = dir.join("credentials.json");

    let history_days = if history_path.is_file() {
        fs::read_to_string(&history_path)
            .ok()
            .and_then(|raw| parse_tm_daily_history(&raw).ok())
            .map(|rows| {
                let unique: HashSet<String> = rows.into_iter().map(|r| r.date).collect();
                unique.len()
            })
            .unwrap_or(0)
    } else {
        0
    };

    let credentials_count = if creds_path.is_file() {
        fs::read_to_string(&creds_path)
            .ok()
            .map(|raw| extract_tm_credentials(&raw).len())
            .unwrap_or(0)
    } else {
        0
    };

    let has_settings = settings_path.is_file();
    let detected = dir.is_dir() && (history_days > 0 || credentials_count > 0 || has_settings);

    TokenMonitorImportInfo {
        detected,
        source_dir: if detected {
            Some(dir.display().to_string())
        } else {
            None
        },
        history_days,
        credentials_count,
        has_settings,
        already_imported: cfg.monitor.imported_tm_at_unix.is_some(),
        dismissed: cfg.monitor.dismissed_tm_import,
    }
}

pub fn perform_import_from_dir(
    dir: &Path,
    include_settings: bool,
    include_credentials: bool,
    cfg: &mut AppConfig,
) -> Result<
    (
        TokenMonitorImportResult,
        Vec<DailyClientModelRecord>,
        HashMap<String, StoredLimitCredential>,
    ),
    AppError,
> {
    if !dir.is_dir() {
        return Err(AppError::Io("未检测到本机 Token Monitor 数据目录".into()));
    }

    let mut imported_records = Vec::new();
    let history_path = dir.join("daily-history-archive.json");
    if history_path.is_file() {
        if let Ok(raw) = fs::read_to_string(&history_path) {
            if let Ok(rows) = parse_tm_daily_history(&raw) {
                imported_records = rows;
            }
        }
    }
    let unique_days: HashSet<&str> = imported_records.iter().map(|r| r.date.as_str()).collect();
    let imported_days = unique_days.len();

    let mut imported_settings = false;
    if include_settings {
        let settings_path = dir.join("settings.json");
        if settings_path.is_file() {
            if let Ok(raw) = fs::read_to_string(&settings_path) {
                imported_settings = apply_tm_settings_to_config(&raw, cfg);
            }
        }
    }

    let mut imported_creds = HashMap::new();
    if include_credentials {
        let creds_path = dir.join("credentials.json");
        if creds_path.is_file() {
            if let Ok(raw) = fs::read_to_string(&creds_path) {
                imported_creds = extract_tm_credentials(&raw);
            }
        }
    }

    let imported_credentials = imported_creds.len();
    let message = format!(
        "已导入 {} 天历史用量、{} 项加密凭据{}",
        imported_days,
        imported_credentials,
        if imported_settings {
            "及外观/偏好设置"
        } else {
            ""
        }
    );

    Ok((
        TokenMonitorImportResult {
            imported_days,
            imported_credentials,
            imported_settings,
            message,
        },
        imported_records,
        imported_creds,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_token_monitor_history_settings_and_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let history_json = r#"{
            "version": 1,
            "days": {
                "2026-10-15": {
                    "date": "2026-10-15",
                    "observations": {
                        "[\"claude\",\"claude-sonnet-4\"]": {
                            "client": "claude",
                            "modelId": "claude-sonnet-4",
                            "tokens": 50000,
                            "outputTokens": 5000,
                            "cacheReadTokens": 20000,
                            "cost": 0.45,
                            "messages": 12
                        }
                    }
                },
                "2026-10-16": {
                    "date": "2026-10-16",
                    "observations": {
                        "[\"antigravity-extension\",\"gemini-4-neon\"]": {
                            "client": "antigravity-extension",
                            "modelId": "gemini-4-neon",
                            "tokens": 120000,
                            "cost": 1.12,
                            "messages": 20
                        }
                    }
                }
            }
        }"#;
        let settings_json = r#"{
            "currency": "USD",
            "glassOpacity": 0.72,
            "glassBlur": 40,
            "zoomFactor": 1.15,
            "windowsBackdrop": "blur",
            "windowBehavior": "floating",
            "windowToggleShortcut": "Ctrl+Alt+T",
            "edgeDockSide": "left"
        }"#;
        let creds_json = r#"{
            "version": 1,
            "credentials": {
                "deepseek": { "apiKey": "sk-dummy-deepseek-0001" },
                "openrouter": { "default": { "apiKey": "sk-or-dummy-0002" } }
            }
        }"#;

        fs::write(dir.path().join("daily-history-archive.json"), history_json).unwrap();
        fs::write(dir.path().join("settings.json"), settings_json).unwrap();
        fs::write(dir.path().join("credentials.json"), creds_json).unwrap();

        let mut cfg = AppConfig::default();
        let info = detect_import_in_dir(dir.path(), &cfg);
        assert!(info.detected);
        assert_eq!(info.history_days, 2);
        assert_eq!(info.credentials_count, 2);
        assert!(info.has_settings);

        let (result, records, creds) = perform_import_from_dir(dir.path(), true, true, &mut cfg).unwrap();
        assert_eq!(result.imported_days, 2);
        assert_eq!(result.imported_credentials, 2);
        assert!(result.imported_settings);
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].client_id, "antigravity");
        assert_eq!(creds.get("deepseek").map(|c| c.secret.as_str()), Some("sk-dummy-deepseek-0001"));
        assert_eq!(creds.get("openrouter").map(|c| c.secret.as_str()), Some("sk-or-dummy-0002"));

        assert_eq!(cfg.monitor.currency, CurrencyCode::USD);
        assert_eq!(cfg.appearance.glass_opacity, 72);
        assert_eq!(cfg.appearance.glass_blur, 40);
        assert_eq!(cfg.appearance.ui_zoom, 115);
        assert_eq!(cfg.appearance.windows_backdrop, WindowsBackdrop::Blur);
        assert_eq!(cfg.window_behavior, WindowBehavior::Topmost);
        assert_eq!(cfg.toggle_panel_shortcut, "Ctrl+Alt+T");
        assert_eq!(cfg.edge_dock_side, "left");
    }
}
