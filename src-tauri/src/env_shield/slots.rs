use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;

pub(crate) fn atomic_write_synced(dst: &Path, bytes: &[u8], err_ctx: &str) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("{}（创建目录失败）: {}", err_ctx, e))?;
    }
    let fname = dst
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp_name = format!(
        ".{}.{}.tmp",
        fname,
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = dst
        .parent()
        .map(|p| p.join(&tmp_name))
        .unwrap_or_else(|| std::path::PathBuf::from(&tmp_name));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("{}: {}", err_ctx, e));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    if let Err(e) = std::fs::rename(&tmp_path, dst) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("{}（原子替换失败）: {}", err_ctx, e));
    }
    Ok(())
}

pub const SNAPSHOT_MAGIC: &[u8; 8] = b"LHSNAP01";
pub const SNAPSHOT_NONCE_LEN: usize = 12;
pub const SLOT_PORT_BASE: u16 = 17901;
pub const SLOT_PORT_MAX: u16 = 17960;

/// Unified serializable tier group & slot sync alert re-exports from `lingo_core::quota_types`
/// (`"ultra" | "pro" | "free" | "unknown"`), keeping legacy `ShieldTierGroup` & `AccountTierGroup` aliases.
pub use lingo_core::quota_types::{
    SlotSyncAlert, TierGroup as AccountTierGroup, TierGroup as ShieldTierGroup,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotPlatform {
    Claude,
    Codex,
    GeminiWeb,
    GeminiCli,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSlot {
    pub slot_id: String,
    pub platform: SlotPlatform,
    pub label: String,
    #[serde(default)]
    pub bound_node_id: Option<String>,
    pub dedicated_port: u16,
    #[serde(default)]
    pub expected_account_fingerprint: Option<String>,
    #[serde(default)]
    pub last_known_tier: ShieldTierGroup,
    #[serde(default)]
    pub active_alert: Option<SlotSyncAlert>,
}

pub fn allocate_dedicated_slot_port(used_ports: &[u16]) -> Result<u16, String> {
    for port in SLOT_PORT_BASE..=SLOT_PORT_MAX {
        if !used_ports.contains(&port) {
            return Ok(port);
        }
    }
    Err(format!(
        "专属沙盒端口池（{}..{}）已满，请先释放闲置账号槽位",
        SLOT_PORT_BASE, SLOT_PORT_MAX
    ))
}

fn slot_aad_bytes(slot_id: &str) -> Vec<u8> {
    format!("lingohub.slot.snapshot.v1:{}", slot_id.trim()).into_bytes()
}

/// Encrypts `payload_json` with AES-256-GCM, prepending the 8-byte `LHSNAP01` magic header
/// and 12-byte random nonce, binding `slot_id` into GCM AAD to prevent cross-slot replay/swap.
pub fn seal_account_snapshot_aes_gcm(
    master_key: &[u8; 32],
    slot_id: &str,
    payload_json: &[u8],
) -> Result<Vec<u8>, String> {
    let clean_slot = slot_id.trim();
    if clean_slot.is_empty() {
        return Err("账号槽位标识不能为空".to_string());
    }
    let unbound = UnboundKey::new(&AES_256_GCM, master_key)
        .map_err(|_| "初始化 AES-256-GCM 密钥失败".to_string())?;
    let key = LessSafeKey::new(unbound);

    let mut nonce_bytes = [0u8; SNAPSHOT_NONCE_LEN];
    crate::crypto_util::random_bytes(&mut nonce_bytes);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let aad_vec = slot_aad_bytes(clean_slot);

    let mut in_out = payload_json.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::from(&aad_vec), &mut in_out)
        .map_err(|_| "AES-256-GCM 快照加密失败".to_string())?;

    let mut blob = Vec::with_capacity(SNAPSHOT_MAGIC.len() + SNAPSHOT_NONCE_LEN + in_out.len());
    blob.extend_from_slice(SNAPSHOT_MAGIC);
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&in_out);
    Ok(blob)
}

