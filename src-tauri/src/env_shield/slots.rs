use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const SNAPSHOT_MAGIC: &[u8; 8] = b"LHSNAP01";
pub const SNAPSHOT_NONCE_LEN: usize = 12;
pub const SLOT_PORT_BASE: u16 = 17901;
pub const SLOT_PORT_MAX: u16 = 17960;

/// Independent serializable tier group enum aligned 1:1 with `webquota::real_quota::AccountTierGroup`
/// and frontend `AccountTierGroup` (`"ultra" | "pro" | "free" | "unknown"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShieldTierGroup {
    Ultra,
    Pro,
    Free,
    #[default]
    Unknown,
}

impl ShieldTierGroup {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ultra => "ultra",
            Self::Pro => "pro",
            Self::Free => "free",
            Self::Unknown => "unknown",
        }
    }

    pub fn is_paid_tier(&self) -> bool {
        matches!(self, Self::Ultra | Self::Pro)
    }
}

impl From<crate::webquota::real_quota::AccountTierGroup> for ShieldTierGroup {
    fn from(value: crate::webquota::real_quota::AccountTierGroup) -> Self {
        match value {
            crate::webquota::real_quota::AccountTierGroup::Ultra => Self::Ultra,
            crate::webquota::real_quota::AccountTierGroup::Pro => Self::Pro,
            crate::webquota::real_quota::AccountTierGroup::Free => Self::Free,
            crate::webquota::real_quota::AccountTierGroup::Unknown => Self::Unknown,
        }
    }
}

impl From<ShieldTierGroup> for crate::webquota::real_quota::AccountTierGroup {
    fn from(value: ShieldTierGroup) -> Self {
        match value {
            ShieldTierGroup::Ultra => Self::Ultra,
            ShieldTierGroup::Pro => Self::Pro,
            ShieldTierGroup::Free => Self::Free,
            ShieldTierGroup::Unknown => Self::Unknown,
        }
    }
}

pub type AccountTierGroup = ShieldTierGroup;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotPlatform {
    Claude,
    Codex,
    GeminiWeb,
    GeminiCli,
}

