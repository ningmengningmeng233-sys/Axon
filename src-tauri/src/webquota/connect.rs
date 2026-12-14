use crate::config::atomic_write_bytes;
use crate::webquota::normalize::{CHAT_MEDIA_EXCLUDE_KEYWORDS, DEFAULT_CONTEXT_LENGTH};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_FALLBACK_CHAT_MODELS: &[&str] = &[
    "gemini-4-neon",
    "gemini-4-hydrogen",
    "gemini-4-carbon",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaConnectResult {
    pub path: String,
    pub backup_path: String,
    pub models_written: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaRevertConflict {
    pub id: String,
    pub model: String,
    pub reason: String,
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaRevertPlan {
    pub can_revert: bool,
    pub legacy_backup_only: bool,
    pub to_remove: Vec<String>,
    pub to_keep_user_count: usize,
    pub conflicts: Vec<WebQuotaRevertConflict>,
    pub unknown_fields_preserved: bool,
    pub snapshot_token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaRevertResult {
    pub applied: bool,
    pub removed: Vec<String>,
    pub kept_user_count: usize,
    pub preserved_conflicts: Vec<String>,
    pub legacy_backup_only: bool,
    pub unchanged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct ManagedEntryRecord {
    id: String,
    action: String,
    prior_entry: Option<Value>,
    written_entry: Value,
    written_hash: String,
}

impl Default for ManagedEntryRecord {
    fn default() -> Self {
        Self {
            id: String::new(),
            action: "created".to_string(),
            prior_entry: None,
            written_entry: Value::Null,
            written_hash: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct ConnectManifest {
    version: u32,
    updated_at_ms: u64,
    backup_path: String,
    managed_entries: Vec<ManagedEntryRecord>,
}

pub fn manifest_path_for(config_path: &Path) -> PathBuf {
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model-connections.json");
    match config_path.parent() {
        Some(parent) => parent.join(format!("{}.lingohub-meta.json", file_name)),
        None => PathBuf::from(format!("{}.lingohub-meta.json", file_name)),
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn canonicalize_json(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for k in keys {
                if let Some(v) = map.get(k) {
                    sorted.insert(k.clone(), canonicalize_json(v));
                }
            }
            Value::Object(sorted)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

fn canonical_value_hash(val: &Value) -> String {
    let canonical = canonicalize_json(val);
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    sha256_hex(&bytes)
}

fn create_unique_backup_path(config_path: &Path, tag: &str) -> Result<PathBuf, String> {
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "模型配置路径无效".to_string())?;
    let parent = config_path
        .parent()
        .ok_or_else(|| "模型配置目录无效".to_string())?;
    let unix_ms = now_unix_ms();
    let mut backup_path = parent.join(format!("{}.{}-{}", file_name, tag, unix_ms));
    let mut seq = 1u32;
    while backup_path.exists() {
        backup_path = parent.join(format!("{}.{}-{}-{}", file_name, tag, unix_ms, seq));
        seq += 1;
    }
    Ok(backup_path)
}

fn find_legacy_backups(config_path: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "模型配置路径无效".to_string())?;
    let parent = config_path
        .parent()
        .ok_or_else(|| "模型配置目录无效".to_string())?;
    if !parent.is_dir() {
        return Err("没有找到该软件的模型配置".to_string());
    }

    let prefix = format!("{}.bak-lingohub-", file_name);
    let pre_revert_prefix = format!("{}.bak-lingohub-pre-revert-", file_name);
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    let entries = fs::read_dir(parent).map_err(|e| format!("扫描备份目录失败: {}", e))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.starts_with(&prefix) && !name.starts_with(&pre_revert_prefix) {
                candidates.push((name.to_string(), p));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(candidates)
}

fn conflict_reason(current: &Value, written: &Value) -> String {
    if let (Some(cur_obj), Some(w_obj)) = (current.as_object(), written.as_object()) {
        let mut changed_keys: Vec<String> = Vec::new();
        for (k, v) in cur_obj {
            match w_obj.get(k) {
                Some(wv) if canonical_value_hash(v) == canonical_value_hash(wv) => {}
                _ => changed_keys.push(k.clone()),
            }
        }
        for k in w_obj.keys() {
            if !cur_obj.contains_key(k) {
                changed_keys.push(k.clone());
            }
        }
        changed_keys.sort();
        changed_keys.dedup();
        if !changed_keys.is_empty() {
            return format!("条目在接入后被手工修改（变更字段：{}）", changed_keys.join(", "));
        }
    }
    "条目在接入后被手工修改".to_string()
}

fn app_support_base_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let trimmed = appdata.to_string_lossy().trim().to_string();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        return dirs::config_dir();
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            return Some(home.join("Library").join("Application Support"));
        }
        return dirs::config_dir();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        dirs::config_dir()
    }
}

pub fn resolve_antigravity_config_path_with_base(
    target: &str,
    base_dir: &Path,
) -> Result<PathBuf, String> {
    let folder = match target.trim().to_ascii_lowercase().as_str() {
        "lab" => "AGY Lab",
        "original" => "Antigravity",
        _ => return Err("不支持的接入目标，仅支持 lab 或 original".to_string()),
    };
    Ok(base_dir.join(folder).join("model-connections.json"))
}

pub fn resolve_antigravity_config_path(target: &str) -> Result<PathBuf, String> {
    let base = app_support_base_dir()
        .ok_or_else(|| "无法定位应用配置目录".to_string())?;
    resolve_antigravity_config_path_with_base(target, &base)
}

fn is_chat_model_id(model: &str) -> bool {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !CHAT_MEDIA_EXCLUDE_KEYWORDS
        .iter()
        .any(|kw| lower.contains(kw))
}

fn collect_chat_models(models: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in models {
        let trimmed = m.trim();
        if is_chat_model_id(trimmed) && !out.iter().any(|x| x == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    if out.is_empty() {
        for &m in DEFAULT_FALLBACK_CHAT_MODELS {
            out.push(m.to_string());
        }
    }
    out
}

pub fn connect_antigravity_at(
    config_path: &Path,
    relay_base_v1: &str,
    api_key: &str,
    models: &[String],
) -> Result<WebQuotaConnectResult, String> {
    if !config_path.is_file() {
        return Err("没有找到该软件的模型配置".to_string());
    }
    let raw_bytes =
        fs::read(config_path).map_err(|e| format!("读取模型配置失败: {}", e))?;
    let raw_str = String::from_utf8_lossy(&raw_bytes);
    let mut entries: Vec<Value> = if raw_str.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&raw_str)
            .map_err(|e| format!("模型配置文件格式无效: {}", e))?
    };

    let manifest_path = manifest_path_for(config_path);
    let existing_manifest: Option<ConnectManifest> = if manifest_path.is_file() {
        fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|s| serde_json::from_str::<ConnectManifest>(&s).ok())
    } else {
        None
    };

    let mut prior_by_id: BTreeMap<String, Option<Value>> = BTreeMap::new();
    if let Some(ref prev_manifest) = existing_manifest {
        for rec in &prev_manifest.managed_entries {
            prior_by_id.insert(rec.id.clone(), rec.prior_entry.clone());
        }
    }
    for item in &entries {
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            if id.starts_with("lingohub-webquota-") && !prior_by_id.contains_key(id) {
                prior_by_id.insert(id.to_string(), Some(item.clone()));
            }
        }
    }

    let backup_path = create_unique_backup_path(config_path, "bak-lingohub")?;
    atomic_write_bytes(&backup_path, &raw_bytes)
        .map_err(|e| format!("创建模型配置备份失败: {}", e))?;

    // Preserve all non-webquota entries untouched
    entries.retain(|item| {
        !item
            .get("id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| id.starts_with("lingohub-webquota-"))
    });

    let clean_base = relay_base_v1.trim_end_matches('/');
    let chosen_models = collect_chat_models(models);
    let mut managed_entries: Vec<ManagedEntryRecord> = Vec::with_capacity(chosen_models.len());
    for model in &chosen_models {
        let id = format!("lingohub-webquota-{}", model);
        let entry_val = json!({
            "id": id,
            "baseUrl": clean_base,
            "model": model,
            "apiKey": api_key,
            "contextTokens": DEFAULT_CONTEXT_LENGTH,
            "providerContextTokens": DEFAULT_CONTEXT_LENGTH,
            "supportsImages": true,
        });
        let prior_entry = prior_by_id.remove(&id).flatten();
        let action = if prior_entry.is_some() {
            "replaced".to_string()
        } else {
            "created".to_string()
        };
        managed_entries.push(ManagedEntryRecord {
            id,
            action,
            prior_entry,
            written_hash: canonical_value_hash(&entry_val),
            written_entry: entry_val.clone(),
        });
        entries.push(entry_val);
    }

    let out_bytes = serde_json::to_vec_pretty(&entries)
        .map_err(|e| format!("序列化模型配置失败: {}", e))?;
    atomic_write_bytes(config_path, &out_bytes)
        .map_err(|e| format!("写入模型配置失败: {}", e))?;

    let manifest = ConnectManifest {
        version: 1,
        updated_at_ms: now_unix_ms(),
        backup_path: backup_path.to_string_lossy().into_owned(),
        managed_entries,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("序列化接入清单失败: {}", e))?;
    if let Err(e) = atomic_write_bytes(&manifest_path, &manifest_bytes) {
        let _ = atomic_write_bytes(config_path, &raw_bytes);
        return Err(format!("写入接入清单元数据失败，已回滚配置: {}", e));
    }

    Ok(WebQuotaConnectResult {
        path: config_path.to_string_lossy().into_owned(),
        backup_path: backup_path.to_string_lossy().into_owned(),
        models_written: chosen_models,
    })
}

pub fn preview_revert_antigravity_at(config_path: &Path) -> Result<WebQuotaRevertPlan, String> {
    if !config_path.is_file() {
        return Err("没有找到该软件的模型配置".to_string());
    }
    let raw_bytes =
        fs::read(config_path).map_err(|e| format!("读取模型配置失败: {}", e))?;
    let snapshot_token = sha256_hex(&raw_bytes);
    let raw_str = String::from_utf8_lossy(&raw_bytes);
    let entries: Vec<Value> = if raw_str.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&raw_str)
            .map_err(|e| format!("模型配置文件格式无效: {}", e))?
    };

    let manifest_path = manifest_path_for(config_path);
    if !manifest_path.is_file() {
        let legacy_backups = find_legacy_backups(config_path)?;
        let legacy_backup_only = !legacy_backups.is_empty();
        return Ok(WebQuotaRevertPlan {
            can_revert: false,
            legacy_backup_only,
            to_remove: Vec::new(),
            to_keep_user_count: entries.len(),
            conflicts: Vec::new(),
            unknown_fields_preserved: !legacy_backup_only,
            snapshot_token,
        });
    }

    let manifest_str = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("读取接入清单元数据失败: {}", e))?;
    let manifest: ConnectManifest = serde_json::from_str(&manifest_str)
        .map_err(|e| format!("接入清单元数据格式无效: {}", e))?;

    let managed_by_id: HashMap<&str, &ManagedEntryRecord> = manifest
        .managed_entries
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect();

    let mut to_remove: Vec<String> = Vec::new();
    let mut to_keep_user_count: usize = 0;
    let mut conflicts: Vec<WebQuotaRevertConflict> = Vec::new();

    for entry in &entries {
        if let Some(id) = entry.get("id").and_then(|v| v.as_str()) {
            if let Some(rec) = managed_by_id.get(id) {
                let current_hash = canonical_value_hash(entry);
                if current_hash == rec.written_hash {
                    to_remove.push(id.to_string());
                } else {
                    let model = entry
                        .get("model")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    conflicts.push(WebQuotaRevertConflict {
                        id: id.to_string(),
                        model,
                        reason: conflict_reason(entry, &rec.written_entry),
                        action: if rec.prior_entry.is_some() {
                            "restore_prior".to_string()
                        } else {
                            "remove".to_string()
                        },
                    });
                }
                continue;
            }
        }
        to_keep_user_count += 1;
    }

    let can_revert = !to_remove.is_empty() || !conflicts.is_empty();
    Ok(WebQuotaRevertPlan {
        can_revert,
        legacy_backup_only: false,
        to_remove,
        to_keep_user_count,
        conflicts,
        unknown_fields_preserved: true,
        snapshot_token,
    })
}

fn revert_antigravity_with_writer<W>(
    config_path: &Path,
    confirm_conflicts: Option<&[String]>,
    expected_snapshot_token: Option<&str>,
    mut write_config: W,
) -> Result<WebQuotaRevertResult, String>
where
    W: FnMut(&Path, &[u8]) -> Result<(), String>,
{
    if !config_path.is_file() {
        return Err("没有找到该软件的模型配置".to_string());
    }
    let raw_bytes =
        fs::read(config_path).map_err(|e| format!("读取模型配置失败: {}", e))?;
    let current_token = sha256_hex(&raw_bytes);
    if let Some(expected) = expected_snapshot_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if expected != current_token {
            return Err("配置文件在预览后已发生变化，请重新预览后再试".to_string());
        }
    }

    let raw_str = String::from_utf8_lossy(&raw_bytes);
    let entries: Vec<Value> = if raw_str.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&raw_str)
            .map_err(|e| format!("模型配置文件格式无效: {}", e))?
    };

    let manifest_path = manifest_path_for(config_path);
    if !manifest_path.is_file() {
        let legacy_backups = find_legacy_backups(config_path)?;
        return Ok(WebQuotaRevertResult {
            applied: false,
            removed: Vec::new(),
            kept_user_count: entries.len(),
            preserved_conflicts: Vec::new(),
            legacy_backup_only: !legacy_backups.is_empty(),
            unchanged: true,
        });
    }

    let manifest_str = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("读取接入清单元数据失败: {}", e))?;
    let mut manifest: ConnectManifest = serde_json::from_str(&manifest_str)
        .map_err(|e| format!("接入清单元数据格式无效: {}", e))?;

    let confirmed_set: HashSet<&str> = confirm_conflicts
        .unwrap_or(&[])
        .iter()
        .map(String::as_str)
        .collect();
    let managed_by_id: HashMap<&str, &ManagedEntryRecord> = manifest
        .managed_entries
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect();

    let mut next_entries: Vec<Value> = Vec::with_capacity(entries.len());
    let mut removed: Vec<String> = Vec::new();
    let mut kept_user_count: usize = 0;
    let mut preserved_conflicts: Vec<String> = Vec::new();

    for entry in entries {
        if let Some(id) = entry.get("id").and_then(|v| v.as_str()).map(str::to_string) {
            if let Some(rec) = managed_by_id.get(id.as_str()) {
                let matches_written = canonical_value_hash(&entry) == rec.written_hash;
                if matches_written || confirmed_set.contains(id.as_str()) {
                    if let Some(prior) = &rec.prior_entry {
                        next_entries.push(prior.clone());
                    }
                    removed.push(id);
                } else {
                    next_entries.push(entry);
                    preserved_conflicts.push(id);
                }
                continue;
            }
        }
        next_entries.push(entry);
        kept_user_count += 1;
    }

    if removed.is_empty() {
        return Ok(WebQuotaRevertResult {
            applied: false,
            removed,
            kept_user_count,
            preserved_conflicts,
            legacy_backup_only: false,
            unchanged: true,
        });
    }

    let out_bytes = serde_json::to_vec_pretty(&next_entries)
        .map_err(|e| format!("序列化模型配置失败: {}", e))?;
    let pre_revert_backup = create_unique_backup_path(config_path, "bak-lingohub-pre-revert")?;
    atomic_write_bytes(&pre_revert_backup, &raw_bytes)
        .map_err(|e| format!("创建撤销前状态备份失败: {}", e))?;

    if let Err(e) = write_config(config_path, &out_bytes) {
        let needs_rollback = fs::read(config_path)
            .map(|cur| cur != raw_bytes)
            .unwrap_or(true);
        if needs_rollback {
            let _ = atomic_write_bytes(config_path, &raw_bytes);
        }
        return Err(format!("写入模型配置失败，已回滚原配置: {}", e));
    }

    let preserved_set: HashSet<&str> = preserved_conflicts.iter().map(String::as_str).collect();
    manifest
        .managed_entries
        .retain(|rec| preserved_set.contains(rec.id.as_str()));
    manifest.updated_at_ms = now_unix_ms();

    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("序列化接入清单失败: {}", e))?;
    if let Err(e) = atomic_write_bytes(&manifest_path, &manifest_bytes) {
        let _ = atomic_write_bytes(config_path, &raw_bytes);
        return Err(format!("更新接入清单元数据失败，已回滚原配置: {}", e));
    }

    Ok(WebQuotaRevertResult {
        applied: true,
        removed,
        kept_user_count,
        preserved_conflicts,
        legacy_backup_only: false,
        unchanged: false,
    })
}