/// Verifies `LHSNAP01` magic header and decrypts `sealed_blob` with AES-256-GCM using `slot_id` AAD.
/// Rejects tampered ciphertext or snapshots sealed for a different `slot_id`.
pub fn open_account_snapshot_aes_gcm(
    master_key: &[u8; 32],
    slot_id: &str,
    sealed_blob: &[u8],
) -> Result<Vec<u8>, String> {
    let clean_slot = slot_id.trim();
    if clean_slot.is_empty() {
        return Err("账号槽位标识不能为空".to_string());
    }
    let min_len = SNAPSHOT_MAGIC.len() + SNAPSHOT_NONCE_LEN + 16;
    if sealed_blob.len() < min_len {
        return Err("加密快照文件长度异常或已损坏".to_string());
    }
    if &sealed_blob[..SNAPSHOT_MAGIC.len()] != SNAPSHOT_MAGIC {
        return Err("快照文件魔数头不匹配（非 LHSNAP01 格式）".to_string());
    }

    let mut nonce_bytes = [0u8; SNAPSHOT_NONCE_LEN];
    nonce_bytes.copy_from_slice(
        &sealed_blob[SNAPSHOT_MAGIC.len()..SNAPSHOT_MAGIC.len() + SNAPSHOT_NONCE_LEN],
    );

    let unbound = UnboundKey::new(&AES_256_GCM, master_key)
        .map_err(|_| "初始化 AES-256-GCM 密钥失败".to_string())?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let aad_vec = slot_aad_bytes(clean_slot);

    let mut cipher_and_tag =
        sealed_blob[SNAPSHOT_MAGIC.len() + SNAPSHOT_NONCE_LEN..].to_vec();
    let plain = key
        .open_in_place(nonce, Aad::from(&aad_vec), &mut cipher_and_tag)
        .map_err(|_| "快照解密校验未通过（可能串用了其他账号槽位的快照或密文被篡改）".to_string())?;
    Ok(plain.to_vec())
}

/// Loads or creates a 32-byte AES-256-GCM master key inside `<shield_dir>/slot_master.key`,
/// protected by Windows DPAPI (`CryptProtectData`) on Windows and strict `0600` permissions on Unix.
pub fn load_or_create_shield_master_key(shield_dir: &Path) -> Result<[u8; 32], String> {
    std::fs::create_dir_all(shield_dir)
        .map_err(|e| format!("创建账号保险箱目录失败: {}", e))?;
    let key_path = shield_dir.join("slot_master.key");

    if key_path.is_file() {
        let raw = std::fs::read(&key_path).map_err(|e| format!("读取保险箱主密钥失败: {}", e))?;
        #[cfg(windows)]
        let plain = crate::crypto_util::dpapi_unprotect(&raw)
            .map_err(|e| format!("DPAPI 解封保险箱主密钥失败: {}", e))?;
        #[cfg(not(windows))]
        let plain = raw;

        if plain.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&plain);
            return Ok(key);
        }
        return Err("保险箱主密钥长度无效".to_string());
    }

    let mut fresh = [0u8; 32];
    crate::crypto_util::random_bytes(&mut fresh);
    #[cfg(windows)]
    let stored = crate::crypto_util::dpapi_protect(&fresh)
        .map_err(|e| format!("DPAPI 封装保险箱主密钥失败: {}", e))?;
    #[cfg(not(windows))]
    let stored = fresh.to_vec();

    atomic_write_synced(&key_path, &stored, "原子保存保险箱主密钥失败")?;
    Ok(fresh)
}

/// Guards WebQuota session credential sync against browser `/u/0..N` login-order drift
/// and silent `Ultra/Pro -> Free` tier downgrades.
/// When a mismatch or downgrade is detected, sets `slot.active_alert = Some(IdentityOrTierDrift { .. })`
/// and returns `Err(alert)` so the caller freezes existing valid credentials without overwriting them.
pub fn verify_webquota_slot_sync_guard(
    slot: &mut AccountSlot,
    incoming_fingerprint: &str,
    incoming_tier: ShieldTierGroup,
) -> Result<(), SlotSyncAlert> {
    let incoming_fp = incoming_fingerprint.trim();
    if incoming_fp.is_empty() {
        let alert = SlotSyncAlert::IdentityOrTierDrift {
            expected: slot
                .expected_account_fingerprint
                .clone()
                .unwrap_or_else(|| "non_empty_fingerprint".to_string()),
            observed: "empty_fingerprint".to_string(),
        };
        slot.active_alert = Some(alert.clone());
        return Err(alert);
    }

    if let Some(ref exp_fp) = slot
        .expected_account_fingerprint
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        if exp_fp != incoming_fp {
            let alert = SlotSyncAlert::IdentityOrTierDrift {
                expected: exp_fp.clone(),
                observed: incoming_fp.to_string(),
            };
            slot.active_alert = Some(alert.clone());
            return Err(alert);
        }
    }

    if slot.last_known_tier.is_paid_tier() && incoming_tier == ShieldTierGroup::Free {
        let alert = SlotSyncAlert::IdentityOrTierDrift {
            expected: slot.last_known_tier.as_str().to_string(),
            observed: ShieldTierGroup::Free.as_str().to_string(),
        };
        slot.active_alert = Some(alert.clone());
        return Err(alert);
    }

    if slot.expected_account_fingerprint.is_none() {
        slot.expected_account_fingerprint = Some(incoming_fp.to_string());
    }
    if incoming_tier != ShieldTierGroup::Unknown {
        slot.last_known_tier = incoming_tier;
    }
    slot.active_alert = None;
    Ok(())
}

