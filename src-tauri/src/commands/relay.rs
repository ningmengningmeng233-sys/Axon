use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub fn list_saved_relays(
    state: State<'_, Arc<AppRuntimeState>>,
) -> Vec<crate::config::SavedRelayInfo> {
    state
        .secrets_store
        .as_ref()
        .and_then(|s| s.load_saved_relays().ok())
        .unwrap_or_default()
        .iter()
        .map(crate::config::SavedRelayRecord::to_info)
        .collect()
}

#[tauri::command]
pub fn save_relay_station(
    state: State<'_, Arc<AppRuntimeState>>,
    id: Option<String>,
    name: String,
    protocol: Option<String>,
    base_url: String,
    api_key: Option<String>,
    default_model: Option<String>,
) -> Result<Vec<crate::config::SavedRelayInfo>, AppError> {
    let store = state
        .secrets_store
        .as_ref()
        .ok_or_else(|| AppError::Config("加密保险库未就绪".into()))?;
    let clean_url = crate::fingerprint::clean_relay_base_url(&base_url);
    if clean_url.is_empty() {
        return Err(AppError::Config("请先填写中转站网址".into()));
    }
    let clean_name: String = {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            clean_url
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or("中转站")
                .chars()
                .take(24)
                .collect()
        } else {
            trimmed.chars().take(24).collect()
        }
    };
    let clean_proto = match protocol
        .as_deref()
        .unwrap_or("auto")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "openai" => "openai",
        "anthropic" | "claude" => "anthropic",
        "gemini" | "google" => "gemini",
        _ => "auto",
    }
    .to_string();
    let clean_model: String = default_model.unwrap_or_default().trim().chars().take(80).collect();
    let incoming_key = api_key.unwrap_or_default().trim().to_string();

    let mut list = store.load_saved_relays().unwrap_or_default();
    let target_id = id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let existing_idx = target_id
        .and_then(|tid| list.iter().position(|r| r.id == tid))
        .or_else(|| list.iter().position(|r| r.base_url.eq_ignore_ascii_case(&clean_url)));
    if let Some(existing) = existing_idx.and_then(|i| list.get_mut(i)) {
        existing.name = clean_name;
        existing.protocol = clean_proto;
        existing.base_url = clean_url;
        if !incoming_key.is_empty() {
            existing.api_key = incoming_key;
        }
        if !clean_model.is_empty() {
            existing.default_model = clean_model;
        }
    } else {
        if incoming_key.is_empty() {
            return Err(AppError::Config("请填写 API 密钥后再收藏".into()));
        }
        let new_id = format!("relay_{}", uuid::Uuid::new_v4().simple());
        list.insert(
            0,
            crate::config::SavedRelayRecord {
                id: new_id,
                name: clean_name,
                protocol: clean_proto,
                base_url: clean_url,
                api_key: incoming_key,
                default_model: clean_model,
                last_verdict: None,
                last_score: None,
                last_model: None,
                last_checked_ms: None,
            },
        );
        list.truncate(20);
    }
    store.save_saved_relays(&list)?;
    Ok(list.iter().map(crate::config::SavedRelayRecord::to_info).collect())
}

#[tauri::command]
pub fn delete_saved_relay(
    state: State<'_, Arc<AppRuntimeState>>,
    id: String,
) -> Result<Vec<crate::config::SavedRelayInfo>, AppError> {
    let store = state
        .secrets_store
        .as_ref()
        .ok_or_else(|| AppError::Config("加密保险库未就绪".into()))?;
    let mut list = store.load_saved_relays().unwrap_or_default();
    list.retain(|r| r.id != id.trim());
    store.save_saved_relays(&list)?;
    Ok(list.iter().map(crate::config::SavedRelayRecord::to_info).collect())
}

#[tauri::command]
pub fn record_saved_relay_result(
    state: State<'_, Arc<AppRuntimeState>>,
    id: String,
    verdict: String,
    score: u32,
    model: String,
) -> Result<Vec<crate::config::SavedRelayInfo>, AppError> {
    let store = state
        .secrets_store
        .as_ref()
        .ok_or_else(|| AppError::Config("加密保险库未就绪".into()))?;
    let mut list = store.load_saved_relays().unwrap_or_default();
    if let Some(found) = list.iter_mut().find(|r| r.id == id.trim()) {
        found.last_verdict = Some(verdict.trim().chars().take(24).collect());
        found.last_score = Some(score.min(100));
        if !model.trim().is_empty() {
            found.last_model = Some(model.trim().chars().take(80).collect());
            if found.default_model.is_empty() {
                found.default_model = model.trim().chars().take(80).collect();
            }
        }
        found.last_checked_ms = Some(crate::monitor::limits::now_unix_ms());
        store.save_saved_relays(&list)?;
    }
    Ok(list.iter().map(crate::config::SavedRelayRecord::to_info).collect())
}
