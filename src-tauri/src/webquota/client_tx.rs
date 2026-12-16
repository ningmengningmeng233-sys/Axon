use crate::security::approval::{
    ApprovalGate, PlanApprovalReceipt, PlanReceiptError,
};
#[cfg(test)]
use crate::security::approval::{
    ApprovalDecision, ApprovalKind, ApprovalRequest, PlanApprovalBinding, VerifiedApprovalFacts,
};
#[cfg(test)]
use crate::security::cmd_guard::RiskLevel;
use crate::security::write_policy::RestrictedTarget;
use crate::webquota::normalize::{CHAT_MEDIA_EXCLUDE_KEYWORDS, DEFAULT_CONTEXT_LENGTH};
use crate::webquota::slots::{
    analyze_orphan_slots, derive_short_id12, parse_json_array_with_format,
    parse_ordered_slots_with_format, remove_slot_keys, render_json_with_format, OrderedJsonObject,
    SlotsError, TextFileFormat,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(test)]
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_FALLBACK_CHAT_MODELS: &[&str] = &[
    "gemini-4-neon",
    "gemini-4-hydrogen",
    "gemini-4-carbon",
];

const PLAN_TTL_MS: i64 = 10 * 60 * 1000;
const DEFAULT_LOCK_WAIT_MS: u64 = 1_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FusionErrorCode {
    Denied,
    Untrusted,
    ForeignOwner,
    Drift,
    Conflict,
    Busy,
    StaleEpoch,
    UnknownOutcome,
    RecoveryRequired,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FusionError {
    pub code: FusionErrorCode,
    pub message: String,
    pub retryable: bool,
    pub local_action: String,
}

impl FusionError {
    pub fn new(
        code: FusionErrorCode,
        message: impl Into<String>,
        retryable: bool,
        local_action: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
            local_action: local_action.into(),
        }
    }
}

impl fmt::Display for FusionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{:?}] {}", self.code, self.message)
    }
}

impl std::error::Error for FusionError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientTargetId {
    Lab,
    Original,
}

impl ClientTargetId {
    pub fn parse(raw: &str) -> Result<Self, FusionError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "lab" => Ok(Self::Lab),
            "original" => Ok(Self::Original),
            _ => Err(FusionError::new(
                FusionErrorCode::Denied,
                "不支持的客户端目标，仅支持 lab 或 original",
                false,
                "check_target",
            )),
        }
    }

    pub fn folder_name(&self) -> &'static str {
        match self {
            Self::Lab => "AGY Lab",
            Self::Original => "Antigravity",
        }
    }

    pub fn allowlisted_kind(&self) -> &'static str {
        match self {
            Self::Lab => "antigravity_lab",
            Self::Original => "antigravity_original",
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Lab => "lab",
            Self::Original => "original",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientAction {
    Repair,
    Attach,
    Update,
    Withdraw,
}

impl ClientAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Repair => "repair",
            Self::Attach => "attach",
            Self::Update => "update",
            Self::Withdraw => "withdraw",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedChange {
    pub action: String,
    pub target_alias: String,
    pub relative_label: String,
    pub masked_diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPlan {
    pub plan_id: Option<String>,
    pub expires_at: Option<i64>,
    pub change_count: usize,
    pub conflict_count: usize,
    pub changes: Vec<SanitizedChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CommitOutcomeState {
    Applied,
    Exact,
    Merged,
    NoChange,
    Conflict,
    RecoveryRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitResult {
    pub state: CommitOutcomeState,
    pub generation: u64,
    pub verified: bool,
}

#[derive(Debug, Clone)]
pub struct ClientTargetPaths {
    pub target: ClientTargetId,
    pub profile_name: String,
    pub profile_dir: PathBuf,
    pub connections_path: PathBuf,
    pub slots_path: PathBuf,
}

impl ClientTargetPaths {
    pub fn from_connections_path(target: ClientTargetId, connections_path: &Path) -> Self {
        let profile_dir = connections_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let profile_name = profile_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| target.folder_name())
            .to_string();
        Self {
            target,
            profile_name,
            slots_path: profile_dir.join("native-model-slots.json"),
            profile_dir,
            connections_path: connections_path.to_path_buf(),
        }
    }

    pub fn resolve_default(target: ClientTargetId) -> Result<Self, FusionError> {
        let conn = crate::webquota::connect::resolve_antigravity_config_path(target.as_str())
            .map_err(|e| FusionError::new(FusionErrorCode::Unavailable, e, false, "check_target"))?;
        Ok(Self::from_connections_path(target, &conn))
    }

    pub fn validate_restricted_targets(&self) -> Result<(), FusionError> {
        RestrictedTarget::resolve_client_config(
            &self.connections_path,
            self.target.allowlisted_kind(),
        )
        .map_err(|e| {
            FusionError::new(
                FusionErrorCode::Untrusted,
                format!("目标配置文件未通过安全路径校验: {}", e),
                false,
                "check_client_path",
            )
        })?;
        RestrictedTarget::resolve_client_config(
            &self.slots_path,
            self.target.allowlisted_kind(),
        )
        .map_err(|e| {
            FusionError::new(
                FusionErrorCode::Untrusted,
                format!("目标槽位文件未通过安全路径校验: {}", e),
                false,
                "check_client_path",
            )
        })?;
        Ok(())
    }
}

/// Validates caller window label ∈ `{"dashboard", "main"}` and URL origin matches
/// the bundled local application page (`dashboard.html` / `index.html`).
pub fn verify_window_label_and_url(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<(), FusionError> {
    let expected_paths: &[&str] = match label {
        "dashboard" => &["/dashboard.html"],
        "main" => &["/index.html", "/"],
        _ => {
            return Err(FusionError::new(
                FusionErrorCode::Denied,
                format!("窗口 \"{}\" 无权修改外部客户端配置", label),
                false,
                "open_panel_or_dashboard",
            ));
        }
    };

    let parsed = reqwest::Url::parse(url_str.trim()).map_err(|_| {
        FusionError::new(
            FusionErrorCode::Untrusted,
            "调用来源 URL 无效，已拒绝执行客户端配置操作",
            false,
            "reload_window",
        )
    })?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(FusionError::new(
            FusionErrorCode::Untrusted,
            "调用来源包含非预期认证信息，已拒绝执行",
            false,
            "reload_window",
        ));
    }

    let scheme = parsed.scheme();
    let host = parsed.host_str();
    let port = parsed.port();

    let bundled_prod = (scheme == "tauri" && host == Some("localhost") && port.is_none())
        || ((scheme == "http" || scheme == "https")
            && host == Some("tauri.localhost")
            && port.is_none());
    let dev_local = is_dev && scheme == "http" && host == Some("localhost") && port == Some(1420);

    if !bundled_prod && !dev_local {
        return Err(FusionError::new(
            FusionErrorCode::Untrusted,
            format!("拒绝来自非随包本地页面 ({}) 的客户端配置请求", scheme),
            false,
            "reload_window",
        ));
    }

    let path = parsed.path();
    if !expected_paths.contains(&path) {
        return Err(FusionError::new(
            FusionErrorCode::Untrusted,
            format!("窗口 \"{}\" 当前页面路径 \"{}\" 与预期内置页面不匹配", label, path),
            false,
            "reload_window",
        ));
    }

    Ok(())
}

pub fn verify_client_command_window(window: &tauri::WebviewWindow) -> Result<(), FusionError> {
    let label = window.label();
    let url = window.url().map_err(|_| {
        FusionError::new(
            FusionErrorCode::Untrusted,
            "无法读取调用窗口来源地址，已拒绝执行",
            false,
            "reload_window",
        )
    })?;
    verify_window_label_and_url(label, url.as_str(), cfg!(debug_assertions))
}

fn now_unix_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn now_unix_ms_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(sha256_bytes(bytes))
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

pub(crate) fn canonical_value_hash(val: &Value) -> String {
    let canonical = canonicalize_json(val);
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    sha256_hex(&bytes)
}

fn strip_verbatim_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    p.to_path_buf()
}

fn canonical_parent_identity(dir: &Path) -> String {
    let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let cleaned = strip_verbatim_path(&canon).to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        cleaned.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        cleaned
    }
}

fn canonical_file_key(path: &Path) -> String {
    let parent_id = path
        .parent()
        .map(canonical_parent_identity)
        .unwrap_or_default();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    #[cfg(windows)]
    let full = format!("{}/{}", parent_id, name.to_ascii_lowercase());
    #[cfg(not(windows))]
    let full = format!("{}/{}", parent_id, name);
    sha256_hex(full.as_bytes())[..16].to_string()
}

/// Stable `targetId` based on client type, profile name, canonical parent directory identity,
/// and target filenames digest (strictly excludes port numbers and instance IDs).
pub fn compute_target_id(
    target: ClientTargetId,
    profile_name: &str,
    parent_dir: &Path,
    filenames: &[&str],
) -> String {
    let parent_id = canonical_parent_identity(parent_dir);
    let mut sorted_names: Vec<&str> = filenames.to_vec();
    sorted_names.sort_unstable();
    let names_digest = sha256_hex(sorted_names.join("\0").as_bytes());
    let mut h = Sha256::new();
    h.update(target.as_str().as_bytes());
    h.update(b"\0");
    h.update(profile_name.as_bytes());
    h.update(b"\0");
    h.update(parent_id.as_bytes());
    h.update(b"\0");
    h.update(names_digest.as_bytes());
    let digest = hex::encode(h.finalize());
    format!("{}-{}", target.as_str(), &digest[..16])
}

#[derive(Debug, Serialize, Deserialize)]
struct ProtectedEnvelope {
    version: u32,
    scheme: String,
    payload: String,
}

#[cfg(windows)]
fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, FusionError> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plaintext.len()).map_err(|_| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                "状态数据过大，无法加密保存",
                false,
                "check_disk",
            )
        })?,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    }
    .map_err(|e| {
        FusionError::new(
            FusionErrorCode::Unavailable,
            format!("DPAPI 加密状态数据失败: {}", e),
            false,
            "retry_later",
        )
    })?;
    let ciphertext = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
        slice
    };
    Ok(ciphertext)
}

#[cfg(windows)]
fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, FusionError> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(ciphertext.len()).map_err(|_| {
            FusionError::new(
                FusionErrorCode::Conflict,
                "状态密文长度异常，已冻结操作",
                false,
                "review_conflict",
            )
        })?,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    }
    .map_err(|e| {
        FusionError::new(
            FusionErrorCode::Conflict,
            format!("DPAPI 解密状态数据失败（可能已损坏或跨用户）: {}", e),
            false,
            "review_conflict",
        )
    })?;
    let plaintext = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
        slice
    };
    Ok(plaintext)
}

fn protect_state_bytes(plaintext: &[u8]) -> Result<Vec<u8>, FusionError> {
    #[cfg(windows)]
    {
        let cipher = dpapi_protect(plaintext)?;
        let env = ProtectedEnvelope {
            version: 1,
            scheme: "dpapi-v1".to_string(),
            payload: base64::engine::general_purpose::STANDARD.encode(cipher),
        };
        serde_json::to_vec_pretty(&env).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("序列化加密信封失败: {}", e),
                false,
                "retry_later",
            )
        })
    }
    #[cfg(not(windows))]
    {
        let env = ProtectedEnvelope {
            version: 1,
            scheme: "b64-v1".to_string(),
            payload: base64::engine::general_purpose::STANDARD.encode(plaintext),
        };
        serde_json::to_vec_pretty(&env).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("序列化状态信封失败: {}", e),
                false,
                "retry_later",
            )
        })
    }
}

fn unprotect_state_bytes(raw: &[u8]) -> Result<Vec<u8>, FusionError> {
    let env: ProtectedEnvelope = serde_json::from_slice(raw).map_err(|e| {
        FusionError::new(
            FusionErrorCode::Conflict,
            format!("状态信封损坏或格式无效: {}", e),
            false,
            "review_conflict",
        )
    })?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&env.payload)
        .map_err(|e| {
            FusionError::new(
                FusionErrorCode::Conflict,
                format!("状态密文编码损坏: {}", e),
                false,
                "review_conflict",
            )
        })?;
    match env.scheme.as_str() {
        #[cfg(windows)]
        "dpapi-v1" => dpapi_unprotect(&decoded),
        #[cfg(not(windows))]
        "b64-v1" => Ok(decoded),
        other => Err(FusionError::new(
            FusionErrorCode::Conflict,
            format!("不支持的状态保护方案: {}", other),
            false,
            "review_conflict",
        )),
    }
}