/// Sanitizes incoming browser cookies and enforces the one-account-one-slot anti-mixup guard
/// before allowing existing WebQuota credentials to be overwritten.
pub fn verify_and_sanitize_slot_session_sync(
    payload: crate::webquota::session::WebQuotaSessionPayload,
    slot: &mut AccountSlot,
    explicit_fingerprint: Option<&str>,
    incoming_tier: ShieldTierGroup,
) -> Result<crate::webquota::session::WebQuotaSessionPayload, String> {
    let clean = crate::webquota::session::sanitize_session_payload(payload)?;
    let fp = match explicit_fingerprint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(explicit) => explicit.to_string(),
        None => crate::webquota::session::derive_session_account_fingerprint(&clean)?,
    };
    verify_webquota_slot_sync_guard(slot, &fp, incoming_tier).map_err(|alert| match alert {
        SlotSyncAlert::IdentityOrTierDrift { expected, observed } => format!(
            "防掉档/身份变更保护已冻结覆盖：槽位「{}」原绑定身份/档位为 {}，本次同步实测为 {}，已保留旧有效凭证并触发告警",
            slot.label, expected, observed
        ),
        SlotSyncAlert::NodeMissingOrBlocked => format!(
            "槽位「{}」专属出口节点缺失或处于阻断保护态，已暂停同步凭证",
            slot.label
        ),
    })?;
    Ok(clean)
}

/// Strict whitelist of volatile CLI login/credential files eligible for deletion during reset.
/// Subdirectories (such as `projects/`, `sessions/`, `todos/`, `skills/`) and non-whitelisted files
/// (such as `history.jsonl`, `config.toml`, `CLAUDE.md`) are NEVER deleted.
const CREDENTIAL_FILES_WHITELIST: &[&str] = &[
    ".credentials.json",
    "credentials.json",
    "auth.json",
    "oauth_creds.json",
    "google_accounts.json",
    "session.json",
    ".auth.json",
    "tokens.json",
];

const PREFERENCE_JSON_FILES: &[&str] = &["settings.json", "settings.local.json", "config.json"];

fn is_safe_single_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name != "."
        && name != ".."
        && !name.contains("..")
}

/// Strictly matches known credential/auth JSON keys without false-positively stripping
/// preference keys such as `includeCoAuthoredBy` or `author`.
pub(crate) fn is_credential_json_key(key: &str) -> bool {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .collect();

    const EXACT_COMPACT_KEYS: &[&str] = &[
        "token",
        "tokens",
        "apikey",
        "apitoken",
        "oauthtoken",
        "oauthaccount",
        "oauthcredentials",
        "oauthconfig",
        "oauth",
        "accesstoken",
        "refreshtoken",
        "idtoken",
        "authtoken",
        "bearertoken",
        "sessiontoken",
        "sessionid",
        "sessionkey",
        "sessioncookie",
        "session",
        "cookie",
        "cookies",
        "secret",
        "secretkey",
        "clientsecret",
        "password",
        "passwd",
        "credential",
        "credentials",
        "auth",
        "authconfig",
        "authcredentials",
        "authheader",
        "authorization",
    ];
    if EXACT_COMPACT_KEYS.contains(&compact.as_str()) {
        return true;
    }

    if compact.starts_with("oauth")
        || lower.starts_with("auth_")
        || lower.starts_with("auth-")
        || trimmed.starts_with("authToken")
        || trimmed.starts_with("authSecret")
        || trimmed.starts_with("authKey")
    {
        return true;
    }

    const CREDENTIAL_SUFFIXES: &[&str] = &[
        "apikey",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "credentials",
        "cookie",
        "cookies",
        "sessionid",
        "sessionkey",
    ];
    CREDENTIAL_SUFFIXES.iter().any(|suf| compact.ends_with(suf))
}