/// Tagged sync alert serialized as `{ "kind": "IdentityOrTierDrift", "expected": "...", "observed": "..." }`
/// or `{ "kind": "NodeMissingOrBlocked" }` to match frontend `SlotSyncAlertDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum SlotSyncAlert {
    IdentityOrTierDrift { expected: String, observed: String },
    NodeMissingOrBlocked,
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

    let tmp_path = shield_dir.join("slot_master.key.tmp");
    std::fs::write(&tmp_path, &stored).map_err(|e| format!("写入保险箱主密钥失败: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp_path, &key_path)
        .map_err(|e| format!("原子保存保险箱主密钥失败: {}", e))?;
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

const PRESERVED_USER_DIRS: &[&str] = &[
    "skills",
    "hooks",
    "commands",
    "agents",
    "plugins",
    "rules",
    "prompts",
    "memories",
];

const PRESERVED_INSTRUCTION_FILES: &[&str] = &[
    "claude.md",
    "agents.md",
    "gemini.md",
    "codex.md",
    "instructions.md",
];

const PREFERENCE_JSON_FILES: &[&str] = &["settings.json", "settings.local.json", "config.json"];

fn is_credential_json_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "token",
        "apikey",
        "api_key",
        "oauth",
        "cookie",
        "session",
        "secret",
        "password",
        "credential",
        "auth",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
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
/// snapshot at `backup_blob_out` (sealed with slot ID `"cli_reset_backup"`), removes volatile login/session
/// caches, and preserves user personal assets (`skills/`, `hooks/`, `CLAUDE.md`, non-auth `settings.json`, etc.).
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
    let mut files_to_delete = Vec::new();
    let mut dirs_to_delete = Vec::new();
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

        if meta.is_dir() {
            if PRESERVED_USER_DIRS.iter().any(|d| *d == lower) {
                preserved_count += 1;
            } else {
                dirs_to_delete.push(path);
            }
            continue;
        }

        if PRESERVED_INSTRUCTION_FILES.iter().any(|f| *f == lower) {
            preserved_count += 1;
            continue;
        }

        if PREFERENCE_JSON_FILES.iter().any(|f| *f == lower) {
            let raw_bytes =
                std::fs::read(&path).map_err(|e| format!("读取偏好文件失败: {}", e))?;
            if let Ok(mut parsed) = serde_json::from_slice::<Value>(&raw_bytes) {
                let removed = scrub_credentials_from_preferences_json(&mut parsed);
                if removed.as_object().is_some_and(|m| !m.is_empty()) {
                    extracted_pref_creds.insert(name.clone(), removed);
                    let clean_bytes = serde_json::to_vec_pretty(&parsed)
                        .map_err(|e| format!("写回清洗后的偏好文件失败: {}", e))?;
                    std::fs::write(&path, clean_bytes)
                        .map_err(|e| format!("保存清洗后的偏好文件失败: {}", e))?;
                }
                preserved_count += 1;
                continue;
            }
        }

        // Archive small auth/session files (<= 2 MiB) into encrypted backup before removal
        if meta.len() <= 2 * 1024 * 1024 {
            if let Ok(bytes) = std::fs::read(&path) {
                archived_files.insert(
                    name,
                    base64::engine::general_purpose::STANDARD.encode(&bytes),
                );
            }
        }
        files_to_delete.push(path);
    }

    // Seal backup BEFORE deleting any auth files!
    let snapshot_json = serde_json::to_vec(&json!({
        "schema": 1,
        "archived_files_b64": archived_files,
        "extracted_pref_credentials": extracted_pref_creds,
    }))
    .map_err(|e| format!("序列化备份快照失败: {}", e))?;

    let sealed = seal_account_snapshot_aes_gcm(master_key, "cli_reset_backup", &snapshot_json)?;
    if let Some(parent) = backup_blob_out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建备份目录失败: {}", e))?;
    }
    std::fs::write(backup_blob_out, &sealed)
        .map_err(|e| format!("写入加密备份快照失败: {}", e))?;

    for f in files_to_delete {
        let _ = std::fs::remove_file(&f);
    }
    for d in dirs_to_delete {
        let _ = std::fs::remove_dir_all(&d);
    }

    Ok(preserved_count)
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
    fn reset_cli_preserves_skills_and_preferences_while_archiving_auth() {
        let tmp = tempfile::tempdir().unwrap();
        let claude_home = tmp.path().join("dot_claude");
        std::fs::create_dir_all(claude_home.join("skills").join("my-skill")).unwrap();
        std::fs::create_dir_all(claude_home.join("hooks")).unwrap();
        std::fs::create_dir_all(claude_home.join("statsig_cache")).unwrap();

        std::fs::write(
            claude_home.join("skills").join("my-skill").join("SKILL.md"),
            b"# Custom Skill",
        )
        .unwrap();
        std::fs::write(claude_home.join("CLAUDE.md"), b"# Personal Rules").unwrap();
        std::fs::write(
            claude_home.join(".credentials.json"),
            br#"{"accessToken":"old_auth_secret"}"#,
        )
        .unwrap();
        std::fs::write(
            claude_home.join("settings.json"),
            br#"{"theme":"dark","model":"sonnet","oauthToken":"strip_me_123"}"#,
        )
        .unwrap();
        std::fs::write(
            claude_home.join("statsig_cache").join("device_id"),
            b"tracking_id_999",
        )
        .unwrap();

        let backup_path = tmp.path().join("backups").join("before_reset.lhsnap");
        let master_key = [0x7Au8; 32];
        let preserved =
            reset_cli_state_preserving_user_assets(&claude_home, &backup_path, &master_key)
                .expect("reset preserving assets must succeed");
        assert_eq!(preserved, 4, "skills/, hooks/, CLAUDE.md, settings.json");

        // Auth file & tracking cache removed
        assert!(!claude_home.join(".credentials.json").exists());
        assert!(!claude_home.join("statsig_cache").exists());

        // Personal assets intact, and settings.json stripped of oauthToken while keeping theme & model!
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
        let clean_settings: Value =
            serde_json::from_slice(&std::fs::read(claude_home.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(clean_settings["theme"], "dark");
        assert_eq!(clean_settings["model"], "sonnet");
        assert!(clean_settings.get("oauthToken").is_none());

        // Encrypted backup is valid and recoverable via open_account_snapshot_aes_gcm
        let raw_backup = std::fs::read(&backup_path).unwrap();
        let decrypted =
            open_account_snapshot_aes_gcm(&master_key, "cli_reset_backup", &raw_backup)
                .expect("encrypted backup must decrypt cleanly");
        let snap_val: Value = serde_json::from_slice(&decrypted).unwrap();
        assert!(snap_val["archived_files_b64"][".credentials.json"].is_string());
        assert_eq!(
            snap_val["extracted_pref_credentials"]["settings.json"]["oauthToken"],
            "strip_me_123"
        );
    }
}