fn ensure_private_dir(dir: &Path) -> Result<(), FusionError> {
    fs::create_dir_all(dir).map_err(|e| {
        FusionError::new(
            FusionErrorCode::Unavailable,
            format!("创建私有状态目录失败: {}", e),
            false,
            "check_disk",
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_private_atomic(dest: &Path, data: &[u8]) -> Result<(), FusionError> {
    let parent = dest.parent().ok_or_else(|| {
        FusionError::new(
            FusionErrorCode::Unavailable,
            "目标状态路径缺少父目录",
            false,
            "check_disk",
        )
    })?;
    ensure_private_dir(parent)?;
    let name = dest.file_name().and_then(|s| s.to_str()).unwrap_or("state");
    let stage = parent.join(format!(".{}.tmp-{}", name, uuid::Uuid::new_v4().simple()));
    let res = (|| -> Result<(), FusionError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&stage).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("创建私有临时文件失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        f.write_all(data).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("写入私有状态文件失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        f.sync_all().map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("刷新私有状态文件失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        drop(f);
        replace_file_same_volume_unchecked(&stage, dest)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&stage);
    }
    res
}

fn replace_file_same_volume_unchecked(stage: &Path, dest: &Path) -> Result<(), FusionError> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, ReplaceFileW, MOVEFILE_WRITE_THROUGH, REPLACEFILE_WRITE_THROUGH,
        };

        let mut stage_w: Vec<u16> = stage.as_os_str().encode_wide().collect();
        stage_w.push(0);
        let mut dest_w: Vec<u16> = dest.as_os_str().encode_wide().collect();
        dest_w.push(0);

        if dest.exists() {
            unsafe {
                ReplaceFileW(
                    PCWSTR(dest_w.as_ptr()),
                    PCWSTR(stage_w.as_ptr()),
                    PCWSTR::null(),
                    REPLACEFILE_WRITE_THROUGH,
                    None,
                    None,
                )
            }
            .map_err(|e| {
                FusionError::new(
                    FusionErrorCode::Busy,
                    format!("原子替换目标文件失败: {}", e),
                    true,
                    "close_client_and_retry",
                )
            })?;
        } else {
            unsafe {
                MoveFileExW(
                    PCWSTR(stage_w.as_ptr()),
                    PCWSTR(dest_w.as_ptr()),
                    MOVEFILE_WRITE_THROUGH,
                )
            }
            .map_err(|e| {
                FusionError::new(
                    FusionErrorCode::Busy,
                    format!("原子创建目标文件失败: {}", e),
                    true,
                    "retry_later",
                )
            })?;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        fs::rename(stage, dest).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Busy,
                format!("原子替换目标文件失败: {}", e),
                true,
                "retry_later",
            )
        })?;
        if let Some(parent) = dest.parent() {
            if let Ok(dir_file) = File::open(parent) {
                let _ = dir_file.sync_all();
            }
        }
        Ok(())
    }
    #[cfg(not(any(windows, unix)))]
    {
        fs::rename(stage, dest).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("替换目标文件失败: {}", e),
                false,
                "retry_later",
            )
        })
    }
}

pub fn atomic_replace_client_file(
    dest: &Path,
    allowlisted_kind: &'static str,
    data: &[u8],
) -> Result<(), FusionError> {
    let checked = RestrictedTarget::resolve_client_config(dest, allowlisted_kind).map_err(|e| {
        FusionError::new(
            FusionErrorCode::Untrusted,
            format!("拒绝写入不受信任路径: {}", e),
            false,
            "check_client_path",
        )
    })?;
    let target = checked.as_path();
    let parent = target.parent().ok_or_else(|| {
        FusionError::new(
            FusionErrorCode::Unavailable,
            "客户端配置路径缺少父目录",
            false,
            "check_client_path",
        )
    })?;
    if !parent.is_dir() {
        return Err(FusionError::new(
            FusionErrorCode::Unavailable,
            "客户端配置目录不存在",
            false,
            "check_client_installed",
        ));
    }
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.json");
    let stage = parent.join(format!(".{}.lh-stage-{}", name, uuid::Uuid::new_v4().simple()));
    let res = (|| -> Result<(), FusionError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&stage).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("创建同卷暂存文件失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        f.write_all(data).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("写入同卷暂存文件失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        f.sync_all().map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("刷新同卷暂存文件失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        drop(f);
        replace_file_same_volume_unchecked(&stage, target)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&stage);
    }
    res
}

/// OS-backed lock handle. Never deletes the lock file or unlocks by PID.
pub struct HeldLock {
    file: File,
    #[allow(dead_code)]
    path: PathBuf,
}