fn scrub_credentials_from_preferences_json(val: &mut Value) -> Value {
    let mut extracted = serde_json::Map::new();
    if let Some(obj) = val.as_object_mut() {
        let remove_keys: Vec<String> = obj
            .keys()
            .filter(|k| is_credential_json_key(k))
            .cloned()
            .collect();
        for k in remove_keys {
            if let Some(v) = obj.remove(&k) {
                extracted.insert(k, v);
            }
        }
    }
    Value::Object(extracted)
}

/// Archives existing CLI authentication state under `home_root` into an AES-256-GCM encrypted
/// snapshot at `backup_blob_out` (sealed with slot ID `"cli_reset_backup"`), then scrubs
/// credential keys from `settings.json`/`config.json` and deletes ONLY strictly whitelisted
/// credential files.
///
/// Safety guarantees:
/// - Backup snapshot is durably written (`sync_all` + atomic rename) BEFORE modifying any file.
/// - Never deletes ANY subdirectory (`projects/`, `sessions/`, `todos/`, `skills/`, etc.).
/// - Never deletes non-whitelisted files (`history.jsonl`, `config.toml`, `CLAUDE.md`, etc.).
/// - Propagates any `remove_file` error instead of silently swallowing it.
/// Returns the count of preserved user asset entries.
pub fn reset_cli_state_preserving_user_assets(
    home_root: &Path,
    backup_blob_out: &Path,
    master_key: &[u8; 32],
) -> Result<usize, String> {
    if home_root.parent().is_none() {
        return Err("安全拦截：拒绝在根目录上执行 CLI 状态重置".to_string());
    }
    let root_meta = std::fs::symlink_metadata(home_root)
        .map_err(|e| format!("读取 CLI 配置目录失败: {}", e))?;
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return Err("安全拦截：CLI 配置目录不能为符号链接或非目录路径".to_string());
    }

    let mut archived_files: BTreeMap<String, String> = BTreeMap::new();
    let mut extracted_pref_creds: BTreeMap<String, Value> = BTreeMap::new();
    let mut pending_pref_writes: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    let mut files_to_delete: Vec<std::path::PathBuf> = Vec::new();
    let mut preserved_count = 0usize;

    let rd =
        std::fs::read_dir(home_root).map_err(|e| format!("枚举 CLI 配置目录失败: {}", e))?;
    for entry_res in rd {
        let entry = entry_res.map_err(|e| format!("读取目录项失败: {}", e))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("读取目录项元数据失败: {}", e))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();

        // Never delete ANY subdirectory (protects projects/, sessions/, todos/, skills/, hooks/, etc.)
        if meta.is_dir() {
            preserved_count += 1;
            continue;
        }

        if PREFERENCE_JSON_FILES.iter().any(|f| *f == lower) {
            let raw_bytes =
                std::fs::read(&path).map_err(|e| format!("读取偏好文件 {} 失败: {}", name, e))?;
            if let Ok(mut parsed) = serde_json::from_slice::<Value>(&raw_bytes) {
                let removed = scrub_credentials_from_preferences_json(&mut parsed);
                if removed.as_object().is_some_and(|m| !m.is_empty()) {
                    extracted_pref_creds.insert(name.clone(), removed);
                    let clean_bytes = serde_json::to_vec_pretty(&parsed)
                        .map_err(|e| format!("序列化清洗后的偏好文件 {} 失败: {}", name, e))?;
                    pending_pref_writes.push((path, clean_bytes));
                }
            }
            preserved_count += 1;
            continue;
        }

        if CREDENTIAL_FILES_WHITELIST.iter().any(|f| *f == lower) {
            let bytes = std::fs::read(&path)
                .map_err(|e| format!("备份前读取登录凭证文件 {} 失败: {}", name, e))?;
            archived_files.insert(
                name,
                base64::engine::general_purpose::STANDARD.encode(&bytes),
            );
            files_to_delete.push(path);
            continue;
        }

        // Preserve all other user files (history.jsonl, config.toml, CLAUDE.md, etc.)
        preserved_count += 1;
    }

    // 1. Durably seal & persist encrypted backup BEFORE mutating preferences or deleting any credential file!
    let snapshot_json = serde_json::to_vec(&json!({
        "schema": 1,
        "archived_files_b64": archived_files,
        "extracted_pref_credentials": extracted_pref_creds,
    }))
    .map_err(|e| format!("序列化备份快照失败: {}", e))?;

    let sealed = seal_account_snapshot_aes_gcm(master_key, "cli_reset_backup", &snapshot_json)?;
    atomic_write_synced(backup_blob_out, &sealed, "写入加密备份快照失败")?;

    // 2. Now safely write scrubbed preference files atomically
    for (pref_path, clean_bytes) in pending_pref_writes {
        atomic_write_synced(&pref_path, &clean_bytes, "保存清洗后的偏好文件失败")?;
    }

    // 3. Delete strictly whitelisted credential files — NEVER swallow errors!
    for f in files_to_delete {
        std::fs::remove_file(&f).map_err(|e| {
            let fname = f.file_name().and_then(|s| s.to_str()).unwrap_or("凭证文件");
            format!(
                "清理登录凭证文件 {} 失败（可能正被运行中的 CLI 或编辑器占用，已保留加密备份，请关闭相关终端后重试）: {}",
                fname, e
            )
        })?;
    }

    Ok(preserved_count)
}

