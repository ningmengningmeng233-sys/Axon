use crate::config::atomic_write_bytes;
use crate::webquota::normalize::{CHAT_MEDIA_EXCLUDE_KEYWORDS, DEFAULT_CONTEXT_LENGTH};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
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

    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "模型配置路径无效".to_string())?;
    let parent = config_path
        .parent()
        .ok_or_else(|| "模型配置目录无效".to_string())?;

    let mut backup_path = parent.join(format!("{}.bak-lingohub-{}", file_name, unix_ms));
    let mut seq = 1u32;
    while backup_path.exists() {
        backup_path = parent.join(format!(
            "{}.bak-lingohub-{}-{}",
            file_name, unix_ms, seq
        ));
        seq += 1;
    }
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
    for model in &chosen_models {
        let id = format!("lingohub-webquota-{}", model);
        entries.push(json!({
            "id": id,
            "baseUrl": clean_base,
            "model": model,
            "apiKey": api_key,
            "contextTokens": DEFAULT_CONTEXT_LENGTH,
            "providerContextTokens": DEFAULT_CONTEXT_LENGTH,
            "supportsImages": true,
        }));
    }

    let out_bytes = serde_json::to_vec_pretty(&entries)
        .map_err(|e| format!("序列化模型配置失败: {}", e))?;
    atomic_write_bytes(config_path, &out_bytes)
        .map_err(|e| format!("写入模型配置失败: {}", e))?;

    Ok(WebQuotaConnectResult {
        path: config_path.to_string_lossy().into_owned(),
        backup_path: backup_path.to_string_lossy().into_owned(),
        models_written: chosen_models,
    })
}

pub fn revert_antigravity_at(config_path: &Path) -> Result<bool, String> {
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
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    let entries = fs::read_dir(parent).map_err(|e| format!("扫描备份目录失败: {}", e))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.starts_with(&prefix) {
                candidates.push((name.to_string(), p));
            }
        }
    }

    if candidates.is_empty() {
        if !config_path.is_file() {
            return Err("没有找到该软件的模型配置".to_string());
        }
        return Ok(false);
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let (_, latest_backup) = candidates.pop().expect("non-empty candidates");
    let backup_bytes =
        fs::read(&latest_backup).map_err(|e| format!("读取备份文件失败: {}", e))?;
    atomic_write_bytes(config_path, &backup_bytes)
        .map_err(|e| format!("还原模型配置失败: {}", e))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_writes_models_and_backup() {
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
    fn revert_restores_latest_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("model-connections.json");
        let bak_old = tmp.path().join("model-connections.json.bak-lingohub-1000000000001");
        let bak_new = tmp.path().join("model-connections.json.bak-lingohub-1000000000002");

        fs::write(&cfg_path, b"[{\"id\":\"modified\"}]").unwrap();
        fs::write(&bak_old, b"[{\"id\":\"older-backup\"}]").unwrap();
        fs::write(&bak_new, b"[{\"id\":\"latest-backup\"}]").unwrap();

        let restored = revert_antigravity_at(&cfg_path).unwrap();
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