pub fn revert_antigravity_with_options_at(
    config_path: &Path,
    confirm_conflicts: Option<&[String]>,
    expected_snapshot_token: Option<&str>,
) -> Result<WebQuotaRevertResult, String> {
    revert_antigravity_with_writer(
        config_path,
        confirm_conflicts,
        expected_snapshot_token,
        |path, bytes| atomic_write_bytes(path, bytes).map_err(|e| e.to_string()),
    )
}

pub fn restore_legacy_backup_at(config_path: &Path) -> Result<bool, String> {
    let mut candidates = find_legacy_backups(config_path)?;
    if candidates.is_empty() {
        if !config_path.is_file() {
            return Err("没有找到该软件的模型配置".to_string());
        }
        return Ok(false);
    }

    let (_, latest_backup) = candidates.pop().expect("non-empty candidates");
    let backup_bytes =
        fs::read(&latest_backup).map_err(|e| format!("读取备份文件失败: {}", e))?;

    if config_path.is_file() {
        if let Ok(current_bytes) = fs::read(config_path) {
            let pre_restore_backup =
                create_unique_backup_path(config_path, "bak-lingohub-pre-revert")?;
            atomic_write_bytes(&pre_restore_backup, &current_bytes)
                .map_err(|e| format!("创建恢复前状态备份失败: {}", e))?;
        }
    }

    atomic_write_bytes(config_path, &backup_bytes)
        .map_err(|e| format!("还原模型配置失败: {}", e))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_writes_models_backup_and_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("model-connections.json");
        let original = json!([
            {
                "id": "existing-custom-1",
                "baseUrl": "https://api.example.com/v1",
                "model": "claude-sonnet",
                "apiKey": "sk-existing",
                "contextTokens": 200000
            }
        ]);
        fs::write(&cfg_path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();

        let models = vec![
            "gemini-4-neon".to_string(),
            "gemini-image".to_string(),
            "gemini-4-hydrogen".to_string(),
        ];
        let res = connect_antigravity_at(
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-xyz",
            &models,
        )
        .unwrap();

        assert_eq!(
            res.models_written,
            vec!["gemini-4-neon".to_string(), "gemini-4-hydrogen".to_string()]
        );
        assert!(Path::new(&res.backup_path).is_file());
        assert!(manifest_path_for(&cfg_path).is_file());
        let backup_val: Value =
            serde_json::from_slice(&fs::read(&res.backup_path).unwrap()).unwrap();
        assert_eq!(backup_val, original);

        let updated: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(updated.len(), 3);
        assert_eq!(updated[0]["id"], "existing-custom-1");
        assert_eq!(updated[0]["apiKey"], "sk-existing");
        assert_eq!(updated[1]["id"], "lingohub-webquota-gemini-4-neon");
        assert_eq!(updated[1]["baseUrl"], "http://127.0.0.1:18084/v1");
        assert_eq!(updated[1]["apiKey"], "local-key-xyz");
        assert_eq!(updated[1]["contextTokens"], 1_000_000);
        assert_eq!(updated[1]["providerContextTokens"], 1_000_000);
        assert_eq!(updated[1]["supportsImages"], true);

        // Idempotent re-connect replaces previous lingohub-webquota-* without duplicating
        let res2 = connect_antigravity_at(
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-new",
            &["gemini-4-neon".to_string()],
        )
        .unwrap();
        assert_eq!(res2.models_written, vec!["gemini-4-neon".to_string()]);
        let updated2: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(updated2.len(), 2);
        assert_eq!(updated2[0]["id"], "existing-custom-1");
        assert_eq!(updated2[1]["apiKey"], "local-key-new");
    }

    #[test]
    fn connect_missing_file_errors_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("AGY Lab").join("model-connections.json");
        let err = connect_antigravity_at(
            &missing,
            "http://127.0.0.1:18084/v1",
            "k",
            &["gemini-4-neon".to_string()],
        )
        .unwrap_err();
        assert_eq!(err, "没有找到该软件的模型配置");
    }

    #[test]
    fn diff_revert_preserves_post_connect_models_unknown_fields_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("model-connections.json");
        let initial = json!([
            {
                "id": "user-model-A",
                "baseUrl": "https://api.example.com/v1",
                "model": "claude-sonnet",
                "displayName": "Original A",
                "customExtra": { "tier": "pro", "flags": [1, 2] },
                "apiKey": "sk-user-a"
            }
        ]);
        fs::write(&cfg_path, serde_json::to_vec_pretty(&initial).unwrap()).unwrap();

        connect_antigravity_at(
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-1",
            &["gemini-4-neon".to_string(), "gemini-4-hydrogen".to_string()],
        )
        .unwrap();

        // After connect: user edits A's displayName and adds model B with unknown fields
        let mut current: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        current[0]["displayName"] = json!("Renamed A By User");
        current.push(json!({
            "id": "user-model-B",
            "baseUrl": "https://custom.local/v1",
            "model": "gpt-5",
            "unknownTag": "keep-me",
            "apiKey": "sk-user-b"
        }));
        fs::write(&cfg_path, serde_json::to_vec_pretty(&current).unwrap()).unwrap();

        let plan = preview_revert_antigravity_at(&cfg_path).unwrap();
        assert!(plan.can_revert);
        assert!(!plan.legacy_backup_only);
        assert!(plan.unknown_fields_preserved);
        assert_eq!(
            plan.to_remove,
            vec![
                "lingohub-webquota-gemini-4-neon".to_string(),
                "lingohub-webquota-gemini-4-hydrogen".to_string()
            ]
        );
        assert_eq!(plan.to_keep_user_count, 2);
        assert!(plan.conflicts.is_empty());

        let res1 = revert_antigravity_with_options_at(
            &cfg_path,
            None,
            Some(&plan.snapshot_token),
        )
        .unwrap();
        assert!(res1.applied);
        assert!(!res1.unchanged);
        assert!(!res1.legacy_backup_only);
        assert_eq!(res1.removed.len(), 2);
        assert_eq!(res1.kept_user_count, 2);

        let after1: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after1.len(), 2);
        assert_eq!(after1[0]["id"], "user-model-A");
        assert_eq!(after1[0]["displayName"], "Renamed A By User");
        assert_eq!(after1[0]["customExtra"]["tier"], "pro");
        assert_eq!(after1[1]["id"], "user-model-B");
        assert_eq!(after1[1]["unknownTag"], "keep-me");

        // Second revert must be idempotent and never touch user data
        let plan2 = preview_revert_antigravity_at(&cfg_path).unwrap();
        assert!(!plan2.can_revert);
        assert!(!plan2.legacy_backup_only);
        assert!(plan2.to_remove.is_empty());
        assert_eq!(plan2.to_keep_user_count, 2);

        let res2 = revert_antigravity_with_options_at(
            &cfg_path,
            None,
            Some(&plan2.snapshot_token),
        )
        .unwrap();
        assert!(!res2.applied);
        assert!(res2.unchanged);
        assert!(!res2.legacy_backup_only);
        assert!(res2.removed.is_empty());
        assert_eq!(res2.kept_user_count, 2);

        let after2: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after2, after1);
    }

    #[test]
    fn diff_revert_preserves_modified_managed_entry_until_conflict_confirmed() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("model-connections.json");
        fs::write(&cfg_path, b"[{\"id\":\"user-a\",\"model\":\"claude\"}]").unwrap();

        connect_antigravity_at(
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-1",
            &["gemini-4-neon".to_string(), "gemini-4-hydrogen".to_string()],
        )
        .unwrap();

        // User modifies gemini-4-neon manually, leaves gemini-4-hydrogen untouched
        let mut current: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        current[1]["displayName"] = json!("My Edited Neon");
        current[1]["contextTokens"] = json!(512000);
        fs::write(&cfg_path, serde_json::to_vec_pretty(&current).unwrap()).unwrap();

        let plan = preview_revert_antigravity_at(&cfg_path).unwrap();
        assert!(plan.can_revert);
        assert_eq!(plan.to_remove, vec!["lingohub-webquota-gemini-4-hydrogen".to_string()]);
        assert_eq!(plan.to_keep_user_count, 1);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].id, "lingohub-webquota-gemini-4-neon");
        assert!(!plan.conflicts[0].reason.contains("local-key-1"));

        // Revert without confirming conflict -> removes only hydrogen, preserves neon
        let res1 = revert_antigravity_with_options_at(
            &cfg_path,
            None,
            Some(&plan.snapshot_token),
        )
        .unwrap();
        assert!(res1.applied);
        assert_eq!(res1.removed, vec!["lingohub-webquota-gemini-4-hydrogen".to_string()]);
        assert_eq!(res1.preserved_conflicts, vec!["lingohub-webquota-gemini-4-neon".to_string()]);

        let after1: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after1.len(), 2);
        assert_eq!(after1[0]["id"], "user-a");
        assert_eq!(after1[1]["id"], "lingohub-webquota-gemini-4-neon");
        assert_eq!(after1[1]["displayName"], "My Edited Neon");

        // Now preview again and explicitly confirm the conflict ID
        let plan2 = preview_revert_antigravity_at(&cfg_path).unwrap();
        assert!(plan2.can_revert);
        assert!(plan2.to_remove.is_empty());
        assert_eq!(plan2.conflicts.len(), 1);

        let confirm = vec!["lingohub-webquota-gemini-4-neon".to_string()];
        let res2 = revert_antigravity_with_options_at(
            &cfg_path,
            Some(&confirm),
            Some(&plan2.snapshot_token),
        )
        .unwrap();
        assert!(res2.applied);
        assert_eq!(res2.removed, vec!["lingohub-webquota-gemini-4-neon".to_string()]);
        assert!(res2.preserved_conflicts.is_empty());

        let after2: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after2.len(), 1);
        assert_eq!(after2[0]["id"], "user-a");
    }

    #[test]
    fn diff_revert_rejects_stale_snapshot_token_and_rolls_back_on_write_error() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("model-connections.json");
        fs::write(&cfg_path, b"[{\"id\":\"user-a\"}]").unwrap();

        connect_antigravity_at(
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-1",
            &["gemini-4-neon".to_string()],
        )
        .unwrap();

        let plan = preview_revert_antigravity_at(&cfg_path).unwrap();
        let pre_edit_bytes = fs::read(&cfg_path).unwrap();

        // Simulate write failure after mutating file -> must roll back to exact pre-revert bytes
        let err_write = revert_antigravity_with_writer(
            &cfg_path,
            None,
            Some(&plan.snapshot_token),
            |p, _| {
                fs::write(p, b"[{\"corrupted\":true}]").unwrap();
                Err("simulated disk error".to_string())
            },
        )
        .unwrap_err();
        assert!(err_write.contains("已回滚"));
        assert_eq!(fs::read(&cfg_path).unwrap(), pre_edit_bytes);

        // Concurrent external edit invalidates expected_snapshot_token
        let mut modified: Vec<Value> = serde_json::from_slice(&pre_edit_bytes).unwrap();
        modified.push(json!({"id": "concurrent-user-c"}));
        fs::write(&cfg_path, serde_json::to_vec_pretty(&modified).unwrap()).unwrap();

        let err_token = revert_antigravity_with_options_at(
            &cfg_path,
            None,
            Some(&plan.snapshot_token),
        )
        .unwrap_err();
        assert!(err_token.contains("发生变化"));
        let still_there: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(still_there.len(), 3);
    }

    #[test]
    fn legacy_backup_only_never_auto_overwrites_and_requires_explicit_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("model-connections.json");
        let bak_old = tmp.path().join("model-connections.json.bak-lingohub-1000000000001");
        let bak_new = tmp.path().join("model-connections.json.bak-lingohub-1000000000002");

        fs::write(&cfg_path, b"[{\"id\":\"user-added-later\"}]").unwrap();
        fs::write(&bak_old, b"[{\"id\":\"older-backup\"}]").unwrap();
        fs::write(&bak_new, b"[{\"id\":\"latest-backup\"}]").unwrap();

        let plan = preview_revert_antigravity_at(&cfg_path).unwrap();
        assert!(!plan.can_revert);
        assert!(plan.legacy_backup_only);
        assert!(!plan.unknown_fields_preserved);

        // Safe revert must refuse to overwrite when legacy_backup_only == true
        let res = revert_antigravity_with_options_at(&cfg_path, None, None).unwrap();
        assert!(!res.applied);
        assert!(res.legacy_backup_only);
        assert!(res.unchanged);
        let unchanged: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(unchanged[0]["id"], "user-added-later");

        // Explicit legacy restore overwrites with latest .bak-lingohub-* backup
        let restored = restore_legacy_backup_at(&cfg_path).unwrap();
        assert!(restored);
        let content: Vec<Value> =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0]["id"], "latest-backup");
    }

    #[test]
    fn connect_paths_resolve_per_platform() {
        let win_base = Path::new("D:\\MockAppData\\Roaming");
        let win_lab = resolve_antigravity_config_path_with_base("lab", win_base).unwrap();
        let win_orig = resolve_antigravity_config_path_with_base("original", win_base).unwrap();
        assert!(win_lab.ends_with(Path::new("AGY Lab").join("model-connections.json")));
        assert!(win_orig.ends_with(Path::new("Antigravity").join("model-connections.json")));

        let mac_base = Path::new("/Users/example/Library/Application Support");
        let mac_lab = resolve_antigravity_config_path_with_base("lab", mac_base).unwrap();
        let mac_orig = resolve_antigravity_config_path_with_base("original", mac_base).unwrap();
        assert_eq!(
            mac_lab,
            mac_base.join("AGY Lab").join("model-connections.json")
        );
        assert_eq!(
            mac_orig,
            mac_base.join("Antigravity").join("model-connections.json")
        );

        let linux_base = Path::new("/home/example/.config");
        let linux_lab = resolve_antigravity_config_path_with_base("lab", linux_base).unwrap();
        assert_eq!(
            linux_lab,
            linux_base.join("AGY Lab").join("model-connections.json")
        );

        assert!(resolve_antigravity_config_path_with_base("unknown", mac_base).is_err());

        // Host resolution must succeed cleanly for both lab and original targets.
        let host_lab = resolve_antigravity_config_path("lab").unwrap();
        let host_orig = resolve_antigravity_config_path("original").unwrap();
        assert!(host_lab.ends_with(Path::new("AGY Lab").join("model-connections.json")));
        assert!(host_orig.ends_with(Path::new("Antigravity").join("model-connections.json")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn lab_config_path_macos() {
        let mac_lab = resolve_antigravity_config_path("lab").unwrap();
        let s = mac_lab.to_string_lossy();
        assert!(
            s.ends_with("Library/Application Support/AGY Lab/model-connections.json"),
            "unexpected macOS lab path: {}",
            s
        );
        let mac_orig = resolve_antigravity_config_path("original").unwrap();
        let so = mac_orig.to_string_lossy();
        assert!(
            so.ends_with("Library/Application Support/Antigravity/model-connections.json"),
            "unexpected macOS original path: {}",
            so
        );
    }
}
