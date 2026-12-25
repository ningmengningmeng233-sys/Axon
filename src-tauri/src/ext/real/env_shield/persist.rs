use super::dto::PersistedEnvShieldState;
use super::slots::{
    atomic_write_synced, load_or_create_shield_master_key, open_account_snapshot_aes_gcm,
    seal_account_snapshot_aes_gcm,
};
use std::collections::HashMap;
use std::path::Path;

pub(super) fn backup_corrupt_state_file(path: &Path) {
    if !path.is_file() {
        return;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("state");
    let bak = path.with_file_name(format!("{}.corrupt.{}.bak", fname, ts));
    let _ = std::fs::rename(path, bak);
}

pub(super) fn load_persisted_topology(shield_dir: &Path) -> Option<PersistedEnvShieldState> {
    let p = shield_dir.join("topology.json");
    if !p.is_file() {
        return None;
    }
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(_) => {
            backup_corrupt_state_file(&p);
            return None;
        }
    };
    match serde_json::from_slice::<PersistedEnvShieldState>(&bytes) {
        Ok(parsed) => Some(parsed),
        Err(_) => {
            backup_corrupt_state_file(&p);
            None
        }
    }
}

pub(super) fn persist_topology(
    shield_dir: &Path,
    st: &PersistedEnvShieldState,
) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(st)
        .map_err(|e| format!("序列化可信环境拓扑失败: {}", e))?;
    let dst = shield_dir.join("topology.json");
    atomic_write_synced(&dst, &raw, "保存可信环境拓扑失败")
}

pub(super) fn load_sealed_secrets(shield_dir: &Path) -> Option<HashMap<String, String>> {
    let blob_path = shield_dir.join("node_secrets.lhsnap");
    if !blob_path.is_file() {
        return None;
    }
    let Ok(key) = load_or_create_shield_master_key(shield_dir) else {
        backup_corrupt_state_file(&blob_path);
        return None;
    };
    let Ok(sealed) = std::fs::read(&blob_path) else {
        backup_corrupt_state_file(&blob_path);
        return None;
    };
    let Ok(plain) = open_account_snapshot_aes_gcm(&key, "env_shield_node_secrets", &sealed) else {
        backup_corrupt_state_file(&blob_path);
        return None;
    };
    match serde_json::from_slice::<HashMap<String, String>>(&plain) {
        Ok(map) => Some(map),
        Err(_) => {
            backup_corrupt_state_file(&blob_path);
            None
        }
    }
}

pub(super) fn persist_sealed_secrets(
    shield_dir: &Path,
    map: &HashMap<String, String>,
) -> Result<(), String> {
    let key = load_or_create_shield_master_key(shield_dir)?;
    let json_bytes =
        serde_json::to_vec(map).map_err(|e| format!("序列化加密凭据表失败: {}", e))?;
    let sealed = seal_account_snapshot_aes_gcm(&key, "env_shield_node_secrets", &json_bytes)?;
    let dst = shield_dir.join("node_secrets.lhsnap");
    atomic_write_synced(&dst, &sealed, "原子保存加密节点凭据失败")
}