/// Restores archived CLI credential files and scrubbed preference JSON keys from an AES-256-GCM
/// backup snapshot created by `reset_cli_state_preserving_user_assets`.
/// Returns the number of restored files and preference documents.
pub fn restore_cli_backup_snapshot(
    home_root: &Path,
    backup_blob_in: &Path,
    master_key: &[u8; 32],
) -> Result<usize, String> {
    if home_root.parent().is_none() {
        return Err("安全拦截：拒绝恢复到根目录".to_string());
    }
    if home_root.exists() {
        let root_meta = std::fs::symlink_metadata(home_root)
            .map_err(|e| format!("读取 CLI 配置目录失败: {}", e))?;
        if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
            return Err("安全拦截：CLI 配置目录不能为符号链接或非目录路径".to_string());
        }
    } else {
        std::fs::create_dir_all(home_root)
            .map_err(|e| format!("创建 CLI 配置目录失败: {}", e))?;
    }

    let raw_blob = std::fs::read(backup_blob_in)
        .map_err(|e| format!("读取加密备份快照失败: {}", e))?;
    let plain = open_account_snapshot_aes_gcm(master_key, "cli_reset_backup", &raw_blob)?;
    let snap: Value = serde_json::from_slice(&plain)
        .map_err(|e| format!("解析备份快照内容失败: {}", e))?;

    let mut restored_count = 0usize;

    if let Some(files_map) = snap.get("archived_files_b64").and_then(|v| v.as_object()) {
        for (fname, b64_val) in files_map {
            if !is_safe_single_filename(fname) {
                return Err(format!("安全拦截：备份快照包含非法文件名 {}", fname));
            }
            let Some(b64_str) = b64_val.as_str() else {
                continue;
            };
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64_str)
                .map_err(|e| format!("解码备份文件 {} 失败: {}", fname, e))?;
            atomic_write_synced(
                &home_root.join(fname),
                &bytes,
                &format!("恢复登录凭证文件 {} 失败", fname),
            )?;
            restored_count += 1;
        }
    }

    if let Some(prefs_map) = snap
        .get("extracted_pref_credentials")
        .and_then(|v| v.as_object())
    {
        for (pref_name, extracted_val) in prefs_map {
            if !is_safe_single_filename(pref_name) {
                return Err(format!("安全拦截：备份快照包含非法偏好文件名 {}", pref_name));
            }
            let Some(extracted_obj) = extracted_val.as_object() else {
                continue;
            };
            if extracted_obj.is_empty() {
                continue;
            }
            let pref_path = home_root.join(pref_name);
            let mut root_val = if pref_path.is_file() {
                let existing = std::fs::read(&pref_path)
                    .map_err(|e| format!("读取现有偏好文件 {} 失败: {}", pref_name, e))?;
                serde_json::from_slice::<Value>(&existing).unwrap_or_else(|_| json!({}))
            } else {
                json!({})
            };
            if !root_val.is_object() {
                root_val = json!({});
            }
            if let Some(target_obj) = root_val.as_object_mut() {
                for (k, v) in extracted_obj {
                    target_obj.insert(k.clone(), v.clone());
                }
            }
            let merged_bytes = serde_json::to_vec_pretty(&root_val)
                .map_err(|e| format!("序列化恢复后的偏好文件 {} 失败: {}", pref_name, e))?;
            atomic_write_synced(
                &pref_path,
                &merged_bytes,
                &format!("恢复偏好文件 {} 失败", pref_name),
            )?;
            restored_count += 1;
        }
    }

    Ok(restored_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_sync_freezes_and_alerts_on_identity_mismatch_or_ultra_to_free_drop() {
        let mut slot = AccountSlot {
            slot_id: "wq_gemini_1".into(),
            platform: SlotPlatform::GeminiWeb,
            label: "Gemini Ultra #1".into(),
            bound_node_id: Some("us_res_1".into()),
            dedicated_port: 17901,
            expected_account_fingerprint: Some("acc_a".into()),
            last_known_tier: AccountTierGroup::Ultra,
            active_alert: None,
        };

        // 1. Browser login-order drift: account B (`acc_b`) pushed into `acc_a`'s slot -> rejected & frozen!
        let err_id = verify_webquota_slot_sync_guard(&mut slot, "acc_b", AccountTierGroup::Ultra)
            .expect_err("account identity mismatch must freeze sync");
        assert!(matches!(err_id, SlotSyncAlert::IdentityOrTierDrift { .. }));
        assert!(slot.active_alert.is_some());
        assert_eq!(
            slot.expected_account_fingerprint.as_deref(),
            Some("acc_a"),
            "original expected fingerprint must not be overwritten"
        );
        assert_eq!(slot.last_known_tier, AccountTierGroup::Ultra);

        // Reset alert and test Ultra -> Free silent tier drop on the same account
        slot.active_alert = None;
        let err_tier = verify_webquota_slot_sync_guard(&mut slot, "acc_a", AccountTierGroup::Free)
            .expect_err("Ultra -> Free drop must freeze sync");
        assert!(matches!(
            err_tier,
            SlotSyncAlert::IdentityOrTierDrift { .. }
        ));
        assert!(slot.active_alert.is_some());
        assert_eq!(
            slot.last_known_tier,
            AccountTierGroup::Ultra,
            "last_known_tier must stay Ultra while frozen"
        );

        // Valid renewal of same Ultra account clears alert and succeeds
        assert!(
            verify_webquota_slot_sync_guard(&mut slot, "acc_a", AccountTierGroup::Ultra).is_ok()
        );
        assert!(slot.active_alert.is_none());
    }

    #[test]
    fn aes_gcm_snapshot_roundtrip_and_aad_rejects_cross_slot_tamper() {
        let key = [0x42u8; 32];
        let secret_payload = br#"{"oauth_token":"tok_demo_123","account":"slot_a_user"}"#;

        let sealed = seal_account_snapshot_aes_gcm(&key, "slot_a", secret_payload)
            .expect("seal must succeed");
        assert_eq!(&sealed[..8], b"LHSNAP01");
        assert!(
            !sealed
                .windows("tok_demo_123".len())
                .any(|w| w == b"tok_demo_123"),
            "plaintext secret must never appear in ciphertext"
        );

        let opened =
            open_account_snapshot_aes_gcm(&key, "slot_a", &sealed).expect("open slot_a must work");
        assert_eq!(opened, secret_payload);

        // Cross-slot replay (`slot_b` trying to decrypt `slot_a`'s snapshot) MUST fail AAD check!
        let cross_err = open_account_snapshot_aes_gcm(&key, "slot_b", &sealed)
            .expect_err("AAD must reject cross-slot decryption");
        assert!(cross_err.contains("校验未通过"));
    }

    #[test]
    fn reset_cli_uses_strict_whitelist_preserves_history_dirs_and_supports_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let claude_home = tmp.path().join("dot_claude");
        std::fs::create_dir_all(claude_home.join("skills").join("my-skill")).unwrap();
        std::fs::create_dir_all(claude_home.join("hooks")).unwrap();
        std::fs::create_dir_all(claude_home.join("projects").join("p1")).unwrap();
        std::fs::create_dir_all(claude_home.join("sessions")).unwrap();
        std::fs::create_dir_all(claude_home.join("todos")).unwrap();

        std::fs::write(
            claude_home.join("skills").join("my-skill").join("SKILL.md"),
            b"# Custom Skill",
        )
        .unwrap();
        std::fs::write(
            claude_home.join("projects").join("p1").join("chat.jsonl"),
            b"{\"msg\":\"important history\"}",
        )
        .unwrap();
        std::fs::write(claude_home.join("CLAUDE.md"), b"# Personal Rules").unwrap();
        std::fs::write(claude_home.join("history.jsonl"), b"large-history-line\n").unwrap();
        std::fs::write(claude_home.join("config.toml"), b"model = \"gpt-5\"\n").unwrap();
        std::fs::write(
            claude_home.join(".credentials.json"),
            br#"{"accessToken":"old_auth_secret"}"#,
        )
        .unwrap();
        std::fs::write(
            claude_home.join("auth.json"),
            br#"{"token":"codex_tok_abc"}"#,
        )
        .unwrap();
        std::fs::write(
            claude_home.join("settings.json"),
            br#"{"theme":"dark","model":"sonnet","includeCoAuthoredBy":false,"oauthToken":"strip_me_123"}"#,
        )
        .unwrap();

        let backup_path = tmp.path().join("backups").join("before_reset.lhsnap");
        let master_key = [0x7Au8; 32];
        let preserved =
            reset_cli_state_preserving_user_assets(&claude_home, &backup_path, &master_key)
                .expect("reset preserving assets must succeed");
        assert!(preserved >= 8, "all dirs and non-credential files preserved");

        // Strictly whitelisted auth files removed
        assert!(!claude_home.join(".credentials.json").exists());
        assert!(!claude_home.join("auth.json").exists());

        // Subdirectories (projects/sessions/todos/skills/hooks) & history.jsonl/config.toml MUST stay intact!
        assert!(claude_home.join("projects").join("p1").join("chat.jsonl").is_file());
        assert!(claude_home.join("sessions").is_dir());
        assert!(claude_home.join("todos").is_dir());
        assert!(claude_home.join("history.jsonl").is_file());
        assert!(claude_home.join("config.toml").is_file());
        assert!(claude_home
            .join("skills")
            .join("my-skill")
            .join("SKILL.md")
            .is_file());
        assert!(claude_home.join("hooks").is_dir());
        assert_eq!(
            std::fs::read_to_string(claude_home.join("CLAUDE.md")).unwrap(),
            "# Personal Rules"
        );

        // settings.json stripped of oauthToken while keeping includeCoAuthoredBy, theme & model!
        let clean_settings: Value =
            serde_json::from_slice(&std::fs::read(claude_home.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(clean_settings["theme"], "dark");
        assert_eq!(clean_settings["model"], "sonnet");
        assert_eq!(clean_settings["includeCoAuthoredBy"], false);
        assert!(clean_settings.get("oauthToken").is_none());

        // Encrypted backup is valid and restorable via restore_cli_backup_snapshot
        let restored = restore_cli_backup_snapshot(&claude_home, &backup_path, &master_key)
            .expect("restore backup snapshot must succeed");
        assert_eq!(restored, 3, ".credentials.json, auth.json, and settings.json");
        assert_eq!(
            std::fs::read_to_string(claude_home.join(".credentials.json")).unwrap(),
            r#"{"accessToken":"old_auth_secret"}"#
        );
        assert_eq!(
            std::fs::read_to_string(claude_home.join("auth.json")).unwrap(),
            r#"{"token":"codex_tok_abc"}"#
        );
        let restored_settings: Value =
            serde_json::from_slice(&std::fs::read(claude_home.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(restored_settings["oauthToken"], "strip_me_123");
        assert_eq!(restored_settings["includeCoAuthoredBy"], false);
        assert_eq!(restored_settings["theme"], "dark");
    }

    #[test]
    fn reset_cli_writes_backup_before_touching_settings_when_backup_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let claude_home = tmp.path().join("dot_claude");
        std::fs::create_dir_all(&claude_home).unwrap();
        let orig_settings = r#"{"theme":"dark","oauthToken":"keep_if_backup_fails"}"#;
        std::fs::write(claude_home.join("settings.json"), orig_settings).unwrap();
        std::fs::write(claude_home.join(".credentials.json"), r#"{"t":"secret"}"#).unwrap();

        // Point backup_blob_out to an existing directory so atomic rename fails!
        let bad_backup_dir = tmp.path().join("backup_is_a_dir");
        std::fs::create_dir_all(&bad_backup_dir).unwrap();
        let master_key = [0x55u8; 32];
        let err =
            reset_cli_state_preserving_user_assets(&claude_home, &bad_backup_dir, &master_key)
                .expect_err("failing backup write must abort reset");
        assert!(err.contains("写入加密备份快照失败"));

        // Original settings.json and .credentials.json MUST remain untouched!
        assert_eq!(
            std::fs::read_to_string(claude_home.join("settings.json")).unwrap(),
            orig_settings
        );
        assert!(claude_home.join(".credentials.json").is_file());
    }

    #[test]
    fn slot_session_sync_freezes_on_account_mixup_or_ultra_to_free_drop() {
        use crate::webquota::session::{SessionCookie, WebQuotaSessionPayload};

        let mk_cookie = |name: &str, value: &str, domain: &str| SessionCookie {
            name: name.to_string(),
            value: value.to_string(),
            domain: domain.to_string(),
            path: "/".to_string(),
        };

        let mut slot = AccountSlot {
            slot_id: "gemini_slot_1".to_string(),
            platform: SlotPlatform::GeminiWeb,
            label: "Gemini Ultra#1".to_string(),
            bound_node_id: Some("us_res".to_string()),
            dedicated_port: 17901,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Unknown,
            active_alert: None,
        };

        let acc_a = WebQuotaSessionPayload {
            authuser: 0,
            label: "账号 1".to_string(),
            account_id: Some("alice@gmail.com".to_string()),
            cookies: vec![
                mk_cookie("__Secure-1PSID", "psid_account_a", ".google.com"),
                mk_cookie("SAPISID", "sapisid_account_a", ".google.com"),
            ],
        };
        let clean_a = verify_and_sanitize_slot_session_sync(
            acc_a.clone(),
            &mut slot,
            None,
            ShieldTierGroup::Ultra,
        )
        .expect("initial Ultra bind must succeed");
        assert_eq!(clean_a.cookies.len(), 2);
        assert_eq!(slot.last_known_tier, ShieldTierGroup::Ultra);
        assert!(slot.active_alert.is_none());
        let bound_fp = slot.expected_account_fingerprint.clone().unwrap();
        assert!(!bound_fp.contains("sapisid_account_a"));

        // R2-1: Same ordinal label ("账号 1") but swapped real Google account_id -> MUST freeze!
        let acc_b = WebQuotaSessionPayload {
            authuser: 0,
            label: "账号 1".to_string(),
            account_id: Some("bob@gmail.com".to_string()),
            cookies: vec![
                mk_cookie("__Secure-1PSID", "psid_account_b", ".google.com"),
                mk_cookie("SAPISID", "sapisid_account_b", ".google.com"),
            ],
        };
        let err_mixup =
            verify_and_sanitize_slot_session_sync(acc_b, &mut slot, None, ShieldTierGroup::Ultra)
                .expect_err("different account_id under same ordinal label must be blocked");
        assert!(err_mixup.contains("已冻结覆盖"));
        assert!(matches!(
            slot.active_alert,
            Some(SlotSyncAlert::IdentityOrTierDrift { .. })
        ));
        assert_eq!(
            slot.expected_account_fingerprint.as_deref(),
            Some(bound_fp.as_str())
        );

        // Same account A suddenly downgraded from Ultra to Free -> blocked & alert raised!
        slot.active_alert = None;
        let err_drop = verify_and_sanitize_slot_session_sync(
            acc_a.clone(),
            &mut slot,
            None,
            ShieldTierGroup::Free,
        )
        .expect_err("Ultra -> Free tier drop must freeze overwrite");
        assert!(err_drop.contains("已冻结覆盖"));
        assert_eq!(slot.last_known_tier, ShieldTierGroup::Ultra);
        assert!(matches!(
            slot.active_alert,
            Some(SlotSyncAlert::IdentityOrTierDrift { .. })
        ));

        // Same account A with rotated cookies & case-changed account_id -> MUST succeed!
        slot.active_alert = None;
        let acc_a_rotated = WebQuotaSessionPayload {
            authuser: 0,
            label: "账号 1".to_string(),
            account_id: Some("  ALICE@GMAIL.COM ".to_string()),
            cookies: vec![
                mk_cookie("__Secure-1PSID", "psid_rotated_new_val", ".google.com"),
                mk_cookie("APISID", "apisid_rotated_new_val", ".google.com"),
            ],
        };
        assert!(verify_and_sanitize_slot_session_sync(
            acc_a_rotated,
            &mut slot,
            None,
            ShieldTierGroup::Ultra,
        )
        .is_ok());
    }
}