impl HeldLock {
    fn try_acquire(path: &Path) -> Result<Option<Self>, FusionError> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(path).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("打开锁文件失败: {}", e),
                false,
                "check_disk",
            )
        })?;

        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::{
                LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
            };
            use windows::Win32::System::IO::OVERLAPPED;

            let mut overlapped = OVERLAPPED::default();
            let res = unsafe {
                LockFileEx(
                    HANDLE(file.as_raw_handle()),
                    LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                    None,
                    1,
                    0,
                    &mut overlapped,
                )
            };
            match res {
                Ok(()) => Ok(Some(Self {
                    file,
                    path: path.to_path_buf(),
                })),
                Err(_) => Ok(None),
            }
        }

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc == 0 {
                Ok(Some(Self {
                    file,
                    path: path.to_path_buf(),
                }))
            } else {
                Ok(None)
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            Ok(Some(Self {
                file,
                path: path.to_path_buf(),
            }))
        }
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::UnlockFileEx;
            use windows::Win32::System::IO::OVERLAPPED;

            let mut overlapped = OVERLAPPED::default();
            unsafe {
                let _ = UnlockFileEx(
                    HANDLE(self.file.as_raw_handle()),
                    None,
                    1,
                    0,
                    &mut overlapped,
                );
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            unsafe {
                let _ = libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

pub struct TotalOrderLockSet {
    _guards: Vec<HeldLock>,
}

/// Acquires profile locks (`locks/profile-<targetId>.lock`) then file locks
/// (`locks/file-<key>.lock`) in strict lexicographical total order.
pub fn acquire_total_order_locks(
    locks_dir: &Path,
    target_ids: &[&str],
    file_paths: &[&Path],
    wait_timeout: Duration,
) -> Result<TotalOrderLockSet, FusionError> {
    ensure_private_dir(locks_dir)?;

    let mut ordered_profiles: BTreeSet<String> = BTreeSet::new();
    for tid in target_ids {
        ordered_profiles.insert(format!("profile-{}.lock", tid));
    }

    let mut ordered_files: BTreeSet<String> = BTreeSet::new();
    for p in file_paths {
        ordered_files.insert(format!("file-{}.lock", canonical_file_key(p)));
    }

    let mut lock_paths: Vec<PathBuf> = Vec::with_capacity(ordered_profiles.len() + ordered_files.len());
    for name in ordered_profiles {
        lock_paths.push(locks_dir.join(name));
    }
    for name in ordered_files {
        lock_paths.push(locks_dir.join(name));
    }

    let deadline = Instant::now() + wait_timeout;
    let mut guards = Vec::with_capacity(lock_paths.len());
    for lock_path in lock_paths {
        loop {
            match HeldLock::try_acquire(&lock_path)? {
                Some(guard) => {
                    guards.push(guard);
                    break;
                }
                None => {
                    if Instant::now() >= deadline {
                        return Err(FusionError::new(
                            FusionErrorCode::Busy,
                            "当前有另一个配置操作正在进行，请稍后再试",
                            true,
                            "retry_later",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    Ok(TotalOrderLockSet { _guards: guards })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ManagedEntrySnapshot {
    id: String,
    action: String,
    prior_entry: Option<Value>,
    written_entry: Value,
    written_hash: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct OwnerLedger {
    version: u32,
    target_id: String,
    owner_instance_id: String,
    foreign_owner_tag: Option<String>,
    generation: u64,
    legacy_repaired: bool,
    h1_connections_sha256: Option<String>,
    h1_connections_bytes: Option<Vec<u8>>,
    h1_slots_sha256: Option<String>,
    h1_slots_bytes: Option<Vec<u8>>,
    managed_entries: Vec<ManagedEntrySnapshot>,
    evidenced_short_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum BeforeFileState {
    Bytes(Vec<u8>),
    Absent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TxFileMutation {
    path: PathBuf,
    allowlisted_kind: String,
    before_state: BeforeFileState,
    old_sha256: Option<String>,
    new_bytes: Option<Vec<u8>>,
    new_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum TxStage {
    Preview,
    Approved,
    Prepared,
    Applying,
    Verified,
    Committed,
    RolledBack,
    Conflict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TxActionPlan {
    tx_id: String,
    plan_id: String,
    target_id: String,
    action: ClientAction,
    instance_id: String,
    epoch: u64,
    created_at_ms: i64,
    mutations: Vec<TxFileMutation>,
    next_owner_ledger: OwnerLedger,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TxJournal {
    tx_id: String,
    stage: TxStage,
    events: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct LegacyConnectManifest {
    version: u32,
    updated_at_ms: u64,
    backup_path: String,
    foreign_owner: Option<String>,
    managed_entries: Vec<LegacyManagedEntryRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct LegacyManagedEntryRecord {
    id: String,
    action: String,
    prior_entry: Option<Value>,
    written_entry: Value,
    written_hash: String,
}

#[derive(Debug, Clone)]
pub struct PreparedClientPlan {
    pub plan_id: String,
    pub plan_digest: [u8; 32],
    pub instance_id: String,
    pub epoch: u64,
    pub expires_at_unix_ms: i64,
    pub target: ClientTargetId,
    pub action: ClientAction,
    pub target_paths: ClientTargetPaths,
    pub target_id: String,
    pub preview: PreviewPlan,
    pub outcome_if_no_change: CommitOutcomeState,
    pub legacy_backup_only: bool,
    pub legacy_restore_source: Option<PathBuf>,
    pub revert_to_remove: Vec<String>,
    pub revert_kept_user_count: usize,
    pub revert_conflicts: Vec<RevertConflictDetail>,
    pub snapshot_token: String,
    mutations: Vec<TxFileMutation>,
    next_owner_ledger: Option<OwnerLedger>,
    confirm_conflicts: Vec<String>,
    models_written: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertConflictDetail {
    pub id: String,
    pub model: String,
    pub reason: String,
    pub action: String,
}

#[derive(Debug, Clone)]
pub struct ClientCommitDetails {
    pub result: CommitResult,
    pub target_id: String,
    pub backup_ref: String,
    pub models_written: Vec<String>,
    pub removed: Vec<String>,
    pub kept_user_count: usize,
    pub preserved_conflicts: Vec<String>,
    pub legacy_backup_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub scanned: usize,
    pub rolled_back: usize,
    pub conflicts: usize,
    pub already_settled: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestFaultPoint {
    AfterPrepareBeforeApply,
    MidApplyAfterFirstFile,
    AfterApplyBeforeVerify,
    AfterVerifyBeforeCommit,
}

#[derive(Debug, Clone)]
pub struct ClientAttachConfig {
    pub relay_base_v1: String,
    pub api_key: String,
    pub models: Vec<String>,
}

pub struct ClientTxCoordinator {
    state_root: PathBuf,
    instance_id: String,
    epoch: AtomicU64,
    lock_timeout: Duration,
    pending_plans: Mutex<HashMap<String, PreparedClientPlan>>,
    #[cfg(test)]
    fault_hook: Mutex<Option<TestFaultPoint>>,
}

impl ClientTxCoordinator {
    pub fn new(state_root: &Path, instance_id: impl Into<String>) -> Self {
        Self {
            state_root: state_root.to_path_buf(),
            instance_id: instance_id.into(),
            epoch: AtomicU64::new(1),
            lock_timeout: Duration::from_millis(DEFAULT_LOCK_WAIT_MS),
            pending_plans: Mutex::new(HashMap::new()),
            #[cfg(test)]
            fault_hook: Mutex::new(None),
        }
    }

    pub fn with_lock_timeout(mut self, timeout: Duration) -> Self {
        self.lock_timeout = timeout;
        self
    }

    #[cfg(test)]
    pub fn set_fault_hook(&self, hook: Option<TestFaultPoint>) {
        *self.fault_hook.lock().unwrap_or_else(|p| p.into_inner()) = hook;
    }

    #[cfg(test)]
    fn maybe_trigger_fault(&self, point: TestFaultPoint) -> Result<(), FusionError> {
        let mut guard = self.fault_hook.lock().unwrap_or_else(|p| p.into_inner());
        if *guard == Some(point) {
            *guard = None;
            return Err(FusionError::new(
                FusionErrorCode::UnknownOutcome,
                format!("simulated crash at {:?}", point),
                false,
                "recover",
            ));
        }
        Ok(())
    }

    #[cfg(not(test))]
    fn maybe_trigger_fault(&self, _point: TestFaultPoint) -> Result<(), FusionError> {
        Ok(())
    }

    pub fn fusion_root(&self) -> PathBuf {
        self.state_root.join("fusion").join("v1")
    }

    pub fn owners_dir(&self) -> PathBuf {
        self.fusion_root().join("owners")
    }

    pub fn tx_dir(&self) -> PathBuf {
        self.fusion_root().join("tx")
    }

    pub fn locks_dir(&self) -> PathBuf {
        self.fusion_root().join("locks")
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn current_epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub fn bump_epoch(&self) -> u64 {
        self.epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn owner_path(&self, target_id: &str) -> PathBuf {
        self.owners_dir().join(format!("{}.json", target_id))
    }

    fn load_owner_ledger(&self, target_id: &str) -> Result<Option<OwnerLedger>, FusionError> {
        let p = self.owner_path(target_id);
        if !p.is_file() {
            return Ok(None);
        }
        let raw = fs::read(&p).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Conflict,
                format!("读取所有权账本失败: {}", e),
                false,
                "review_conflict",
            )
        })?;
        let plain = unprotect_state_bytes(&raw)?;
        let ledger: OwnerLedger = serde_json::from_slice(&plain).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Conflict,
                format!("解析所有权账本失败: {}", e),
                false,
                "review_conflict",
            )
        })?;
        Ok(Some(ledger))
    }

    fn save_owner_ledger(&self, ledger: &OwnerLedger) -> Result<(), FusionError> {
        let plain = serde_json::to_vec(ledger).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("序列化所有权账本失败: {}", e),
                false,
                "retry_later",
            )
        })?;
        let protected = protect_state_bytes(&plain)?;
        write_private_atomic(&self.owner_path(&ledger.target_id), &protected)
    }

    pub fn acquire_locks_for_paths(
        &self,
        paths: &ClientTargetPaths,
    ) -> Result<(String, TotalOrderLockSet), FusionError> {
        let target_id = compute_target_id(
            paths.target,
            &paths.profile_name,
            &paths.profile_dir,
            &["model-connections.json", "native-model-slots.json"],
        );
        let locks = acquire_total_order_locks(
            &self.locks_dir(),
            &[&target_id],
            &[&paths.connections_path, &paths.slots_path],
            self.lock_timeout,
        )?;
        Ok((target_id, locks))
    }

    pub fn recover_unfinished_transactions(&self) -> Result<RecoveryReport, FusionError> {
        let tx_root = self.tx_dir();
        if !tx_root.is_dir() {
            return Ok(RecoveryReport::default());
        }
        let mut report = RecoveryReport::default();
        let entries = fs::read_dir(&tx_root).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("扫描未结事务目录失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        let mut tx_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        tx_dirs.sort();

        for dir in tx_dirs {
            let plan_file = dir.join("plan.enc");
            let journal_file = dir.join("journal.enc");
            if !plan_file.is_file() || !journal_file.is_file() {
                continue;
            }
            report.scanned += 1;
            let journal_raw = fs::read(&journal_file).map_err(|e| {
                FusionError::new(
                    FusionErrorCode::RecoveryRequired,
                    format!("读取恢复日志失败: {}", e),
                    false,
                    "review_conflict",
                )
            })?;
            let mut journal: TxJournal =
                serde_json::from_slice(&unprotect_state_bytes(&journal_raw)?).map_err(|e| {
                    FusionError::new(
                        FusionErrorCode::RecoveryRequired,
                        format!("解析恢复日志失败: {}", e),
                        false,
                        "review_conflict",
                    )
                })?;

            if matches!(
                journal.stage,
                TxStage::Committed | TxStage::RolledBack | TxStage::Conflict
            ) {
                report.already_settled += 1;
                continue;
            }

            let plan_raw = fs::read(&plan_file).map_err(|e| {
                FusionError::new(
                    FusionErrorCode::RecoveryRequired,
                    format!("读取事务计划失败: {}", e),
                    false,
                    "review_conflict",
                )
            })?;
            let plan: TxActionPlan =
                serde_json::from_slice(&unprotect_state_bytes(&plan_raw)?).map_err(|e| {
                    FusionError::new(
                        FusionErrorCode::RecoveryRequired,
                        format!("解析事务计划失败: {}", e),
                        false,
                        "review_conflict",
                    )
                })?;

            let file_refs: Vec<&Path> = plan.mutations.iter().map(|m| m.path.as_path()).collect();
            let _locks = acquire_total_order_locks(
                &self.locks_dir(),
                &[&plan.target_id],
                &file_refs,
                self.lock_timeout,
            )?;

            if matches!(journal.stage, TxStage::Preview | TxStage::Approved | TxStage::Prepared) {
                for m in &plan.mutations {
                    cleanup_stage_files_for(&m.path);
                }
                journal.stage = TxStage::RolledBack;
                journal.events.push("recovered_before_apply".to_string());
                let j_enc = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())?;
                write_private_atomic(&journal_file, &j_enc)?;
                report.rolled_back += 1;
                continue;
            }

            // Applying or Verified -> check each file against old_sha256 / new_sha256
            let mut has_third_party_drift = false;
            for m in &plan.mutations {
                let current_hash = if m.path.exists() {
                    let cur = fs::read(&m.path).map_err(|e| {
                        FusionError::new(
                            FusionErrorCode::RecoveryRequired,
                            format!("恢复检查读取文件失败: {}", e),
                            false,
                            "review_conflict",
                        )
                    })?;
                    Some(sha256_hex(&cur))
                } else {
                    None
                };
                let matches_old = current_hash == m.old_sha256;
                let matches_new = current_hash == m.new_sha256;
                if !matches_old && !matches_new {
                    has_third_party_drift = true;
                    break;
                }
            }

            if has_third_party_drift {
                journal.stage = TxStage::Conflict;
                journal
                    .events
                    .push("recovery_frozen_third_party_drift".to_string());
                let j_enc = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())?;
                write_private_atomic(&journal_file, &j_enc)?;
                report.conflicts += 1;
                continue;
            }

            for m in plan.mutations.iter().rev() {
                cleanup_stage_files_for(&m.path);
                let kind_static: &'static str = match m.allowlisted_kind.as_str() {
                    "antigravity_lab" => "antigravity_lab",
                    _ => "antigravity_original",
                };
                match &m.before_state {
                    BeforeFileState::Bytes(orig) => {
                        let needs_restore = if m.path.exists() {
                            fs::read(&m.path).map(|c| c != *orig).unwrap_or(true)
                        } else {
                            true
                        };
                        if needs_restore {
                            atomic_replace_client_file(&m.path, kind_static, orig)?;
                        }
                    }
                    BeforeFileState::Absent => {
                        if m.path.is_file() {
                            let _ = RestrictedTarget::resolve_client_config(&m.path, kind_static)
                                .map_err(|e| {
                                    FusionError::new(
                                        FusionErrorCode::Untrusted,
                                        format!("恢复删除受限检查失败: {}", e),
                                        false,
                                        "review_conflict",
                                    )
                                })?;
                            let _ = fs::remove_file(&m.path);
                        }
                    }
                }
            }

            journal.stage = TxStage::RolledBack;
            journal.events.push("recovered_rolled_back".to_string());
            let j_enc = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())?;
            write_private_atomic(&journal_file, &j_enc)?;
            report.rolled_back += 1;
        }

        Ok(report)
    }

    pub fn preview(
        &self,
        paths: &ClientTargetPaths,
        action: ClientAction,
        attach_cfg: Option<&ClientAttachConfig>,
        route_ref: Option<&str>,
        confirm_conflicts: Option<&[String]>,
        expected_snapshot_token: Option<&str>,
    ) -> Result<PreparedClientPlan, FusionError> {
        paths.validate_restricted_targets()?;
        let _ = self.recover_unfinished_transactions()?;

        let target_id = compute_target_id(
            paths.target,
            &paths.profile_name,
            &paths.profile_dir,
            &["model-connections.json", "native-model-slots.json"],
        );

        let owner_ledger = self.load_owner_ledger(&target_id)?;
        let legacy_manifest = read_legacy_manifest_readonly(&paths.connections_path);
        let legacy_backups = find_legacy_backups_readonly(&paths.connections_path);

        if let Some(ref ledger) = owner_ledger {
            if let Some(ref foreign) = ledger.foreign_owner_tag {
                return Err(FusionError::new(
                    FusionErrorCode::ForeignOwner,
                    format!("客户端配置当前由外部实例（{}）托管，禁止双写", foreign),
                    false,
                    "disconnect_foreign_owner",
                ));
            }
            if !ledger.owner_instance_id.is_empty()
                && ledger.owner_instance_id != self.instance_id
                && matches!(action, ClientAction::Attach | ClientAction::Update)
            {
                return Err(FusionError::new(
                    FusionErrorCode::ForeignOwner,
                    "客户端配置归属于另一个活跃智枢实例，已拒绝双写",
                    false,
                    "disconnect_foreign_owner",
                ));
            }
        }
        if let Some(ref lm) = legacy_manifest {
            if let Some(ref foreign) = lm.foreign_owner {
                return Err(FusionError::new(
                    FusionErrorCode::ForeignOwner,
                    format!("检测到外部独立版（{}）声明了该配置所有权，禁止双写", foreign),
                    false,
                    "disconnect_foreign_owner",
                ));
            }
        }
        if let Some(rr) = route_ref {
            if rr.trim_start().starts_with("foreign:") {
                return Err(FusionError::new(
                    FusionErrorCode::ForeignOwner,
                    "外部独立版正在占用目标客户端配置，禁止双写",
                    false,
                    "disconnect_foreign_owner",
                ));
            }
        }

        if !paths.connections_path.is_file() {
            return Err(FusionError::new(
                FusionErrorCode::Unavailable,
                "没有找到该软件的模型配置",
                false,
                "check_client_installed",
            ));
        }

        let conn_raw = fs::read(&paths.connections_path).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("读取模型配置失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        let snapshot_token = sha256_hex(&conn_raw);

        if let Some(expected) = expected_snapshot_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if expected != snapshot_token {
                return Err(FusionError::new(
                    FusionErrorCode::Drift,
                    "配置文件在预览后已发生变化，请重新预览后再试",
                    false,
                    "re_preview",
                ));
            }
        }

        let (entries, conn_fmt) = parse_json_array_with_format(&conn_raw).map_err(map_slots_err)?;

        let slots_raw_opt = if paths.slots_path.is_file() {
            Some(fs::read(&paths.slots_path).map_err(|e| {
                FusionError::new(
                    FusionErrorCode::Unavailable,
                    format!("读取槽位配置失败: {}", e),
                    false,
                    "check_disk",
                )
            })?)
        } else {
            None
        };

        let slots_parsed_opt = match slots_raw_opt.as_deref() {
            Some(raw) => Some(parse_ordered_slots_with_format(raw).map_err(map_slots_err)?),
            None => None,
        };

        let mut evidenced_short_ids: HashSet<String> = HashSet::new();
        if let Some(ref ledger) = owner_ledger {
            for s in &ledger.evidenced_short_ids {
                evidenced_short_ids.insert(s.to_ascii_lowercase());
            }
            for rec in &ledger.managed_entries {
                evidenced_short_ids.insert(derive_short_id12(&rec.id).to_ascii_lowercase());
            }
        }
        if let Some(ref lm) = legacy_manifest {
            for rec in &lm.managed_entries {
                evidenced_short_ids.insert(derive_short_id12(&rec.id).to_ascii_lowercase());
            }
        }
        for (_, bak_path) in &legacy_backups {
            collect_lingohub_evidence_from_backup(bak_path, &mut evidenced_short_ids);
        }

        let epoch = self.current_epoch();
        let expires_at = now_unix_ms_i64() + PLAN_TTL_MS;

        let plan = match action {
            ClientAction::Repair => self.build_repair_plan(
                paths,
                &target_id,
                epoch,
                expires_at,
                &conn_raw,
                &entries,
                &conn_fmt,
                slots_raw_opt.as_deref(),
                slots_parsed_opt.as_ref(),
                owner_ledger.as_ref(),
                legacy_manifest.as_ref(),
                &mut evidenced_short_ids,
                &snapshot_token,
            )?,
            ClientAction::Attach | ClientAction::Update => {
                let cfg = attach_cfg.ok_or_else(|| {
                    FusionError::new(
                        FusionErrorCode::Unavailable,
                        "缺少中继接入参数",
                        false,
                        "enable_webquota",
                    )
                })?;
                self.build_attach_plan(
                    paths,
                    action,
                    &target_id,
                    epoch,
                    expires_at,
                    cfg,
                    &conn_raw,
                    &entries,
                    &conn_fmt,
                    slots_raw_opt.as_deref(),
                    slots_parsed_opt.as_ref(),
                    owner_ledger.as_ref(),
                    legacy_manifest.as_ref(),
                    &mut evidenced_short_ids,
                    &snapshot_token,
                )?
            }
            ClientAction::Withdraw => self.build_withdraw_plan(
                paths,
                &target_id,
                epoch,
                expires_at,
                &conn_raw,
                &entries,
                &conn_fmt,
                slots_raw_opt.as_deref(),
                slots_parsed_opt.as_ref(),
                owner_ledger.as_ref(),
                legacy_manifest.as_ref(),
                &legacy_backups,
                confirm_conflicts.unwrap_or(&[]),
                &snapshot_token,
            )?,
        };

        if plan.preview.plan_id.is_some() {
            let mut guard = self.pending_plans.lock().unwrap_or_else(|p| p.into_inner());
            guard.retain(|_, p| p.expires_at_unix_ms >= now_unix_ms_i64());
            guard.insert(plan.plan_id.clone(), plan.clone());
        }

        Ok(plan)
    }

    pub fn preview_restore_legacy_backup(
        &self,
        paths: &ClientTargetPaths,
    ) -> Result<PreparedClientPlan, FusionError> {
        paths.validate_restricted_targets()?;
        let _ = self.recover_unfinished_transactions()?;
        let target_id = compute_target_id(
            paths.target,
            &paths.profile_name,
            &paths.profile_dir,
            &["model-connections.json", "native-model-slots.json"],
        );
        let mut candidates = find_legacy_backups_readonly(&paths.connections_path);
        let conn_raw = if paths.connections_path.is_file() {
            fs::read(&paths.connections_path).map_err(|e| {
                FusionError::new(
                    FusionErrorCode::Unavailable,
                    format!("读取模型配置失败: {}", e),
                    false,
                    "check_disk",
                )
            })?
        } else if candidates.is_empty() {
            return Err(FusionError::new(
                FusionErrorCode::Unavailable,
                "没有找到该软件的模型配置",
                false,
                "check_client_installed",
            ));
        } else {
            Vec::new()
        };

        if candidates.is_empty() {
            return Ok(PreparedClientPlan {
                plan_id: uuid::Uuid::new_v4().to_string(),
                plan_digest: [0u8; 32],
                instance_id: self.instance_id.clone(),
                epoch: self.current_epoch(),
                expires_at_unix_ms: now_unix_ms_i64() + PLAN_TTL_MS,
                target: paths.target,
                action: ClientAction::Withdraw,
                target_paths: paths.clone(),
                target_id,
                preview: PreviewPlan {
                    plan_id: None,
                    expires_at: None,
                    change_count: 0,
                    conflict_count: 0,
                    changes: Vec::new(),
                },
                outcome_if_no_change: CommitOutcomeState::NoChange,
                legacy_backup_only: false,
                legacy_restore_source: None,
                revert_to_remove: Vec::new(),
                revert_kept_user_count: 0,
                revert_conflicts: Vec::new(),
                snapshot_token: sha256_hex(&conn_raw),
                mutations: Vec::new(),
                next_owner_ledger: None,
                confirm_conflicts: Vec::new(),
                models_written: Vec::new(),
            });
        }

        let (_, latest_backup) = candidates.pop().expect("non-empty candidates");
        let backup_bytes = fs::read(&latest_backup).map_err(|e| {
            FusionError::new(
                FusionErrorCode::Unavailable,
                format!("读取旧版备份失败: {}", e),
                false,
                "check_disk",
            )
        })?;
        let before_state = if paths.connections_path.is_file() {
            BeforeFileState::Bytes(conn_raw.clone())
        } else {
            BeforeFileState::Absent
        };
        let old_sha = if paths.connections_path.is_file() {
            Some(sha256_hex(&conn_raw))
        } else {
            None
        };
        let new_sha = sha256_hex(&backup_bytes);
        let mutations = vec![TxFileMutation {
            path: paths.connections_path.clone(),
            allowlisted_kind: paths.target.allowlisted_kind().to_string(),
            before_state,
            old_sha256: old_sha,
            new_bytes: Some(backup_bytes),
            new_sha256: Some(new_sha),
        }];
        let plan_id = uuid::Uuid::new_v4().to_string();
        let epoch = self.current_epoch();
        let expires_at = now_unix_ms_i64() + PLAN_TTL_MS;
        let digest = compute_plan_digest(
            &plan_id,
            &target_id,
            ClientAction::Withdraw,
            &self.instance_id,
            epoch,
            &mutations,
        );
        let plan = PreparedClientPlan {
            plan_id: plan_id.clone(),
            plan_digest: digest,
            instance_id: self.instance_id.clone(),
            epoch,
            expires_at_unix_ms: expires_at,
            target: paths.target,
            action: ClientAction::Withdraw,
            target_paths: paths.clone(),
            target_id,
            preview: PreviewPlan {
                plan_id: Some(plan_id.clone()),
                expires_at: Some(expires_at),
                change_count: 1,
                conflict_count: 0,
                changes: vec![SanitizedChange {
                    action: "withdraw".to_string(),
                    target_alias: paths.target.folder_name().to_string(),
                    relative_label: "model-connections.json".to_string(),
                    masked_diff: "整份恢复为历史旧版备份".to_string(),
                }],
            },
            outcome_if_no_change: CommitOutcomeState::Applied,
            legacy_backup_only: true,
            legacy_restore_source: Some(latest_backup),
            revert_to_remove: Vec::new(),
            revert_kept_user_count: 0,
            revert_conflicts: Vec::new(),
            snapshot_token: sha256_hex(&conn_raw),
            mutations,
            next_owner_ledger: None,
            confirm_conflicts: Vec::new(),
            models_written: Vec::new(),
        };
        let mut guard = self.pending_plans.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(plan_id, plan.clone());
        Ok(plan)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_repair_plan(
        &self,
        paths: &ClientTargetPaths,
        target_id: &str,
        epoch: u64,
        expires_at: i64,
        conn_raw: &[u8],
        entries: &[Value],
        conn_fmt: &TextFileFormat,
        slots_raw_opt: Option<&[u8]>,
        slots_parsed_opt: Option<&(OrderedJsonObject, TextFileFormat)>,
        owner_ledger: Option<&OwnerLedger>,
        legacy_manifest: Option<&LegacyConnectManifest>,
        evidenced_short_ids: &mut HashSet<String>,
        snapshot_token: &str,
    ) -> Result<PreparedClientPlan, FusionError> {
        let mut prior_by_id: BTreeMap<String, Option<Value>> = BTreeMap::new();
        if let Some(ledger) = owner_ledger {
            for rec in &ledger.managed_entries {
                prior_by_id.insert(rec.id.clone(), rec.prior_entry.clone());
            }
        }
        if let Some(lm) = legacy_manifest {
            for rec in &lm.managed_entries {
                prior_by_id
                    .entry(rec.id.clone())
                    .or_insert_with(|| rec.prior_entry.clone());
            }
        }

        let mut cleaned_entries = Vec::with_capacity(entries.len());
        let mut removed_conn_ids = Vec::new();
        for item in entries {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                if id.starts_with("lingohub-webquota-") {
                    evidenced_short_ids.insert(derive_short_id12(id).to_ascii_lowercase());
                    if let Some(Some(prior)) = prior_by_id.get(id) {
                        cleaned_entries.push(prior.clone());
                    }
                    removed_conn_ids.push(id.to_string());
                    continue;
                }
            }
            cleaned_entries.push(item.clone());
        }

        let conn_changed = !removed_conn_ids.is_empty();
        let next_conn_bytes = if conn_changed {
            render_json_with_format(&cleaned_entries, conn_fmt).map_err(map_slots_err)?
        } else {
            conn_raw.to_vec()
        };

        let mut mutations = Vec::new();
        let mut changes = Vec::new();
        if conn_changed {
            let new_sha = sha256_hex(&next_conn_bytes);
            mutations.push(TxFileMutation {
                path: paths.connections_path.clone(),
                allowlisted_kind: paths.target.allowlisted_kind().to_string(),
                before_state: BeforeFileState::Bytes(conn_raw.to_vec()),
                old_sha256: Some(sha256_hex(conn_raw)),
                new_bytes: Some(next_conn_bytes.clone()),
                new_sha256: Some(new_sha),
            });
            changes.push(SanitizedChange {
                action: "repair".to_string(),
                target_alias: paths.target.folder_name().to_string(),
                relative_label: "model-connections.json".to_string(),
                masked_diff: format!("清理 {} 条历史遗留受管连接条目", removed_conn_ids.len()),
            });
        }

        let mut next_slots_bytes_for_h1 = slots_raw_opt.map(|b| b.to_vec());
        if let (Some(slots_raw), Some((slots_obj, slots_fmt))) = (slots_raw_opt, slots_parsed_opt)
        {
            let analysis = analyze_orphan_slots(&cleaned_entries, slots_obj, evidenced_short_ids);
            if !analysis.confirmed_orphan_keys.is_empty() {
                let remove_set: HashSet<String> =
                    analysis.confirmed_orphan_keys.iter().cloned().collect();
                let cleaned_slots = remove_slot_keys(slots_obj, &remove_set);
                let next_slots_bytes =
                    render_json_with_format(&cleaned_slots, slots_fmt).map_err(map_slots_err)?;
                let new_sha = sha256_hex(&next_slots_bytes);
                next_slots_bytes_for_h1 = Some(next_slots_bytes.clone());
                mutations.push(TxFileMutation {
                    path: paths.slots_path.clone(),
                    allowlisted_kind: paths.target.allowlisted_kind().to_string(),
                    before_state: BeforeFileState::Bytes(slots_raw.to_vec()),
                    old_sha256: Some(sha256_hex(slots_raw)),
                    new_bytes: Some(next_slots_bytes),
                    new_sha256: Some(new_sha),
                });
                changes.push(SanitizedChange {
                    action: "repair".to_string(),
                    target_alias: paths.target.folder_name().to_string(),
                    relative_label: "native-model-slots.json".to_string(),
                    masked_diff: format!(
                        "清理 {} 条已确认孤儿槽位键（保留用户与外部有效槽位）",
                        analysis.confirmed_orphan_keys.len()
                    ),
                });
            }
        }

        if mutations.is_empty() {
            return Ok(PreparedClientPlan {
                plan_id: uuid::Uuid::new_v4().to_string(),
                plan_digest: [0u8; 32],
                instance_id: self.instance_id.clone(),
                epoch,
                expires_at_unix_ms: expires_at,
                target: paths.target,
                action: ClientAction::Repair,
                target_paths: paths.clone(),
                target_id: target_id.to_string(),
                preview: PreviewPlan {
                    plan_id: None,
                    expires_at: None,
                    change_count: 0,
                    conflict_count: 0,
                    changes: Vec::new(),
                },
                outcome_if_no_change: CommitOutcomeState::NoChange,
                legacy_backup_only: false,
                legacy_restore_source: None,
                revert_to_remove: Vec::new(),
                revert_kept_user_count: cleaned_entries.len(),
                revert_conflicts: Vec::new(),
                snapshot_token: snapshot_token.to_string(),
                mutations: Vec::new(),
                next_owner_ledger: None,
                confirm_conflicts: Vec::new(),
                models_written: Vec::new(),
            });
        }

        let mut ev_vec: Vec<String> = evidenced_short_ids.iter().cloned().collect();
        ev_vec.sort();
        let next_gen = owner_ledger.map(|l| l.generation + 1).unwrap_or(1);
        let h1_conn_sha = sha256_hex(&next_conn_bytes);
        let h1_slots_sha = next_slots_bytes_for_h1.as_deref().map(sha256_hex);

        let next_ledger = OwnerLedger {
            version: 1,
            target_id: target_id.to_string(),
            owner_instance_id: self.instance_id.clone(),
            foreign_owner_tag: None,
            generation: next_gen,
            legacy_repaired: true,
            h1_connections_sha256: Some(h1_conn_sha),
            h1_connections_bytes: Some(next_conn_bytes),
            h1_slots_sha256: h1_slots_sha,
            h1_slots_bytes: next_slots_bytes_for_h1,
            managed_entries: Vec::new(),
            evidenced_short_ids: ev_vec,
        };

        let plan_id = uuid::Uuid::new_v4().to_string();
        let digest = compute_plan_digest(
            &plan_id,
            target_id,
            ClientAction::Repair,
            &self.instance_id,
            epoch,
            &mutations,
        );

        Ok(PreparedClientPlan {
            plan_id: plan_id.clone(),
            plan_digest: digest,
            instance_id: self.instance_id.clone(),
            epoch,
            expires_at_unix_ms: expires_at,
            target: paths.target,
            action: ClientAction::Repair,
            target_paths: paths.clone(),
            target_id: target_id.to_string(),
            preview: PreviewPlan {
                plan_id: Some(plan_id),
                expires_at: Some(expires_at),
                change_count: changes.len(),
                conflict_count: 0,
                changes,
            },
            outcome_if_no_change: CommitOutcomeState::Applied,
            legacy_backup_only: false,
            legacy_restore_source: None,
            revert_to_remove: Vec::new(),
            revert_kept_user_count: cleaned_entries.len(),
            revert_conflicts: Vec::new(),
            snapshot_token: snapshot_token.to_string(),
            mutations,
            next_owner_ledger: Some(next_ledger),
            confirm_conflicts: Vec::new(),
            models_written: Vec::new(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_attach_plan(
        &self,
        paths: &ClientTargetPaths,
        action: ClientAction,
        target_id: &str,
        epoch: u64,
        expires_at: i64,
        cfg: &ClientAttachConfig,
        conn_raw: &[u8],
        entries: &[Value],
        conn_fmt: &TextFileFormat,
        slots_raw_opt: Option<&[u8]>,
        slots_parsed_opt: Option<&(OrderedJsonObject, TextFileFormat)>,
        owner_ledger: Option<&OwnerLedger>,
        legacy_manifest: Option<&LegacyConnectManifest>,
        evidenced_short_ids: &mut HashSet<String>,
        snapshot_token: &str,
    ) -> Result<PreparedClientPlan, FusionError> {
        let mut prior_by_id: BTreeMap<String, Option<Value>> = BTreeMap::new();
        if let Some(ledger) = owner_ledger {
            for rec in &ledger.managed_entries {
                prior_by_id.insert(rec.id.clone(), rec.prior_entry.clone());
            }
        }
        if let Some(lm) = legacy_manifest {
            for rec in &lm.managed_entries {
                prior_by_id
                    .entry(rec.id.clone())
                    .or_insert_with(|| rec.prior_entry.clone());
            }
        }

        let mut kept_entries = Vec::with_capacity(entries.len());
        let mut existing_managed: Vec<Value> = Vec::new();
        for item in entries {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                if id.starts_with("lingohub-webquota-") {
                    evidenced_short_ids.insert(derive_short_id12(id).to_ascii_lowercase());
                    existing_managed.push(item.clone());
                    continue;
                }
            }
            kept_entries.push(item.clone());
        }

        let clean_base = cfg.relay_base_v1.trim_end_matches('/');
        let chosen_models = collect_chat_models(&cfg.models);
        let mut next_entries = kept_entries.clone();
        let mut managed_entries = Vec::with_capacity(chosen_models.len());

        for model in &chosen_models {
            let id = format!("lingohub-webquota-{}", model);
            evidenced_short_ids.insert(derive_short_id12(&id).to_ascii_lowercase());
            let entry_val = json!({
                "id": id,
                "baseUrl": clean_base,
                "model": model,
                "apiKey": cfg.api_key,
                "contextTokens": DEFAULT_CONTEXT_LENGTH,
                "providerContextTokens": DEFAULT_CONTEXT_LENGTH,
                "supportsImages": true,
            });
            let prior_entry = prior_by_id.remove(&id).flatten();
            let entry_action = if prior_entry.is_some() {
                "replaced".to_string()
            } else {
                "created".to_string()
            };
            managed_entries.push(ManagedEntrySnapshot {
                id,
                action: entry_action,
                prior_entry,
                written_hash: canonical_value_hash(&entry_val),
                written_entry: entry_val.clone(),
            });
            next_entries.push(entry_val);
        }

        // Check if current model-connections.json already matches next_entries canonically AND owner ledger is synced
        let entries_unchanged = entries.len() == next_entries.len()
            && entries
                .iter()
                .zip(next_entries.iter())
                .all(|(a, b)| canonical_value_hash(a) == canonical_value_hash(b));
        let ledger_synced = owner_ledger.is_some_and(|l| {
            l.owner_instance_id == self.instance_id
                && l.managed_entries.len() == managed_entries.len()
                && l.managed_entries
                    .iter()
                    .zip(managed_entries.iter())
                    .all(|(a, b)| a.id == b.id && a.written_hash == b.written_hash)
        });

        // Establish clean H1 baseline (without H0 legacy orphans or legacy lingohub-webquota-* entries)
        let has_prior_to_restore = managed_entries.iter().any(|r| r.prior_entry.is_some());
        let (h1_conn_bytes, h1_conn_sha) = if existing_managed.is_empty() && !has_prior_to_restore {
            // Current file has no managed entries, so its exact raw bytes ARE the clean H1 baseline
            (conn_raw.to_vec(), sha256_hex(conn_raw))
        } else if let Some(ledger) =
            owner_ledger.filter(|l| l.h1_connections_bytes.is_some())
        {
            let b = ledger.h1_connections_bytes.clone().unwrap_or_default();
            let s = ledger
                .h1_connections_sha256
                .clone()
                .unwrap_or_else(|| sha256_hex(&b));
            (b, s)
        } else {
            let mut h1_entries = kept_entries.clone();
            for rec in &managed_entries {
                if let Some(ref prior) = rec.prior_entry {
                    h1_entries.push(prior.clone());
                }
            }
            let bytes = render_json_with_format(&h1_entries, conn_fmt).map_err(map_slots_err)?;
            let sha = sha256_hex(&bytes);
            (bytes, sha)
        };

        let mut h1_slots_bytes = slots_raw_opt.map(|b| b.to_vec());
        let mut h1_slots_sha = slots_raw_opt.map(sha256_hex);
        let mut mutations = Vec::new();
        let mut changes = Vec::new();

        if let (Some(slots_raw), Some((slots_obj, slots_fmt))) = (slots_raw_opt, slots_parsed_opt)
        {
            let analysis = analyze_orphan_slots(&kept_entries, slots_obj, evidenced_short_ids);
            if !analysis.confirmed_orphan_keys.is_empty() {
                let remove_set: HashSet<String> =
                    analysis.confirmed_orphan_keys.iter().cloned().collect();
                let cleaned_slots = remove_slot_keys(slots_obj, &remove_set);
                let clean_slots_bytes =
                    render_json_with_format(&cleaned_slots, slots_fmt).map_err(map_slots_err)?;
                h1_slots_sha = Some(sha256_hex(&clean_slots_bytes));
                h1_slots_bytes = Some(clean_slots_bytes);
            } else if let Some(ledger) = owner_ledger {
                if ledger.h1_slots_bytes.is_some() {
                    h1_slots_bytes = ledger.h1_slots_bytes.clone();
                    h1_slots_sha = ledger.h1_slots_sha256.clone();
                }
            }
            let _ = slots_raw;
        }

        if entries_unchanged && ledger_synced {
            return Ok(PreparedClientPlan {
                plan_id: uuid::Uuid::new_v4().to_string(),
                plan_digest: [0u8; 32],
                instance_id: self.instance_id.clone(),
                epoch,
                expires_at_unix_ms: expires_at,
                target: paths.target,
                action,
                target_paths: paths.clone(),
                target_id: target_id.to_string(),
                preview: PreviewPlan {
                    plan_id: None,
                    expires_at: None,
                    change_count: 0,
                    conflict_count: 0,
                    changes: Vec::new(),
                },
                outcome_if_no_change: CommitOutcomeState::NoChange,
                legacy_backup_only: false,
                legacy_restore_source: None,
                revert_to_remove: Vec::new(),
                revert_kept_user_count: kept_entries.len(),
                revert_conflicts: Vec::new(),
                snapshot_token: snapshot_token.to_string(),
                mutations: Vec::new(),
                next_owner_ledger: None,
                confirm_conflicts: Vec::new(),
                models_written: chosen_models,
            });
        }

        let next_conn_bytes = if entries_unchanged {
            conn_raw.to_vec()
        } else {
            render_json_with_format(&next_entries, conn_fmt).map_err(map_slots_err)?
        };
        if !entries_unchanged {
            let new_sha = sha256_hex(&next_conn_bytes);
            mutations.push(TxFileMutation {
                path: paths.connections_path.clone(),
                allowlisted_kind: paths.target.allowlisted_kind().to_string(),
                before_state: BeforeFileState::Bytes(conn_raw.to_vec()),
                old_sha256: Some(sha256_hex(conn_raw)),
                new_bytes: Some(next_conn_bytes),
                new_sha256: Some(new_sha),
            });
            changes.push(SanitizedChange {
                action: action.as_str().to_string(),
                target_alias: paths.target.folder_name().to_string(),
                relative_label: "model-connections.json".to_string(),
                masked_diff: format!(
                    "写入 {} 个网页额度模型至 {}（保留 {} 项已有配置，密钥已脱敏）",
                    chosen_models.len(),
                    clean_base,
                    kept_entries.len()
                ),
            });
        } else {
            changes.push(SanitizedChange {
                action: action.as_str().to_string(),
                target_alias: paths.target.folder_name().to_string(),
                relative_label: "owners".to_string(),
                masked_diff: "同步所有权账本与清洁基准 H1".to_string(),
            });
        }

        let mut ev_vec: Vec<String> = evidenced_short_ids.iter().cloned().collect();
        ev_vec.sort();
        let next_gen = owner_ledger.map(|l| l.generation + 1).unwrap_or(1);
        let next_ledger = OwnerLedger {
            version: 1,
            target_id: target_id.to_string(),
            owner_instance_id: self.instance_id.clone(),
            foreign_owner_tag: None,
            generation: next_gen,
            legacy_repaired: owner_ledger.is_some_and(|l| l.legacy_repaired),
            h1_connections_sha256: Some(h1_conn_sha),
            h1_connections_bytes: Some(h1_conn_bytes),
            h1_slots_sha256: h1_slots_sha,
            h1_slots_bytes: h1_slots_bytes,
            managed_entries,
            evidenced_short_ids: ev_vec,
        };

        let plan_id = uuid::Uuid::new_v4().to_string();
        let digest = compute_plan_digest(
            &plan_id,
            target_id,
            action,
            &self.instance_id,
            epoch,
            &mutations,
        );

        Ok(PreparedClientPlan {
            plan_id: plan_id.clone(),
            plan_digest: digest,
            instance_id: self.instance_id.clone(),
            epoch,
            expires_at_unix_ms: expires_at,
            target: paths.target,
            action,
            target_paths: paths.clone(),
            target_id: target_id.to_string(),
            preview: PreviewPlan {
                plan_id: Some(plan_id),
                expires_at: Some(expires_at),
                change_count: changes.len(),
                conflict_count: 0,
                changes,
            },
            outcome_if_no_change: CommitOutcomeState::Applied,
            legacy_backup_only: false,
            legacy_restore_source: None,
            revert_to_remove: Vec::new(),
            revert_kept_user_count: kept_entries.len(),
            revert_conflicts: Vec::new(),
            snapshot_token: snapshot_token.to_string(),
            mutations,
            next_owner_ledger: Some(next_ledger),
            confirm_conflicts: Vec::new(),
            models_written: chosen_models,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_withdraw_plan(
        &self,
        paths: &ClientTargetPaths,
        target_id: &str,
        epoch: u64,
        expires_at: i64,
        conn_raw: &[u8],
        entries: &[Value],
        conn_fmt: &TextFileFormat,
        slots_raw_opt: Option<&[u8]>,
        slots_parsed_opt: Option<&(OrderedJsonObject, TextFileFormat)>,
        owner_ledger: Option<&OwnerLedger>,
        legacy_manifest: Option<&LegacyConnectManifest>,
        legacy_backups: &[(String, PathBuf)],
        confirm_conflicts: &[String],
        snapshot_token: &str,
    ) -> Result<PreparedClientPlan, FusionError> {
        let managed_list: Vec<ManagedEntrySnapshot> = if let Some(ledger) = owner_ledger {
            ledger.managed_entries.clone()
        } else if let Some(lm) = legacy_manifest {
            lm.managed_entries
                .iter()
                .map(|r| ManagedEntrySnapshot {
                    id: r.id.clone(),
                    action: r.action.clone(),
                    prior_entry: r.prior_entry.clone(),
                    written_entry: r.written_entry.clone(),
                    written_hash: r.written_hash.clone(),
                })
                .collect()
        } else {
            let legacy_backup_only = !legacy_backups.is_empty();
            return Ok(PreparedClientPlan {
                plan_id: uuid::Uuid::new_v4().to_string(),
                plan_digest: [0u8; 32],
                instance_id: self.instance_id.clone(),
                epoch,
                expires_at_unix_ms: expires_at,
                target: paths.target,
                action: ClientAction::Withdraw,
                target_paths: paths.clone(),
                target_id: target_id.to_string(),
                preview: PreviewPlan {
                    plan_id: None,
                    expires_at: None,
                    change_count: 0,
                    conflict_count: 0,
                    changes: Vec::new(),
                },
                outcome_if_no_change: CommitOutcomeState::NoChange,
                legacy_backup_only,
                legacy_restore_source: None,
                revert_to_remove: Vec::new(),
                revert_kept_user_count: entries.len(),
                revert_conflicts: Vec::new(),
                snapshot_token: snapshot_token.to_string(),
                mutations: Vec::new(),
                next_owner_ledger: None,
                confirm_conflicts: Vec::new(),
                models_written: Vec::new(),
            });
        };

        let managed_by_id: HashMap<&str, &ManagedEntrySnapshot> =
            managed_list.iter().map(|r| (r.id.as_str(), r)).collect();
        let confirmed_set: HashSet<&str> = confirm_conflicts.iter().map(String::as_str).collect();

        let mut to_remove = Vec::new();
        let mut to_keep_user_count = 0usize;
        let mut conflicts = Vec::new();
        let mut next_entries = Vec::with_capacity(entries.len());
        let mut preserved_conflicts = Vec::new();
        let mut will_remove_any = false;

        for entry in entries {
            if let Some(id) = entry.get("id").and_then(|v| v.as_str()) {
                if let Some(rec) = managed_by_id.get(id) {
                    let cur_hash = canonical_value_hash(entry);
                    if cur_hash == rec.written_hash {
                        to_remove.push(id.to_string());
                        if let Some(ref prior) = rec.prior_entry {
                            next_entries.push(prior.clone());
                        }
                        will_remove_any = true;
                    } else {
                        let model = entry
                            .get("model")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        conflicts.push(RevertConflictDetail {
                            id: id.to_string(),
                            model,
                            reason: conflict_reason_masked(entry, &rec.written_entry),
                            action: if rec.prior_entry.is_some() {
                                "restore_prior".to_string()
                            } else {
                                "remove".to_string()
                            },
                        });
                        if confirmed_set.contains(id) {
                            if let Some(ref prior) = rec.prior_entry {
                                next_entries.push(prior.clone());
                            }
                            will_remove_any = true;
                        } else {
                            next_entries.push(entry.clone());
                            preserved_conflicts.push(id.to_string());
                        }
                    }
                    continue;
                }
            }
            next_entries.push(entry.clone());
            to_keep_user_count += 1;
        }

        // Determine if baseline H1 bytes match exact restoration or if user added/modified non-managed entries (MERGED)
        let mut h1_corrupted = false;
        let mut is_exact_h1 = false;
        let mut next_conn_bytes = Vec::new();

        if will_remove_any && preserved_conflicts.is_empty() {
            if let Some(ledger) = owner_ledger {
                if let (Some(ref h1_bytes), Some(ref h1_sha)) =
                    (&ledger.h1_connections_bytes, &ledger.h1_connections_sha256)
                {
                    if sha256_hex(h1_bytes) != *h1_sha {
                        h1_corrupted = true;
                    } else if let Ok((h1_entries, _)) = parse_json_array_with_format(h1_bytes) {
                        let matches_h1_semantically = h1_entries.len() == next_entries.len()
                            && h1_entries
                                .iter()
                                .zip(next_entries.iter())
                                .all(|(a, b)| canonical_value_hash(a) == canonical_value_hash(b));
                        if matches_h1_semantically {
                            is_exact_h1 = true;
                            next_conn_bytes = h1_bytes.clone();
                        }
                    }
                }
            }
        }

        if h1_corrupted {
            conflicts.push(RevertConflictDetail {
                id: "baseline-h1".to_string(),
                model: String::new(),
                reason: "H1 基准快照校验和损坏，已冻结撤回".to_string(),
                action: "freeze".to_string(),
            });
            return Ok(PreparedClientPlan {
                plan_id: uuid::Uuid::new_v4().to_string(),
                plan_digest: [0u8; 32],
                instance_id: self.instance_id.clone(),
                epoch,
                expires_at_unix_ms: expires_at,
                target: paths.target,
                action: ClientAction::Withdraw,
                target_paths: paths.clone(),
                target_id: target_id.to_string(),
                preview: PreviewPlan {
                    plan_id: None,
                    expires_at: None,
                    change_count: 0,
                    conflict_count: conflicts.len(),
                    changes: vec![SanitizedChange {
                        action: "withdraw".to_string(),
                        target_alias: paths.target.folder_name().to_string(),
                        relative_label: "model-connections.json".to_string(),
                        masked_diff: "基准快照损坏，冻结撤回操作".to_string(),
                    }],
                },
                outcome_if_no_change: CommitOutcomeState::Conflict,
                legacy_backup_only: false,
                legacy_restore_source: None,
                revert_to_remove: Vec::new(),
                revert_kept_user_count: to_keep_user_count,
                revert_conflicts: conflicts,
                snapshot_token: snapshot_token.to_string(),
                mutations: Vec::new(),
                next_owner_ledger: None,
                confirm_conflicts: confirm_conflicts.to_vec(),
                models_written: Vec::new(),
            });
        }

        if !will_remove_any {
            let outcome = if !conflicts.is_empty() {
                CommitOutcomeState::Conflict
            } else {
                CommitOutcomeState::NoChange
            };
            let changes = conflicts
                .iter()
                .map(|c| SanitizedChange {
                    action: "withdraw".to_string(),
                    target_alias: paths.target.folder_name().to_string(),
                    relative_label: "model-connections.json".to_string(),
                    masked_diff: format!("{}：{}", c.id, c.reason),
                })
                .collect();
            return Ok(PreparedClientPlan {
                plan_id: uuid::Uuid::new_v4().to_string(),
                plan_digest: [0u8; 32],
                instance_id: self.instance_id.clone(),
                epoch,
                expires_at_unix_ms: expires_at,
                target: paths.target,
                action: ClientAction::Withdraw,
                target_paths: paths.clone(),
                target_id: target_id.to_string(),
                preview: PreviewPlan {
                    plan_id: None,
                    expires_at: None,
                    change_count: 0,
                    conflict_count: conflicts.len(),
                    changes,
                },
                outcome_if_no_change: outcome,
                legacy_backup_only: false,
                legacy_restore_source: None,
                revert_to_remove: to_remove,
                revert_kept_user_count: to_keep_user_count,
                revert_conflicts: conflicts,
                snapshot_token: snapshot_token.to_string(),
                mutations: Vec::new(),
                next_owner_ledger: None,
                confirm_conflicts: confirm_conflicts.to_vec(),
                models_written: Vec::new(),
            });
        }

        if next_conn_bytes.is_empty() {
            next_conn_bytes =
                render_json_with_format(&next_entries, conn_fmt).map_err(map_slots_err)?;
        }

        let mut mutations = vec![TxFileMutation {
            path: paths.connections_path.clone(),
            allowlisted_kind: paths.target.allowlisted_kind().to_string(),
            before_state: BeforeFileState::Bytes(conn_raw.to_vec()),
            old_sha256: Some(sha256_hex(conn_raw)),
            new_bytes: Some(next_conn_bytes.clone()),
            new_sha256: Some(sha256_hex(&next_conn_bytes)),
        }];

        let mut changes = vec![SanitizedChange {
            action: "withdraw".to_string(),
            target_alias: paths.target.folder_name().to_string(),
            relative_label: "model-connections.json".to_string(),
            masked_diff: if is_exact_h1 {
                format!("精确撤回至干净基准 H1（保留 {} 项用户配置）", to_keep_user_count)
            } else {
                format!(
                    "差量撤回 {} 项受管配置并合并保留 {} 项用户改动",
                    to_remove.len() + (conflicts.len() - preserved_conflicts.len()),
                    to_keep_user_count
                )
            },
        }];

        // Check native-model-slots.json against H1 baseline if we also hold H1 slots snapshot
        if let (Some(ledger), Some(slots_raw), Some((slots_obj, _))) =
            (owner_ledger, slots_raw_opt, slots_parsed_opt)
        {
            if let (Some(ref h1_slots_bytes), Some(ref h1_slots_sha)) =
                (&ledger.h1_slots_bytes, &ledger.h1_slots_sha256)
            {
                if sha256_hex(h1_slots_bytes) == *h1_slots_sha && slots_raw != h1_slots_bytes.as_slice()
                {
                    let mut ev = HashSet::new();
                    for s in &ledger.evidenced_short_ids {
                        ev.insert(s.to_ascii_lowercase());
                    }
                    let analysis = analyze_orphan_slots(&next_entries, slots_obj, &ev);
                    if !analysis.confirmed_orphan_keys.is_empty() {
                        // Only restore/clean slots if confirmed orphans exist and no unconfirmed conflicts remain
                        if is_exact_h1 && preserved_conflicts.is_empty() {
                            mutations.push(TxFileMutation {
                                path: paths.slots_path.clone(),
                                allowlisted_kind: paths.target.allowlisted_kind().to_string(),
                                before_state: BeforeFileState::Bytes(slots_raw.to_vec()),
                                old_sha256: Some(sha256_hex(slots_raw)),
                                new_bytes: Some(h1_slots_bytes.clone()),
                                new_sha256: Some(h1_slots_sha.clone()),
                            });
                            changes.push(SanitizedChange {
                                action: "withdraw".to_string(),
                                target_alias: paths.target.folder_name().to_string(),
                                relative_label: "native-model-slots.json".to_string(),
                                masked_diff: "恢复干净槽位基准 H1".to_string(),
                            });
                        }
                    }
                }
            }
        }

        let outcome = if is_exact_h1 {
            CommitOutcomeState::Exact
        } else {
            CommitOutcomeState::Merged
        };

        let preserved_set: HashSet<&str> = preserved_conflicts.iter().map(String::as_str).collect();
        let next_managed: Vec<ManagedEntrySnapshot> = managed_list
            .into_iter()
            .filter(|m| preserved_set.contains(m.id.as_str()))
            .collect();
        let next_gen = owner_ledger.map(|l| l.generation + 1).unwrap_or(1);
        let mut ev_vec: Vec<String> = owner_ledger
            .map(|l| l.evidenced_short_ids.clone())
            .unwrap_or_default();
        if ev_vec.is_empty() {
            for r in &next_managed {
                ev_vec.push(derive_short_id12(&r.id).to_ascii_lowercase());
            }
        }
        ev_vec.sort();
        ev_vec.dedup();

        let next_ledger = OwnerLedger {
            version: 1,
            target_id: target_id.to_string(),
            owner_instance_id: self.instance_id.clone(),
            foreign_owner_tag: None,
            generation: next_gen,
            legacy_repaired: owner_ledger.is_some_and(|l| l.legacy_repaired),
            h1_connections_sha256: Some(sha256_hex(&next_conn_bytes)),
            h1_connections_bytes: Some(next_conn_bytes),
            h1_slots_sha256: owner_ledger.and_then(|l| l.h1_slots_sha256.clone()),
            h1_slots_bytes: owner_ledger.and_then(|l| l.h1_slots_bytes.clone()),
            managed_entries: next_managed,
            evidenced_short_ids: ev_vec,
        };

        let plan_id = uuid::Uuid::new_v4().to_string();
        let digest = compute_plan_digest(
            &plan_id,
            target_id,
            ClientAction::Withdraw,
            &self.instance_id,
            epoch,
            &mutations,
        );

        Ok(PreparedClientPlan {
            plan_id: plan_id.clone(),
            plan_digest: digest,
            instance_id: self.instance_id.clone(),
            epoch,
            expires_at_unix_ms: expires_at,
            target: paths.target,
            action: ClientAction::Withdraw,
            target_paths: paths.clone(),
            target_id: target_id.to_string(),
            preview: PreviewPlan {
                plan_id: Some(plan_id),
                expires_at: Some(expires_at),
                change_count: changes.len(),
                conflict_count: conflicts.len(),
                changes,
            },
            outcome_if_no_change: outcome,
            legacy_backup_only: false,
            legacy_restore_source: None,
            revert_to_remove: to_remove,
            revert_kept_user_count: to_keep_user_count,
            revert_conflicts: conflicts,
            snapshot_token: snapshot_token.to_string(),
            mutations,
            next_owner_ledger: Some(next_ledger),
            confirm_conflicts: confirm_conflicts.to_vec(),
            models_written: Vec::new(),
        })
    }

    pub fn commit_with_receipt(
        &self,
        gate: &ApprovalGate,
        plan_id: &str,
        request_id: &str,
    ) -> Result<ClientCommitDetails, FusionError> {
        let plan = {
            let mut guard = self.pending_plans.lock().unwrap_or_else(|p| p.into_inner());
            guard.remove(plan_id).ok_or_else(|| {
                FusionError::new(
                    FusionErrorCode::StaleEpoch,
                    "预览计划不存在或已失效，请重新预览",
                    false,
                    "re_preview",
                )
            })?
        };

        // Atomically consume one-time PlanApprovalReceipt BEFORE acquiring file locks or mutating files!
        let _receipt: PlanApprovalReceipt = gate
            .consume_plan_receipt(
                request_id,
                &plan.plan_id,
                &plan.plan_digest,
                &plan.instance_id,
                plan.epoch,
                now_unix_ms_i64(),
            )
            .map_err(map_receipt_err)?;

        self.execute_verified_plan(plan)
    }

    /// Commits a `NO_CHANGE` / frozen-conflict preview without mutating any files (0 writes).
    pub fn finish_noop_plan(&self, plan: PreparedClientPlan) -> Result<ClientCommitDetails, FusionError> {
        if !plan.mutations.is_empty() {
            return Err(FusionError::new(
                FusionErrorCode::Denied,
                "存在待写入变更的计划必须经过单次审批凭证核销后方可提交",
                false,
                "request_approval",
            ));
        }
        let ledger_gen = self
            .load_owner_ledger(&plan.target_id)?
            .map(|l| l.generation)
            .unwrap_or(0);
        Ok(ClientCommitDetails {
            result: CommitResult {
                state: plan.outcome_if_no_change,
                generation: ledger_gen,
                verified: true,
            },
            target_id: plan.target_id,
            backup_ref: String::new(),
            models_written: plan.models_written,
            removed: Vec::new(),
            kept_user_count: plan.revert_kept_user_count,
            preserved_conflicts: plan
                .revert_conflicts
                .iter()
                .map(|c| c.id.clone())
                .collect(),
            legacy_backup_only: plan.legacy_backup_only,
        })
    }

    fn execute_verified_plan(
        &self,
        plan: PreparedClientPlan,
    ) -> Result<ClientCommitDetails, FusionError> {
        plan.target_paths.validate_restricted_targets()?;

        if plan.epoch != self.current_epoch() {
            return Err(FusionError::new(
                FusionErrorCode::StaleEpoch,
                "配置代次已变更，请重新预览",
                false,
                "re_preview",
            ));
        }

        let file_refs: Vec<&Path> = plan.mutations.iter().map(|m| m.path.as_path()).collect();
        let _locks = acquire_total_order_locks(
            &self.locks_dir(),
            &[&plan.target_id],
            &file_refs,
            self.lock_timeout,
        )?;

        // Check for any unfinished crash journals before proceeding
        let rec = self.recover_unfinished_transactions()?;
        if rec.conflicts > 0 {
            return Err(FusionError::new(
                FusionErrorCode::RecoveryRequired,
                "检测到未结事务存在第三方并发修改冲突，已冻结写入",
                false,
                "review_conflict",
            ));
        }

        // Verify current disk bytes match pre-hash from preview (no TOCTOU drift!)
        for m in &plan.mutations {
            let actual_sha = if m.path.exists() {
                let cur = fs::read(&m.path).map_err(|e| {
                    FusionError::new(
                        FusionErrorCode::Unavailable,
                        format!("提交前读取校验失败: {}", e),
                        false,
                        "check_disk",
                    )
                })?;
                Some(sha256_hex(&cur))
            } else {
                None
            };
            if actual_sha != m.old_sha256 {
                return Err(FusionError::new(
                    FusionErrorCode::Drift,
                    "目标配置文件在预览后已被外部修改，请重新预览",
                    false,
                    "re_preview",
                ));
            }
        }

        let tx_id = format!("tx-{}-{}", now_unix_ms_u64(), &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let tx_folder = self.tx_dir().join(&tx_id);
        ensure_private_dir(&tx_folder)?;

        let next_gen = plan
            .next_owner_ledger
            .as_ref()
            .map(|l| l.generation)
            .unwrap_or_else(|| {
                self.load_owner_ledger(&plan.target_id)
                    .ok()
                    .flatten()
                    .map(|l| l.generation + 1)
                    .unwrap_or(1)
            });

        if plan.mutations.is_empty() {
            if let Some(ref ledger) = plan.next_owner_ledger {
                self.save_owner_ledger(ledger)?;
            }
            return Ok(ClientCommitDetails {
                result: CommitResult {
                    state: plan.outcome_if_no_change,
                    generation: next_gen,
                    verified: true,
                },
                target_id: plan.target_id,
                backup_ref: tx_folder.to_string_lossy().into_owned(),
                models_written: plan.models_written,
                removed: Vec::new(),
                kept_user_count: plan.revert_kept_user_count,
                preserved_conflicts: Vec::new(),
                legacy_backup_only: plan.legacy_backup_only,
            });
        }

        // Phase 1: Prepared (persist encrypted plan & journal)
        let tx_plan = TxActionPlan {
            tx_id: tx_id.clone(),
            plan_id: plan.plan_id.clone(),
            target_id: plan.target_id.clone(),
            action: plan.action,
            instance_id: plan.instance_id.clone(),
            epoch: plan.epoch,
            created_at_ms: now_unix_ms_i64(),
            mutations: plan.mutations.clone(),
            next_owner_ledger: plan.next_owner_ledger.clone().unwrap_or_default(),
        };
        let mut journal = TxJournal {
            tx_id: tx_id.clone(),
            stage: TxStage::Prepared,
            events: vec!["prepared".to_string()],
        };
        let plan_enc = protect_state_bytes(&serde_json::to_vec(&tx_plan).unwrap_or_default())?;
        write_private_atomic(&tx_folder.join("plan.enc"), &plan_enc)?;
        let journal_enc = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())?;
        write_private_atomic(&tx_folder.join("journal.enc"), &journal_enc)?;

        self.maybe_trigger_fault(TestFaultPoint::AfterPrepareBeforeApply)?;

        // Phase 2: Applying
        journal.stage = TxStage::Applying;
        journal.events.push("applying".to_string());
        let journal_enc = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())?;
        write_private_atomic(&tx_folder.join("journal.enc"), &journal_enc)?;

        let mut applied_count = 0usize;
        for (idx, m) in plan.mutations.iter().enumerate() {
            if idx == 1 {
                self.maybe_trigger_fault(TestFaultPoint::MidApplyAfterFirstFile)?;
            }
            let kind_static = if m.allowlisted_kind == "antigravity_lab" {
                "antigravity_lab"
            } else {
                "antigravity_original"
            };
            if let Some(ref new_bytes) = m.new_bytes {
                if let Err(err) = atomic_replace_client_file(&m.path, kind_static, new_bytes) {
                    // Rollback already-applied files inside this tx
                    let _ = rollback_mutations_in_place(&plan.mutations[..applied_count]);
                    journal.stage = TxStage::RolledBack;
                    journal.events.push(format!("apply_failed_rolled_back: {}", err));
                    let _ = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())
                        .and_then(|b| write_private_atomic(&tx_folder.join("journal.enc"), &b));
                    return Err(err);
                }
            }
            applied_count += 1;
        }

        self.maybe_trigger_fault(TestFaultPoint::AfterApplyBeforeVerify)?;

        // Phase 3: Verified
        for m in &plan.mutations {
            if let Some(ref expected_sha) = m.new_sha256 {
                let actual = fs::read(&m.path).map(|b| sha256_hex(&b)).unwrap_or_default();
                if actual != *expected_sha {
                    let _ = rollback_mutations_in_place(&plan.mutations);
                    journal.stage = TxStage::RolledBack;
                    journal.events.push("verify_mismatch_rolled_back".to_string());
                    let _ = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())
                        .and_then(|b| write_private_atomic(&tx_folder.join("journal.enc"), &b));
                    return Err(FusionError::new(
                        FusionErrorCode::UnknownOutcome,
                        "写后哈希校验不匹配，已自动回滚原配置",
                        false,
                        "retry_later",
                    ));
                }
            }
        }
        journal.stage = TxStage::Verified;
        journal.events.push("verified".to_string());
        let journal_enc = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())?;
        write_private_atomic(&tx_folder.join("journal.enc"), &journal_enc)?;

        self.maybe_trigger_fault(TestFaultPoint::AfterVerifyBeforeCommit)?;

        // Phase 4: Committed
        if let Some(ref ledger) = plan.next_owner_ledger {
            self.save_owner_ledger(ledger)?;
        }
        journal.stage = TxStage::Committed;
        journal.events.push("committed".to_string());
        let journal_enc = protect_state_bytes(&serde_json::to_vec(&journal).unwrap_or_default())?;
        write_private_atomic(&tx_folder.join("journal.enc"), &journal_enc)?;

        let mut removed = plan.revert_to_remove.clone();
        for cid in &plan.confirm_conflicts {
            if !removed.contains(cid) && plan.revert_conflicts.iter().any(|c| c.id == *cid) {
                removed.push(cid.clone());
            }
        }
        let preserved_conflicts: Vec<String> = plan
            .revert_conflicts
            .iter()
            .filter(|c| !plan.confirm_conflicts.contains(&c.id))
            .map(|c| c.id.clone())
            .collect();

        Ok(ClientCommitDetails {
            result: CommitResult {
                state: plan.outcome_if_no_change,
                generation: next_gen,
                verified: true,
            },
            target_id: plan.target_id,
            backup_ref: tx_folder.to_string_lossy().into_owned(),
            models_written: plan.models_written,
            removed,
            kept_user_count: plan.revert_kept_user_count,
            preserved_conflicts,
            legacy_backup_only: plan.legacy_backup_only,
        })
    }
}

fn rollback_mutations_in_place(mutations: &[TxFileMutation]) -> Result<(), FusionError> {
    for m in mutations.iter().rev() {
        let kind_static = if m.allowlisted_kind == "antigravity_lab" {
            "antigravity_lab"
        } else {
            "antigravity_original"
        };
        match &m.before_state {
            BeforeFileState::Bytes(orig) => {
                atomic_replace_client_file(&m.path, kind_static, orig)?;
            }
            BeforeFileState::Absent => {
                if m.path.is_file() {
                    let _ = fs::remove_file(&m.path);
                }
            }
        }
    }
    Ok(())
}

fn cleanup_stage_files_for(target: &Path) {
    let Some(parent) = target.parent() else {
        return;
    };
    let Some(name) = target.file_name().and_then(|s| s.to_str()) else {
        return;
    };
    let prefix = format!(".{}.lh-stage-", name);
    if let Ok(entries) = fs::read_dir(parent) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_file() {
                if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
                    if fname.starts_with(&prefix) {
                        let _ = fs::remove_file(&p);
                    }
                }
            }
        }
    }
}

fn compute_plan_digest(
    plan_id: &str,
    target_id: &str,
    action: ClientAction,
    instance_id: &str,
    epoch: u64,
    mutations: &[TxFileMutation],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(plan_id.as_bytes());
    h.update(b"\0");
    h.update(target_id.as_bytes());
    h.update(b"\0");
    h.update(action.as_str().as_bytes());
    h.update(b"\0");
    h.update(instance_id.as_bytes());
    h.update(b"\0");
    h.update(epoch.to_le_bytes());
    for m in mutations {
        h.update(b"\0");
        h.update(m.path.to_string_lossy().as_bytes());
        h.update(b"\0");
        if let Some(ref s) = m.old_sha256 {
            h.update(s.as_bytes());
        }
        h.update(b"\0");
        if let Some(ref s) = m.new_sha256 {
            h.update(s.as_bytes());
        }
    }
    h.finalize().into()
}

fn map_slots_err(err: SlotsError) -> FusionError {
    match err {
        SlotsError::JsoncCommentsPresent => FusionError::new(
            FusionErrorCode::Drift,
            "配置文件包含 JSONC 注释，无法安全无损自动重写，请先手动审阅或清理注释",
            false,
            "review_conflict",
        ),
        SlotsError::UnsupportedEncoding(msg) => FusionError::new(
            FusionErrorCode::Drift,
            msg,
            false,
            "review_conflict",
        ),
        SlotsError::InvalidJson(msg) => FusionError::new(
            FusionErrorCode::Conflict,
            format!("模型配置文件格式无效: {}", msg),
            false,
            "review_conflict",
        ),
    }
}

fn map_receipt_err(err: PlanReceiptError) -> FusionError {
    match err {
        PlanReceiptError::KillSwitched => FusionError::new(
            FusionErrorCode::Denied,
            "系统处于紧急断开状态，所有待审批凭证已作废",
            false,
            "release_kill_switch",
        ),
        PlanReceiptError::MissingOrAlreadyConsumed => FusionError::new(
            FusionErrorCode::Denied,
            "缺少有效的单次审批凭证或凭证已被消费，禁止重放",
            false,
            "request_approval",
        ),
        PlanReceiptError::PlanMismatch | PlanReceiptError::DigestMismatch => FusionError::new(
            FusionErrorCode::Drift,
            "计划摘要与审批凭证不匹配，请重新预览并审批",
            false,
            "re_preview",
        ),
        PlanReceiptError::InstanceMismatch
        | PlanReceiptError::EpochMismatch
        | PlanReceiptError::PermissionEpochStale => FusionError::new(
            FusionErrorCode::StaleEpoch,
            "权限或实例代次已变更，审批凭证已失效，请重新预览并审批",
            false,
            "re_preview",
        ),
        PlanReceiptError::Expired => FusionError::new(
            FusionErrorCode::StaleEpoch,
            "审批凭证已过期，请重新预览并审批",
            false,
            "re_preview",
        ),
    }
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
    let mut out = Vec::new();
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

fn conflict_reason_masked(current: &Value, written: &Value) -> String {
    if let (Some(cur_obj), Some(w_obj)) = (current.as_object(), written.as_object()) {
        let mut changed_keys = Vec::new();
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
            return format!(
                "条目在接入后被手工修改（变更字段：{}）",
                changed_keys.join(", ")
            );
        }
    }
    "条目在接入后被手工修改".to_string()
}

fn legacy_manifest_path(config_path: &Path) -> PathBuf {
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model-connections.json");
    match config_path.parent() {
        Some(parent) => parent.join(format!("{}.lingohub-meta.json", file_name)),
        None => PathBuf::from(format!("{}.lingohub-meta.json", file_name)),
    }
}

fn read_legacy_manifest_readonly(config_path: &Path) -> Option<LegacyConnectManifest> {
    let p = legacy_manifest_path(config_path);
    if !p.is_file() {
        return None;
    }
    fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<LegacyConnectManifest>(&s).ok())
}

fn find_legacy_backups_readonly(config_path: &Path) -> Vec<(String, PathBuf)> {
    let Some(file_name) = config_path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Some(parent) = config_path.parent() else {
        return Vec::new();
    };
    if !parent.is_dir() {
        return Vec::new();
    }
    let prefix = format!("{}.bak-lingohub-", file_name);
    let pre_revert_prefix = format!("{}.bak-lingohub-pre-revert-", file_name);
    let mut candidates = Vec::new();
    if let Ok(entries) = fs::read_dir(parent) {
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
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    candidates
}

fn collect_lingohub_evidence_from_backup(bak_path: &Path, out_short_ids: &mut HashSet<String>) {
    let Ok(bytes) = fs::read(bak_path) else {
        return;
    };
    let Ok((arr, _)) = parse_json_array_with_format(&bytes) else {
        return;
    };
    for item in arr {
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            if id.starts_with("lingohub-webquota-") || id.starts_with("lingohubwebq") {
                out_short_ids.insert(derive_short_id12(id).to_ascii_lowercase());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webquota::slots::all_slot_keys_for_short_id;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    fn approve_plan_in_gate(
        gate: &ApprovalGate,
        plan: &PreparedClientPlan,
        req_id: &str,
    ) -> ApprovalDecision {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let g_spawn = gate.clone();
            let rid = req_id.to_string();
            let h = tokio::spawn(async move {
                for _ in 0..50 {
                    if g_spawn.pending_count() > 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                g_spawn.resolve(&rid, true, false);
            });
            let dec = gate
                .request_plan_approval(
                    ApprovalRequest {
                        id: req_id.to_string(),
                        workspace_id: "client-tx-test".to_string(),
                        kind: ApprovalKind::FileWrite,
                        allow_session_grant: false,
                        verified_facts: VerifiedApprovalFacts {
                            action_label: "测试客户端写入".to_string(),
                            risk_level: RiskLevel::Red,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    PlanApprovalBinding {
                        plan_id: plan.plan_id.clone(),
                        plan_digest: plan.plan_digest,
                        instance_id: plan.instance_id.clone(),
                        epoch: plan.epoch,
                        expires_at_unix_ms: plan.expires_at_unix_ms,
                    },
                    Duration::from_secs(2),
                    &|_| {},
                )
                .await;
            let _ = h.await;
            dec
        })
    }

    fn build_24_orphan_slots_bytes(has_bom: bool, crlf: bool) -> Vec<u8> {
        let mut entries = Vec::new();
        entries.push(("officialSlots".to_string(), json!([])));
        entries.push(("agy-ext-111122223333-low".to_string(), json!(1200)));
        entries.push(("agy-ext-111122223333-high".to_string(), json!(1201)));
        for (idx, k) in all_slot_keys_for_short_id("lingohubwebq")
            .into_iter()
            .enumerate()
        {
            entries.push((k, json!(1255 + idx)));
        }
        let obj = OrderedJsonObject(entries);
        let fmt = TextFileFormat {
            has_bom,
            style: if crlf {
                crate::webquota::slots::JsonLineStyle::PrettyCrlf
            } else {
                crate::webquota::slots::JsonLineStyle::Compact
            },
            indent: "  ".to_string(),
            trailing_newline: crlf,
            has_jsonc_comments: false,
        };
        render_json_with_format(&obj, &fmt).unwrap()
    }

    #[test]
    fn b01a_repair_24_orphans_mixed_prefix_external_valid_and_twice_reload_equivalence() {
        // Case 1: Pure 24 orphans + external valid entry + legacy .lingohub-meta.json evidence + UTF-8 BOM + CRLF
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();

        let conn_path = client_dir.join("model-connections.json");
        let slots_path = client_dir.join("native-model-slots.json");

        let mut h0_conn = b"\xEF\xBB\xBF[\r\n  {\r\n    \"id\": \"11112222-3333-4444-5555-666677778888\",\r\n    \"baseUrl\": \"http://127.0.0.1:8084/v1\",\r\n    \"model\": \"gemini-4-neon\",\r\n    \"displayName\": \"External Neon\",\r\n    \"customField\": 99\r\n  }\r\n]\r\n".to_vec();
        fs::write(&conn_path, &h0_conn).unwrap();
        let h0_slots = build_24_orphan_slots_bytes(false, false);
        fs::write(&slots_path, &h0_slots).unwrap();

        // Legacy manifest proves lingohub-webquota-* was previously installed here
        let meta_path = legacy_manifest_path(&conn_path);
        fs::write(
            &meta_path,
            serde_json::to_vec_pretty(&json!({
                "version": 1,
                "managed_entries": [{
                    "id": "lingohub-webquota-gemini-4-neon",
                    "action": "created",
                    "prior_entry": null,
                    "written_entry": {"id": "lingohub-webquota-gemini-4-neon"},
                    "written_hash": "abc"
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let coord = ClientTxCoordinator::new(&state_dir, "inst-b01a");
        let gate = ApprovalGate::new_default();
        let paths = ClientTargetPaths::from_connections_path(ClientTargetId::Lab, &conn_path);

        // Repair H0 -> H1
        let repair_plan = coord
            .preview(&paths, ClientAction::Repair, None, None, None, None)
            .unwrap();
        assert_eq!(repair_plan.preview.change_count, 1);
        assert_eq!(
            approve_plan_in_gate(&gate, &repair_plan, "req-repair-1"),
            ApprovalDecision::ApprovedOnce
        );
        let repair_res = coord
            .commit_with_receipt(&gate, &repair_plan.plan_id, "req-repair-1")
            .unwrap();
        assert_eq!(repair_res.result.state, CommitOutcomeState::Applied);
        assert!(repair_res.result.verified);

        let h1_slots_bytes = fs::read(&slots_path).unwrap();
        let (h1_slots_obj, h1_slots_fmt) = parse_ordered_slots_with_format(&h1_slots_bytes).unwrap();
        assert_eq!(h1_slots_fmt.style, crate::webquota::slots::JsonLineStyle::Compact);
        assert_eq!(h1_slots_obj.len(), 3); // officialSlots + 2 external keys; 24 orphans gone!
        assert!(h1_slots_obj.get("agy-ext-111122223333-low").is_some());
        assert!(h1_slots_obj.get("agy-ext-111122223333-high").is_some());
        assert!(h1_slots_obj.get("agy-ext-lingohubwebq").is_none());

        // Attach H1 -> H2, preserving BOM + CRLF + external entry + unknown fields
        let attach_cfg = ClientAttachConfig {
            relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
            api_key: "sk-local-secret-test".to_string(),
            models: vec!["gemini-4-neon".to_string()],
        };
        let attach_plan = coord
            .preview(&paths, ClientAction::Attach, Some(&attach_cfg), None, None, None)
            .unwrap();
        assert!(!attach_plan.preview.changes[0].masked_diff.contains("sk-local-secret-test"));
        assert_eq!(
            approve_plan_in_gate(&gate, &attach_plan, "req-attach-1"),
            ApprovalDecision::ApprovedOnce
        );
        let attach_res = coord
            .commit_with_receipt(&gate, &attach_plan.plan_id, "req-attach-1")
            .unwrap();
        assert_eq!(attach_res.result.state, CommitOutcomeState::Applied);

        // Verify no new .bak-lingohub-* or .lingohub-meta.json added to client dir
        let client_entries: Vec<String> = fs::read_dir(&client_dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .collect();
        assert!(!client_entries.iter().any(|n| n.contains(".bak-lingohub-")));

        // Verify BOM & CRLF preserved in model-connections.json
        let h2_conn = fs::read(&conn_path).unwrap();
        assert!(h2_conn.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert!(String::from_utf8_lossy(&h2_conn[3..]).contains("\r\n"));

        // Withdraw H2 -> H1 (EXACT), simulating 2 client reloads (parse + verify stability)
        let wd_plan = coord
            .preview(&paths, ClientAction::Withdraw, None, None, None, None)
            .unwrap();
        assert_eq!(
            approve_plan_in_gate(&gate, &wd_plan, "req-wd-1"),
            ApprovalDecision::ApprovedOnce
        );
        let wd_res = coord
            .commit_with_receipt(&gate, &wd_plan.plan_id, "req-wd-1")
            .unwrap();
        assert_eq!(wd_res.result.state, CommitOutcomeState::Exact);
        assert_eq!(fs::read(&conn_path).unwrap(), h0_conn);

        // Simulate 2 client reloads (parse model-connections.json & native-model-slots.json twice)
        for reload in 0..2 {
            let c_bytes = fs::read(&conn_path).unwrap();
            let s_bytes = fs::read(&slots_path).unwrap();
            let (c_arr, _) = parse_json_array_with_format(&c_bytes).unwrap();
            let (s_obj, _) = parse_ordered_slots_with_format(&s_bytes).unwrap();
            assert_eq!(c_arr.len(), 1, "reload {} connection count", reload);
            assert_eq!(c_arr[0]["id"], "11112222-3333-4444-5555-666677778888");
            assert_eq!(c_arr[0]["customField"], 99);
            assert_eq!(s_obj.len(), 3, "reload {} slot count (0 orphans)", reload);
        }

        // Case 2: Mixed same-prefix user custom entry ("lingohubwebq-custom-user") protects ALL 24 keys!
        h0_conn = serde_json::to_vec_pretty(&json!([
            {
                "id": "11112222-3333-4444-5555-666677778888",
                "baseUrl": "http://127.0.0.1:8084/v1",
                "model": "gemini-4-neon"
            },
            {
                "id": "lingohubwebq-custom-user",
                "baseUrl": "https://example.invalid/v1",
                "model": "custom-model",
                "apiKey": "sk-test-placeholder"
            }
        ]))
        .unwrap();
        fs::write(&conn_path, &h0_conn).unwrap();
        fs::write(&slots_path, &h0_slots).unwrap();
        let mixed_repair = coord
            .preview(&paths, ClientAction::Repair, None, None, None, None)
            .unwrap();
        assert_eq!(mixed_repair.preview.change_count, 0);
        assert_eq!(mixed_repair.outcome_if_no_change, CommitOutcomeState::NoChange);
        let mixed_slots_after = fs::read(&slots_path).unwrap();
        let (mixed_obj, _) = parse_ordered_slots_with_format(&mixed_slots_after).unwrap();
        assert_eq!(mixed_obj.len(), 27); // officialSlots + 2 external + ALL 24 protected lingohubwebq keys!
    }

    #[test]
    fn b01b_100x_attach_single_effective_write_dual_handle_contention_and_shared_slot_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let conn_path = client_dir.join("model-connections.json");
        fs::write(&conn_path, b"[]").unwrap();

        let coord = ClientTxCoordinator::new(&state_dir, "inst-b01b");
        let gate = ApprovalGate::new_default();
        let paths = ClientTargetPaths::from_connections_path(ClientTargetId::Lab, &conn_path);
        let cfg = ClientAttachConfig {
            relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
            api_key: "sk-local-test".to_string(),
            models: vec!["gemini-4-neon".to_string()],
        };

        let mut effective_writes = 0usize;
        for i in 0..100 {
            let plan = coord
                .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
                .unwrap();
            let res = if plan.preview.change_count == 0 {
                coord.finish_noop_plan(plan).unwrap()
            } else {
                let rid = format!("req-100-{}", i);
                assert_eq!(
                    approve_plan_in_gate(&gate, &plan, &rid),
                    ApprovalDecision::ApprovedOnce
                );
                effective_writes += 1;
                coord.commit_with_receipt(&gate, &plan.plan_id, &rid).unwrap()
            };
            if i == 0 {
                assert_eq!(res.result.state, CommitOutcomeState::Applied);
            } else {
                assert_eq!(res.result.state, CommitOutcomeState::NoChange);
            }
        }
        assert_eq!(effective_writes, 1, "100 consecutive attaches must produce exactly 1 write");

        // Dual-handle OS lock contention + shared slot cross-profile total-order locking
        let shared_slots = client_dir.join("native-model-slots.json");
        fs::write(&shared_slots, b"{\"officialSlots\":[]}").unwrap();
        let coord_fast = ClientTxCoordinator::new(&state_dir, "inst-fast")
            .with_lock_timeout(Duration::from_millis(30));

        let tid_a = compute_target_id(ClientTargetId::Lab, "A", &client_dir, &["model-connections.json", "native-model-slots.json"]);
        let tid_b = compute_target_id(ClientTargetId::Original, "B", &client_dir, &["model-connections.json", "native-model-slots.json"]);

        let held = acquire_total_order_locks(
            &coord_fast.locks_dir(),
            &[&tid_a],
            &[&conn_path, &shared_slots],
            Duration::from_millis(100),
        )
        .unwrap();

        // Different profile tid_b sharing the SAME shared_slots path must hit Busy while held
        let busy_err = acquire_total_order_locks(
            &coord_fast.locks_dir(),
            &[&tid_b],
            &[&shared_slots],
            Duration::from_millis(40),
        )
        .err()
        .expect("contended shared slot lock must return Busy");
        assert_eq!(busy_err.code, FusionErrorCode::Busy);

        // Dropping held releases lock cleanly (without deleting lock file!), allowing tid_b to succeed
        drop(held);
        assert!(coord_fast.locks_dir().join(format!("profile-{}.lock", tid_a)).is_file());
        let acquired_after = acquire_total_order_locks(
            &coord_fast.locks_dir(),
            &[&tid_b],
            &[&shared_slots],
            Duration::from_millis(200),
        )
        .unwrap();
        drop(acquired_after);

        // Concurrent threads racing on shared slot lock never deadlock
        let success_cnt = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for t in 0..4 {
            let locks_dir = coord.locks_dir();
            let s_path = shared_slots.clone();
            let c_path = conn_path.clone();
            let sc = Arc::clone(&success_cnt);
            let tid = if t % 2 == 0 { tid_a.clone() } else { tid_b.clone() };
            handles.push(std::thread::spawn(move || {
                let _g = acquire_total_order_locks(
                    &locks_dir,
                    &[&tid],
                    &[&s_path, &c_path],
                    Duration::from_secs(3),
                )
                .unwrap();
                std::thread::sleep(Duration::from_millis(5));
                sc.fetch_add(1, AtomicOrdering::SeqCst);
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(success_cnt.load(AtomicOrdering::SeqCst), 4);
    }

    #[test]
    fn b01c_crash_recovery_missing_file_drift_merged_vs_conflict_and_window_whitelist() {
        // 1. Window whitelist checks
        assert!(verify_window_label_and_url("dashboard", "http://tauri.localhost/dashboard.html", false).is_ok());
        assert!(verify_window_label_and_url("dashboard", "tauri://localhost/dashboard.html", false).is_ok());
        assert!(verify_window_label_and_url("main", "https://tauri.localhost/index.html", false).is_ok());
        assert!(verify_window_label_and_url("main", "http://localhost:1420/index.html", true).is_ok());
        // Denied windows & remote origins
        assert_eq!(
            verify_window_label_and_url("ball", "http://tauri.localhost/ball.html", false)
                .unwrap_err()
                .code,
            FusionErrorCode::Denied
        );
        assert_eq!(
            verify_window_label_and_url("edge-dock", "http://tauri.localhost/edge-dock.html", false)
                .unwrap_err()
                .code,
            FusionErrorCode::Denied
        );
        assert_eq!(
            verify_window_label_and_url("ball-menu", "http://tauri.localhost/ball-menu.html", false)
                .unwrap_err()
                .code,
            FusionErrorCode::Denied
        );
        assert_eq!(
            verify_window_label_and_url("approve", "http://tauri.localhost/approve.html", false)
                .unwrap_err()
                .code,
            FusionErrorCode::Denied
        );
        assert_eq!(
            verify_window_label_and_url("dashboard", "https://evil.example/dashboard.html", false)
                .unwrap_err()
                .code,
            FusionErrorCode::Untrusted
        );
        assert_eq!(
            verify_window_label_and_url("dashboard", "http://localhost:1420/dashboard.html", false)
                .unwrap_err()
                .code,
            FusionErrorCode::Untrusted
        );

        // 2. Missing file -> clean Unavailable error
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("Antigravity");
        fs::create_dir_all(&client_dir).unwrap();
        let conn_path = client_dir.join("model-connections.json");
        let paths = ClientTargetPaths::from_connections_path(ClientTargetId::Original, &conn_path);
        let coord = ClientTxCoordinator::new(&state_dir, "inst-b01c");
        let gate = ApprovalGate::new_default();
        let cfg = ClientAttachConfig {
            relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
            api_key: "sk-local-test".to_string(),
            models: vec!["gemini-4-neon".to_string()],
        };
        assert_eq!(
            coord
                .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
                .unwrap_err()
                .code,
            FusionErrorCode::Unavailable
        );

        // 3. Crash injection at every boundary (AfterPrepareBeforeApply, AfterApplyBeforeVerify, AfterVerifyBeforeCommit)
        let h1_bytes = b"[\n  {\n    \"id\": \"user-orig\",\n    \"model\": \"claude\"\n  }\n]\n";
        fs::write(&conn_path, h1_bytes).unwrap();

        for (idx, fault) in [
            TestFaultPoint::AfterPrepareBeforeApply,
            TestFaultPoint::AfterApplyBeforeVerify,
            TestFaultPoint::AfterVerifyBeforeCommit,
        ]
        .into_iter()
        .enumerate()
        {
            let plan = coord
                .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
                .unwrap();
            let rid = format!("req-fault-{}", idx);
            assert_eq!(
                approve_plan_in_gate(&gate, &plan, &rid),
                ApprovalDecision::ApprovedOnce
            );
            coord.set_fault_hook(Some(fault));
            let err = coord
                .commit_with_receipt(&gate, &plan.plan_id, &rid)
                .unwrap_err();
            assert_eq!(err.code, FusionErrorCode::UnknownOutcome);

            // Recovery restores exact H1 bytes
            let rec = coord.recover_unfinished_transactions().unwrap();
            assert_eq!(rec.rolled_back, 1);
            assert_eq!(fs::read(&conn_path).unwrap(), h1_bytes);
        }

        // 4. Normal attach -> user adds unmanaged entry -> Withdraw produces MERGED preserving user edit
        let p_ok = coord
            .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
            .unwrap();
        assert_eq!(
            approve_plan_in_gate(&gate, &p_ok, "req-ok-1"),
            ApprovalDecision::ApprovedOnce
        );
        coord
            .commit_with_receipt(&gate, &p_ok.plan_id, "req-ok-1")
            .unwrap();

        let mut with_user_edit: Vec<Value> =
            serde_json::from_slice(&fs::read(&conn_path).unwrap()).unwrap();
        with_user_edit.push(json!({"id": "user-added-post-attach", "model": "gpt-5", "extra": true}));
        fs::write(&conn_path, serde_json::to_vec_pretty(&with_user_edit).unwrap()).unwrap();

        let wd_merged = coord
            .preview(&paths, ClientAction::Withdraw, None, None, None, None)
            .unwrap();
        assert_eq!(
            approve_plan_in_gate(&gate, &wd_merged, "req-wd-merged"),
            ApprovalDecision::ApprovedOnce
        );
        let merged_res = coord
            .commit_with_receipt(&gate, &wd_merged.plan_id, "req-wd-merged")
            .unwrap();
        assert_eq!(merged_res.result.state, CommitOutcomeState::Merged);
        let after_merged: Vec<Value> =
            serde_json::from_slice(&fs::read(&conn_path).unwrap()).unwrap();
        assert_eq!(after_merged.len(), 2);
        assert_eq!(after_merged[0]["id"], "user-orig");
        assert_eq!(after_merged[1]["id"], "user-added-post-attach");
        assert_eq!(after_merged[1]["extra"], true);

        // 5. Re-attach -> user modifies managed entry -> Withdraw freezes as CONFLICT (0 writes)
        let p_ok2 = coord
            .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
            .unwrap();
        assert_eq!(
            approve_plan_in_gate(&gate, &p_ok2, "req-ok-2"),
            ApprovalDecision::ApprovedOnce
        );
        coord
            .commit_with_receipt(&gate, &p_ok2.plan_id, "req-ok-2")
            .unwrap();

        let mut with_conflict: Vec<Value> =
            serde_json::from_slice(&fs::read(&conn_path).unwrap()).unwrap();
        with_conflict[2]["contextTokens"] = json!(128000);
        let conflict_bytes = serde_json::to_vec_pretty(&with_conflict).unwrap();
        fs::write(&conn_path, &conflict_bytes).unwrap();

        let wd_conflict = coord
            .preview(&paths, ClientAction::Withdraw, None, None, None, None)
            .unwrap();
        assert_eq!(wd_conflict.preview.conflict_count, 1);
        assert_eq!(wd_conflict.outcome_if_no_change, CommitOutcomeState::Conflict);
        let frozen_res = coord.finish_noop_plan(wd_conflict).unwrap();
        assert_eq!(frozen_res.result.state, CommitOutcomeState::Conflict);
        assert_eq!(fs::read(&conn_path).unwrap(), conflict_bytes);

        // 6. Foreign owner refuses double-write
        let foreign_err = coord
            .preview(
                &paths,
                ClientAction::Attach,
                Some(&cfg),
                Some("foreign:standalone-8084"),
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(foreign_err.code, FusionErrorCode::ForeignOwner);
    }
}
